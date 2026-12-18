use std::time::{Duration, Instant};
use termway::terminal::cell_query::{QUERY_TIMEOUT, WINCH_SETTLE};
use termway::terminal::{
    find_terminal_size_response, size_after_winch, CellSizeQuery, RawModeGuard, SizeReplies,
    TerminalSize, TerminalSizeResponse,
};

const MS: Duration = Duration::from_millis(1);

/// A query whose startup window has already expired, so no reply is awaited.
fn query_after_startup(t0: Instant) -> CellSizeQuery {
    let mut q = CellSizeQuery::new(false);
    q.open_startup(t0);
    assert!(q.on_cell_reply());
    assert!(!q.poll(t0 + QUERY_TIMEOUT + MS));
    assert_eq!(
        q.accepted_replies(t0 + QUERY_TIMEOUT + MS),
        SizeReplies::None
    );
    q
}

#[test]
fn test_terminal_size_fallback() {
    let size = TerminalSize::fallback(100, 30);
    assert_eq!(size.cols, 100);
    assert_eq!(size.rows, 30);
    assert_eq!(size.cell_width_px, 9);
    assert_eq!(size.cell_height_px, 18);
    assert_eq!(size.width_px, 900);
    assert_eq!(size.height_px, 540);
}

#[test]
fn test_cell_to_pixel_mapping() {
    let size = TerminalSize::fallback(100, 50); // 900x900 px, cell 9x18
                                                // col 1, row 1 -> center of first cell: (9/2 = 4, 18/2 = 9)
    let (px, py) = size.cell_to_pixel(1, 1);
    assert_eq!(px, 4);
    assert_eq!(py, 9);

    // col 2, row 1 -> 9 + 4 = 13, 9
    let (px2, py2) = size.cell_to_pixel(2, 1);
    assert_eq!(px2, 13);
    assert_eq!(py2, 9);
}

#[test]
fn test_map_cell_to_target_x11() {
    let size = TerminalSize::fallback(100, 50); // 900x900
                                                // Target display is 800x600
    let (tx, ty) = size.map_cell_to_target(1, 1, 800, 600);
    assert!((0..800).contains(&tx));
    assert!((0..600).contains(&ty));

    // Bottom right cell
    let (br_x, br_y) = size.map_cell_to_target(100, 50, 800, 600);
    assert!(br_x < 800);
    assert!(br_y < 600);
    assert!(br_x > 750);
    assert!(br_y > 550);
}

#[test]
fn test_raw_mode_guard_dummy_drop() {
    {
        let _guard = RawModeGuard::dummy();
    }
    // Verifies no panic on drop
}

#[test]
fn test_terminal_backend_mode_names() {
    let sixel_backend =
        termway::backend::TerminalBackend::new(TerminalSize::fallback(80, 24), true, false, 80);
    assert_eq!(sixel_backend.name(), "Sixel");
    assert!(sixel_backend.is_sixel());
    assert!(!sixel_backend.is_jpeg());

    let kitty_backend =
        termway::backend::TerminalBackend::new(TerminalSize::fallback(80, 24), false, false, 80);
    assert_eq!(kitty_backend.name(), "Kitty");
    assert!(!kitty_backend.is_sixel());
    assert!(!kitty_backend.is_jpeg());

    let kitty_jpeg_backend =
        termway::backend::TerminalBackend::new(TerminalSize::fallback(80, 24), false, true, 85);
    assert_eq!(kitty_jpeg_backend.name(), "Kitty-JPEG");
    assert!(!kitty_jpeg_backend.is_sixel());
    assert!(kitty_jpeg_backend.is_jpeg());
}

#[test]
fn test_signal_exit_flag_and_raw_mode_restore() {
    use std::sync::atomic::Ordering;
    use termway::compositor::env::{setup_signals, EXIT_REQUESTED};

    setup_signals();
    assert!(!EXIT_REQUESTED.swap(false, Ordering::Relaxed));

    // Simulate SIGINT / exit flag
    EXIT_REQUESTED.store(true, Ordering::Relaxed);
    assert!(EXIT_REQUESTED.swap(false, Ordering::Relaxed));
    assert!(!EXIT_REQUESTED.load(Ordering::Relaxed));

    // Verify explicit restore and subsequent drop of RawModeGuard
    let mut guard = RawModeGuard::dummy();
    guard.restore();
    drop(guard);
}

#[test]
fn test_find_terminal_size_response_strict_parsing() {
    assert_eq!(
        find_terminal_size_response(b"\x1b[6;20;10t"),
        Some((
            TerminalSizeResponse::CellSize {
                width_px: 10,
                height_px: 20,
            },
            0,
            10,
        ))
    );

    assert_eq!(
        find_terminal_size_response(b"abc\x1b[4;600;1200txyz"),
        Some((
            TerminalSizeResponse::WindowSize {
                width_px: 1200,
                height_px: 600,
            },
            3,
            16,
        ))
    );

    // Non-UTF-8 prefix before a valid response still works cleanly.
    assert_eq!(
        find_terminal_size_response(b"\xff\xfe\x1b[6;18;9t"),
        Some((
            TerminalSizeResponse::CellSize {
                width_px: 9,
                height_px: 18,
            },
            2,
            11,
        ))
    );

    // Malformed / non-numeric / extra-semicolon sequences must be ignored, not swallowed.
    for invalid in [
        b"\x1b[6;abc;10t".as_slice(),
        b"\x1b[6;20;10;99t".as_slice(),
        b"\x1b[6;20hello worldt".as_slice(),
        b"\x1b[4;;100t".as_slice(),
        // Out of range values
        b"\x1b[6;0;10t".as_slice(),
        b"\x1b[6;999;999t".as_slice(),
        b"\x1b[4;10;10t".as_slice(),
        b"\x1b[4;65000;65000t".as_slice(),
    ] {
        assert_eq!(
            find_terminal_size_response(invalid),
            None,
            "Unexpected match for {:?}",
            invalid
        );
    }
}

#[test]
fn test_cell_query_startup_window_takes_both_replies_until_timeout() {
    let t0 = Instant::now();
    let mut q = CellSizeQuery::new(false);
    assert_eq!(q.accepted_replies(t0), SizeReplies::None);
    assert!(!q.cell_known());

    q.open_startup(t0);
    assert_eq!(q.accepted_replies(t0), SizeReplies::CellAndWindow);

    // The cell reply does not close the startup window: the `\x1b[14t` reply may follow.
    assert!(q.on_cell_reply());
    assert!(q.cell_known());
    assert_eq!(q.accepted_replies(t0 + MS), SizeReplies::CellAndWindow);

    assert!(!q.poll(t0 + QUERY_TIMEOUT));
    assert_eq!(
        q.accepted_replies(t0 + QUERY_TIMEOUT),
        SizeReplies::CellAndWindow
    );
    assert!(!q.poll(t0 + QUERY_TIMEOUT + MS));
    assert_eq!(
        q.accepted_replies(t0 + QUERY_TIMEOUT + MS),
        SizeReplies::None
    );
}

#[test]
fn test_cell_query_winch_requeries_cell_only_once_resizes_stop() {
    let t0 = Instant::now();
    let mut q = query_after_startup(t0);
    let t = t0 + Duration::from_secs(10);

    q.on_winch(t);
    assert!(
        !q.poll(t + WINCH_SETTLE - MS),
        "the query waits for the resizes to stop"
    );
    assert!(q.poll(t + WINCH_SETTLE), "then it sends \\x1b[16t");
    assert_eq!(q.accepted_replies(t + WINCH_SETTLE), SizeReplies::CellOnly);
    assert!(!q.poll(t + WINCH_SETTLE + MS), "only once");

    assert!(q.on_cell_reply());
    assert_eq!(q.accepted_replies(t + WINCH_SETTLE + MS), SizeReplies::None);
    assert!(!q.poll(t + WINCH_SETTLE + QUERY_TIMEOUT + 2 * MS));
}

#[test]
fn test_cell_query_window_drag_sends_one_query() {
    let t0 = Instant::now();
    let mut q = query_after_startup(t0);
    let t = t0 + Duration::from_secs(10);

    // 20 SIGWINCHs 30 ms apart, the main loop polling every 10 ms, the terminal answering
    // each query at once.
    let mut queries = 0;
    for step in 0u32..=90 {
        let now = t + 10 * MS * step;
        if step % 3 == 0 && step < 60 {
            q.on_winch(now);
        }
        if q.poll(now) {
            queries += 1;
            assert!(q.on_cell_reply());
        }
    }
    assert_eq!(queries, 1);
}

#[test]
fn test_cell_query_requery_without_reply_expires() {
    let t0 = Instant::now();
    let mut q = query_after_startup(t0);
    let t = t0 + Duration::from_secs(10);

    q.on_winch(t);
    let sent = t + WINCH_SETTLE;
    assert!(q.poll(sent));
    assert!(!q.poll(sent + QUERY_TIMEOUT));
    assert_eq!(
        q.accepted_replies(sent + QUERY_TIMEOUT),
        SizeReplies::CellOnly
    );
    assert!(!q.poll(sent + QUERY_TIMEOUT + MS));
    assert_eq!(
        q.accepted_replies(sent + QUERY_TIMEOUT + MS),
        SizeReplies::None
    );

    // The next SIGWINCH asks again.
    let next = sent + QUERY_TIMEOUT + 2 * MS;
    q.on_winch(next);
    assert!(q.poll(next + WINCH_SETTLE));
}

#[test]
fn test_cell_query_forced_cell_never_queries_nor_takes_replies() {
    let t0 = Instant::now();
    let mut q = CellSizeQuery::new(true);
    assert!(q.cell_known());

    q.open_startup(t0);
    assert_eq!(q.accepted_replies(t0), SizeReplies::None);
    q.on_winch(t0 + MS);
    assert!(!q.poll(t0 + WINCH_SETTLE + MS));
    assert!(!q.poll(t0 + QUERY_TIMEOUT + MS));
    assert_eq!(
        q.accepted_replies(t0 + QUERY_TIMEOUT + MS),
        SizeReplies::None
    );
    assert!(!q.on_cell_reply());
    assert!(q.cell_known());
}

#[test]
fn test_cell_query_winch_during_requery_waits_for_its_reply() {
    let t0 = Instant::now();
    let mut q = query_after_startup(t0);
    let t = t0 + Duration::from_secs(10);

    q.on_winch(t);
    let sent = t + WINCH_SETTLE;
    assert!(q.poll(sent));

    // A SIGWINCH while the reply is awaited: never two queries in flight.
    q.on_winch(sent + MS);
    let later = sent + MS + 2 * WINCH_SETTLE;
    assert!(!q.poll(later));
    assert!(q.on_cell_reply());
    assert!(q.poll(later), "the reply lets the postponed query go");
    assert_eq!(q.accepted_replies(later), SizeReplies::CellOnly);
}

#[test]
fn test_cell_query_postponed_query_is_sent_on_timeout() {
    let t0 = Instant::now();
    let mut q = query_after_startup(t0);
    let t = t0 + Duration::from_secs(10);

    q.on_winch(t);
    let sent = t + WINCH_SETTLE;
    assert!(q.poll(sent));
    q.on_winch(sent + Duration::from_secs(1));
    assert!(!q.poll(sent + QUERY_TIMEOUT));

    let expired = sent + QUERY_TIMEOUT + MS;
    assert!(
        q.poll(expired),
        "the postponed query goes out when the window expires"
    );
    assert_eq!(q.accepted_replies(expired), SizeReplies::CellOnly);
    assert!(!q.poll(expired + MS));
}

/// Known limit: a reply carries no query id. A reply to an expired query that arrives
/// after the next query left is taken as the reply to that one.
#[test]
fn test_cell_query_late_reply_is_taken_by_the_next_query() {
    let t0 = Instant::now();
    let mut q = query_after_startup(t0);
    let t = t0 + Duration::from_secs(10);

    q.on_winch(t);
    let first = t + WINCH_SETTLE;
    assert!(q.poll(first));
    q.on_winch(first + Duration::from_secs(1));
    let second = first + QUERY_TIMEOUT + MS;
    assert!(
        q.poll(second),
        "the first query expired: the second one goes out"
    );

    // The late reply to the first query closes the window of the second one, so the reply
    // to the second one is not taken: the cell waits for the next SIGWINCH.
    assert!(q.on_cell_reply());
    assert_eq!(q.accepted_replies(second + MS), SizeReplies::None);
    assert!(!q.poll(second + QUERY_TIMEOUT));
}

#[test]
fn test_cell_query_winch_during_startup_waits_for_startup_reply() {
    let t0 = Instant::now();
    let mut q = CellSizeQuery::new(false);
    q.open_startup(t0);

    // The startup window stays open, so its `\x1b[14t` reply is still taken.
    q.on_winch(t0 + 100 * MS);
    assert!(!q.poll(t0 + 300 * MS));
    assert_eq!(
        q.accepted_replies(t0 + 300 * MS),
        SizeReplies::CellAndWindow
    );

    assert!(q.on_cell_reply());
    assert!(q.poll(t0 + 300 * MS));
    assert_eq!(q.accepted_replies(t0 + 300 * MS), SizeReplies::CellOnly);
}

#[test]
fn test_cell_query_winch_after_startup_cell_reply_does_not_wait_for_the_window() {
    let t0 = Instant::now();
    let mut q = CellSizeQuery::new(false);
    q.open_startup(t0);
    assert!(q.on_cell_reply());

    // No cell reply is awaited any more: a font change in the first seconds is not delayed
    // until the startup window expires.
    let t = t0 + Duration::from_secs(2);
    q.on_winch(t);
    assert!(q.poll(t + WINCH_SETTLE));
    assert_eq!(q.accepted_replies(t + WINCH_SETTLE), SizeReplies::CellOnly);
}

#[test]
fn test_cell_query_startup_without_reply_sends_postponed_query_on_timeout() {
    let t0 = Instant::now();
    let mut q = CellSizeQuery::new(false);
    q.open_startup(t0);

    q.on_winch(t0 + Duration::from_secs(1));
    assert!(!q.poll(t0 + QUERY_TIMEOUT));
    assert!(q.poll(t0 + QUERY_TIMEOUT + MS));
    assert!(!q.cell_known());
    assert_eq!(
        q.accepted_replies(t0 + QUERY_TIMEOUT + MS),
        SizeReplies::CellOnly
    );
}

#[test]
fn test_size_after_winch_keeps_known_cell() {
    // Inside Zellij TIOCGWINSZ reports the host window pixels, not the pane's.
    let queried = TerminalSize {
        cols: 221,
        rows: 58,
        width_px: 2570,
        height_px: 1334,
        cell_width_px: 11,
        cell_height_px: 23,
    };
    let current = TerminalSize {
        cols: 257,
        rows: 58,
        width_px: 2570,
        height_px: 1334,
        cell_width_px: 10,
        cell_height_px: 23,
    };

    assert_eq!(
        size_after_winch(queried, current, true),
        TerminalSize {
            cols: 221,
            rows: 58,
            width_px: 2210,
            height_px: 1334,
            cell_width_px: 10,
            cell_height_px: 23,
        }
    );
    assert_eq!(size_after_winch(queried, current, false), queried);
}
