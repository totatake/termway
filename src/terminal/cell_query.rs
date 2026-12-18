//! Cell-size query state: the startup `\x1b[16t\x1b[14t` window and the `\x1b[16t`
//! re-query sent after each SIGWINCH, so a font change in the host terminal reaches the
//! frame geometry. No I/O here: the compositor writes the query and feeds the replies.

use super::TerminalSize;
use std::time::{Duration, Instant};

/// Sent after a SIGWINCH. `\x1b[14t` is not repeated: inside Zellij it reports the host
/// window, not the pane.
pub const CELL_SIZE_QUERY: &[u8] = b"\x1b[16t";

/// How long a reply is awaited, at startup and after a re-query.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// Which size replies the input parser may consume right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeReplies {
    None,
    /// After a re-query: only `\x1b[6;h;wt`.
    CellOnly,
    /// Startup window: `\x1b[6;h;wt` and `\x1b[4;h;wt`.
    CellAndWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    Startup,
    Requery,
}

#[derive(Debug)]
pub struct CellSizeQuery {
    forced: bool,
    known: bool,
    window: Option<(Window, Instant)>,
    requery_pending: bool,
}

impl CellSizeQuery {
    /// `forced`: the cell comes from `--cell-size`, `TERMWAY_CELL_SIZE` or `config.toml`.
    /// A forced cell never sends a query and never takes a reply.
    pub fn new(forced: bool) -> Self {
        Self {
            forced,
            known: forced,
            window: None,
            requery_pending: false,
        }
    }

    /// Opens the startup window once the raw-mode guard has sent `\x1b[16t\x1b[14t`.
    pub fn open_startup(&mut self, now: Instant) {
        if !self.forced {
            self.window = Some((Window::Startup, now + QUERY_TIMEOUT));
        }
    }

    /// True once the cell is forced or reported by the terminal. A SIGWINCH then keeps
    /// the current cell: TIOCGWINSZ pixels can describe the host window, not the pane.
    pub fn cell_known(&self) -> bool {
        self.known
    }

    /// Called on SIGWINCH. Returns true when the caller must send [`CELL_SIZE_QUERY`] now.
    /// While a cell reply is still awaited (startup or re-query), the new query waits for
    /// that reply or the timeout, so a window drag inside Zellij does not stack forwarded
    /// queries and the startup window keeps its `\x1b[14t` reply. Once the startup cell
    /// reply has arrived, that window only waits for `\x1b[14t`, which a known cell ignores.
    pub fn on_winch(&mut self, now: Instant) -> bool {
        if self.forced {
            return false;
        }
        let awaiting_cell = match self.window {
            Some((Window::Requery, deadline)) => now <= deadline,
            Some((Window::Startup, deadline)) => now <= deadline && !self.known,
            None => false,
        };
        if awaiting_cell {
            self.requery_pending = true;
            return false;
        }
        self.window = Some((Window::Requery, now + QUERY_TIMEOUT));
        self.requery_pending = false;
        true
    }

    /// Closes an expired window. Returns true when a re-query postponed by
    /// [`Self::on_winch`] must be sent now.
    pub fn poll(&mut self, now: Instant) -> bool {
        match self.window {
            Some((_, deadline)) if now > deadline => {
                self.window = None;
                self.take_pending(now)
            }
            _ => false,
        }
    }

    pub fn accepted_replies(&self, now: Instant) -> SizeReplies {
        match self.window {
            Some((_, deadline)) if now > deadline => SizeReplies::None,
            Some((Window::Startup, _)) => SizeReplies::CellAndWindow,
            Some((Window::Requery, _)) => SizeReplies::CellOnly,
            None => SizeReplies::None,
        }
    }

    /// Called on a `\x1b[6;h;wt` reply. Returns `(apply, send_again)`: whether the
    /// reported cell replaces the current one, and whether a postponed re-query must be
    /// sent now. A re-query window closes on its first reply.
    pub fn on_cell_reply(&mut self, now: Instant) -> (bool, bool) {
        if self.forced {
            return (false, false);
        }
        self.known = true;
        if matches!(self.window, Some((Window::Requery, _))) {
            self.window = None;
        }
        (true, self.take_pending(now))
    }

    fn take_pending(&mut self, now: Instant) -> bool {
        if !self.requery_pending {
            return false;
        }
        self.requery_pending = false;
        self.window = Some((Window::Requery, now + QUERY_TIMEOUT));
        true
    }
}

/// The size to apply on SIGWINCH: the TIOCGWINSZ grid, with the current cell when the
/// cell is known, until the reply to the re-query arrives.
pub fn size_after_winch(
    queried: TerminalSize,
    current: TerminalSize,
    keep_cell: bool,
) -> TerminalSize {
    if !keep_cell {
        return queried;
    }
    TerminalSize {
        cell_width_px: current.cell_width_px,
        cell_height_px: current.cell_height_px,
        width_px: queried.cols.saturating_mul(current.cell_width_px),
        height_px: queried.rows.saturating_mul(current.cell_height_px),
        ..queried
    }
}
