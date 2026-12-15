use std::io::{self, IoSlice};
use std::os::unix::io::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Default cumulative timeout (ms) waiting on EAGAIN without forward progress.
pub const DEFAULT_WRITEV_TIMEOUT_MS: u64 = 5000;
const WRITEV_POLL_SLICE_MS: u64 = 100;
const STACK_IOV_CAP: usize = 16;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WritevStats {
    pub bytes: usize,
    pub syscalls: u32,
    pub eagain_waits: u32,
}

/// Writes all buffers to `fd` using `writev(2)`.
/// Handles partial writes, EINTR, and EAGAIN (bounded by `DEFAULT_WRITEV_TIMEOUT_MS`).
pub fn writev_all(fd: RawFd, bufs: &mut [IoSlice<'_>]) -> io::Result<WritevStats> {
    writev_all_cancellable(fd, bufs, DEFAULT_WRITEV_TIMEOUT_MS, None)
}

/// Writes all buffers to `fd` using `writev(2)`, bounding consecutive EAGAIN stalls
/// to `timeout_ms` (reset whenever forward progress is made) and aborting promptly
/// when `cancel` is set.
pub fn writev_all_cancellable(
    fd: RawFd,
    bufs: &mut [IoSlice<'_>],
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> io::Result<WritevStats> {
    let mut stats = WritevStats::default();

    // Find the first non-empty slice
    let mut slice_idx = 0;
    while slice_idx < bufs.len() && bufs[slice_idx].is_empty() {
        slice_idx += 1;
    }

    if slice_idx == bufs.len() {
        return Ok(stats);
    }

    let mut current_offset = 0;
    let mut no_progress_start: Option<Instant> = None;

    while slice_idx < bufs.len() {
        // Construct array of iovec pointing to remaining buffers
        // We can pass at most libc::UIO_MAXIOV or 1024
        let remaining_slices = bufs.len() - slice_idx;
        let count = remaining_slices.min(1024);

        let mut stack_iov = [libc::iovec {
            iov_base: std::ptr::null_mut(),
            iov_len: 0,
        }; STACK_IOV_CAP];
        let mut heap_iov: Vec<libc::iovec> = Vec::new();

        let first_slice = &bufs[slice_idx][current_offset..];
        let first_iov = libc::iovec {
            iov_base: first_slice.as_ptr() as *mut libc::c_void,
            iov_len: first_slice.len(),
        };

        let iov_ptr = if count <= STACK_IOV_CAP {
            stack_iov[0] = first_iov;
            for (idx, s) in bufs[slice_idx + 1..slice_idx + count].iter().enumerate() {
                stack_iov[idx + 1] = libc::iovec {
                    iov_base: s.as_ptr() as *mut libc::c_void,
                    iov_len: s.len(),
                };
            }
            stack_iov.as_ptr()
        } else {
            heap_iov.reserve(count);
            heap_iov.push(first_iov);
            for s in &bufs[slice_idx + 1..slice_idx + count] {
                heap_iov.push(libc::iovec {
                    iov_base: s.as_ptr() as *mut libc::c_void,
                    iov_len: s.len(),
                });
            }
            heap_iov.as_ptr()
        };

        let res = unsafe { libc::writev(fd, iov_ptr, count as libc::c_int) };
        stats.syscalls += 1;

        if res > 0 {
            no_progress_start = None;
            let mut written = res as usize;
            stats.bytes += written;

            while slice_idx < bufs.len() && written > 0 {
                let available = bufs[slice_idx].len() - current_offset;
                if written >= available {
                    written -= available;
                    slice_idx += 1;
                    current_offset = 0;
                } else {
                    current_offset += written;
                    written = 0;
                }
            }
        } else if res == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "writev returned 0 bytes",
            ));
        } else {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "writev cancelled",
                        ));
                    }
                    continue;
                }
                Some(libc::EAGAIN) => {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "writev cancelled",
                        ));
                    }
                    let start = *no_progress_start.get_or_insert_with(Instant::now);
                    let elapsed_ms = start.elapsed().as_millis() as u64;
                    if elapsed_ms >= timeout_ms {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "writev timed out waiting for writable fd",
                        ));
                    }
                    let poll_ms = timeout_ms
                        .saturating_sub(elapsed_ms)
                        .clamp(1, WRITEV_POLL_SLICE_MS)
                        as libc::c_int;
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let poll_res = unsafe { libc::poll(&mut pfd, 1, poll_ms) };
                    stats.eagain_waits += 1;
                    if poll_res < 0 {
                        let poll_err = io::Error::last_os_error();
                        if poll_err.raw_os_error() == Some(libc::EINTR) {
                            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "writev cancelled",
                                ));
                            }
                            continue;
                        }
                        return Err(poll_err);
                    }
                    if poll_res == 0 {
                        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                            return Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "writev cancelled",
                            ));
                        }
                        if start.elapsed().as_millis() as u64 >= timeout_ms {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "writev timed out waiting for writable fd",
                            ));
                        }
                    }
                    continue;
                }
                _ => return Err(err),
            }
        }
    }

    Ok(stats)
}
