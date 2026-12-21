use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};

pub static WINCH_RECEIVED: AtomicBool = AtomicBool::new(false);

pub fn setup_sigwinch() {
    unsafe {
        libc::signal(libc::SIGWINCH, handle_sigwinch as *const () as usize);
    }
}

extern "C" fn handle_sigwinch(_: libc::c_int) {
    WINCH_RECEIVED.store(true, Ordering::Relaxed);
}

/// Terminal window size and resolution information
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
    pub width_px: u16,
    pub height_px: u16,
    pub cell_width_px: u16,
    pub cell_height_px: u16,
}

impl TerminalSize {
    /// Query the current terminal window size using ioctl(TIOCGWINSZ).
    /// If pixel resolution is not reported by the terminal (returns 0), sensible font cell defaults (9x18) are used.
    pub fn query() -> Result<Self, std::io::Error> {
        let stdout_fd = std::io::stdout().as_raw_fd();
        let mut ws = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };

        let res = unsafe { libc::ioctl(stdout_fd, libc::TIOCGWINSZ, &mut ws) };
        if res < 0 {
            // Default fallback if not a TTY or error
            return Ok(Self::fallback(80, 24));
        }

        let cols = if ws.ws_col > 0 { ws.ws_col } else { 80 };
        let rows = if ws.ws_row > 0 { ws.ws_row } else { 24 };

        // Parse TERMWAY_CELL_SIZE env var (e.g., "10x20" or "10x22") if present
        let env_cell_size = std::env::var("TERMWAY_CELL_SIZE").ok().and_then(|s| {
            let parts: Vec<&str> = s.split('x').collect();
            if parts.len() == 2 {
                if let (Ok(w), Ok(h)) = (
                    parts[0].trim().parse::<u16>(),
                    parts[1].trim().parse::<u16>(),
                ) {
                    return Some((w, h));
                }
            }
            None
        });

        let (def_cell_w, def_cell_h) = env_cell_size.unwrap_or((9, 18));

        let cell_width_px = if ws.ws_xpixel > 0 && cols > 0 {
            (ws.ws_xpixel / cols).max(1)
        } else {
            def_cell_w
        };

        let cell_height_px = if ws.ws_ypixel > 0 && rows > 0 {
            (ws.ws_ypixel / rows).max(1)
        } else {
            def_cell_h
        };

        let width_px = if ws.ws_xpixel > 0 {
            ws.ws_xpixel
        } else {
            cols * cell_width_px
        };

        let height_px = if ws.ws_ypixel > 0 {
            ws.ws_ypixel
        } else {
            rows * cell_height_px
        };

        Ok(Self {
            cols,
            rows,
            width_px,
            height_px,
            cell_width_px,
            cell_height_px,
        })
    }

    /// Construct a fallback size with specified columns and rows
    pub fn fallback(cols: u16, rows: u16) -> Self {
        let env_cell_size = std::env::var("TERMWAY_CELL_SIZE").ok().and_then(|s| {
            let parts: Vec<&str> = s.split('x').collect();
            if parts.len() == 2 {
                if let (Ok(w), Ok(h)) = (
                    parts[0].trim().parse::<u16>(),
                    parts[1].trim().parse::<u16>(),
                ) {
                    return Some((w, h));
                }
            }
            None
        });
        let (cell_width_px, cell_height_px) = env_cell_size.unwrap_or((9, 18));
        Self {
            cols,
            rows,
            width_px: cols * cell_width_px,
            height_px: rows * cell_height_px,
            cell_width_px,
            cell_height_px,
        }
    }

    /// The same grid with another cell size, and the pixel size it spans.
    pub fn with_cell(self, cell_width_px: u16, cell_height_px: u16) -> Self {
        Self {
            cell_width_px,
            cell_height_px,
            width_px: self.cols.saturating_mul(cell_width_px),
            height_px: self.rows.saturating_mul(cell_height_px),
            ..self
        }
    }

    /// Convert 1-indexed terminal cell coordinates (col, row) to pixel coordinates (x, y)
    /// within this terminal window.
    pub fn cell_to_pixel(&self, col: u16, row: u16) -> (u32, u32) {
        let c = col.saturating_sub(1);
        let r = row.saturating_sub(1);

        let x = (c as u32) * (self.cell_width_px as u32) + (self.cell_width_px as u32 / 2);
        let y = (r as u32) * (self.cell_height_px as u32) + (self.cell_height_px as u32 / 2);

        let max_x = (self.width_px as u32).saturating_sub(1);
        let max_y = (self.height_px as u32).saturating_sub(1);

        (x.min(max_x), y.min(max_y))
    }

    /// Map cell coordinates to a target X11 / virtual display resolution.
    pub fn map_cell_to_target(
        &self,
        col: u16,
        row: u16,
        target_w: u32,
        target_h: u32,
    ) -> (i32, i32) {
        let (px, py) = self.cell_to_pixel(col, row);
        if self.width_px == 0 || self.height_px == 0 {
            return (0, 0);
        }

        let mapped_x = (px as u64 * target_w as u64 / self.width_px as u64) as i32;
        let mapped_y = (py as u64 * target_h as u64 / self.height_px as u64) as i32;

        (
            mapped_x.clamp(0, (target_w.saturating_sub(1)) as i32),
            mapped_y.clamp(0, (target_h.saturating_sub(1)) as i32),
        )
    }
}

pub const MIN_CELL_SIZE_PX: u16 = 2;
pub const MAX_CELL_SIZE_PX: u16 = 128;
pub const MIN_WINDOW_SIZE_PX: u16 = 64;
pub const MAX_WINDOW_SIZE_PX: u16 = 16384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalSizeResponse {
    CellSize { width_px: u16, height_px: u16 },
    WindowSize { width_px: u16, height_px: u16 },
}

fn parse_u16_digits(bytes: &[u8]) -> Option<u16> {
    if bytes.is_empty() || bytes.len() > 5 || !bytes.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<u16>().ok()
}

/// Strictly locates and parses a terminal size response (`ESC [ 6 ; <h> ; <w> t`
/// or `ESC [ 4 ; <h> ; <w> t`) within `buf`, validating parameter syntax and bounds.
pub fn find_terminal_size_response(buf: &[u8]) -> Option<(TerminalSizeResponse, usize, usize)> {
    let mut i = 0;
    while i + 4 <= buf.len() {
        if buf[i] == 0x1b
            && buf[i + 1] == b'['
            && (buf[i + 2] == b'6' || buf[i + 2] == b'4')
            && buf[i + 3] == b';'
        {
            let is_cell = buf[i + 2] == b'6';
            let mut j = i + 4;
            let mut semi_pos = None;
            let mut end_pos = None;
            while j < buf.len() && j - (i + 4) <= 12 {
                let b = buf[j];
                if b.is_ascii_digit() {
                    j += 1;
                } else if b == b';' && semi_pos.is_none() {
                    semi_pos = Some(j);
                    j += 1;
                } else if b == b't' {
                    end_pos = Some(j + 1);
                    break;
                } else {
                    break;
                }
            }
            if let (Some(semi), Some(end)) = (semi_pos, end_pos) {
                let h_bytes = &buf[i + 4..semi];
                let w_bytes = &buf[semi + 1..end - 1];
                if let (Some(h), Some(w)) = (parse_u16_digits(h_bytes), parse_u16_digits(w_bytes)) {
                    if is_cell {
                        if (MIN_CELL_SIZE_PX..=MAX_CELL_SIZE_PX).contains(&w)
                            && (MIN_CELL_SIZE_PX..=MAX_CELL_SIZE_PX).contains(&h)
                        {
                            return Some((
                                TerminalSizeResponse::CellSize {
                                    width_px: w,
                                    height_px: h,
                                },
                                i,
                                end,
                            ));
                        }
                    } else if (MIN_WINDOW_SIZE_PX..=MAX_WINDOW_SIZE_PX).contains(&w)
                        && (MIN_WINDOW_SIZE_PX..=MAX_WINDOW_SIZE_PX).contains(&h)
                    {
                        return Some((
                            TerminalSizeResponse::WindowSize {
                                width_px: w,
                                height_px: h,
                            },
                            i,
                            end,
                        ));
                    }
                }
            }
        }
        i += 1;
    }
    None
}
