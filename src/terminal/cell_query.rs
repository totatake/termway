//! Cell-size query state: the startup `\x1b[16t\x1b[14t` window and the `\x1b[16t`
//! re-query sent once the SIGWINCHs stop, so a font change in the host terminal reaches
//! the frame geometry. No I/O here: the compositor writes the query and feeds the replies.

use super::TerminalSize;
use std::time::{Duration, Instant};

/// Sent after a SIGWINCH. `\x1b[14t` is not repeated: inside Zellij it reports the host
/// window, not the pane.
pub const CELL_SIZE_QUERY: &[u8] = b"\x1b[16t";

/// How long a reply is awaited, at startup and after a re-query.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long SIGWINCHs must stop before the re-query goes out: a window drag sends one
/// query, not one per step (inside Zellij each forwarded query pauses the pane).
pub const WINCH_SETTLE: Duration = Duration::from_millis(150);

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
    /// The last SIGWINCH that no query has answered yet.
    last_winch: Option<Instant>,
}

impl CellSizeQuery {
    /// `forced`: the cell comes from `--cell-size`, `TERMWAY_CELL_SIZE` or `config.toml`.
    /// A forced cell never sends a query and never takes a reply.
    pub fn new(forced: bool) -> Self {
        Self {
            forced,
            known: forced,
            window: None,
            last_winch: None,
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

    /// Called on SIGWINCH: [`Self::poll`] sends the re-query once the resizes stop.
    pub fn on_winch(&mut self, now: Instant) {
        if !self.forced {
            self.last_winch = Some(now);
        }
    }

    /// Closes an expired window. Returns true when the caller must send
    /// [`CELL_SIZE_QUERY`] now: a SIGWINCH is [`WINCH_SETTLE`] old and no cell reply is
    /// awaited. While a cell reply is awaited (startup or re-query), the query waits for
    /// that reply or the timeout, so only one is in flight and the startup window keeps
    /// its `\x1b[14t` reply. Once the startup cell reply has arrived, that window only
    /// waits for `\x1b[14t`, which a known cell ignores.
    pub fn poll(&mut self, now: Instant) -> bool {
        if matches!(self.window, Some((_, deadline)) if now > deadline) {
            self.window = None;
        }
        let awaiting_cell = match self.window {
            Some((Window::Requery, _)) => true,
            Some((Window::Startup, _)) => !self.known,
            None => false,
        };
        match self.last_winch {
            Some(at) if !awaiting_cell && now >= at + WINCH_SETTLE => {
                self.last_winch = None;
                self.window = Some((Window::Requery, now + QUERY_TIMEOUT));
                true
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

    /// Called on a `\x1b[6;h;wt` reply. Returns whether the reported cell replaces the
    /// current one. A re-query window closes on its first reply; a SIGWINCH that arrived
    /// meanwhile is sent by the next [`Self::poll`].
    pub fn on_cell_reply(&mut self) -> bool {
        if self.forced {
            return false;
        }
        self.known = true;
        if matches!(self.window, Some((Window::Requery, _))) {
            self.window = None;
        }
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
    queried.with_cell(current.cell_width_px, current.cell_height_px)
}
