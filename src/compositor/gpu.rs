//! Experimental opt-in GPU / dmabuf backend with runtime EGL/GBM initialization
//! and GPU-to-CPU readback into `TermwayRenderer`'s Pixman composition pipeline.
//!
//! By default (`--gpu` disabled), `termway` remains a pure CPU Pixman compositor
//! with zero GPU driver or `/dev/dri` dependencies so headless SSH servers work
//! everywhere. When `--gpu` (`TERMWAY_GPU=1`) is enabled, this module loads
//! `libgbm.so.1`, `libEGL.so.1`, and `libGLESv2.so.2` via `dlopen` at runtime
//! (requiring zero compile-time C GPU headers or extra crates) and exposes
//! `zwp_linux_dmabuf_v1`.

use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::hash::Hash;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

use smithay::backend::allocator::{
    dmabuf::{Dmabuf, DmabufMappingMode, DmabufSyncFlags},
    Buffer as _, Format, Fourcc, Modifier,
};

use super::{MAX_DISPLAY_HEIGHT, MAX_DISPLAY_WIDTH};
use crate::error::{Result, TermwayError};

/// Standard 32-bit DRM fourcc formats supported for dmabuf readback into RGBA8888.
pub const LINEAR_DMABUF_FOURCCS: [Fourcc; 4] = [
    Fourcc::Argb8888,
    Fourcc::Xrgb8888,
    Fourcc::Abgr8888,
    Fourcc::Xbgr8888,
];

/// Cached CPU RGBA8888 frame produced from a client's committed `Dmabuf`.
#[derive(Debug, Clone)]
pub struct DmabufReadbackFrame {
    pub width: u32,
    pub height: u32,
    /// Pixel buffer in little-endian `Fourcc::Abgr8888` byte order (`[R, G, B, A]`).
    pub rgba: Vec<u8>,
}

/// Summary returned by `--query` when probing GPU/dmabuf availability.
#[derive(Debug, Clone)]
pub struct GpuProbeInfo {
    pub available: bool,
    pub device_path: Option<String>,
    pub summary: String,
}

/// Returns the baseline linear dmabuf formats supported even without EGL.
pub fn linear_dmabuf_formats() -> Vec<Format> {
    LINEAR_DMABUF_FOURCCS
        .iter()
        .map(|&code| Format {
            code,
            modifier: Modifier::Linear,
        })
        .collect()
}

/// Linux DRM character device major number (`/dev/dri/renderD*`).
const DRM_CHAR_MAJOR: u32 = 226;

/// Verifies that an opened file descriptor refers to a DRM character device (major 226)
/// and returns its `st_rdev`. Prevents hanging on FIFOs or misusing arbitrary files.
fn validate_drm_render_node_fd(fd: RawFd, path: &Path) -> Result<libc::dev_t> {
    let mut stat_buf = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, stat_buf.as_mut_ptr()) } != 0 {
        return Err(TermwayError::Renderer(format!(
            "fstat failed on {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        )));
    }
    let st = unsafe { stat_buf.assume_init() };
    if (st.st_mode & libc::S_IFMT) != libc::S_IFCHR {
        return Err(TermwayError::Renderer(format!(
            "{} is not a character device",
            path.display()
        )));
    }
    let major = libc::major(st.st_rdev);
    if major != DRM_CHAR_MAJOR {
        return Err(TermwayError::Renderer(format!(
            "{} is not a DRM device (major={})",
            path.display(),
            major
        )));
    }
    Ok(st.st_rdev)
}

fn open_drm_node_nonblocking(path: &Path) -> Result<OwnedFd> {
    let c_path = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| TermwayError::Renderer("invalid render node path".into()))?;
    let raw_fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDWR | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if raw_fd < 0 {
        return Err(TermwayError::Renderer(format!(
            "failed to open {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(raw_fd) })
}

/// Validates dmabuf format, dimensions, plane count, and checked `i32` offset/stride ranges
/// before importing into EGL/FFI or performing CPU readback.
pub fn validate_dmabuf_params(dmabuf: &Dmabuf, allow_modifiers: bool) -> Result<()> {
    let code = dmabuf.format().code;
    if !LINEAR_DMABUF_FOURCCS.contains(&code) {
        return Err(TermwayError::Renderer(format!(
            "unsupported dmabuf format: {:?}",
            code
        )));
    }

    let size = dmabuf.size();
    if size.w <= 0
        || size.h <= 0
        || (size.w as u32) > MAX_DISPLAY_WIDTH
        || (size.h as u32) > MAX_DISPLAY_HEIGHT
    {
        return Err(TermwayError::Renderer(format!(
            "dmabuf dimensions out of bounds: {}x{}",
            size.w, size.h
        )));
    }

    let num_planes = dmabuf.num_planes();
    if num_planes == 0 || num_planes > 4 {
        return Err(TermwayError::Renderer(format!(
            "unsupported dmabuf plane count: {}",
            num_planes
        )));
    }

    if !allow_modifiers && (dmabuf.has_modifier() || num_planes != 1) {
        return Err(TermwayError::Renderer(format!(
            "linear single-plane dmabuf required (modifier={:?}, planes={})",
            dmabuf.format().modifier,
            num_planes
        )));
    }

    let mut plane_count = 0usize;
    for (offset, stride) in dmabuf.offsets().zip(dmabuf.strides()) {
        if i32::try_from(offset).is_err() {
            return Err(TermwayError::Renderer(format!(
                "dmabuf plane {} offset exceeds i32::MAX: {}",
                plane_count, offset
            )));
        }
        if stride == 0 || i32::try_from(stride).is_err() {
            return Err(TermwayError::Renderer(format!(
                "dmabuf plane {} stride out of range: {}",
                plane_count, stride
            )));
        }
        plane_count += 1;
    }
    if plane_count != num_planes {
        return Err(TermwayError::Renderer(
            "dmabuf plane metadata mismatch".into(),
        ));
    }

    if !dmabuf.has_modifier() && num_planes == 1 {
        let width = size.w as usize;
        let height = size.h as usize;
        let row_bytes = width
            .checked_mul(4)
            .ok_or_else(|| TermwayError::Renderer("dmabuf row byte size overflow".into()))?;
        let offset = dmabuf
            .offsets()
            .next()
            .ok_or_else(|| TermwayError::Renderer("dmabuf missing plane 0 offset".into()))?
            as usize;
        let stride = dmabuf
            .strides()
            .next()
            .ok_or_else(|| TermwayError::Renderer("dmabuf missing plane 0 stride".into()))?
            as usize;
        if stride < row_bytes {
            return Err(TermwayError::Renderer(format!(
                "dmabuf stride {} smaller than row bytes {}",
                stride, row_bytes
            )));
        }
        let plane_span = stride
            .checked_mul(height)
            .ok_or_else(|| TermwayError::Renderer("dmabuf plane size overflow".into()))?;
        offset
            .checked_add(plane_span)
            .ok_or_else(|| TermwayError::Renderer("dmabuf offset + plane size overflow".into()))?;
    }

    Ok(())
}

/// Inserts/touches `keep` as most-recently-used and evicts oldest entries until both
/// `max_entries` and total `rgba.len() <= max_bytes` are satisfied.
pub fn prune_dmabuf_readback_map<K: Eq + Hash + Clone>(
    map: &mut HashMap<K, DmabufReadbackFrame>,
    order: &mut VecDeque<K>,
    keep: Option<&K>,
    max_bytes: usize,
    max_entries: usize,
) {
    order.retain(|k| map.contains_key(k));
    if let Some(k) = keep {
        if map.contains_key(k) {
            order.retain(|existing| existing != k);
            order.push_back(k.clone());
        }
    }

    let mut total_bytes: usize = map
        .values()
        .fold(0usize, |acc, f| acc.saturating_add(f.rgba.len()));

    while map.len() > max_entries || total_bytes > max_bytes {
        let Some(pos) = order.iter().position(|k| keep != Some(k)) else {
            break;
        };
        let Some(evict_key) = order.remove(pos) else {
            break;
        };
        if let Some(removed) = map.remove(&evict_key) {
            total_bytes = total_bytes.saturating_sub(removed.rgba.len());
        }
    }

    if total_bytes > max_bytes {
        if let Some(k) = keep {
            if let Some(removed) = map.remove(k) {
                order.retain(|existing| existing != k);
                let _ = removed;
            }
        }
    }
}

/// Discovers an accessible DRM render node (`/dev/dri/renderD*`) or returns
/// the caller-specified override path.
pub fn discover_render_node(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(path) = override_path.map(str::trim).filter(|p| !p.is_empty()) {
        let candidate = PathBuf::from(path);
        return candidate.exists().then_some(candidate);
    }

    let entries = std::fs::read_dir("/dev/dri").ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("renderD"))
        })
        .collect();
    candidates.sort();

    candidates.into_iter().find(|path| {
        open_drm_node_nonblocking(path)
            .and_then(|fd| validate_drm_render_node_fd(fd.as_raw_fd(), path))
            .is_ok()
    })
}

// ============================================================================
// Runtime EGL / GBM / GLES2 FFI constants and dynamic symbol tables
// ============================================================================

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglContext = *mut c_void;
type EglSurface = *mut c_void;
type EglImageKHR = *mut c_void;
type EglClientBuffer = *mut c_void;
type EglBoolean = c_uint;
type EglInt = i32;
type EglEnum = c_uint;

const EGL_FALSE: EglBoolean = 0;
const EGL_TRUE: EglBoolean = 1;
const EGL_NONE: EglInt = 0x3038;
const EGL_SURFACE_TYPE: EglInt = 0x3033;
const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
const EGL_WIDTH: EglInt = 0x3057;
const EGL_HEIGHT: EglInt = 0x3056;
const EGL_EXTENSIONS: EglInt = 0x3055;
const EGL_CONTEXT_CLIENT_VERSION: EglInt = 0x3098;
const EGL_OPENGL_ES2_BIT: EglInt = 0x0004;
const EGL_OPENGL_ES_API: EglEnum = 0x30A0;

const EGL_PLATFORM_GBM_KHR: EglEnum = 0x31D7;
const EGL_LINUX_DMA_BUF_EXT: EglEnum = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: EglInt = 0x3271;

const EGL_DMA_BUF_PLANE0_FD_EXT: EglInt = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EglInt = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EglInt = 0x3274;
const EGL_DMA_BUF_PLANE1_FD_EXT: EglInt = 0x3275;
const EGL_DMA_BUF_PLANE1_OFFSET_EXT: EglInt = 0x3276;
const EGL_DMA_BUF_PLANE1_PITCH_EXT: EglInt = 0x3277;
const EGL_DMA_BUF_PLANE2_FD_EXT: EglInt = 0x3278;
const EGL_DMA_BUF_PLANE2_OFFSET_EXT: EglInt = 0x3279;
const EGL_DMA_BUF_PLANE2_PITCH_EXT: EglInt = 0x327A;
const EGL_DMA_BUF_PLANE3_FD_EXT: EglInt = 0x3440;
const EGL_DMA_BUF_PLANE3_OFFSET_EXT: EglInt = 0x3441;
const EGL_DMA_BUF_PLANE3_PITCH_EXT: EglInt = 0x3442;

const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EglInt = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EglInt = 0x3444;
const EGL_DMA_BUF_PLANE1_MODIFIER_LO_EXT: EglInt = 0x3445;
const EGL_DMA_BUF_PLANE1_MODIFIER_HI_EXT: EglInt = 0x3446;
const EGL_DMA_BUF_PLANE2_MODIFIER_LO_EXT: EglInt = 0x3447;
const EGL_DMA_BUF_PLANE2_MODIFIER_HI_EXT: EglInt = 0x3448;
const EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT: EglInt = 0x3449;
const EGL_DMA_BUF_PLANE3_MODIFIER_HI_EXT: EglInt = 0x344A;

const GL_NO_ERROR: c_uint = 0;
const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE_MAG_FILTER: c_int = 0x2800;
const GL_TEXTURE_MIN_FILTER: c_int = 0x2801;
const GL_TEXTURE_WRAP_S: c_int = 0x2802;
const GL_TEXTURE_WRAP_T: c_int = 0x2803;
const GL_NEAREST: c_int = 0x2600;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;
const GL_FRAMEBUFFER: c_uint = 0x8D40;
const GL_COLOR_ATTACHMENT0: c_uint = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: c_uint = 0x8CD5;
const GL_PACK_ALIGNMENT: c_uint = 0x0D05;
const GL_RGBA: c_uint = 0x1908;
const GL_UNSIGNED_BYTE: c_uint = 0x1401;

struct DynLib {
    handle: *mut c_void,
}

unsafe impl Send for DynLib {}

impl DynLib {
    fn open(candidates: &[&str]) -> Result<Self> {
        let mut last_err = String::new();
        for name in candidates {
            let Ok(c_name) = CString::new(*name) else {
                continue;
            };
            let handle =
                unsafe { libc::dlopen(c_name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if !handle.is_null() {
                return Ok(Self { handle });
            }
            let err_ptr = unsafe { libc::dlerror() };
            if !err_ptr.is_null() {
                last_err = unsafe { CStr::from_ptr(err_ptr) }
                    .to_string_lossy()
                    .into_owned();
            }
        }
        Err(TermwayError::Renderer(format!(
            "failed to dlopen [{}]: {}",
            candidates.join(", "),
            last_err
        )))
    }

    unsafe fn sym<T: Copy>(&self, name: &CStr) -> Result<T> {
        if std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
            return Err(TermwayError::Renderer(
                "invalid FFI function pointer size".into(),
            ));
        }
        let ptr = unsafe { libc::dlsym(self.handle, name.as_ptr()) };
        if ptr.is_null() {
            return Err(TermwayError::Renderer(format!(
                "missing symbol `{}`",
                name.to_string_lossy()
            )));
        }
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
    }
}

impl Drop for DynLib {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct GbmApi {
    create_device: unsafe extern "C" fn(RawFd) -> *mut c_void,
    device_destroy: unsafe extern "C" fn(*mut c_void),
}

#[derive(Clone, Copy)]
struct EglApi {
    get_display: unsafe extern "C" fn(*mut c_void) -> EglDisplay,
    initialize: unsafe extern "C" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean,
    terminate: unsafe extern "C" fn(EglDisplay) -> EglBoolean,
    bind_api: unsafe extern "C" fn(EglEnum) -> EglBoolean,
    choose_config: unsafe extern "C" fn(
        EglDisplay,
        *const EglInt,
        *mut EglConfig,
        EglInt,
        *mut EglInt,
    ) -> EglBoolean,
    create_context:
        unsafe extern "C" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext,
    destroy_context: unsafe extern "C" fn(EglDisplay, EglContext) -> EglBoolean,
    make_current:
        unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean,
    query_string: unsafe extern "C" fn(EglDisplay, EglInt) -> *const c_char,
    get_error: unsafe extern "C" fn() -> EglInt,
    get_platform_display_ext:
        Option<unsafe extern "C" fn(EglEnum, *mut c_void, *const EglInt) -> EglDisplay>,
    create_image_khr: unsafe extern "C" fn(
        EglDisplay,
        EglContext,
        EglEnum,
        EglClientBuffer,
        *const EglInt,
    ) -> EglImageKHR,
    destroy_image_khr: unsafe extern "C" fn(EglDisplay, EglImageKHR) -> EglBoolean,
    query_dmabuf_formats_ext:
        Option<unsafe extern "C" fn(EglDisplay, EglInt, *mut i32, *mut EglInt) -> EglBoolean>,
    query_dmabuf_modifiers_ext: Option<
        unsafe extern "C" fn(
            EglDisplay,
            i32,
            EglInt,
            *mut u64,
            *mut EglBoolean,
            *mut EglInt,
        ) -> EglBoolean,
    >,
}

#[derive(Clone, Copy)]
struct GlesApi {
    gen_textures: unsafe extern "C" fn(c_int, *mut c_uint),
    delete_textures: unsafe extern "C" fn(c_int, *const c_uint),
    bind_texture: unsafe extern "C" fn(c_uint, c_uint),
    tex_parameteri: unsafe extern "C" fn(c_uint, c_uint, c_int),
    gen_framebuffers: unsafe extern "C" fn(c_int, *mut c_uint),
    delete_framebuffers: unsafe extern "C" fn(c_int, *const c_uint),
    bind_framebuffer: unsafe extern "C" fn(c_uint, c_uint),
    framebuffer_texture_2d: unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint, c_int),
    check_framebuffer_status: unsafe extern "C" fn(c_uint) -> c_uint,
    pixel_storei: unsafe extern "C" fn(c_uint, c_int),
    read_pixels: unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_uint, c_uint, *mut c_void),
    get_error: unsafe extern "C" fn() -> c_uint,
    egl_image_target_texture_2d_oes: unsafe extern "C" fn(c_uint, *mut c_void),
}

unsafe fn egl_proc_opt<T: Copy>(
    get_proc: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    name: &CStr,
) -> Option<T> {
    if std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
        return None;
    }
    let ptr = unsafe { get_proc(name.as_ptr()) };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
    }
}

/// Runtime EGL/GBM context capable of importing client dmabuf buffers and
/// reading rendered pixels back into CPU RGBA buffers for `TermwayRenderer`.
pub struct GpuBackend {
    device_path: PathBuf,
    render_node_dev_t: libc::dev_t,
    supported_formats: Vec<Format>,
    _drm_fd: OwnedFd,
    gbm_device: *mut c_void,
    egl_display: EglDisplay,
    egl_context: EglContext,
    fbo: c_uint,
    texture: c_uint,
    gbm: GbmApi,
    egl: EglApi,
    gles: GlesApi,
    _lib_gbm: DynLib,
    _lib_egl: DynLib,
    _lib_gles: DynLib,
}

unsafe impl Send for GpuBackend {}

impl std::fmt::Debug for GpuBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuBackend")
            .field("device_path", &self.device_path)
            .field("render_node_dev_t", &self.render_node_dev_t)
            .field("format_count", &self.supported_formats.len())
            .finish()
    }
}

impl Drop for GpuBackend {
    fn drop(&mut self) {
        unsafe {
            if !self.egl_display.is_null() && !self.egl_context.is_null() {
                let _ = (self.egl.make_current)(
                    self.egl_display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    self.egl_context,
                );
                if self.fbo != 0 {
                    (self.gles.delete_framebuffers)(1, &self.fbo);
                }
                if self.texture != 0 {
                    (self.gles.delete_textures)(1, &self.texture);
                }
                let _ = (self.egl.make_current)(
                    self.egl_display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                let _ = (self.egl.destroy_context)(self.egl_display, self.egl_context);
            }
            if !self.egl_display.is_null() {
                let _ = (self.egl.terminate)(self.egl_display);
            }
            if !self.gbm_device.is_null() {
                (self.gbm.device_destroy)(self.gbm_device);
            }
        }
    }
}

impl GpuBackend {
    /// Attempts to open a DRM render node and initialize GBM + surfaceless EGL + GLES2.
    pub fn open(device_override: Option<&str>) -> Result<Self> {
        let device_path = discover_render_node(device_override).ok_or_else(|| {
            if let Some(p) = device_override {
                TermwayError::Renderer(format!("DRM render node not found: {}", p))
            } else {
                TermwayError::Renderer("no accessible /dev/dri/renderD* node found".into())
            }
        })?;

        let drm_fd = open_drm_node_nonblocking(&device_path)?;
        let render_node_dev_t = validate_drm_render_node_fd(drm_fd.as_raw_fd(), &device_path)?;

        let lib_gbm = DynLib::open(&["libgbm.so.1", "libgbm.so"])?;
        let lib_egl = DynLib::open(&["libEGL.so.1", "libEGL.so"])?;
        let lib_gles = DynLib::open(&["libGLESv2.so.2", "libGLESv2.so"])?;

        let gbm = unsafe {
            GbmApi {
                create_device: lib_gbm.sym(c"gbm_create_device")?,
                device_destroy: lib_gbm.sym(c"gbm_device_destroy")?,
            }
        };

        let get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void =
            unsafe { lib_egl.sym(c"eglGetProcAddress")? };
        let egl = unsafe {
            EglApi {
                get_display: lib_egl.sym(c"eglGetDisplay")?,
                initialize: lib_egl.sym(c"eglInitialize")?,
                terminate: lib_egl.sym(c"eglTerminate")?,
                bind_api: lib_egl.sym(c"eglBindAPI")?,
                choose_config: lib_egl.sym(c"eglChooseConfig")?,
                create_context: lib_egl.sym(c"eglCreateContext")?,
                destroy_context: lib_egl.sym(c"eglDestroyContext")?,
                make_current: lib_egl.sym(c"eglMakeCurrent")?,
                query_string: lib_egl.sym(c"eglQueryString")?,
                get_error: lib_egl.sym(c"eglGetError")?,
                get_platform_display_ext: egl_proc_opt(
                    get_proc_address,
                    c"eglGetPlatformDisplayEXT",
                ),
                create_image_khr: egl_proc_opt(get_proc_address, c"eglCreateImageKHR")
                    .ok_or_else(|| TermwayError::Renderer("missing eglCreateImageKHR".into()))?,
                destroy_image_khr: egl_proc_opt(get_proc_address, c"eglDestroyImageKHR")
                    .ok_or_else(|| TermwayError::Renderer("missing eglDestroyImageKHR".into()))?,
                query_dmabuf_formats_ext: egl_proc_opt(
                    get_proc_address,
                    c"eglQueryDmaBufFormatsEXT",
                ),
                query_dmabuf_modifiers_ext: egl_proc_opt(
                    get_proc_address,
                    c"eglQueryDmaBufModifiersEXT",
                ),
            }
        };

        let gles = unsafe {
            GlesApi {
                gen_textures: lib_gles.sym(c"glGenTextures")?,
                delete_textures: lib_gles.sym(c"glDeleteTextures")?,
                bind_texture: lib_gles.sym(c"glBindTexture")?,
                tex_parameteri: lib_gles.sym(c"glTexParameteri")?,
                gen_framebuffers: lib_gles.sym(c"glGenFramebuffers")?,
                delete_framebuffers: lib_gles.sym(c"glDeleteFramebuffers")?,
                bind_framebuffer: lib_gles.sym(c"glBindFramebuffer")?,
                framebuffer_texture_2d: lib_gles.sym(c"glFramebufferTexture2D")?,
                check_framebuffer_status: lib_gles.sym(c"glCheckFramebufferStatus")?,
                pixel_storei: lib_gles.sym(c"glPixelStorei")?,
                read_pixels: lib_gles.sym(c"glReadPixels")?,
                get_error: lib_gles.sym(c"glGetError")?,
                egl_image_target_texture_2d_oes: egl_proc_opt(
                    get_proc_address,
                    c"glEGLImageTargetTexture2DOES",
                )
                .ok_or_else(|| {
                    TermwayError::Renderer("missing glEGLImageTargetTexture2DOES".into())
                })?,
            }
        };

        let gbm_device = unsafe { (gbm.create_device)(drm_fd.as_raw_fd()) };
        if gbm_device.is_null() {
            return Err(TermwayError::Renderer(format!(
                "gbm_create_device failed on {}",
                device_path.display()
            )));
        }

        // Wrap early in Self so any subsequent error cleans up via Drop cleanly.
        let mut backend = Self {
            device_path,
            render_node_dev_t,
            supported_formats: linear_dmabuf_formats(),
            _drm_fd: drm_fd,
            gbm_device,
            egl_display: std::ptr::null_mut(),
            egl_context: std::ptr::null_mut(),
            fbo: 0,
            texture: 0,
            gbm,
            egl,
            gles,
            _lib_gbm: lib_gbm,
            _lib_egl: lib_egl,
            _lib_gles: lib_gles,
        };

        backend.init_egl_and_gl()?;
        Ok(backend)
    }

    fn init_egl_and_gl(&mut self) -> Result<()> {
        let egl_display = if let Some(get_platform_display) = self.egl.get_platform_display_ext {
            let dpy = unsafe {
                get_platform_display(EGL_PLATFORM_GBM_KHR, self.gbm_device, std::ptr::null())
            };
            if dpy.is_null() {
                unsafe { (self.egl.get_display)(self.gbm_device) }
            } else {
                dpy
            }
        } else {
            unsafe { (self.egl.get_display)(self.gbm_device) }
        };

        if egl_display.is_null() {
            return Err(TermwayError::Renderer(
                "eglGetPlatformDisplayEXT/eglGetDisplay returned EGL_NO_DISPLAY".into(),
            ));
        }

        let mut major: EglInt = 0;
        let mut minor: EglInt = 0;
        if unsafe { (self.egl.initialize)(egl_display, &mut major, &mut minor) } == EGL_FALSE {
            return Err(TermwayError::Renderer(format!(
                "eglInitialize failed (err=0x{:x})",
                unsafe { (self.egl.get_error)() }
            )));
        }
        self.egl_display = egl_display;

        let exts_ptr = unsafe { (self.egl.query_string)(egl_display, EGL_EXTENSIONS) };
        let exts = if exts_ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(exts_ptr) }
                .to_string_lossy()
                .into_owned()
        };

        if !exts
            .split_whitespace()
            .any(|e| e == "EGL_EXT_image_dma_buf_import")
        {
            return Err(TermwayError::Renderer(
                "EGL_EXT_image_dma_buf_import not supported by EGL driver".into(),
            ));
        }
        if !exts
            .split_whitespace()
            .any(|e| e == "EGL_KHR_surfaceless_context")
        {
            return Err(TermwayError::Renderer(
                "EGL_KHR_surfaceless_context not supported by EGL driver".into(),
            ));
        }

        if unsafe { (self.egl.bind_api)(EGL_OPENGL_ES_API) } == EGL_FALSE {
            return Err(TermwayError::Renderer(format!(
                "eglBindAPI(EGL_OPENGL_ES_API) failed (err=0x{:x})",
                unsafe { (self.egl.get_error)() }
            )));
        }

        let mut config: EglConfig = std::ptr::null_mut();
        let has_no_config = exts
            .split_whitespace()
            .any(|e| e == "EGL_KHR_no_config_context");

        let config_attrs_surfaceless = [
            EGL_SURFACE_TYPE,
            0,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_NONE,
        ];
        let config_attrs_basic = [EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_NONE];
        let mut num_configs: EglInt = 0;

        let chose_cfg = unsafe {
            (self.egl.choose_config)(
                egl_display,
                config_attrs_surfaceless.as_ptr(),
                &mut config,
                1,
                &mut num_configs,
            ) == EGL_TRUE
                && num_configs > 0
        } || unsafe {
            num_configs = 0;
            (self.egl.choose_config)(
                egl_display,
                config_attrs_basic.as_ptr(),
                &mut config,
                1,
                &mut num_configs,
            ) == EGL_TRUE
                && num_configs > 0
        };

        if !chose_cfg && !has_no_config {
            return Err(TermwayError::Renderer(
                "eglChooseConfig failed to find an OpenGL ES 2.0 config".into(),
            ));
        }
        if !chose_cfg {
            config = std::ptr::null_mut();
        }

        let ctx_attrs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let egl_context = unsafe {
            (self.egl.create_context)(
                egl_display,
                config,
                std::ptr::null_mut(),
                ctx_attrs.as_ptr(),
            )
        };
        if egl_context.is_null() {
            return Err(TermwayError::Renderer(format!(
                "eglCreateContext failed (err=0x{:x})",
                unsafe { (self.egl.get_error)() }
            )));
        }
        self.egl_context = egl_context;

        if unsafe {
            (self.egl.make_current)(
                egl_display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                egl_context,
            )
        } == EGL_FALSE
        {
            return Err(TermwayError::Renderer(format!(
                "eglMakeCurrent failed (err=0x{:x})",
                unsafe { (self.egl.get_error)() }
            )));
        }

        let mut tex: c_uint = 0;
        let mut fbo: c_uint = 0;
        unsafe {
            (self.gles.gen_textures)(1, &mut tex);
            (self.gles.bind_texture)(GL_TEXTURE_2D, tex);
            (self.gles.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER as c_uint, GL_NEAREST);
            (self.gles.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER as c_uint, GL_NEAREST);
            (self.gles.tex_parameteri)(
                GL_TEXTURE_2D,
                GL_TEXTURE_WRAP_S as c_uint,
                GL_CLAMP_TO_EDGE,
            );
            (self.gles.tex_parameteri)(
                GL_TEXTURE_2D,
                GL_TEXTURE_WRAP_T as c_uint,
                GL_CLAMP_TO_EDGE,
            );
            (self.gles.bind_texture)(GL_TEXTURE_2D, 0);
            (self.gles.gen_framebuffers)(1, &mut fbo);
        }
        if tex == 0 || fbo == 0 {
            return Err(TermwayError::Renderer(
                "failed to allocate GLES texture/FBO for dmabuf readback".into(),
            ));
        }
        self.texture = tex;
        self.fbo = fbo;

        self.supported_formats = self.query_supported_formats();
        Ok(())
    }

    fn query_supported_formats(&self) -> Vec<Format> {
        let mut formats = Vec::new();
        let Some(query_formats) = self.egl.query_dmabuf_formats_ext else {
            return linear_dmabuf_formats();
        };

        let mut count: EglInt = 0;
        if unsafe { query_formats(self.egl_display, 0, std::ptr::null_mut(), &mut count) }
            == EGL_FALSE
            || count <= 0
        {
            return linear_dmabuf_formats();
        }

        let mut raw_fourccs = vec![0i32; count as usize];
        let mut actual_count: EglInt = 0;
        if unsafe {
            query_formats(
                self.egl_display,
                count,
                raw_fourccs.as_mut_ptr(),
                &mut actual_count,
            )
        } == EGL_FALSE
        {
            return linear_dmabuf_formats();
        }
        raw_fourccs.truncate(actual_count.max(0) as usize);

        for raw_code in raw_fourccs {
            let Ok(code) = Fourcc::try_from(raw_code as u32) else {
                continue;
            };
            if !LINEAR_DMABUF_FOURCCS.contains(&code) {
                continue;
            }

            if let Some(query_mods) = self.egl.query_dmabuf_modifiers_ext {
                let mut mod_count: EglInt = 0;
                if unsafe {
                    query_mods(
                        self.egl_display,
                        raw_code,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        &mut mod_count,
                    )
                } == EGL_TRUE
                    && mod_count > 0
                {
                    let mut mods = vec![0u64; mod_count as usize];
                    let mut external_only = vec![EGL_FALSE; mod_count as usize];
                    let mut actual_mods: EglInt = 0;
                    if unsafe {
                        query_mods(
                            self.egl_display,
                            raw_code,
                            mod_count,
                            mods.as_mut_ptr(),
                            external_only.as_mut_ptr(),
                            &mut actual_mods,
                        )
                    } == EGL_TRUE
                    {
                        for (&m, &ext) in mods
                            .iter()
                            .zip(external_only.iter())
                            .take(actual_mods.max(0) as usize)
                        {
                            if ext == EGL_TRUE {
                                continue;
                            }
                            formats.push(Format {
                                code,
                                modifier: Modifier::from(m),
                            });
                        }
                    }
                }
            }

            let linear_fmt = Format {
                code,
                modifier: Modifier::Linear,
            };
            if !formats.contains(&linear_fmt) {
                formats.push(linear_fmt);
            }
        }

        for fmt in linear_dmabuf_formats() {
            if !formats.contains(&fmt) {
                formats.push(fmt);
            }
        }

        formats
    }

    pub fn device_path(&self) -> &Path {
        &self.device_path
    }

    pub fn render_node_dev_t(&self) -> libc::dev_t {
        self.render_node_dev_t
    }

    pub fn supported_formats(&self) -> &[Format] {
        &self.supported_formats
    }

    /// Imports a client `Dmabuf` via `EGL_EXT_image_dma_buf_import` and reads
    /// pixels back into `out_rgba` in little-endian `Abgr8888` (`[R, G, B, A]`) order.
    pub fn readback_dmabuf(
        &mut self,
        dmabuf: &Dmabuf,
        out_rgba: &mut Vec<u8>,
    ) -> Result<(u32, u32)> {
        validate_dmabuf_params(dmabuf, true)?;
        let size = dmabuf.size();
        let width = size.w as u32;
        let height = size.h as u32;

        if unsafe {
            (self.egl.make_current)(
                self.egl_display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self.egl_context,
            )
        } == EGL_FALSE
        {
            return Err(TermwayError::Renderer(format!(
                "eglMakeCurrent failed before dmabuf readback (err=0x{:x})",
                unsafe { (self.egl.get_error)() }
            )));
        }

        let fmt = dmabuf.format();
        let modifier_raw: u64 = fmt.modifier.into();
        let has_modifier = dmabuf.has_modifier() || fmt.modifier == Modifier::Linear;

        let mut attrs: Vec<EglInt> = Vec::with_capacity(42);
        attrs.extend_from_slice(&[
            EGL_WIDTH,
            size.w,
            EGL_HEIGHT,
            size.h,
            EGL_LINUX_DRM_FOURCC_EXT,
            (fmt.code as u32) as EglInt,
        ]);

        const PLANE_ATTRS: [(EglInt, EglInt, EglInt, EglInt, EglInt); 4] = [
            (
                EGL_DMA_BUF_PLANE0_FD_EXT,
                EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                EGL_DMA_BUF_PLANE0_PITCH_EXT,
                EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
            ),
            (
                EGL_DMA_BUF_PLANE1_FD_EXT,
                EGL_DMA_BUF_PLANE1_OFFSET_EXT,
                EGL_DMA_BUF_PLANE1_PITCH_EXT,
                EGL_DMA_BUF_PLANE1_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE1_MODIFIER_HI_EXT,
            ),
            (
                EGL_DMA_BUF_PLANE2_FD_EXT,
                EGL_DMA_BUF_PLANE2_OFFSET_EXT,
                EGL_DMA_BUF_PLANE2_PITCH_EXT,
                EGL_DMA_BUF_PLANE2_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE2_MODIFIER_HI_EXT,
            ),
            (
                EGL_DMA_BUF_PLANE3_FD_EXT,
                EGL_DMA_BUF_PLANE3_OFFSET_EXT,
                EGL_DMA_BUF_PLANE3_PITCH_EXT,
                EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE3_MODIFIER_HI_EXT,
            ),
        ];

        for (idx, ((fd, offset), stride)) in dmabuf
            .handles()
            .zip(dmabuf.offsets())
            .zip(dmabuf.strides())
            .enumerate()
        {
            let offset_i32 = i32::try_from(offset).map_err(|_| {
                TermwayError::Renderer(format!("dmabuf plane {} offset exceeds i32::MAX", idx))
            })?;
            let stride_i32 = i32::try_from(stride).map_err(|_| {
                TermwayError::Renderer(format!("dmabuf plane {} stride exceeds i32::MAX", idx))
            })?;
            let (fd_k, off_k, pitch_k, mod_lo_k, mod_hi_k) = PLANE_ATTRS[idx];
            attrs.extend_from_slice(&[
                fd_k,
                fd.as_raw_fd(),
                off_k,
                offset_i32,
                pitch_k,
                stride_i32,
            ]);
            if has_modifier {
                attrs.extend_from_slice(&[
                    mod_lo_k,
                    (modifier_raw & 0xFFFF_FFFF) as u32 as EglInt,
                    mod_hi_k,
                    ((modifier_raw >> 32) & 0xFFFF_FFFF) as u32 as EglInt,
                ]);
            }
        }
        attrs.push(EGL_NONE);

        let image = unsafe {
            (self.egl.create_image_khr)(
                self.egl_display,
                std::ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                std::ptr::null_mut(),
                attrs.as_ptr(),
            )
        };
        if image.is_null() {
            return Err(TermwayError::Renderer(format!(
                "eglCreateImageKHR(dmabuf {}x{} {:?}) failed (err=0x{:x})",
                width,
                height,
                fmt,
                unsafe { (self.egl.get_error)() }
            )));
        }

        let required_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| TermwayError::Renderer("dmabuf output buffer size overflow".into()))?;
        if out_rgba.len() != required_len {
            out_rgba.resize(required_len, 0);
        }

        let read_res = unsafe {
            (self.gles.bind_texture)(GL_TEXTURE_2D, self.texture);
            (self.gles.egl_image_target_texture_2d_oes)(GL_TEXTURE_2D, image);
            let tex_err = (self.gles.get_error)();
            if tex_err != GL_NO_ERROR {
                (self.gles.bind_texture)(GL_TEXTURE_2D, 0);
                Err(TermwayError::Renderer(format!(
                    "glEGLImageTargetTexture2DOES failed (gl=0x{:x})",
                    tex_err
                )))
            } else {
                (self.gles.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
                (self.gles.framebuffer_texture_2d)(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    self.texture,
                    0,
                );
                let status = (self.gles.check_framebuffer_status)(GL_FRAMEBUFFER);
                if status != GL_FRAMEBUFFER_COMPLETE {
                    (self.gles.bind_framebuffer)(GL_FRAMEBUFFER, 0);
                    (self.gles.bind_texture)(GL_TEXTURE_2D, 0);
                    Err(TermwayError::Renderer(format!(
                        "dmabuf FBO incomplete (status=0x{:x})",
                        status
                    )))
                } else {
                    (self.gles.pixel_storei)(GL_PACK_ALIGNMENT, 1);
                    (self.gles.read_pixels)(
                        0,
                        0,
                        width as c_int,
                        height as c_int,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        out_rgba.as_mut_ptr() as *mut c_void,
                    );
                    let read_err = (self.gles.get_error)();
                    (self.gles.bind_framebuffer)(GL_FRAMEBUFFER, 0);
                    (self.gles.bind_texture)(GL_TEXTURE_2D, 0);
                    if read_err != GL_NO_ERROR {
                        Err(TermwayError::Renderer(format!(
                            "glReadPixels failed (gl=0x{:x})",
                            read_err
                        )))
                    } else {
                        Ok(())
                    }
                }
            }
        };

        unsafe {
            let _ = (self.egl.destroy_image_khr)(self.egl_display, image);
        }
        read_res?;

        if dmabuf.y_inverted() {
            flip_rgba_rows_in_place(out_rgba, width as usize, height as usize);
        }
        if matches!(fmt.code, Fourcc::Xrgb8888 | Fourcc::Xbgr8888) {
            force_opaque_alpha(out_rgba);
        }

        Ok((width, height))
    }
}

fn flip_rgba_rows_in_place(buf: &mut [u8], width: usize, height: usize) {
    let row_bytes = width * 4;
    if row_bytes == 0 || height <= 1 || buf.len() < row_bytes * height {
        return;
    }
    for y in 0..(height / 2) {
        let top_start = y * row_bytes;
        let bot_start = (height - 1 - y) * row_bytes;
        let (top_half, bot_half) = buf.split_at_mut(bot_start);
        top_half[top_start..top_start + row_bytes].swap_with_slice(&mut bot_half[..row_bytes]);
    }
}

fn force_opaque_alpha(rgba: &mut [u8]) {
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for px in pixels {
        px[3] = 0xFF;
    }
}

fn convert_linear_row(code: Fourcc, src_row: &[u8], dst_row: &mut [u8]) {
    match code {
        Fourcc::Abgr8888 => dst_row.copy_from_slice(src_row),
        Fourcc::Xbgr8888 => {
            dst_row.copy_from_slice(src_row);
            force_opaque_alpha(dst_row);
        }
        Fourcc::Argb8888 => {
            let (src_px, _) = src_row.as_chunks::<4>();
            let (dst_px, _) = dst_row.as_chunks_mut::<4>();
            for (s, d) in src_px.iter().zip(dst_px.iter_mut()) {
                // Little-endian Argb8888 is [B, G, R, A] -> output [R, G, B, A].
                *d = [s[2], s[1], s[0], s[3]];
            }
        }
        Fourcc::Xrgb8888 => {
            let (src_px, _) = src_row.as_chunks::<4>();
            let (dst_px, _) = dst_row.as_chunks_mut::<4>();
            for (s, d) in src_px.iter().zip(dst_px.iter_mut()) {
                // Little-endian Xrgb8888 is [B, G, R, X] -> output [R, G, B, 0xFF].
                *d = [s[2], s[1], s[0], 0xFF];
            }
        }
        _ => {}
    }
}

fn pread_exact_at(fd: RawFd, mut offset: u64, mut dst: &mut [u8]) -> Result<()> {
    while !dst.is_empty() {
        let off = libc::off_t::try_from(offset)
            .map_err(|_| TermwayError::Renderer("dmabuf read offset overflow".into()))?;
        let rc = unsafe { libc::pread(fd, dst.as_mut_ptr() as *mut c_void, dst.len(), off) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(TermwayError::Renderer(format!(
                "dmabuf plane pread failed: {}",
                err
            )));
        }
        if rc == 0 {
            return Err(TermwayError::Renderer(
                "dmabuf plane truncated or unreadable".into(),
            ));
        }
        let n = rc as usize;
        offset = offset
            .checked_add(n as u64)
            .ok_or_else(|| TermwayError::Renderer("dmabuf read offset overflow".into()))?;
        dst = &mut dst[n..];
    }
    Ok(())
}

/// Pure-CPU fallback readback for single-plane linear dmabuf buffers.
///
/// For real kernel `dma-buf` descriptors (where `DMA_BUF_IOCTL_SYNC` succeeds and
/// the backing size is immutable), maps plane 0 after verifying the fd size.
/// For non-dmabuf descriptors such as `memfd` or regular files (which return
/// `ENOTTY` on sync and can be shrunk by a malicious client), reads rows via
/// `pread` instead of `mmap` so truncation returns `Err` rather than raising
/// `SIGBUS` and bypassing `RawModeGuard`.
pub fn readback_linear_dmabuf(dmabuf: &Dmabuf, out_rgba: &mut Vec<u8>) -> Result<(u32, u32)> {
    validate_dmabuf_params(dmabuf, false)?;

    let size = dmabuf.size();
    let width = size.w as usize;
    let height = size.h as usize;
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| TermwayError::Renderer("dmabuf row byte size overflow".into()))?;
    let plane_offset = dmabuf
        .offsets()
        .next()
        .ok_or_else(|| TermwayError::Renderer("dmabuf missing plane 0 offset".into()))?
        as u64;
    let stride = dmabuf
        .strides()
        .next()
        .ok_or_else(|| TermwayError::Renderer("dmabuf missing plane 0 stride".into()))?
        as usize;
    let required_map_len = stride
        .checked_mul(height)
        .ok_or_else(|| TermwayError::Renderer("dmabuf plane size overflow".into()))?;
    let required_end = plane_offset
        .checked_add(required_map_len as u64)
        .ok_or_else(|| TermwayError::Renderer("dmabuf offset + plane size overflow".into()))?;
    let dst_len = row_bytes
        .checked_mul(height)
        .ok_or_else(|| TermwayError::Renderer("dmabuf output buffer size overflow".into()))?;
    let code = dmabuf.format().code;
    let y_inverted = dmabuf.y_inverted();
    let fd = dmabuf
        .handles()
        .next()
        .ok_or_else(|| TermwayError::Renderer("dmabuf missing plane 0 fd".into()))?
        .as_raw_fd();

    if dmabuf
        .sync_plane(0, DmabufSyncFlags::START | DmabufSyncFlags::READ)
        .is_ok()
    {
        // Guard against underflow inside Smithay's `Dmabuf::map_plane` (`size - plane.offset`).
        let fd_size = unsafe { libc::lseek(fd, 0, libc::SEEK_END) };
        let _ = unsafe { libc::lseek(fd, 0, libc::SEEK_SET) };
        if fd_size < 0 || (fd_size as u64) < required_end {
            let _ = dmabuf.sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ);
            return Err(TermwayError::Renderer(format!(
                "dmabuf backing size {} smaller than required {}",
                fd_size, required_end
            )));
        }

        let mapping = dmabuf.map_plane(0, DmabufMappingMode::READ).map_err(|e| {
            let _ = dmabuf.sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ);
            TermwayError::Renderer(format!("dmabuf map_plane failed: {}", e))
        })?;
        if mapping.length() < required_map_len {
            let _ = dmabuf.sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ);
            return Err(TermwayError::Renderer(format!(
                "dmabuf plane mapping too short: {} < {}",
                mapping.length(),
                required_map_len
            )));
        }

        let src_bytes =
            unsafe { std::slice::from_raw_parts(mapping.ptr() as *const u8, mapping.length()) };
        if out_rgba.len() != dst_len {
            out_rgba.resize(dst_len, 0);
        }

        for dst_y in 0..height {
            let src_y = if y_inverted {
                height - 1 - dst_y
            } else {
                dst_y
            };
            let src_start = src_y * stride;
            let src_row = &src_bytes[src_start..src_start + row_bytes];
            let dst_row = &mut out_rgba[dst_y * row_bytes..(dst_y + 1) * row_bytes];
            convert_linear_row(code, src_row, dst_row);
        }

        let _ = dmabuf.sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ);
        return Ok((width as u32, height as u32));
    }

    // Non-kernel-dmabuf backing (e.g. memfd or regular file): read safely via pread
    // so client-side ftruncate yields Err instead of SIGBUS.
    let mut row_buf = vec![0u8; row_bytes];
    if out_rgba.len() != dst_len {
        out_rgba.resize(dst_len, 0);
    }
    for dst_y in 0..height {
        let src_y = if y_inverted {
            height - 1 - dst_y
        } else {
            dst_y
        };
        let row_offset = plane_offset
            .checked_add((src_y * stride) as u64)
            .ok_or_else(|| TermwayError::Renderer("dmabuf row offset overflow".into()))?;
        pread_exact_at(fd, row_offset, &mut row_buf)?;
        let dst_row = &mut out_rgba[dst_y * row_bytes..(dst_y + 1) * row_bytes];
        convert_linear_row(code, &row_buf, dst_row);
    }

    Ok((width as u32, height as u32))
}

/// Probes GPU / dmabuf readiness for `termway --query` without panicking on GPU-less hosts.
pub fn probe_gpu_capability(device_override: Option<&str>) -> GpuProbeInfo {
    let Some(node) = discover_render_node(device_override) else {
        return GpuProbeInfo {
            available: false,
            device_path: None,
            summary: match device_override {
                Some(p) => format!(
                    "Unavailable (device not found: {}; default CPU Pixman unaffected)",
                    p
                ),
                None => {
                    "Unavailable (no /dev/dri/renderD* node; default CPU Pixman unaffected)".into()
                }
            },
        };
    };

    let node_str = node.display().to_string();
    match GpuBackend::open(Some(&node_str)) {
        Ok(backend) => GpuProbeInfo {
            available: true,
            device_path: Some(node_str.clone()),
            summary: format!(
                "Available ({}, EGL/GBM dmabuf readback, {} formats; opt-in via --gpu)",
                node_str,
                backend.supported_formats().len()
            ),
        },
        Err(err) => GpuProbeInfo {
            available: false,
            device_path: Some(node_str),
            summary: format!(
                "Unavailable ({}; linear dmabuf CPU fallback only; default CPU Pixman unaffected)",
                err
            ),
        },
    }
}
