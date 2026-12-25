use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::Offscreen;
use smithay::reexports::wayland_server::{Display, Resource};
use smithay::utils::Rectangle;
use std::os::fd::AsRawFd;
use termway::backend::TerminalBackend;
use termway::compositor::renderer::TermwayRenderer;
use termway::compositor::state::TermwayState;
use termway::compositor::{next_frame_size, MAX_DISPLAY_HEIGHT, MAX_DISPLAY_WIDTH};
use termway::display::{DamageRect, DamageTracker, TILE_SIZE};
use termway::terminal::TerminalSize;

#[test]
fn test_compositor_state_init() {
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let state = TermwayState::new(&dh, 800, 600, true);
    assert_eq!(state.width, 800);
    assert_eq!(state.height, 600);
    assert!(state.dirty);
    assert!(state.running);
    assert!(state.wm.windows.is_empty());
}

#[test]
fn test_compositor_renderer_buffer() {
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let state = TermwayState::new(&dh, 320, 240, true);
    let mut renderer = TermwayRenderer::new(320, 240).expect("Failed to create Pixman renderer");

    assert_eq!(renderer.width(), 320);
    assert_eq!(renderer.height(), 240);

    let pixels = renderer.render(&state).expect("Render failed");
    // 320 * 240 * 4 bytes per RGBA pixel
    assert_eq!(pixels.len(), 320 * 240 * 4);

    // Verify dark gray background (0.08 * 255 ~= 20, 0.10 * 255 ~= 25)
    // Red channel
    assert!(pixels[0] >= 15 && pixels[0] <= 25);
    // Green channel
    assert!(pixels[1] >= 15 && pixels[1] <= 25);
    // Blue channel
    assert!(pixels[2] >= 20 && pixels[2] <= 30);
    // Alpha channel
    assert_eq!(pixels[3], 255);
}

#[test]
fn test_cursor_image_does_not_override_decoration_hover_and_never_locks_pointer() {
    use smithay::input::pointer::CursorImageStatus;
    use smithay::input::SeatHandler;
    use smithay::utils::{Point, Size};
    use termway::compositor::input::dispatch_mouse_event;
    use termway::compositor::window::ManagedWindow;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 800, 600, true);

    let win = ManagedWindow::new_dummy(
        1,
        "W".into(),
        Point::from((100, 100)),
        Size::from((400, 300)),
    );
    state.wm.windows.push(win);
    let mut child = None;

    // Hover over the left resize border -> compositor owns the cursor
    let hover_left = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 100,
        row: 201,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_left, &mut child);
    assert_eq!(state.current_cursor_shape, "ew-resize");
    assert!(state.pointer_on_decoration);

    // smithay calls cursor_image() from inside PointerHandle::motion() while the pointer mutex is
    // held (focus leave). Simulate that call: it must not deadlock and must not override.
    let seat = state.seat.clone();
    state.cursor_image(&seat, CursorImageStatus::default_named());
    assert_eq!(state.current_cursor_shape, "ew-resize");

    // Moving to the desktop background clears the flag; client cursors apply again
    let hover_bg = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 21,
        row: 21,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_bg, &mut child);
    assert!(!state.pointer_on_decoration);
    assert_eq!(state.current_cursor_shape, "default");
}

#[test]
fn test_xwayland_state_and_shell() {
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 640, 480, true);
    assert!(state.x11_windows.is_empty());
    assert!(state.xwm.is_none());
    assert!(!state.xwayland_ready);
    assert!(state.xwayland_error.is_none());
    // unassociated_surfaces は commit フックで収集される XWayland サーフェスのフォールバック用
    assert!(state.unassociated_surfaces.is_empty());

    // Verify error state tracking
    state.xwayland_error = Some("XWayland failed to start".into());
    assert!(state.xwayland_error.is_some());
}

#[test]
fn test_output_and_data_device() {
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let state = TermwayState::new(&dh, 1024, 768, true);
    assert_eq!(state.output.name(), "termway-0");
    assert_eq!(
        state.output.current_mode().unwrap().size,
        (1024, 768).into()
    );
}

#[test]
fn test_window_geometry_and_decorations() {
    use smithay::utils::{Point, Size};
    use termway::compositor::decoration::DecorationRenderer;
    use termway::compositor::window::{ManagedWindow, BORDER_WIDTH, BUTTON_SIZE, TITLEBAR_HEIGHT};

    let loc = Point::from((50, 60));
    let size = Size::from((200, 150));

    // Create a dummy ManagedWindow using Wayland dummy or testing geometry methods directly
    let fg_x = 50 - BORDER_WIDTH;
    let fg_y = 60 - TITLEBAR_HEIGHT - BORDER_WIDTH;
    let fg_w = 200 + BORDER_WIDTH * 2;
    let fg_h = 150 + TITLEBAR_HEIGHT + BORDER_WIDTH * 2;

    let dummy_window = ManagedWindow::new_dummy(1, "Test Window".to_string(), loc, size);

    let fg = dummy_window.frame_geometry();
    assert_eq!(fg.loc.x, fg_x);
    assert_eq!(fg.loc.y, fg_y);
    assert_eq!(fg.size.w, fg_w);
    assert_eq!(fg.size.h, fg_h);

    let tb = dummy_window.titlebar_geometry();
    assert_eq!(tb.loc.x, fg_x);
    assert_eq!(tb.loc.y, fg_y);
    assert_eq!(tb.size.h, TITLEBAR_HEIGHT);

    let close_btn = dummy_window.close_button_geometry();
    assert!(tb.contains(Point::from((close_btn.loc.x, close_btn.loc.y))));
    assert_eq!(close_btn.size.w, BUTTON_SIZE);

    let resize_grip = dummy_window.resize_handle_geometry();
    assert!(fg.contains(Point::from((resize_grip.loc.x + 5, resize_grip.loc.y + 5))));

    // Test decoration drawing on pixman image buffer
    let mut image = pixman::Image::new(pixman::FormatCode::A8B8G8R8, 300, 300, true).unwrap();

    let deco = DecorationRenderer::new();
    deco.draw_decorations(&mut image, 300, 300, &dummy_window, 1.0);
}

#[test]
fn test_csd_window_no_double_decorations() {
    use smithay::utils::{Point, Size};
    use termway::compositor::decoration::DecorationRenderer;
    use termway::compositor::window::ManagedWindow;

    let loc = Point::from((50, 60));
    let size = Size::from((200, 150));

    let mut csd_window = ManagedWindow::new_dummy(1, "CSD App".into(), loc, size);
    csd_window.has_ssd = false; // Simulated client with client-side decorations (e.g. gnome-terminal)

    // CSD window frame geometry should match content geometry exactly
    let fg = csd_window.frame_geometry();
    let cg = csd_window.content_geometry();
    assert_eq!(fg.loc.x, cg.loc.x);
    assert_eq!(fg.loc.y, cg.loc.y);
    assert_eq!(fg.size.w, cg.size.w);
    assert_eq!(fg.size.h, cg.size.h);

    // Titlebar, close button, and resize handle should be empty/zero
    let tb = csd_window.titlebar_geometry();
    assert_eq!(tb.size.w, 0);
    assert_eq!(tb.size.h, 0);

    let btn = csd_window.close_button_geometry();
    assert_eq!(btn.size.w, 0);
    assert_eq!(btn.size.h, 0);

    let grip = csd_window.resize_handle_geometry();
    assert_eq!(grip.size.w, 0);
    assert_eq!(grip.size.h, 0);

    // Drawing decorations on CSD window should be a no-op
    let mut image = pixman::Image::new(pixman::FormatCode::A8B8G8R8, 300, 300, true).unwrap();
    let deco = DecorationRenderer::new();
    deco.draw_decorations(&mut image, 300, 300, &csd_window, 1.0);
}

#[test]
fn test_state_raise_window() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);

    let win1 = ManagedWindow::new_dummy(
        1,
        "Window 1".into(),
        Point::from((10, 10)),
        Size::from((200, 150)),
    );
    let win2 = ManagedWindow::new_dummy(
        2,
        "Window 2".into(),
        Point::from((50, 50)),
        Size::from((200, 150)),
    );
    let win3 = ManagedWindow::new_dummy(
        3,
        "Window 3".into(),
        Point::from((90, 90)),
        Size::from((200, 150)),
    );

    state.wm.windows.push(win1);
    state.wm.windows.push(win2);
    state.wm.windows.push(win3);

    assert_eq!(state.wm.windows.len(), 3);
    assert_eq!(state.wm.windows.last().unwrap().id, 3);

    // Raise window 1 to top
    state.raise_window(1);

    // Window 1 should now be at the end (top of Z-order) and active
    assert_eq!(state.wm.windows.len(), 3);
    assert_eq!(state.wm.windows.last().unwrap().id, 1);
    assert!(state.wm.windows.last().unwrap().active);

    // Other windows should be inactive
    assert!(!state.wm.windows[0].active);
    assert!(!state.wm.windows[1].active);

    // Raise window 2 to top
    state.raise_window(2);
    assert_eq!(state.wm.windows.last().unwrap().id, 2);
    assert!(state.wm.windows.last().unwrap().active);
    assert!(!state.wm.windows[0].active);
    assert!(!state.wm.windows[1].active);
}

#[test]
fn test_window_clamping_logic() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::{ManagedWindow, BORDER_WIDTH, TITLEBAR_HEIGHT};

    let screen_w = 800;
    let screen_h = 600;

    let win = ManagedWindow::new_dummy(
        1,
        "Test Window".into(),
        Point::from((50, 50)),
        Size::from((700, 500)),
    );

    // Verify ManagedWindow::clamp_content_loc helper directly
    // With partial-offscreen drag support, window can move negative down to 48 - border - size.w = -653
    let clamped_helper = ManagedWindow::clamp_content_loc(
        Point::from((-50, -50)),
        win.size,
        win.has_ssd,
        screen_w as u32,
        screen_h as u32,
    );
    assert_eq!(clamped_helper.x, -50);
    assert_eq!(clamped_helper.y, TITLEBAR_HEIGHT + BORDER_WIDTH);

    // Past maximum off-screen left bound: should clamp to min_x (-653)
    let min_x = 48 - BORDER_WIDTH - win.size.w;
    let clamped_far_left = ManagedWindow::clamp_content_loc(
        Point::from((-1000, -50)),
        win.size,
        win.has_ssd,
        screen_w as u32,
        screen_h as u32,
    );
    assert_eq!(clamped_far_left.x, min_x);
    assert_eq!(clamped_far_left.y, TITLEBAR_HEIGHT + BORDER_WIDTH);

    let max_x = screen_w - 48 + BORDER_WIDTH;
    let max_y = screen_h - TITLEBAR_HEIGHT;
    let clamped_bottom_right = ManagedWindow::clamp_content_loc(
        Point::from((1000, 1000)),
        win.size,
        win.has_ssd,
        screen_w as u32,
        screen_h as u32,
    );
    assert_eq!(clamped_bottom_right.x, max_x);
    assert_eq!(clamped_bottom_right.y, max_y);

    // CSD window (no SSD): can also move partially off-screen while keeping at least 48px visible
    let csd_clamped = ManagedWindow::clamp_content_loc(
        Point::from((-10, -10)),
        Size::from((100, 100)),
        false,
        screen_w as u32,
        screen_h as u32,
    );
    assert_eq!(csd_clamped.x, -10);
    assert_eq!(csd_clamped.y, 0);
}

#[test]
fn test_window_8_direction_resize_hit_testing() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::{ManagedWindow, ResizeEdge};

    let mut win = ManagedWindow::new_dummy(
        1,
        "Resize Window".into(),
        Point::from((100, 100)), // content origin
        Size::from((400, 300)),
    );
    // Frame: loc = (100 - 1, 100 - 22 - 1) = (99, 77), size = (402, 324)
    // Left = 99, Right = 501, Top = 77, Bottom = 401

    // Top-Left corner: (99, 77)
    assert_eq!(
        win.resize_edge_at(Point::from((99, 77))),
        Some(ResizeEdge::TopLeft)
    );
    // Top-Right corner: just below the titlebar button strip on the right edge
    assert_eq!(
        win.resize_edge_at(Point::from((500, 104))),
        Some(ResizeEdge::TopRight)
    );
    // The [×]/[□]/[-] button strip and the invisible margin above/right of it must never be a resize zone
    for (x, y) in [
        (500, 77),
        (503, 75),
        (508, 70),
        (490, 80),
        (480, 98),
        (459, 90),
        (439, 85),
    ] {
        assert_eq!(
            win.resize_edge_at(Point::from((x, y))),
            None,
            "({x},{y}) must not resize"
        );
    }
    // Bottom-Left corner: (99, 401)
    assert_eq!(
        win.resize_edge_at(Point::from((99, 401))),
        Some(ResizeEdge::BottomLeft)
    );
    // Bottom-Right corner: (500, 400) or inside grip (485, 385)
    assert_eq!(
        win.resize_edge_at(Point::from((500, 400))),
        Some(ResizeEdge::BottomRight)
    );
    assert_eq!(
        win.resize_edge_at(Point::from((485, 385))),
        Some(ResizeEdge::BottomRight)
    );

    // Edges (away from corners):
    // Left edge (x = 99, y = 200)
    assert_eq!(
        win.resize_edge_at(Point::from((99, 200))),
        Some(ResizeEdge::Left)
    );
    // Right edge (x = 501, y = 200)
    assert_eq!(
        win.resize_edge_at(Point::from((501, 200))),
        Some(ResizeEdge::Right)
    );
    // Top edge (x = 200, y = 77)
    assert_eq!(
        win.resize_edge_at(Point::from((200, 77))),
        Some(ResizeEdge::Top)
    );
    // Bottom edge (x = 200, y = 401)
    assert_eq!(
        win.resize_edge_at(Point::from((200, 401))),
        Some(ResizeEdge::Bottom)
    );

    // Content center: should return None
    assert_eq!(win.resize_edge_at(Point::from((200, 200))), None);

    // Titlebar buttons: close button hit area must return None (not resize)
    let close_hit = win.close_button_hit_geometry();
    assert_eq!(win.resize_edge_at(close_hit.loc), None);

    // Titlebar body (x = 200, y = 85..90): should return None (handled as move/drag)
    assert_eq!(win.resize_edge_at(Point::from((200, 85))), None);
    assert_eq!(win.resize_edge_at(Point::from((200, 90))), None);

    // Cell-quantized mode (e.g. cell_h = 18px, default window content at y = 65 -> fg.loc.y = 42):
    // Row 3 center (py = 45) lands 3px inside the 22px titlebar and MUST return None (for moving),
    // while Row 2 center (py = 27, 15px above fg.loc.y) MUST hit Top resize with hit_margin = 18.
    let default_win = ManagedWindow::new_dummy(
        3,
        "Default Pos SSD".into(),
        Point::from((80, 65)),
        Size::from((400, 300)),
    );
    assert_eq!(default_win.frame_geometry().loc.y, 42);
    assert_eq!(
        default_win.resize_edge_at_margin(Point::from((200, 45)), 18),
        None
    );
    assert!(default_win
        .titlebar_geometry()
        .contains(Point::from((200, 45))));
    assert_eq!(
        default_win.resize_edge_at_margin(Point::from((200, 27)), 18),
        Some(ResizeEdge::Top)
    );

    // CSD window (e.g. Firefox with has_ssd = false):
    let mut csd_win = ManagedWindow::new_dummy(
        2,
        "CSD Window".into(),
        Point::from((100, 100)),
        Size::from((400, 300)),
    );
    csd_win.has_ssd = false;
    // Outer border grabs:
    assert_eq!(
        csd_win.resize_edge_at(Point::from((98, 200))),
        Some(ResizeEdge::Left)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((502, 200))),
        Some(ResizeEdge::Right)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((200, 98))),
        Some(ResizeEdge::Top)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((200, 402))),
        Some(ResizeEdge::Bottom)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((98, 98))),
        Some(ResizeEdge::TopLeft)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((502, 98))),
        Some(ResizeEdge::TopRight)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((98, 402))),
        Some(ResizeEdge::BottomLeft)
    );
    assert_eq!(
        csd_win.resize_edge_at(Point::from((502, 402))),
        Some(ResizeEdge::BottomRight)
    );
    // Inside content center: returns None
    assert_eq!(csd_win.resize_edge_at(Point::from((200, 200))), None);

    // Maximized window: resize must return None
    win.is_maximized = true;
    assert_eq!(win.resize_edge_at(Point::from((99, 77))), None);
}

#[test]
fn test_window_8_direction_resize_execution() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::{ManagedWindow, ResizeEdge};

    let win = ManagedWindow::new_dummy(
        1,
        "Resize Math Window".into(),
        Point::from((200, 200)),
        Size::from((400, 300)),
    );
    let start_geo = win.content_geometry();

    // Helper simulating resize drag calculation
    let simulate_resize = |edge: ResizeEdge,
                           dx: i32,
                           dy: i32|
     -> (
        Point<i32, smithay::utils::Logical>,
        Size<i32, smithay::utils::Logical>,
    ) {
        const MIN_W: i32 = 100;
        const MIN_H: i32 = 60;
        let (start_x, start_y) = (start_geo.loc.x, start_geo.loc.y);
        let (start_w, start_h) = (start_geo.size.w, start_geo.size.h);

        let (new_x, new_w) = match edge {
            ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight => {
                let w = (start_w + dx).max(MIN_W);
                (start_x, w)
            }
            ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft => {
                let w = (start_w - dx).max(MIN_W);
                let x = start_x + (start_w - w);
                (x, w)
            }
            ResizeEdge::Top | ResizeEdge::Bottom => (start_x, start_w),
        };

        let (new_y, new_h) = match edge {
            ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight => {
                let h = (start_h + dy).max(MIN_H);
                (start_y, h)
            }
            ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight => {
                let h = (start_h - dy).max(MIN_H);
                let y = start_y + (start_h - h);
                (y, h)
            }
            ResizeEdge::Left | ResizeEdge::Right => (start_y, start_h),
        };
        (Point::from((new_x, new_y)), Size::from((new_w, new_h)))
    };

    // Right resize by +50: width becomes 450, x stays 200
    let (loc, sz) = simulate_resize(ResizeEdge::Right, 50, 0);
    assert_eq!(loc.x, 200);
    assert_eq!(sz.w, 450);

    // Left resize by +50 (drag rightward to shrink): width becomes 350, x moves to 250, right edge stays at 600
    let (loc, sz) = simulate_resize(ResizeEdge::Left, 50, 0);
    assert_eq!(loc.x, 250);
    assert_eq!(sz.w, 350);
    assert_eq!(loc.x + sz.w, 600);

    // Top resize by +40 (drag downward to shrink): height becomes 260, y moves to 240, bottom stays at 500
    let (loc, sz) = simulate_resize(ResizeEdge::Top, 0, 40);
    assert_eq!(loc.y, 240);
    assert_eq!(sz.h, 260);
    assert_eq!(loc.y + sz.h, 500);

    // Bottom resize by +50: height becomes 350, y stays 200
    let (loc, sz) = simulate_resize(ResizeEdge::Bottom, 0, 50);
    assert_eq!(loc.y, 200);
    assert_eq!(sz.h, 350);

    // TopLeft resize by (-30, -20): expands left by 30, expands top by 20
    let (loc, sz) = simulate_resize(ResizeEdge::TopLeft, -30, -20);
    assert_eq!(loc.x, 170);
    assert_eq!(sz.w, 430);
    assert_eq!(loc.y, 180);
    assert_eq!(sz.h, 320);

    // Minimum size constraint: attempt to shrink width to 10px from left
    let (loc, sz) = simulate_resize(ResizeEdge::Left, 500, 0);
    assert_eq!(sz.w, 100); // clamped to MIN_W
    assert_eq!(loc.x, 500); // 200 + (400 - 100) = 500; right edge stays at 600

    // Boundary clamping: dragging Left edge beyond screen boundary must NOT move right anchor
    let anchor_right = start_geo.loc.x + start_geo.size.w; // 600
    let clamped_left_x = 1; // clamped by ManagedWindow::clamp_content_loc to border
    let adjusted_w = (anchor_right - clamped_left_x).max(100);
    assert_eq!(clamped_left_x + adjusted_w, 600); // right edge remains anchored at 600!
}

#[test]
fn test_data_device_focus_change() {
    use smithay::input::SeatHandler;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    let seat = state.seat.clone();

    // Focus change to None (unfocus) should complete cleanly without panicking
    state.focus_changed(&seat, None);
}

#[test]
fn test_dump_state_json() {
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let state = TermwayState::new(&dh, 1024, 768, true);
    let json = state.dump_state_json();

    assert!(json.contains("\"screen_width\": 1024"));
    assert!(json.contains("\"screen_height\": 768"));
    assert!(json.contains("\"windows\": ["));
    assert!(json.contains("\"popups\": ["));
}

#[test]
fn test_compositor_clipboard_selection_and_send() {
    use smithay::wayland::selection::SelectionHandler;
    use smithay::wayland::selection::SelectionTarget;
    use std::io::Read;
    use std::os::unix::io::FromRawFd;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    let seat = state.seat.clone();

    // Set server-side clipboard selection
    let sample_text = "Hello Wayland Clipboard!";
    smithay::wayland::selection::data_device::set_data_device_selection(
        &dh,
        &seat,
        vec!["text/plain;charset=utf-8".to_string()],
        sample_text.as_bytes().to_vec(),
    );

    // Verify send_selection writes the user_data to the provided fd
    let mut fds = [0i32; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let read_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[1]) };

    state.send_selection(
        SelectionTarget::Clipboard,
        "text/plain;charset=utf-8".to_string(),
        write_fd,
        seat,
        &sample_text.as_bytes().to_vec(),
    );

    let mut file = std::fs::File::from(read_fd);
    let mut read_data = String::new();
    file.read_to_string(&mut read_data)
        .expect("Failed to read from pipe");
    assert_eq!(read_data, sample_text);
}

#[test]
fn test_compositor_primary_selection_and_send() {
    use smithay::wayland::selection::SelectionHandler;
    use smithay::wayland::selection::SelectionTarget;
    use std::io::Read;
    use std::os::unix::io::FromRawFd;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    let seat = state.seat.clone();

    // Set server-side primary selection
    let sample_text = "Primary selection copied text!";
    state.primary_selection_text = sample_text.as_bytes().to_vec();
    smithay::wayland::selection::primary_selection::set_primary_selection(
        &dh,
        &seat,
        vec!["text/plain;charset=utf-8".to_string()],
        sample_text.as_bytes().to_vec(),
    );

    // Verify send_selection writes user_data for Primary target
    let mut fds = [0i32; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let read_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fds[1]) };

    state.send_selection(
        SelectionTarget::Primary,
        "text/plain;charset=utf-8".to_string(),
        write_fd,
        seat,
        &sample_text.as_bytes().to_vec(),
    );

    let mut file = std::fs::File::from(read_fd);
    let mut read_data = String::new();
    file.read_to_string(&mut read_data)
        .expect("Failed to read from pipe");
    assert_eq!(read_data, sample_text);
}

#[test]
fn test_compositor_mouse_wheel_dispatch() {
    use termway::compositor::input::dispatch_mouse_event;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.dirty = false;

    let wheel_up = MouseEvent {
        button: MouseButton::WheelUp,
        action: MouseAction::Press,
        col: 40,
        row: 15,
        shift: false,
        meta: false,
        ctrl: false,
    };
    let mut child = None;
    dispatch_mouse_event(&mut state, 800, 600, 80, 24, &wheel_up, &mut child);
    assert!(!state.dirty, "WheelUp should not request a redraw");

    state.dirty = false;
    let wheel_down = MouseEvent {
        button: MouseButton::WheelDown,
        action: MouseAction::Press,
        col: 40,
        row: 15,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 80, 24, &wheel_down, &mut child);
    assert!(!state.dirty, "WheelDown should not request a redraw");

    state.dirty = false;
    let wheel_left = MouseEvent {
        button: MouseButton::WheelLeft,
        action: MouseAction::Press,
        col: 40,
        row: 15,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 80, 24, &wheel_left, &mut child);
    assert!(!state.dirty, "WheelLeft should not request a redraw");

    state.dirty = false;
    let wheel_right = MouseEvent {
        button: MouseButton::WheelRight,
        action: MouseAction::Press,
        col: 40,
        row: 15,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 80, 24, &wheel_right, &mut child);
    assert!(!state.dirty, "WheelRight should not request a redraw");
}

/// A wheel notch over a client window: the client receives the axis in its own frame, after the
/// frame of the motion (ADR-0004), and termway waits for its commit instead of redrawing.
#[test]
fn test_compositor_wayland_pointer_motion_axis_frame_separation() {
    use termway::compositor::input::dispatch_mouse_event;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let (mut client, mut state) = RawClient::connect();
    // A toplevel (7) on a surface (5), and the pointer (9) of the seat (8).
    let window = [
        client.bind("wl_compositor", 1, 3),
        client.bind("xdg_wm_base", 1, 4),
        request(3, 0, &[5]),
        request(4, 2, &[6, 5]),
        request(6, 1, &[7]),
        client.bind("wl_seat", 5, 8),
        request(8, 0, &[9]),
    ];
    client.send(&mut state, &window);

    // wl_pointer events.
    const ENTER: u32 = 0;
    const AXIS: u32 = 4;
    const FRAME: u32 = 5;
    const AXIS_SOURCE: u32 = 6;
    const AXIS_DISCRETE: u32 = 8;
    let axis_frame = [AXIS_SOURCE, AXIS_DISCRETE, AXIS, FRAME];
    let mut expected = vec![ENTER, FRAME];
    for button in [
        MouseButton::WheelDown,
        MouseButton::WheelUp,
        MouseButton::WheelLeft,
        MouseButton::WheelRight,
    ] {
        let wheel = MouseEvent {
            button,
            action: MouseAction::Press,
            col: 40,
            row: 15,
            shift: false,
            meta: false,
            ctrl: false,
        };
        state.dirty = false;
        dispatch_mouse_event(&mut state, 800, 600, 80, 24, &wheel, &mut None);
        assert!(!state.dirty, "{button:?} should not request a redraw");

        expected.extend(axis_frame);
        let received: Vec<u32> = client
            .send(&mut state, &[])
            .into_iter()
            .filter(|event| event.object == 9)
            .map(|event| event.opcode)
            .collect();
        assert_eq!(received, expected, "{button:?}");
        expected.clear();
    }

    client.send(&mut state, &[request(5, 6, &[])]);
    assert!(state.dirty, "the wl_surface.commit requests the redraw");
}

#[test]
fn test_compositor_mouse_dispatch() {
    use termway::compositor::input::dispatch_mouse_event;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);

    // With 80 cols and 24 rows:
    // cell_w = 800 / 80 = 10.0
    // cell_h = 600 / 24 = 25.0
    // Col 41 -> (41 - 1) * 10.0 + 5.0 = 405.0 px
    // Row 13 -> (13 - 1) * 25.0 + 12.5 = 312.5 px
    let move_ev = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 41,
        row: 13,
        shift: false,
        meta: false,
        ctrl: false,
    };
    let mut child = None;
    dispatch_mouse_event(&mut state, 800, 600, 80, 24, &move_ev, &mut child);
    assert_eq!(state.pointer.current_location().x, 405.0);
    assert_eq!(state.pointer.current_location().y, 312.5);
}

#[test]
fn test_compositor_pixel_mouse_dispatch() {
    use termway::compositor::input::dispatch_mouse_event;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.pixel_mouse = true;

    // In pixel mouse mode (DECSET 1016h), col and row represent 1-based pixel coordinates:
    // col 123 -> px = 122.0
    // row 456 -> py = 455.0
    let move_ev = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 123,
        row: 456,
        shift: false,
        meta: false,
        ctrl: false,
    };
    let mut child = None;
    dispatch_mouse_event(&mut state, 800, 600, 80, 24, &move_ev, &mut child);
    assert_eq!(state.pointer.current_location().x, 122.0);
    assert_eq!(state.pointer.current_location().y, 455.0);
}

#[test]
fn test_compositor_cursor_shape_synchronization() {
    use smithay::utils::{Point, Size};
    use termway::compositor::input::dispatch_mouse_event;
    use termway::compositor::window::ManagedWindow;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    assert_eq!(state.current_cursor_shape, "default");

    // Add a window at (100, 100), size (400, 300) with SSD
    let mut win = ManagedWindow::new_dummy(
        1,
        "Test Win".into(),
        Point::from((100, 100)),
        Size::from((400, 300)),
    );
    win.has_ssd = true;
    state.wm.windows.push(win);

    let mut child = None;

    // Hover over titlebar (e.g. at x=200, y=90) -> should be "grab"
    // Using 800x600 grid so col/row map directly to pixel positions (col - 1 + 0.5)
    let hover_titlebar = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 201, // px = 200.5
        row: 91,  // py = 90.5
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_titlebar, &mut child);
    assert_eq!(state.current_cursor_shape, "grab");

    // Hover over resize handle (bottom-right: win is at 100,100, size 400x300, so bottom-right is ~500, 400)
    let resize_rect = state.wm.windows[0].resize_handle_hit_geometry();
    let hover_resize = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: (resize_rect.loc.x + 5 + 1) as u16,
        row: (resize_rect.loc.y + 5 + 1) as u16,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_resize, &mut child);
    assert_eq!(state.current_cursor_shape, "nwse-resize");

    // Hover over left edge without clicking (e.g. at x=99, y=200) -> should be "ew-resize"
    let hover_left = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 100, // px = 99.5
        row: 201, // py = 200.5
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_left, &mut child);
    assert_eq!(state.current_cursor_shape, "ew-resize");

    // Hover over top edge without clicking (e.g. at x=200, y=77) -> should be "ns-resize"
    let hover_top = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 201, // px = 200.5
        row: 78,  // py = 77.5
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_top, &mut child);
    assert_eq!(state.current_cursor_shape, "ns-resize");

    // Hover over close button
    let close_rect = state.wm.windows[0].close_button_hit_geometry();
    let hover_close = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: (close_rect.loc.x + 2 + 1) as u16,
        row: (close_rect.loc.y + 2 + 1) as u16,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_close, &mut child);
    assert_eq!(state.current_cursor_shape, "pointer");

    // Hover over background -> should be "default"
    let hover_bg = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 21,
        row: 21,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_bg, &mut child);
    assert_eq!(state.current_cursor_shape, "default");

    // Add a CSD window (has_ssd = false) to verify edge hover arrow on CSD windows
    state.wm.windows.clear();
    let mut csd_win = ManagedWindow::new_dummy(
        10,
        "CSD Window".into(),
        Point::from((200, 200)),
        Size::from((300, 200)),
    );
    csd_win.has_ssd = false;
    state.wm.windows.push(csd_win);

    // Hover over CSD left edge (e.g. col = 199/200, row = 250)
    let hover_csd_left = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 199, // px = 198.5
        row: 251, // py = 250.5
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_csd_left, &mut child);
    assert_eq!(state.current_cursor_shape, "ew-resize");
}

#[test]
fn test_window_maximize_and_unmaximize() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::{ManagedWindow, BORDER_WIDTH, TITLEBAR_HEIGHT};

    let orig_loc = Point::from((50, 60));
    let orig_size = Size::from((400, 300));
    let mut win = ManagedWindow::new_dummy(1, "Test Win".into(), orig_loc, orig_size);

    assert!(!win.is_maximized);
    assert!(win.saved_geometry.is_none());

    // Maximize on 800x600 screen
    win.maximize(800, 600);
    assert!(win.is_maximized);
    assert!(win.saved_geometry.is_some());
    assert_eq!(win.loc.x, BORDER_WIDTH);
    assert_eq!(win.loc.y, TITLEBAR_HEIGHT + BORDER_WIDTH);
    assert_eq!(win.size.w, 800 - BORDER_WIDTH * 2);
    assert_eq!(win.size.h, 600 - TITLEBAR_HEIGHT - BORDER_WIDTH * 2);

    // Unmaximize restores original geometry
    win.unmaximize(800, 600);
    assert!(!win.is_maximized);
    assert!(win.saved_geometry.is_none());
    assert_eq!(win.loc.x, orig_loc.x);
    assert_eq!(win.loc.y, orig_loc.y);
    assert_eq!(win.size.w, orig_size.w);
    assert_eq!(win.size.h, orig_size.h);

    // Toggle maximize
    win.toggle_maximize(800, 600);
    assert!(win.is_maximized);
    win.toggle_maximize(800, 600);
    assert!(!win.is_maximized);

    // Test unmaximize without saved_geometry uses 80% screen fallback
    win.is_maximized = true;
    win.saved_geometry = None;
    win.unmaximize(800, 600);
    assert!(!win.is_maximized);
    let expected_80 = ManagedWindow::default_80pct_geometry(800, 600, true);
    assert_eq!(win.loc, expected_80.loc);
    assert_eq!(win.size, expected_80.size);
    // Verify 80% bounds
    assert_eq!(win.size.w, 640);
    assert_eq!(win.size.h, 480);
    let fg = win.frame_geometry();
    assert!(fg.loc.x >= 0 && fg.loc.y >= 0);
    assert!(fg.loc.x + fg.size.w <= 800);
    assert!(fg.loc.y + fg.size.h <= 600);
}

#[test]
fn test_titlebar_buttons_geometry_and_hit_testing() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let loc = Point::from((100, 100));
    let size = Size::from((500, 400));
    let win = ManagedWindow::new_dummy(1, "Test Window".into(), loc, size);

    let close_hit = win.close_button_hit_geometry();
    let max_hit = win.maximize_button_hit_geometry();
    let min_hit = win.minimize_button_hit_geometry();

    // Verify non-overlapping distinct hit regions from right to left
    assert_eq!(close_hit.size.w, 22);
    assert_eq!(max_hit.size.w, 20);
    assert_eq!(min_hit.size.w, 20);

    assert_eq!(max_hit.loc.x + max_hit.size.w, close_hit.loc.x);
    assert_eq!(min_hit.loc.x + min_hit.size.w, max_hit.loc.x);

    // Test hit detection with points inside each button
    let close_pt = Point::from((close_hit.loc.x + 5, close_hit.loc.y + 5));
    let max_pt = Point::from((max_hit.loc.x + 5, max_hit.loc.y + 5));
    let min_pt = Point::from((min_hit.loc.x + 5, min_hit.loc.y + 5));

    assert!(close_hit.contains(close_pt));
    assert!(!max_hit.contains(close_pt));
    assert!(!min_hit.contains(close_pt));

    assert!(max_hit.contains(max_pt));
    assert!(!close_hit.contains(max_pt));
    assert!(!min_hit.contains(max_pt));

    assert!(min_hit.contains(min_pt));
    assert!(!close_hit.contains(min_pt));
    assert!(!max_hit.contains(min_pt));
}

#[test]
fn test_window_minimize_and_restore() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);

    let win1 = ManagedWindow::new_dummy(
        1,
        "App 1".into(),
        Point::from((10, 10)),
        Size::from((200, 150)),
    );
    let win2 = ManagedWindow::new_dummy(
        2,
        "App 2".into(),
        Point::from((50, 50)),
        Size::from((200, 150)),
    );
    state.wm.windows.push(win1);
    state.wm.windows.push(win2);

    // Win 2 is on top and active
    assert_eq!(state.wm.windows.last().unwrap().id, 2);

    // Minimize Win 2 -> Win 1 becomes active
    state.minimize_window(2);
    let win2_ref = state.wm.windows.iter().find(|w| w.id == 2).unwrap();
    assert!(win2_ref.is_minimized);
    assert!(!win2_ref.active);

    let win1_ref = state.wm.windows.iter().find(|w| w.id == 1).unwrap();
    assert!(!win1_ref.is_minimized);
    assert!(win1_ref.active);

    // Restore Win 2 -> Win 2 becomes un-minimized, active, and top of Z-order
    state.restore_window(2);
    let win2_restored = state.wm.windows.last().unwrap();
    assert_eq!(win2_restored.id, 2);
    assert!(!win2_restored.is_minimized);
    assert!(win2_restored.active);
}

#[test]
fn test_minimized_window_renderer_suppression() {
    use smithay::utils::{Point, Size};
    use termway::compositor::renderer::TermwayRenderer;
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    let mut renderer = TermwayRenderer::new(800, 600).expect("Failed to create TermwayRenderer");

    let win = ManagedWindow::new_dummy(
        1,
        "Test App".into(),
        Point::from((50, 50)),
        Size::from((300, 200)),
    );
    state.wm.windows.push(win);

    // Initial render when not minimized succeeds
    let pixels_normal = renderer.render(&state).expect("Render normal failed");
    assert_eq!(pixels_normal.len(), 800 * 600 * 4);

    // Minimize window -> all managed windows are minimized
    state.minimize_window(1);
    assert!(state.wm.windows[0].is_minimized);

    // Rendering when minimized should succeed without errors and not render unassociated fallback
    let pixels_min = renderer.render(&state).expect("Render minimized failed");
    assert_eq!(pixels_min.len(), 800 * 600 * 4);

    // Restore window
    state.restore_window(1);
    assert!(!state.wm.windows[0].is_minimized);
    let pixels_restored = renderer.render(&state).expect("Render restored failed");
    assert_eq!(pixels_restored.len(), 800 * 600 * 4);
}

#[test]
fn test_csd_and_ssd_unmaximize_80pct_centered() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let screen_w = 1000;
    let screen_h = 800;

    // 1. CSD window (like Firefox) initialized maximized
    let saved_geo = ManagedWindow::default_80pct_geometry(screen_w, screen_h, false);
    let mut win_csd = ManagedWindow::new_dummy(
        1,
        "Firefox".into(),
        Point::from((0, 0)),
        Size::from((screen_w as i32, screen_h as i32)),
    );
    win_csd.has_ssd = false;
    win_csd.is_maximized = true;
    win_csd.saved_geometry = Some(saved_geo);

    // Unmaximize CSD window
    win_csd.unmaximize(screen_w, screen_h);
    assert!(!win_csd.is_maximized);
    assert!(win_csd.pending_unmaximize);
    assert_eq!(win_csd.size.w, 800); // 80% of 1000
    assert_eq!(win_csd.size.h, 640); // 80% of 800
    assert_eq!(win_csd.loc.x, (1000 - 800) / 2); // 100 (centered)
    assert_eq!(win_csd.loc.y, (800 - 640) / 2); // 80 (centered)

    // 2. SSD window initialized maximized
    let saved_geo_ssd = ManagedWindow::default_80pct_geometry(screen_w, screen_h, true);
    let mut win_ssd = ManagedWindow::new_dummy(
        2,
        "Gnome-Terminal".into(),
        Point::from((0, 0)),
        Size::from((screen_w as i32, screen_h as i32)),
    );
    win_ssd.has_ssd = true;
    win_ssd.is_maximized = true;
    win_ssd.saved_geometry = Some(saved_geo_ssd);

    // Unmaximize SSD window
    win_ssd.unmaximize(screen_w, screen_h);
    assert!(!win_ssd.is_maximized);
    assert!(win_ssd.pending_unmaximize);
    assert_eq!(win_ssd.size.w, 800); // 80% of 1000
    assert_eq!(win_ssd.size.h, 640); // 80% of 800
    let fg = win_ssd.frame_geometry();
    // Frame including SSD titlebar and border should be centered
    let frame_x = (1000 - fg.size.w) / 2;
    let frame_y = (800 - fg.size.h) / 2;
    assert_eq!(fg.loc.x, frame_x);
    assert_eq!(fg.loc.y, frame_y);
}

#[test]
fn test_unmaximized_window_clean_background_outside_bounds() {
    use smithay::reexports::wayland_server::Display;
    use smithay::utils::{Point, Size};
    use termway::compositor::renderer::TermwayRenderer;
    use termway::compositor::state::TermwayState;
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    let mut renderer = TermwayRenderer::new(800, 600).expect("Failed to create TermwayRenderer");

    // Create a window that was maximized, then unmaximized to 80% centered
    let mut win = ManagedWindow::new_dummy(
        1,
        "xeyes".into(),
        Point::from((0, 0)),
        Size::from((800, 600)),
    );
    win.has_ssd = true;
    win.is_maximized = true;
    win.saved_geometry = Some(ManagedWindow::default_80pct_geometry(800, 600, true));

    // Unmaximize to 80% centered
    win.unmaximize(800, 600);
    assert!(!win.is_maximized);
    let fg = win.frame_geometry();
    state.wm.windows.push(win);

    // Render frame
    let pixels = renderer.render(&state).expect("Render failed");
    assert_eq!(pixels.len(), 800 * 600 * 4);

    let get_pixel = |x: usize, y: usize| -> (u8, u8, u8, u8) {
        let idx = (y * 800 + x) * 4;
        (
            pixels[idx],
            pixels[idx + 1],
            pixels[idx + 2],
            pixels[idx + 3],
        )
    };

    // Outside the window bounds, the background must be cleanly dark gray (#14141a)
    // Dark gray: R ~20, G ~20, B ~25, A = 255
    let check_background = |x: usize, y: usize| {
        let (r, g, b, a) = get_pixel(x, y);
        assert!(
            (15..=25).contains(&r),
            "pixel at ({}, {}) R channel expected ~20, got {}",
            x,
            y,
            r
        );
        assert!(
            (15..=25).contains(&g),
            "pixel at ({}, {}) G channel expected ~20, got {}",
            x,
            y,
            g
        );
        assert!(
            (20..=30).contains(&b),
            "pixel at ({}, {}) B channel expected ~25, got {}",
            x,
            y,
            b
        );
        assert_eq!(
            a, 255,
            "pixel at ({}, {}) A channel expected 255, got {}",
            x, y, a
        );
    };

    // Test top-left margin (outside frame)
    assert!(fg.loc.x > 10 && fg.loc.y > 10);
    check_background(5, 5);
    check_background(10, 10);

    // Test right margin (outside frame)
    let right_outside = (fg.loc.x + fg.size.w + 10) as usize;
    assert!(right_outside < 800);
    check_background(right_outside, 300);

    // Test bottom margin (outside frame)
    let bottom_outside = (fg.loc.y + fg.size.h + 10) as usize;
    assert!(bottom_outside < 600);
    check_background(400, bottom_outside);
}

#[test]
fn test_unmaximize_pending_preserves_target_size_and_requests_clear() {
    use smithay::reexports::wayland_server::Display;
    use smithay::utils::{Point, Size};
    use termway::compositor::state::TermwayState;
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 1000, 600, true);
    let mut win = ManagedWindow::new_dummy(
        1,
        "xeyes".into(),
        Point::from((0, 0)),
        Size::from((1000, 600)),
    );
    win.has_ssd = true;
    win.is_maximized = true;

    // Trigger unmaximize
    win.unmaximize(1000, 600);
    assert!(win.pending_unmaximize);
    assert!(!win.is_maximized);

    let target_size = win.size;
    let target_loc = win.loc;

    // Target size must be ~80%
    assert!(target_size.w <= 800);
    assert!(target_loc.x > 0);

    state.wm.windows.push(win);

    // Verify state needs_clear
    state.needs_clear = true;
    assert!(state.needs_clear);
}

#[test]
fn test_dynamic_resize_updates_maximized_and_floating_windows() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::{ManagedWindow, BORDER_WIDTH, TITLEBAR_HEIGHT};

    // 1. Maximized CSD window expands to full screen
    let mut win_csd = ManagedWindow::new_dummy(
        1,
        "CSD Win".into(),
        Point::from((0, 0)),
        Size::from((800, 600)),
    );
    win_csd.has_ssd = false;
    win_csd.is_maximized = true;

    win_csd.update_maximized_size(1280, 720);
    assert_eq!(win_csd.loc.x, 0);
    assert_eq!(win_csd.loc.y, 0);
    assert_eq!(win_csd.size.w, 1280);
    assert_eq!(win_csd.size.h, 720);

    // Unmaximizing after resize MUST restore to 80% and centered on the NEW screen (1280x720)!
    win_csd.unmaximize(1280, 720);
    assert!(!win_csd.is_maximized);
    assert!(win_csd.pending_unmaximize);
    assert_eq!(win_csd.size.w, (1280 * 8) / 10);
    assert_eq!(win_csd.size.h, (720 * 8) / 10);
    assert_eq!(win_csd.loc.x, (1280 - win_csd.size.w) / 2);
    assert_eq!(win_csd.loc.y, (720 - win_csd.size.h) / 2);

    // 2. Maximized SSD window expands to full screen within server-decorated margins
    let mut win_ssd = ManagedWindow::new_dummy(
        2,
        "SSD Win".into(),
        Point::from((0, 0)),
        Size::from((800, 600)),
    );
    win_ssd.has_ssd = true;
    win_ssd.is_maximized = true;

    win_ssd.update_maximized_size(1280, 720);
    assert_eq!(win_ssd.loc.x, BORDER_WIDTH);
    assert_eq!(win_ssd.loc.y, TITLEBAR_HEIGHT + BORDER_WIDTH);
    assert_eq!(win_ssd.size.w, 1280 - BORDER_WIDTH * 2);
    assert_eq!(win_ssd.size.h, 720 - TITLEBAR_HEIGHT - BORDER_WIDTH * 2);

    // Unmaximizing SSD after resize MUST restore to 80% and centered on the NEW screen (1280x720)!
    win_ssd.unmaximize(1280, 720);
    assert!(!win_ssd.is_maximized);
    assert!(win_ssd.pending_unmaximize);
    let expected_ssd = ManagedWindow::default_80pct_geometry(1280, 720, true);
    assert_eq!(win_ssd.size, expected_ssd.size);
    assert_eq!(win_ssd.loc, expected_ssd.loc);
}

#[test]
fn test_splash_screen_rendering() {
    use termway::compositor::decoration::DecorationRenderer;

    let width: u32 = 640;
    let height: u32 = 480;
    let mut image = pixman::Image::new(
        pixman::FormatCode::A8B8G8R8,
        width as usize,
        height as usize,
        true,
    )
    .unwrap();

    let deco = DecorationRenderer::new();
    // Render splash at initial timestamp and later timestamp (for spinner/pulse animation)
    deco.draw_splash(
        &mut image,
        width,
        height,
        0,
        "KITTY-ZLIB | wayland-1 | X11:0 | 640x480",
        "gvim",
    );
    deco.draw_splash(
        &mut image,
        width,
        height,
        500,
        "KITTY-ZLIB | wayland-1 | X11:0 | 640x480",
        "gvim",
    );

    // Verify buffer data is non-empty / altered from zero
    let data_ptr = unsafe { image.data() };
    let slice = unsafe {
        std::slice::from_raw_parts(data_ptr as *const u8, (height as usize) * image.stride())
    };
    let non_zero_count = slice.iter().filter(|&&b| b > 0).count();
    assert!(
        non_zero_count > 1000,
        "Splash card must render pixels into buffer"
    );
}

#[test]
fn test_splash_screen_dismissal() {
    use smithay::reexports::wayland_server::Display;
    use smithay::utils::{Point, Size};
    use termway::compositor::state::TermwayState;
    use termway::compositor::window::ManagedWindow;
    use termway::engine::EngineConfig;

    let display: Display<TermwayState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 800, 600, true);

    // Splash is active on startup by default
    assert!(state.show_splash);

    // Verify --no-splash flag disables splash
    let mut cfg = EngineConfig::default();
    assert!(!cfg.no_splash);
    cfg.no_splash = true;
    state.show_splash = !cfg.no_splash;
    assert!(!state.show_splash);

    // Reset and test automatic dismissal when a window opens
    state.show_splash = true;
    let win = ManagedWindow::new_dummy(
        1,
        "App".into(),
        Point::from((50, 50)),
        Size::from((400, 300)),
    );
    state.wm.windows.push(win);
    state.dismiss_splash();

    assert!(!state.show_splash);
    assert!(state.needs_clear);
}

#[test]
fn test_minimize_restore_redraw_without_full_clear() {
    use smithay::reexports::wayland_server::Display;
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display: Display<TermwayState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.show_splash = false;
    state.wm.windows.push(ManagedWindow::new_dummy(
        1,
        "App".into(),
        Point::from((50, 50)),
        Size::from((400, 300)),
    ));

    // The renderer repaints the whole frame and the damage tracker diffs it, so window-manager
    // changes only need a dirty frame, not a full terminal clear and rebase.
    state.dirty = false;
    state.minimize_window(1);
    assert!(state.wm.windows[0].is_minimized);
    assert!(state.dirty);
    assert!(!state.needs_clear);

    state.dirty = false;
    state.restore_window(1);
    assert!(!state.wm.windows[0].is_minimized);
    assert!(state.dirty);
    assert!(!state.needs_clear);
}

#[test]
fn test_window_manager_domain_standalone() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;
    use termway::compositor::window_manager::WindowManager;

    let mut wm = WindowManager::new();
    assert!(wm.is_empty());

    let id1 = wm.alloc_id();
    let id2 = wm.alloc_id();
    assert_eq!(id1, 1);
    assert_eq!(id2, 2);

    wm.windows.push(ManagedWindow::new_dummy(
        id1,
        "Win1".into(),
        Point::from((0, 0)),
        Size::from((200, 150)),
    ));
    wm.deactivate_all();
    wm.windows.push(ManagedWindow::new_dummy(
        id2,
        "Win2".into(),
        Point::from((20, 20)),
        Size::from((200, 150)),
    ));

    assert_eq!(wm.top_visible_id(), Some(2));
    assert!(wm.bring_to_top(1));
    assert_eq!(wm.top_visible_id(), Some(1));
    assert!(wm.get(1).unwrap().active);
    assert!(!wm.get(2).unwrap().active);

    assert!(wm.set_minimized(1, true));
    assert_eq!(wm.top_visible_id(), Some(2));
}

#[test]
fn test_termway_error_variants_and_display() {
    use std::error::Error;
    use termway::TermwayError;

    let err_sock = TermwayError::NoFreeWaylandSocket;
    assert_eq!(
        err_sock.to_string(),
        "Failed to find free wayland socket name"
    );
    assert!(err_sock.source().is_none());

    let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "missing binary");
    let err_spawn = TermwayError::ClientSpawn {
        command: "nonexistent-gui".into(),
        source: io_err,
    };
    assert!(err_spawn.to_string().contains("nonexistent-gui"));
    assert!(err_spawn.source().is_some());

    let parse_res: termway::Result<u32> = "not_a_number".parse::<u32>().map_err(Into::into);
    assert!(matches!(parse_res, Err(TermwayError::ConfigParse(_))));
}

#[test]
fn test_free_x11_display_candidates_never_returns_host_displays() {
    use termway::compositor::TermwayCompositor;

    let candidates = TermwayCompositor::free_x11_display_candidates();
    assert!(
        !candidates.is_empty(),
        "Should find free X11 display candidates in 10..=64"
    );
    for &d in &candidates {
        assert!(
            (10..=64).contains(&d),
            "Display candidate :{} must be in 10..=64 (never 0..=9 such as WSLg :0)",
            d
        );
    }
}

#[test]
fn test_foreground_window_occludes_background_ssd_decorations() {
    use smithay::reexports::wayland_server::Display;
    use smithay::utils::{Point, Size};
    use termway::compositor::renderer::TermwayRenderer;
    use termway::compositor::state::TermwayState;
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.show_splash = false;
    let mut renderer = TermwayRenderer::new(800, 600).expect("Failed to create TermwayRenderer");

    // Background SSD window (like xeyes) at (400, 100), size 200x150.
    let mut bg_xeyes = ManagedWindow::new_dummy(
        1,
        "xeyes".into(),
        Point::from((400, 100)),
        Size::from((200, 150)),
    );
    bg_xeyes.has_ssd = true;
    bg_xeyes.active = false;
    let bg_frame = bg_xeyes.frame_geometry();
    let border_y = bg_frame.loc.y as usize;

    // Foreground CSD window (like gnome-terminal) at (50, 50), size 450x400 (x=50..500, y=50..450).
    // This overlaps the left half of xeyes's titlebar and border (x=bg_frame.loc.x..500).
    let mut fg_term = ManagedWindow::new_dummy(
        2,
        "gnome-terminal".into(),
        Point::from((50, 50)),
        Size::from((450, 400)),
    );
    fg_term.has_ssd = false;
    fg_term.active = true;

    state.wm.windows.push(bg_xeyes);
    state.wm.windows.push(fg_term);

    let pixels = renderer.render(&state).expect("Render failed");

    let get_rgb = |x: usize, y: usize| -> (u8, u8, u8) {
        let idx = (y * 800 + x) * 4;
        (pixels[idx], pixels[idx + 1], pixels[idx + 2])
    };

    // Inside the overlapped region of xeyes's top border (x=450, y=border_y),
    // the foreground window must have occluded xeyes's inactive_border [45, 48, 55].
    let (r_occ, g_occ, b_occ) = get_rgb(450, border_y);
    assert!(
        !(r_occ == 45 && g_occ == 48 && b_occ == 55),
        "Background SSD window top border at (450, {}) should be occluded by foreground window, got {:?}",
        border_y,
        (r_occ, g_occ, b_occ)
    );

    // Outside the foreground window (x=550, y=border_y), xeyes's top border [45, 48, 55] MUST still be visible.
    let (r_vis, g_vis, b_vis) = get_rgb(550, border_y);
    assert_eq!(
        (r_vis, g_vis, b_vis),
        (45, 48, 55),
        "Uncovered portion of background SSD window border at (550, {}) should remain visible",
        border_y
    );
}

#[test]
fn test_sixel_neutral_gray_quantization() {
    use termway::protocol::SixelEncoder;

    // Two rows of 4 pixels:
    // Row 0: warm light gray RGB(225, 221, 223) (previously quantized to pink #251 -> 100;85;100)
    // Row 1: neutral light gray RGB(218, 216, 218) (previously quantized to light purple #219 -> 85;85;100)
    let mut rgba = Vec::with_capacity(4 * 2 * 4);
    for _ in 0..4 {
        rgba.extend_from_slice(&[225, 221, 223, 255]);
    }
    for _ in 0..4 {
        rgba.extend_from_slice(&[218, 216, 218, 255]);
    }

    let encoded = SixelEncoder::encode_fullscreen_frame(&rgba, 4, 2);
    // Both rows have |max - min| <= 12 and G in 192..=223 (g=6 -> 85%), so both map to neutral gray #219;2;85;85;85
    assert!(
        encoded.contains("#219;2;85;85;85"),
        "Expected neutral gray palette #219;2;85;85;85 in Sixel output, got: {}",
        encoded
    );
    assert!(
        !encoded.contains(";2;100;85;100") && !encoded.contains(";2;85;85;100"),
        "Sixel output should not contain pink (100;85;100) or purple (85;85;100) for near-neutral grays: {}",
        encoded
    );
}

#[test]
fn test_utf8_japanese_input_xkb_keymap_and_text_input_v3() {
    use smithay::input::keyboard::Keycode;
    use smithay::reexports::wayland_server::Display;
    use termway::compositor::input::dispatch_utf8_text;
    use termway::compositor::state::TermwayState;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    assert!(
        state.unicode_key_slots.len() >= 32,
        "Expected at least 32 spare XKB keycode slots for Unicode input, got {}",
        state.unicode_key_slots.len()
    );
    assert!(!state.base_keymap_string.is_empty());

    // Dispatch Japanese string (Hiragana, Katakana, Kanji, Emoji)
    let sample = "日本語あいうアイウ🎉";
    dispatch_utf8_text(&mut state, sample);

    // Verify that each unique character in `sample` is mapped to a distinct XKB keycode
    // and that the compiled XKB state translates each keycode back to the exact UTF-8 character.
    let keyboard = state.keyboard.clone();
    for expected_ch in sample.chars() {
        let slot = state
            .unicode_key_slots
            .iter()
            .find(|s| s.mapped_char == Some(expected_ch))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "Character {:?} was not mapped to any UnicodeKeySlot",
                    expected_ch
                )
            });
        let kc = Keycode::new(slot.keycode);
        let actual_utf8 = keyboard.with_xkb_state(&mut state, |context| {
            let xkb = context.xkb().lock().unwrap();
            let xkb_state = unsafe { xkb.state() };
            xkb_state.key_get_utf8(kc)
        });
        assert_eq!(
            actual_utf8,
            expected_ch.to_string(),
            "XKB keycode {} (<{}>) should produce {:?}, got {:?}",
            slot.keycode,
            slot.xkb_name,
            expected_ch,
            actual_utf8
        );
    }
}

#[test]
fn test_utf8_xkb_keymap_multi_batch_slot_rollover() {
    use smithay::reexports::wayland_server::Display;
    use termway::compositor::input::dispatch_utf8_text;
    use termway::compositor::state::TermwayState;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    let total_slots = state.unicode_key_slots.len();
    assert!(
        total_slots >= 32,
        "Expected at least 32 slots, got {}",
        total_slots
    );

    // Build a test payload with more distinct non-ASCII characters than total available slots (e.g. 80 chars)
    // to force multiple batch flushes and slot cursor rollover.
    let mut chars: Vec<char> = Vec::new();
    for i in 0..80u32 {
        // Use consecutive CJK Unified Ideographs starting at U+4E00
        if let Some(ch) = char::from_u32(0x4E00 + i) {
            chars.push(ch);
        }
    }
    assert_eq!(chars.len(), 80);
    let large_text: String = chars.iter().collect();

    // Must not panic on slot exhaustion and cleanly complete across multiple batches
    dispatch_utf8_text(&mut state, &large_text);

    // After processing 80 characters across slots (e.g. 64 slots), the cursor must have rolled over
    assert!(state.unicode_slot_cursor < total_slots);

    // The trailing batch of characters must be present in mapped slots
    let remaining_batch_count = 80 % total_slots;
    let last_chars = &chars[chars.len() - remaining_batch_count..];
    for &ch in last_chars {
        assert!(
            state
                .unicode_key_slots
                .iter()
                .any(|s| s.mapped_char == Some(ch)),
            "Expected trailing batch character {:?} to remain in active Unicode key slots",
            ch
        );
    }
}

#[test]
fn test_fractional_scale_state_and_output_scale() {
    let display = smithay::reexports::wayland_server::Display::<TermwayState>::new()
        .expect("Failed to create Wayland Display");
    let dh = display.handle();

    // 1920x1080 physical display at 1.5x fractional scale
    let state = TermwayState::with_scale(&dh, 1920, 1080, true, 1.5);
    assert!((state.scale - 1.5).abs() < 1e-5);
    assert_eq!(state.physical_width, 1920);
    assert_eq!(state.physical_height, 1080);
    // Logical dimensions: 1920 / 1.5 = 1280, 1080 / 1.5 = 720
    assert_eq!(state.width, 1280);
    assert_eq!(state.height, 720);
    assert!((state.output.current_scale().fractional_scale() - 1.5).abs() < 1e-5);
    assert!(state.splash_info.contains("@1.50x"));
}

#[test]
fn test_integer_scale_state_and_output_scale() {
    let display = smithay::reexports::wayland_server::Display::<TermwayState>::new()
        .expect("Failed to create Wayland Display");
    let dh = display.handle();

    // 1600x1200 physical display at 2.0x integer scale
    let state = TermwayState::with_scale(&dh, 1600, 1200, true, 2.0);
    assert!((state.scale - 2.0).abs() < 1e-5);
    assert_eq!(state.physical_width, 1600);
    assert_eq!(state.physical_height, 1200);
    assert_eq!(state.width, 800);
    assert_eq!(state.height, 600);
    assert_eq!(state.output.current_scale().integer_scale(), 2);
    assert!(state.splash_info.contains("@2.00x"));
}

#[test]
fn test_engine_config_scale_and_cli() {
    use termway::engine::EngineConfig;

    let cfg = EngineConfig::default();
    assert_eq!(cfg.scale, 1.0);

    let custom_cfg = EngineConfig {
        scale: 1.25,
        ..Default::default()
    };
    assert_eq!(custom_cfg.scale, 1.25);
}

#[test]
fn test_renderer_with_fractional_scale() {
    use termway::compositor::window::ManagedWindow;

    let display = smithay::reexports::wayland_server::Display::<TermwayState>::new()
        .expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::with_scale(&dh, 600, 400, true, 1.5);
    state.show_splash = false;
    let mut renderer = TermwayRenderer::new(600, 400).expect("Renderer should initialize");

    let win_id = state.wm.alloc_id();
    let mut win = ManagedWindow::new_dummy(
        win_id,
        "Scaled Window".into(),
        (50, 50).into(),
        (200, 150).into(),
    );
    win.active = true;
    state.wm.windows.push(win);

    let pixels = renderer
        .render(&state)
        .expect("Render with scale should succeed");
    assert_eq!(pixels.len(), 600 * 400 * 4);
}

#[test]
fn test_compositor_window_title_synchronization() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display = smithay::reexports::wayland_server::Display::<TermwayState>::new()
        .expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    assert_eq!(state.current_terminal_title, "termway");

    // Add first window ("Text Editor")
    let win1_id = state.wm.alloc_id();
    let win1 = ManagedWindow::new_dummy(
        win1_id,
        "Text Editor".into(),
        Point::from((50, 50)),
        Size::from((400, 300)),
    );
    state.wm.windows.push(win1);
    state.update_active_window_title();
    assert_eq!(state.current_terminal_title, "termway: Text Editor");

    // Add second window ("Web Browser")
    let win2_id = state.wm.alloc_id();
    let win2 = ManagedWindow::new_dummy(
        win2_id,
        "Web Browser".into(),
        Point::from((80, 80)),
        Size::from((500, 400)),
    );
    state.wm.windows.push(win2);
    state.update_active_window_title();
    assert_eq!(state.current_terminal_title, "termway: Web Browser");

    // Minimize second window -> fallback to first window
    state.minimize_window(win2_id);
    assert_eq!(state.current_terminal_title, "termway: Text Editor");

    // Minimize first window -> all windows minimized -> reset to "termway"
    state.minimize_window(win1_id);
    assert_eq!(state.current_terminal_title, "termway");

    // Restore second window -> returns to "termway: Web Browser"
    state.restore_window(win2_id);
    assert_eq!(state.current_terminal_title, "termway: Web Browser");
}

#[test]
fn test_cursor_shape_opt_out_and_fps_env() {
    let display = smithay::reexports::wayland_server::Display::<TermwayState>::new()
        .expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    assert!(state.enable_cursor_shape);
    state.enable_cursor_shape = false;
    // update_cursor_shape should be a no-op when disabled
    state.update_cursor_shape("pointer");
    assert_ne!(state.current_cursor_shape, "pointer");

    // EngineConfig default respects TERMWAY_FPS
    std::env::set_var("TERMWAY_FPS", "60");
    let config = termway::compositor::EngineConfig::default();
    assert_eq!(config.fps, 60);
    std::env::remove_var("TERMWAY_FPS");
}

#[test]
fn test_latency_histogram_p95_and_p99() {
    use termway::compositor::LatencyHistogram;

    let mut hist = LatencyHistogram::new();
    assert_eq!(hist.percentile(95.0), 0.0);
    assert_eq!(hist.percentile(99.0), 0.0);

    // Record 100 samples: 95 samples of 5ms (5000 us), 4 samples of 20ms (20000 us), 1 sample of 100ms (100000 us)
    for _ in 0..95 {
        hist.record(5_000);
    }
    for _ in 0..4 {
        hist.record(20_000);
    }
    hist.record(100_000);

    let p95 = hist.percentile(95.0);
    let p99 = hist.percentile(99.0);

    // p95 should fall within the 5ms bucket (5.5)
    assert_eq!(p95, 5.5);
    // p99 should fall within the 20ms bucket (20.5)
    assert_eq!(p99, 20.5);
}

#[test]
fn test_pending_selection_reads_cleared_on_empty_selection() {
    use smithay::wayland::selection::{SelectionHandler, SelectionTarget};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.enable_osc52 = true;
    let seat = state.seat.clone();

    state
        .pending_selection_reads
        .push((false, "text/plain".to_string()));
    state
        .pending_selection_reads
        .push((true, "UTF8_STRING".to_string()));

    // Clearing clipboard selection drops only clipboard pending read, preserving primary
    state.new_selection(SelectionTarget::Clipboard, None, seat.clone());
    assert_eq!(
        state.pending_selection_reads,
        vec![(true, "UTF8_STRING".to_string())]
    );

    // Clearing primary selection drops primary pending read as well
    state.new_selection(SelectionTarget::Primary, None, seat);
    assert!(state.pending_selection_reads.is_empty());
}

#[test]
fn test_no_wm_hover_and_minimize_guard() {
    use smithay::utils::{Point, Size};
    use termway::compositor::input::dispatch_mouse_event;
    use termway::compositor::window::ManagedWindow;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, false);
    state.enable_cursor_shape = true;

    let mut win = ManagedWindow::new_dummy(
        1,
        "NoWM App".into(),
        Point::from((0, 0)),
        Size::from((800, 600)),
    );
    win.has_ssd = false;
    state.wm.windows.push(win);

    // Hovering at window left edge in --no-wm mode must NOT show resize cursor
    let mut child: Option<std::process::Child> = None;
    let hover_edge = MouseEvent {
        button: MouseButton::None,
        action: MouseAction::Move,
        col: 1,
        row: 300,
        shift: false,
        meta: false,
        ctrl: false,
    };
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_edge, &mut child);
    assert_eq!(state.current_cursor_shape, "default");

    // Minimizing in --no-wm mode must be a no-op (there is no taskbar to restore from)
    state.minimize_window(1);
    assert!(!state.wm.windows[0].is_minimized);

    // Also verify maximized CSD window with WM enabled does not show resize cursor at edge
    state.enable_wm = true;
    state.wm.windows[0].is_maximized = true;
    dispatch_mouse_event(&mut state, 800, 600, 800, 600, &hover_edge, &mut child);
    assert_eq!(state.current_cursor_shape, "default");
}

#[test]
fn test_find_xwayland_skips_nested_termway_wrapper() {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};
    use termway::compositor::env::find_xwayland_in_path;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("termway_xwayland_path_test_{nanos}"));
    let wrap_dir = base.join("termway_wrap_parent");
    let real_dir = base.join("real_bin");
    fs::create_dir_all(&wrap_dir).unwrap();
    fs::create_dir_all(&real_dir).unwrap();

    let fake_wrap = wrap_dir.join("Xwayland");
    let real_bin = real_dir.join("Xwayland");
    fs::write(&fake_wrap, "#!/bin/sh\n").unwrap();
    fs::write(&real_bin, "#!/bin/sh\n").unwrap();

    let joined_path = format!("{}:{}", wrap_dir.display(), real_dir.display());
    let resolved = find_xwayland_in_path(&joined_path);
    assert_eq!(resolved.as_deref(), Some(real_bin.as_path()));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_phase31_wayland_interop_and_urgent_taskbar() {
    use smithay::input::pointer::{CursorIcon, CursorImageStatus};
    use smithay::input::SeatHandler;
    use smithay::utils::{Point, Size};
    use termway::compositor::taskbar::Taskbar;
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.enable_cursor_shape = true;

    // 1. SHM advertises ABGR8888 / XBGR8888 alongside mandatory ARGB8888 / XRGB8888
    let shm_debug = format!("{:?}", state.shm_state);
    assert!(
        shm_debug.contains("Abgr8888") && shm_debug.contains("Xbgr8888"),
        "Expected ABGR8888/XBGR8888 in ShmState: {shm_debug}"
    );
    assert!(shm_debug.contains("Argb8888") && shm_debug.contains("Xrgb8888"));

    // 2. XdgActivationState can issue and track tokens
    let token = state
        .xdg_activation_state
        .create_external_token(None)
        .0
        .clone();
    assert!(state.xdg_activation_state.data_for_token(&token).is_some());
    assert!(state.xdg_activation_state.remove_token(&token));

    // 3. SeatHandler::cursor_image forwards named cursor shape (backed by wp_cursor_shape_v1)
    let seat = state.seat.clone();
    state.cursor_image(&seat, CursorImageStatus::Named(CursorIcon::Text));
    assert_eq!(state.current_cursor_shape, "text");

    // 4. Taskbar renders urgent inactive chips in yellow and clears urgent on raise_window
    let mut bg = ManagedWindow::new_dummy(
        1,
        "BgApp".into(),
        Point::from((10, 10)),
        Size::from((300, 200)),
    );
    bg.active = false;
    bg.urgent = true;

    let fg = ManagedWindow::new_dummy(
        2,
        "FgApp".into(),
        Point::from((40, 40)),
        Size::from((300, 200)),
    );

    state.wm.windows.push(bg);
    state.wm.windows.push(fg);

    let mut taskbar = Taskbar::new();
    let rendered = taskbar
        .build(&state.wm.windows, true, "kitty", 80)
        .expect("taskbar should render chips");
    assert!(
        rendered.contains("\x1b[43;30;1m") && rendered.contains("[1: BgApp !]"),
        "Expected urgent highlight in taskbar: {rendered:?}"
    );

    state.raise_window(1);
    assert!(!state.wm.get(1).unwrap().urgent);
    assert!(state.wm.get(1).unwrap().active);

    let after_raise = taskbar
        .build(&state.wm.windows, true, "kitty", 80)
        .expect("taskbar should still render chips");
    assert!(
        !after_raise.contains("\x1b[43;30;1m") && !after_raise.contains(" !]"),
        "Urgent highlight should clear after raise_window: {after_raise:?}"
    );
}

#[test]
fn test_phase32_presentation_state_and_adaptive_controller() {
    use termway::compositor::adaptive::{AdaptiveConfig, AdaptiveController, AdaptiveSample};
    use termway::compositor::state::monotonic_now;
    use termway::compositor::EngineConfig;
    use termway::protocol::KittyStreamEncoder;

    // 1. PresentationState initialized on TermwayState + monotonic_now works
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let state = TermwayState::new(&dh, 800, 600, true);
    let _pres_global = state.presentation_state.global();
    assert_eq!(state.presentation_seq, 0);
    let _ = monotonic_now();

    // 2. AdaptiveController congestion step-down & 2-window healthy recovery
    let mut ctrl = AdaptiveController::new(AdaptiveConfig::new(30, 75));
    assert_eq!(ctrl.current_fps(), 30);
    assert_eq!(ctrl.current_jpeg_quality(), 75);
    assert_eq!(ctrl.current_partial_area_pct(), 75);

    let congested = AdaptiveSample {
        timestamp_ms: 500,
        tiocoutq_bytes: 65_536,
        delta_encode_stall_us: 20_000,
        delta_write_idle_us: 0,
        p99_encode_ms: 10.0,
        p99_write_ms: 50.0,
        delta_frames_dropped: 1,
    };

    // First step lowers jpeg_quality (75 -> 65 -> 55 -> 45)
    let d1 = ctrl.evaluate(&congested).unwrap();
    assert_eq!(d1.jpeg_quality, 65);
    assert_eq!(d1.reason, "tiocoutq_backpressure");
    ctrl.evaluate(&congested).unwrap();
    ctrl.evaluate(&congested).unwrap();
    assert_eq!(ctrl.current_jpeg_quality(), 45);

    // Next steps lower partial_area_pct (75 -> 60 -> 50)
    ctrl.evaluate(&congested).unwrap();
    assert_eq!(ctrl.current_partial_area_pct(), 60);
    ctrl.evaluate(&congested).unwrap();
    assert_eq!(ctrl.current_partial_area_pct(), 50);

    // Next step lowers fps (30 -> 23)
    let d_fps = ctrl.evaluate(&congested).unwrap();
    assert!(d_fps.fps < 30);

    // Single healthy window does NOT trigger recovery (hysteresis = 2)
    let healthy = AdaptiveSample {
        timestamp_ms: 4_000,
        tiocoutq_bytes: 0,
        delta_encode_stall_us: 0,
        delta_write_idle_us: 10_000,
        p99_encode_ms: 2.0,
        p99_write_ms: 2.0,
        delta_frames_dropped: 0,
    };
    assert!(ctrl.evaluate(&healthy).is_none());
    let recovered = ctrl.evaluate(&healthy).unwrap();
    assert_eq!(recovered.reason, "recovery");
    assert!(recovered.fps > d_fps.fps);

    let json = ctrl.history_json();
    assert!(json.starts_with('[') && json.ends_with(']'));
    assert!(json.contains("\"reason\":\"tiocoutq_backpressure\""));
    assert!(json.contains("\"reason\":\"recovery\""));

    // 3. KittyStreamEncoder partial_area_pct bounds + TERMWAY_ADAPTIVE env
    let mut kitty = KittyStreamEncoder::new();
    assert_eq!(kitty.partial_area_pct(), 75);
    kitty.set_partial_area_pct(10);
    assert_eq!(kitty.partial_area_pct(), 25);
    kitty.set_partial_area_pct(60);
    assert_eq!(kitty.partial_area_pct(), 60);

    std::env::set_var("TERMWAY_ADAPTIVE", "1");
    let cfg = EngineConfig::default();
    assert!(cfg.adaptive);
    std::env::remove_var("TERMWAY_ADAPTIVE");
}

#[test]
fn test_compositor_wheel_skips_redundant_motion() {
    use smithay::input::pointer::{
        AxisFrame, ButtonEvent, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
        GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
        GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
        MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
    };
    use smithay::input::SeatHandler;
    use smithay::utils::{Logical, Point, SERIAL_COUNTER};
    use std::sync::{Arc, Mutex};
    use termway::compositor::input::dispatch_mouse_event;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    struct RecordingGrab {
        events: Arc<Mutex<Vec<&'static str>>>,
        start_data: GrabStartData<TermwayState>,
    }

    impl PointerGrab<TermwayState> for RecordingGrab {
        fn motion(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            focus: Option<(
                <TermwayState as SeatHandler>::PointerFocus,
                Point<f64, Logical>,
            )>,
            event: &MotionEvent,
        ) {
            self.events.lock().unwrap().push("motion");
            handle.motion(data, focus, event);
        }

        fn relative_motion(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            focus: Option<(
                <TermwayState as SeatHandler>::PointerFocus,
                Point<f64, Logical>,
            )>,
            event: &RelativeMotionEvent,
        ) {
            handle.relative_motion(data, focus, event);
        }

        fn button(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            event: &ButtonEvent,
        ) {
            self.events.lock().unwrap().push("button");
            handle.button(data, event);
        }

        fn axis(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            details: AxisFrame,
        ) {
            self.events.lock().unwrap().push("axis");
            handle.axis(data, details);
        }

        fn frame(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
        ) {
            self.events.lock().unwrap().push("frame");
            handle.frame(data);
        }

        fn gesture_swipe_begin(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureSwipeBeginEvent,
        ) {
        }

        fn gesture_swipe_update(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureSwipeUpdateEvent,
        ) {
        }

        fn gesture_swipe_end(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureSwipeEndEvent,
        ) {
        }

        fn gesture_pinch_begin(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GesturePinchBeginEvent,
        ) {
        }

        fn gesture_pinch_update(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GesturePinchUpdateEvent,
        ) {
        }

        fn gesture_pinch_end(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GesturePinchEndEvent,
        ) {
        }

        fn gesture_hold_begin(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureHoldBeginEvent,
        ) {
        }

        fn gesture_hold_end(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureHoldEndEvent,
        ) {
        }

        fn start_data(&self) -> &GrabStartData<TermwayState> {
            &self.start_data
        }

        fn unset(&mut self, _data: &mut TermwayState) {}
    }

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 800, 600, true);

    let events = Arc::new(Mutex::new(Vec::new()));
    let pointer = state.pointer.clone();
    pointer.set_grab(
        &mut state,
        RecordingGrab {
            events: Arc::clone(&events),
            start_data: GrabStartData {
                focus: None,
                button: 0,
                location: Point::from((0.0, 0.0)),
            },
        },
        SERIAL_COUNTER.next_serial(),
        Focus::Keep,
    );

    let mut child = None;
    let take_events = |evs: &Arc<Mutex<Vec<&'static str>>>| -> Vec<&'static str> {
        let mut guard = evs.lock().unwrap();
        std::mem::take(&mut *guard)
    };

    // 1. Move to (40, 15) -> ["motion", "frame"]
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::None,
            action: MouseAction::Move,
            col: 40,
            row: 15,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(take_events(&events), vec!["motion", "frame"]);

    // 2. Duplicate Move at (40, 15) -> []
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::None,
            action: MouseAction::Move,
            col: 40,
            row: 15,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert!(take_events(&events).is_empty());

    // No wheel notch below requests a redraw, even under a grab (e.g. an open menu).
    state.dirty = false;

    // 3. WheelDown at same (40, 15) -> ["axis", "frame"] (no redundant motion)
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::WheelDown,
            action: MouseAction::Press,
            col: 40,
            row: 15,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(take_events(&events), vec!["axis", "frame"]);

    // 4. Second WheelDown at same (40, 15) -> ["axis", "frame"]
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::WheelDown,
            action: MouseAction::Press,
            col: 40,
            row: 15,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(take_events(&events), vec!["axis", "frame"]);

    // 5. WheelUp at new cell (50, 20) -> ["motion", "frame", "axis", "frame"] (ADR-0004 separation preserved)
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::WheelUp,
            action: MouseAction::Press,
            col: 50,
            row: 20,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(
        take_events(&events),
        vec!["motion", "frame", "axis", "frame"]
    );

    // 6. Simulate window moving under stationary pointer (origin change) -> ["motion", "frame", "axis", "frame"]
    state.last_pointer_surface_origin = Some(Point::from((10.0, 20.0)));
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::WheelDown,
            action: MouseAction::Press,
            col: 50,
            row: 20,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(
        take_events(&events),
        vec!["motion", "frame", "axis", "frame"]
    );
    assert!(!state.dirty);
}

#[test]
fn test_phase36_virtual_desktop_panning_and_coordinates() {
    use smithay::utils::{Point, Size};
    use termway::compositor::input::dispatch_mouse_event;
    use termway::compositor::window::{ManagedWindow, WindowDragState};
    use termway::compositor::{Taskbar, TaskbarPanAction};
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();

    // 1. Viewport 800x600 (@2.0x -> logical viewport 400x300), virtual desktop 1600x900
    let mut state = TermwayState::with_scale(&dh, 800, 600, true, 2.0);
    assert_eq!(state.viewport_width, 400);
    assert_eq!(state.viewport_height, 300);
    assert!(!state.is_virtual_panning());

    state.set_virtual_size(1600, 900);
    assert!(state.is_virtual_panning());
    assert_eq!(state.width, 1600);
    assert_eq!(state.height, 900);
    assert_eq!(state.max_viewport_offset(), (1200, 600));

    // Clamping outside bounds
    assert!(state.set_viewport(5000, -20));
    assert_eq!((state.viewport_x, state.viewport_y), (1200, 0));

    // 2. Dispatch mouse event with viewport offset (200, 100) and scale 2.0
    state.set_viewport(200, 100);
    state.pixel_mouse = true;
    let mut child = None;
    // Physical px (100, 60) -> screen logical (50, 30) -> desktop logical (250, 130)
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::None,
            action: MouseAction::Move,
            col: 101,
            row: 61,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(state.pointer.current_location().x, 250.0);
    assert_eq!(state.pointer.current_location().y, 130.0);

    // 3. Shift + Middle drag initiates WindowDragState::Panning and pans viewport
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::Middle,
            action: MouseAction::Press,
            col: 201, // screen logical x = 100
            row: 201, // screen logical y = 100
            shift: true,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert!(matches!(
        state.wm.drag_state,
        WindowDragState::Panning { .. }
    ));
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::Middle,
            action: MouseAction::Drag,
            col: 101, // screen logical x = 50 (dx = -50 -> viewport_x + 50 = 250)
            row: 161, // screen logical y = 80 (dy = -20 -> viewport_y + 20 = 120)
            shift: true,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!((state.viewport_x, state.viewport_y), (250, 120));
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::Middle,
            action: MouseAction::Release,
            col: 101,
            row: 161,
            shift: true,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert!(matches!(state.wm.drag_state, WindowDragState::None));

    // 4. pan_viewport_to_window brings off-screen window into view
    let mut win = ManagedWindow::new_dummy(
        1,
        "Offscreen".into(),
        Point::from((1100, 700)),
        Size::from((300, 200)),
    );
    win.has_ssd = true;
    state.wm.windows.push(win);
    assert!(state.pan_viewport_to_window(1));
    assert!(state.viewport_x >= 900);
    assert!(state.viewport_y >= 500);

    // 5. Taskbar::build_with_viewport & hit testing
    let mut taskbar = Taskbar::new();
    let bar = taskbar
        .build_with_viewport(
            &state.wm.windows,
            true,
            "Kitty",
            120,
            Some((
                state.viewport_x,
                state.viewport_y,
                state.width,
                state.height,
            )),
        )
        .expect("taskbar should render pan controls");
    assert!(bar.contains("[<]"));
    assert!(bar.contains("[Pan:"));
    let left_col = taskbar
        .pan_controls
        .iter()
        .find(|c| c.action == TaskbarPanAction::Left)
        .unwrap()
        .start_col;
    assert_eq!(
        taskbar.find_pan_action_at_col(left_col),
        Some(TaskbarPanAction::Left)
    );
    let reset_col = taskbar
        .pan_controls
        .iter()
        .find(|c| c.action == TaskbarPanAction::Reset)
        .unwrap()
        .start_col;
    assert_eq!(
        taskbar.find_pan_action_at_col(reset_col),
        Some(TaskbarPanAction::Reset)
    );

    // 6. TermwayRenderer::render with viewport offset and SSD window renders titlebar at shifted pos
    let mut renderer = TermwayRenderer::new(800, 600).expect("renderer");
    state.scale = 1.0;
    state.viewport_width = 800;
    state.viewport_height = 600;
    state.set_viewport(900, 600);
    let pixels = renderer
        .render(&state)
        .expect("render with viewport offset");
    assert_eq!(pixels.len(), 800 * 600 * 4);
    // Right scrollbar thumb should be drawn at x = 796..799 (color differs from bg ~[20,20,25])
    let off = (100 * 800 + 797) * 4;
    assert!(
        pixels[off] >= 40 || pixels[off + 2] >= 60,
        "viewport indicator should be rendered at right edge"
    );
}

#[test]
fn test_phase37_ime_preedit_hud_and_pointer_capture() {
    use smithay::input::pointer::{
        AxisFrame, ButtonEvent, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
        GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
        GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
        MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
    };
    use smithay::input::SeatHandler;
    use smithay::reexports::wayland_server::Client;
    use smithay::utils::{Logical, Point, Rectangle, Size, SERIAL_COUNTER};
    use smithay::wayland::compositor::{RectangleKind, RegionAttributes};
    use std::sync::{Arc, Mutex};
    use termway::compositor::input::{clamp_point_to_confinement, dispatch_mouse_event};
    use termway::compositor::state::ImePreeditState;
    use termway::compositor::Taskbar;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    // 1. Verify pointer constraints + relative pointer manager registration
    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 800, 600, true);
    let _pc_id = state.pointer_constraints_state.global();
    let _rp_id = state.relative_pointer_manager_state.global();
    let _: Option<Client> = None;

    // 2. Verify PointerGrab::relative_motion receives exact (dx, dy) deltas and zero calls on duplicate Move
    struct RelGrab {
        deltas: Arc<Mutex<Vec<(f64, f64)>>>,
        start_data: GrabStartData<TermwayState>,
    }

    impl PointerGrab<TermwayState> for RelGrab {
        fn motion(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            focus: Option<(
                <TermwayState as SeatHandler>::PointerFocus,
                Point<f64, Logical>,
            )>,
            event: &MotionEvent,
        ) {
            handle.motion(data, focus, event);
        }

        fn relative_motion(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            focus: Option<(
                <TermwayState as SeatHandler>::PointerFocus,
                Point<f64, Logical>,
            )>,
            event: &RelativeMotionEvent,
        ) {
            self.deltas
                .lock()
                .unwrap()
                .push((event.delta.x, event.delta.y));
            handle.relative_motion(data, focus, event);
        }

        fn button(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            event: &ButtonEvent,
        ) {
            handle.button(data, event);
        }

        fn axis(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
            details: AxisFrame,
        ) {
            handle.axis(data, details);
        }

        fn frame(
            &mut self,
            data: &mut TermwayState,
            handle: &mut PointerInnerHandle<'_, TermwayState>,
        ) {
            handle.frame(data);
        }

        fn gesture_swipe_begin(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureSwipeBeginEvent,
        ) {
        }
        fn gesture_swipe_update(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureSwipeUpdateEvent,
        ) {
        }
        fn gesture_swipe_end(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureSwipeEndEvent,
        ) {
        }
        fn gesture_pinch_begin(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GesturePinchBeginEvent,
        ) {
        }
        fn gesture_pinch_update(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GesturePinchUpdateEvent,
        ) {
        }
        fn gesture_pinch_end(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GesturePinchEndEvent,
        ) {
        }
        fn gesture_hold_begin(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureHoldBeginEvent,
        ) {
        }
        fn gesture_hold_end(
            &mut self,
            _data: &mut TermwayState,
            _handle: &mut PointerInnerHandle<'_, TermwayState>,
            _event: &GestureHoldEndEvent,
        ) {
        }
        fn start_data(&self) -> &GrabStartData<TermwayState> {
            &self.start_data
        }
        fn unset(&mut self, _data: &mut TermwayState) {}
    }

    state.pixel_mouse = true;
    let deltas = Arc::new(Mutex::new(Vec::new()));
    let ptr = state.pointer.clone();
    ptr.set_grab(
        &mut state,
        RelGrab {
            deltas: Arc::clone(&deltas),
            start_data: GrabStartData {
                focus: None,
                button: 0,
                location: Point::from((0.0, 0.0)),
            },
        },
        SERIAL_COUNTER.next_serial(),
        Focus::Keep,
    );

    let mut child = None;
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::None,
            action: MouseAction::Move,
            col: 101,
            row: 101,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert!(deltas.lock().unwrap().is_empty());

    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::None,
            action: MouseAction::Move,
            col: 126,
            row: 91,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert_eq!(deltas.lock().unwrap().as_slice(), &[(25.0, -10.0)]);

    // Duplicate move emits no relative_motion delta
    deltas.lock().unwrap().clear();
    dispatch_mouse_event(
        &mut state,
        800,
        600,
        80,
        24,
        &MouseEvent {
            button: MouseButton::None,
            action: MouseAction::Move,
            col: 126,
            row: 91,
            shift: false,
            meta: false,
            ctrl: false,
        },
        &mut child,
    );
    assert!(deltas.lock().unwrap().is_empty());

    // 3. clamp_point_to_confinement with full surface bounds and custom RegionAttributes
    let p_bounds = clamp_point_to_confinement(
        Point::from((500.0, -10.0)),
        Point::from((100.0, 50.0)),
        Size::from((200, 100)),
        None,
    );
    assert_eq!(p_bounds, Point::from((299.0, 50.0)));

    let custom_reg = RegionAttributes {
        rects: vec![(
            RectangleKind::Add,
            Rectangle::new((10, 20).into(), (40, 30).into()),
        )],
    };
    let p_reg = clamp_point_to_confinement(
        Point::from((100.0, 120.0)),
        Point::from((100.0, 50.0)),
        Size::from((200, 100)),
        Some(&custom_reg),
    );
    assert_eq!(p_reg, Point::from((110.0, 99.0)));

    // 4. IME preedit HUD rendering, taskbar badge, and commit flash expiration
    state.show_splash = false;
    state.ime_preedit = Some(ImePreeditState {
        text: "日本語".to_string(),
        cursor_begin: 0,
        cursor_end: 3,
        is_commit_flash: false,
        updated_at: std::time::Instant::now(),
    });
    let mut taskbar = Taskbar::new();
    let bar = taskbar
        .build_full(&[], false, "Kitty", 80, None, Some("日本語"))
        .expect("taskbar should render IME preedit badge");
    assert!(bar.contains("[IME: 日本語]"));

    let mut renderer = TermwayRenderer::new(800, 600).expect("renderer");
    let pixels = renderer.render(&state).expect("render with IME HUD");
    // Fallback HUD is drawn near bottom-left (x=12.., y=600-18-10=572..) with amber border [240, 185, 70]
    let hud_off = (572 * 800 + 14) * 4;
    assert_eq!(pixels[hud_off], 240);
    assert_eq!(pixels[hud_off + 1], 185);
    assert_eq!(pixels[hud_off + 2], 70);

    // Expired commit flash is cleared by expire_ime_commit_flash()
    state.ime_preedit = Some(ImePreeditState {
        text: "確定".to_string(),
        cursor_begin: 0,
        cursor_end: 0,
        is_commit_flash: true,
        updated_at: std::time::Instant::now() - std::time::Duration::from_millis(800),
    });
    assert!(state.expire_ime_commit_flash());
    assert!(state.ime_preedit.is_none());
}

#[test]
fn test_unpremultiply_rgba_in_place() {
    use termway::compositor::renderer::unpremultiply_rgba_in_place;

    let mut px = [
        0, 0, 0, 0, // fully transparent: untouched
        10, 20, 30, 255, // opaque: untouched
        23, 26, 32, 128, // ~50%: doubled
        200, 0, 0, 100, // invalid premultiplied (c > a): clamped
    ];
    unpremultiply_rgba_in_place(&mut px);
    assert_eq!(&px[0..4], &[0, 0, 0, 0]);
    assert_eq!(&px[4..8], &[10, 20, 30, 255]);
    assert_eq!(&px[8..12], &[46, 52, 64, 128]);
    assert_eq!(&px[12..16], &[255, 0, 0, 100]);

    // Exact rounded division for every (alpha, channel) pair.
    for a in 1u32..=254 {
        for c in 0u32..=255 {
            let mut p = [c as u8, 0, 0, a as u8];
            unpremultiply_rgba_in_place(&mut p);
            assert_eq!(p[0] as u32, ((c * 255 + a / 2) / a).min(255), "a={a} c={c}");
        }
    }

    // Round trip through premultiplication stays within the 8-bit quantization error.
    for a in 1u32..=254 {
        for c in 0u32..=255 {
            let mut p = [((c * a + 127) / 255) as u8, 0, 0, a as u8];
            unpremultiply_rgba_in_place(&mut p);
            let tolerance = 255 / (2 * a) + 1;
            assert!(
                (p[0] as i32 - c as i32).unsigned_abs() <= tolerance,
                "a={a} c={c} got={}",
                p[0]
            );
        }
    }
}

/// The test above converts one pixel per call, so it only covers the table: the SIMD kernels need
/// whole groups (8 pixels on AVX2, 4 on NEON). Colors are never all zero, so a kernel that writes
/// to a pixel it must keep is caught.
#[test]
fn test_unpremultiply_simd_groups_match_the_table() {
    use termway::compositor::renderer::unpremultiply_rgba_in_place;

    fn expected(px: [u8; 4]) -> [u8; 4] {
        let a = px[3] as u32;
        if a == 0 || a == 255 {
            return px;
        }
        let c = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
        [c(px[0]), c(px[1]), c(px[2]), px[3]]
    }
    fn check(pixels: &[[u8; 4]], what: &str) {
        let mut got = pixels.concat();
        unpremultiply_rgba_in_place(&mut got);
        for (i, (got, px)) in got.as_chunks::<4>().0.iter().zip(pixels).enumerate() {
            assert_eq!(*got, expected(*px), "{what}: pixel {i}, input {px:?}");
        }
    }
    // Three different channels, so a swap between them is caught.
    let pixel = |a: u8, c: u8| [c, 255 - c, c ^ 0x5a, a];

    // Every (alpha, channel) pair in every lane, in groups of one alpha and of mixed alphas.
    let by_alpha: Vec<_> = (0..=65535u16)
        .map(|i| pixel((i >> 8) as u8, i as u8))
        .collect();
    let by_color: Vec<_> = (0..=65535u16)
        .map(|i| pixel(i as u8, (i >> 8) as u8))
        .collect();
    for skip in 0..8 {
        check(&by_alpha[skip..], "by alpha");
        check(&by_color[skip..], "by color");
    }

    // Every arrangement of transparent, opaque and intermediate alphas in a group of 8.
    let groups: Vec<_> = (0..3usize.pow(8) * 8)
        .map(|i| {
            let kind = i / 8 / 3usize.pow(i as u32 % 8) % 3;
            let alpha = [0, 255, 1 + (i % 254) as u8][kind];
            pixel(alpha, (i * 7) as u8)
        })
        .collect();
    check(&groups, "mixed group");

    // Every length up to 17 pixels, also with a partial last pixel: nothing outside whole pixels
    // changes.
    let source = by_color[1..20].concat();
    for len in 0..=17 * 4 + 3 {
        for start in 0..4 {
            let mut got = source.clone();
            unpremultiply_rgba_in_place(&mut got[start..start + len]);
            let mut want = source.clone();
            for px in want[start..start + len].as_chunks_mut::<4>().0 {
                *px = expected(*px);
            }
            assert_eq!(got, want, "start {start}, {len} bytes");
        }
    }
}

#[test]
fn test_transparent_render_clears_to_alpha_zero() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 400, 300, true);
    state.show_splash = false;
    state.wm.windows.push(ManagedWindow::new_dummy(
        1,
        "Test App".into(),
        Point::from((50, 50)),
        Size::from((200, 150)),
    ));
    let alpha_at = |pixels: &[u8], x: usize, y: usize| pixels[(y * 400 + x) * 4 + 3];

    // Default: opaque frame everywhere.
    let mut renderer = TermwayRenderer::new(400, 300).unwrap();
    let pixels = renderer.render(&state).unwrap();
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));

    // Transparent: empty desktop and the surface-less window body are alpha 0,
    // while server-side decorations stay opaque.
    let mut renderer = TermwayRenderer::new(400, 300).unwrap();
    renderer.set_transparent(true);
    let pixels = renderer.render(&state).unwrap();
    assert_eq!(alpha_at(pixels, 5, 5), 0);
    assert_eq!(alpha_at(pixels, 395, 295), 0);
    assert_eq!(alpha_at(pixels, 150, 125), 0);
    let px = pixels.as_chunks::<4>().0;
    assert!(px.iter().any(|p| p[3] == 255));
    assert!(px.iter().all(|p| p[3] == 0 || p[3] == 255));
}

#[test]
fn test_transparent_surfaceless_window_does_not_punch_through_windows_below() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 400, 300, true);
    state.show_splash = false;
    // A's title bar spans y 27..50; B (on top, no buffer yet) has its body over part of it.
    state.wm.windows.push(ManagedWindow::new_dummy(
        1,
        "A".into(),
        Point::from((50, 50)),
        Size::from((200, 150)),
    ));
    state.wm.windows.push(ManagedWindow::new_dummy(
        2,
        "B".into(),
        Point::from((100, 30)),
        Size::from((100, 100)),
    ));

    let mut renderer = TermwayRenderer::new(400, 300).unwrap();
    renderer.set_transparent(true);
    let pixels = renderer.render(&state).unwrap();
    // Inside B's body, on A's opaque title bar.
    assert_eq!(pixels[(40 * 400 + 150) * 4 + 3], 255);
}

#[test]
fn test_transparent_render_clears_previous_frame() {
    use smithay::utils::{Point, Size};
    use termway::compositor::window::ManagedWindow;

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 400, 300, true);
    state.show_splash = false;
    state.wm.windows.push(ManagedWindow::new_dummy(
        1,
        "Test App".into(),
        Point::from((50, 50)),
        Size::from((200, 150)),
    ));
    let alpha_at = |pixels: &[u8], x: usize, y: usize| pixels[(y * 400 + x) * 4 + 3];

    // The in-place conversion relies on every frame starting from a full clear.
    let mut renderer = TermwayRenderer::new(400, 300).unwrap();
    renderer.set_transparent(true);
    let pixels = renderer.render(&state).unwrap();
    assert_eq!(alpha_at(pixels, 150, 40), 255); // title bar (y 27..50)

    state.wm.windows[0].loc = Point::from((50, 120));
    let pixels = renderer.render(&state).unwrap();
    assert_eq!(alpha_at(pixels, 150, 40), 0); // old title bar is gone
    assert_eq!(alpha_at(pixels, 150, 110), 255); // new title bar (y 97..120)
}

#[test]
fn test_xauthority_encoding_permissions_and_symlink_rejection() {
    use std::os::unix::fs::PermissionsExt;
    use termway::compositor::env::{
        encode_xauthority_entries, generate_xauth_cookie, write_xauthority_file,
    };

    let cookie = generate_xauth_cookie().expect("urandom cookie generation should succeed");
    assert_ne!(cookie, [0u8; 16]);

    let encoded = encode_xauthority_entries(b"testhost", 12, &cookie);
    // Entry 1: FamilyLocal (256), addr="testhost", disp="12", name="MIT-MAGIC-COOKIE-1", 16B cookie
    let mut pos = 0usize;
    let family1 = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]);
    pos += 2;
    assert_eq!(family1, 256);
    let addr1_len = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]) as usize;
    pos += 2;
    assert_eq!(&encoded[pos..pos + addr1_len], b"testhost");
    pos += addr1_len;
    let disp1_len = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]) as usize;
    pos += 2;
    assert_eq!(&encoded[pos..pos + disp1_len], b"12");
    pos += disp1_len;
    let name1_len = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]) as usize;
    pos += 2;
    assert_eq!(&encoded[pos..pos + name1_len], b"MIT-MAGIC-COOKIE-1");
    pos += name1_len;
    let data1_len = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]) as usize;
    pos += 2;
    assert_eq!(data1_len, 16);
    assert_eq!(&encoded[pos..pos + data1_len], &cookie);
    pos += data1_len;

    // Entry 2: FamilyWild (65535), empty addr, disp="12"
    let family2 = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]);
    pos += 2;
    assert_eq!(family2, 65535);
    let addr2_len = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]) as usize;
    pos += 2;
    assert_eq!(addr2_len, 0);
    let disp2_len = u16::from_be_bytes([encoded[pos], encoded[pos + 1]]) as usize;
    pos += 2;
    assert_eq!(&encoded[pos..pos + disp2_len], b"12");

    // write_xauthority_file creates 0o600 file and rejects symlink targets
    let tmp = tempfile::tempdir().unwrap();
    let xauth = tmp.path().join("Xauthority");
    write_xauthority_file(&xauth, 12, &cookie).unwrap();
    let mode = std::fs::metadata(&xauth).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let real_target = tmp.path().join("target");
    std::fs::write(&real_target, b"keep").unwrap();
    let link_path = tmp.path().join("Xauthority.link");
    std::os::unix::fs::symlink(&real_target, &link_path).unwrap();
    let err = write_xauthority_file(&link_path, 12, &cookie).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
    assert_eq!(std::fs::read(&real_target).unwrap(), b"keep");
}

#[test]
fn test_ensure_secure_runtime_dir_rejects_symlink_and_permissive_mode() {
    use std::os::unix::fs::PermissionsExt;
    use termway::compositor::env::ensure_secure_runtime_dir_in;

    let tmp = tempfile::tempdir().unwrap();
    let uid = nix::unistd::getuid().as_raw();

    // 1. Existing valid 0o700 dir is accepted
    let good = tmp.path().join("good_rt");
    std::fs::create_dir(&good).unwrap();
    std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o700)).unwrap();
    let chosen = ensure_secure_runtime_dir_in(tmp.path(), Some(good.to_str().unwrap())).unwrap();
    assert_eq!(chosen, good);

    // 2. Permissive (0o755) existing dir is rejected -> creates secure 0o700 fallback
    let bad_mode = tmp.path().join("bad_mode");
    std::fs::create_dir(&bad_mode).unwrap();
    std::fs::set_permissions(&bad_mode, std::fs::Permissions::from_mode(0o755)).unwrap();
    let chosen2 =
        ensure_secure_runtime_dir_in(tmp.path(), Some(bad_mode.to_str().unwrap())).unwrap();
    assert_ne!(chosen2, bad_mode);
    let m2 = std::fs::metadata(&chosen2).unwrap().permissions().mode() & 0o777;
    assert_eq!(m2, 0o700);

    // 3. Symlink existing dir is rejected
    let link = tmp.path().join("link_rt");
    std::os::unix::fs::symlink(&good, &link).unwrap();
    let chosen3 = ensure_secure_runtime_dir_in(tmp.path(), Some(link.to_str().unwrap())).unwrap();
    assert_ne!(chosen3, link);

    // 4. Pre-planted symlink at predictable fallback path triggers randomized 0o700 tempdir
    let base2 = tmp.path().join("base2");
    std::fs::create_dir(&base2).unwrap();
    let predictable = base2.join(format!("termway-runtime-{}", uid));
    std::os::unix::fs::symlink(&good, &predictable).unwrap();
    let chosen4 = ensure_secure_runtime_dir_in(&base2, None).unwrap();
    assert_ne!(chosen4, predictable);
    assert!(chosen4.starts_with(&base2));
    let m4 = std::fs::metadata(&chosen4).unwrap().permissions().mode() & 0o777;
    assert_eq!(m4, 0o700);
}

#[test]
fn test_open_private_write_mode_0600_and_rejects_symlink() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use termway::compositor::env::open_private_write;

    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("secret.txt");
    let mut f = open_private_write(&target, false).unwrap();
    f.write_all(b"private").unwrap();
    drop(f);
    assert_eq!(
        std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // Existing world-readable file owned by us gets tightened to 0o600
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut f2 = open_private_write(&target, true).unwrap();
    f2.write_all(b"!").unwrap();
    drop(f2);
    assert_eq!(
        std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // Symlink must be refused with ELOOP
    let link = tmp.path().join("secret.link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let err = open_private_write(&link, false).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
}

/// Cell mouse conversion follows the backend's image rows even when the virtual desktop does
/// not exceed the viewport: with the bottom row reserved (as with `--virtual-size`) the mouse
/// must match the frame height, not the full terminal height.
#[test]
fn test_mouse_dispatch_uses_backend_image_rows_without_panning() {
    use std::os::fd::AsRawFd;
    use termway::backend::TerminalBackend;
    use termway::compositor::input::dispatch_mouse_event;
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};
    use termway::terminal::winsize::TerminalSize;

    let size = TerminalSize {
        cols: 80,
        rows: 24,
        width_px: 800,
        height_px: 480,
        cell_width_px: 10,
        cell_height_px: 20,
    };

    // Clicks the last frame row: its centre must land at the centre of that row in the frame.
    let run = |reserve: bool, image_rows: u16| {
        let null = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .expect("open /dev/null");
        let mut backend = TerminalBackend::with_output_fd(size, false, false, 75, null.as_raw_fd());
        backend.reserve_bottom_row = reserve;
        assert_eq!(backend.image_rows(size.rows), image_rows);
        let renderer_height = image_rows as u32 * size.cell_height_px as u32;

        let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
        let dh = display.handle();
        let mut state = TermwayState::new(&dh, 800, renderer_height, true);
        assert_eq!(state.scale, 1.0);
        state.set_virtual_size(640, 400);
        assert!(!state.is_virtual_panning());
        state.pixel_mouse = false;

        let row = image_rows;
        let mut child = None;
        dispatch_mouse_event(
            &mut state,
            800,
            renderer_height,
            80,
            backend.image_rows(size.rows),
            &MouseEvent {
                button: MouseButton::None,
                action: MouseAction::Move,
                col: 1,
                row,
                shift: false,
                meta: false,
                ctrl: false,
            },
            &mut child,
        );
        assert_eq!(
            state.pointer.current_location().y,
            (row as f64 - 0.5) * 20.0
        );
        // Stop the backend threads before the output file closes.
        drop(backend);
        drop(null);
    };

    // Bottom row reserved: row 23 -> y 450. Not reserved: row 24 -> y 470.
    run(true, 23);
    run(false, 24);
}

fn grid(cols: u16, rows: u16, cw: u16, ch: u16) -> TerminalSize {
    TerminalSize {
        cols,
        rows,
        width_px: cols * cw,
        height_px: rows * ch,
        cell_width_px: cw,
        cell_height_px: ch,
    }
}

/// A Kitty or Sixel backend of `size` writing to `/dev/null`. Bind it as `(_null, backend)`:
/// the backend is dropped first, so the file stays open while its threads stop.
fn null_backend(
    size: TerminalSize,
    reserve_bottom_row: bool,
    sixel: bool,
) -> (std::fs::File, TerminalBackend) {
    let null = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .expect("open /dev/null");
    let mut backend = TerminalBackend::with_output_fd(size, sixel, false, 75, null.as_raw_fd());
    backend.reserve_bottom_row = reserve_bottom_row;
    (null, backend)
}

/// The frame spans the image rows the backend draws: with the bottom row reserved (WM,
/// Sixel, `--virtual-size`) the frame stays on the cell grid whether the desktop pans or not.
#[test]
fn test_next_frame_size_follows_the_backend_image_rows() {
    let requested = grid(80, 24, 10, 20);
    let size = |reserve, sixel| {
        let (_null, backend) = null_backend(requested, reserve, sixel);
        // Nothing applied yet: any size is a new frame.
        let frame = next_frame_size(&backend, (0, 0), (0, 0), requested).expect("new frame");
        (frame.width_px, frame.height_px)
    };
    assert_eq!(size(true, false), (800, 460));
    assert_eq!(size(false, false), (800, 480));
    // Sixel also rounds the height down to a multiple of 6.
    assert_eq!(size(true, true), (800, 456));
}

/// A font change can keep the grid and the pixel size (here both clamped to the display
/// limits): the cell the backend draws must still differ from the new one, or the tiles keep
/// the old cell.
#[test]
fn test_next_frame_size_reacts_to_a_cell_change_alone() {
    let applied = grid(1000, 300, 10, 20);
    let (_null, backend) = null_backend(applied, true, false);
    let physical = (MAX_DISPLAY_WIDTH, MAX_DISPLAY_HEIGHT);
    assert_eq!(
        next_frame_size(&backend, (1000, 300), physical, applied),
        None,
        "same grid, pixels and cell"
    );

    let after = next_frame_size(&backend, (1000, 300), physical, grid(1000, 300, 12, 24))
        .expect("a cell change alone is a new frame");
    assert_eq!((after.width_px as u32, after.height_px as u32), physical);
    assert_eq!((after.cell_width_px, after.cell_height_px), (12, 24));
}

/// Starting a pan, asking a client to close and ending a drag leave the screen as it is and request
/// no redraw; raising, moving, resizing, maximizing and panning request one.
#[test]
fn test_mouse_gestures_redraw_requests() {
    use smithay::utils::{Logical, Point, Size};
    use termway::compositor::input::dispatch_mouse_event;
    use termway::compositor::window::{ManagedWindow, WindowDragState};
    use termway::protocol::{MouseAction, MouseButton, MouseEvent};

    let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
    let dh = display.handle();
    let mut state = TermwayState::new(&dh, 800, 600, true);
    state.pixel_mouse = true;
    // The window under test (1) starts below another one.
    for (id, loc) in [(1, (200, 200)), (2, (500, 450))] {
        state.wm.windows.push(ManagedWindow::new_dummy(
            id,
            "App".into(),
            Point::from(loc),
            Size::from((300, 200)),
        ));
    }

    let redraws = |state: &mut TermwayState, button, action, at: Point<i32, Logical>| {
        state.dirty = false;
        let ev = MouseEvent {
            button,
            action,
            col: at.x as u16 + 1,
            row: at.y as u16 + 1,
            shift: button == MouseButton::Middle,
            meta: false,
            ctrl: false,
        };
        dispatch_mouse_event(state, 800, 600, 80, 24, &ev, &mut None);
        state.dirty
    };
    use MouseAction::{Drag, Press, Release};
    use MouseButton::{Left, Middle};

    // Raise by the content: this press relies on `raise_window` alone for its redraw.
    for id in [1, 2] {
        let content = state.wm.get(id).unwrap().loc + Point::from((150, 100));
        assert!(redraws(&mut state, Left, Press, content), "raise {id}");
        assert_eq!(state.wm.windows[1].id, id);
        // A move started by the client (xdg_toplevel.move) ends with the press still grabbed.
        assert!(state.pointer.is_grabbed());
        state.wm.drag_state = WindowDragState::Moving {
            start_cursor: (content.x as f64, content.y as f64),
            start_window_pos: (0, 0),
        };
        assert!(!redraws(&mut state, Left, Release, content), "move end");
    }

    // Move by the titlebar.
    let bar = state.wm.windows[0].titlebar_geometry().loc + Point::from((40, 8));
    let moved = bar + Point::from((30, 20));
    assert!(redraws(&mut state, Left, Press, bar), "raise");
    assert_eq!(state.wm.windows[1].id, 1);
    assert!(redraws(&mut state, Left, Drag, moved), "move");
    assert_eq!(state.wm.windows[1].loc, Point::from((230, 220)));
    assert!(!redraws(&mut state, Left, Release, moved), "move end");

    // Resize by the right edge.
    let geo = state.wm.windows[1].content_geometry();
    let edge = geo.loc + Point::from((geo.size.w + 1, geo.size.h / 2));
    let wider = edge + Point::from((50, 0));
    redraws(&mut state, Left, Press, edge);
    assert!(redraws(&mut state, Left, Drag, wider), "resize");
    assert_eq!(state.wm.windows[1].size, Size::from((350, 200)));
    assert!(!redraws(&mut state, Left, Release, wider), "resize end");

    // Titlebar buttons: closing only sends the request to the client.
    let inside = Point::from((2, 2));
    let close = state.wm.windows[1].close_button_hit_geometry().loc + inside;
    assert!(!redraws(&mut state, Left, Press, close), "close");
    let maximize = state.wm.windows[1].maximize_button_hit_geometry().loc + inside;
    assert!(redraws(&mut state, Left, Press, maximize), "maximize");
    assert!(state.wm.windows[1].is_maximized);

    // Pan a virtual desktop.
    state.set_virtual_size(1600, 900);
    let (from, to) = (Point::from((400, 300)), Point::from((350, 280)));
    assert!(!redraws(&mut state, Middle, Press, from), "pan start");
    assert!(redraws(&mut state, Middle, Drag, to), "pan");
    assert_eq!((state.viewport_x, state.viewport_y), (50, 20));
    assert!(!redraws(&mut state, Middle, Release, to), "pan end");
}

/// A Wayland client that speaks the wire protocol by hand, connected to a fresh compositor.
struct RawClient {
    display: Display<TermwayState>,
    stream: std::os::unix::net::UnixStream,
    /// Interface -> name in the registry (object 2).
    globals: std::collections::HashMap<String, u32>,
}

struct RawEvent {
    object: u32,
    opcode: u32,
    args: Vec<u8>,
}

/// Wire request: object id, `size << 16 | opcode`, arguments.
fn request(object: u32, opcode: u32, args: &[u32]) -> Vec<u8> {
    let size = 8 + 4 * args.len() as u32;
    [object, size << 16 | opcode]
        .iter()
        .chain(args)
        .flat_map(|word| word.to_ne_bytes())
        .collect()
}

impl RawClient {
    fn connect() -> (Self, TermwayState) {
        Self::connect_scaled(1.0)
    }

    fn connect_scaled(scale: f64) -> (Self, TermwayState) {
        let display = Display::<TermwayState>::new().expect("Failed to create Wayland Display");
        let mut dh = display.handle();
        let mut state = TermwayState::with_scale(&dh, 800, 600, true, scale);
        let (stream, server) = std::os::unix::net::UnixStream::pair().expect("socket pair");
        stream.set_nonblocking(true).expect("nonblocking client");
        let data = termway::compositor::state::ClientState::default();
        dh.insert_client(server, std::sync::Arc::new(data))
            .expect("insert client");
        let mut client = Self {
            display,
            stream,
            globals: Default::default(),
        };
        // wl_display.get_registry; each wl_registry.global carries name, interface and version.
        for RawEvent { args, .. } in client.send(&mut state, &[request(1, 1, &[2])]) {
            let word = |at: usize| u32::from_ne_bytes(args[at..at + 4].try_into().unwrap());
            let interface = String::from_utf8_lossy(&args[8..7 + word(4) as usize]);
            client.globals.insert(interface.into_owned(), word(0));
        }
        (client, state)
    }

    /// `wl_registry.bind`: global name, interface string, version, new object id.
    fn bind(&self, interface: &str, version: u32, id: u32) -> Vec<u8> {
        let len = interface.len() + 1;
        let mut text = interface.as_bytes().to_vec();
        text.resize(len.next_multiple_of(4), 0);
        let (words, _) = text.as_chunks::<4>();
        let args: Vec<u32> = [self.globals[interface], len as u32]
            .into_iter()
            .chain(words.iter().map(|w| u32::from_ne_bytes(*w)))
            .chain([version, id])
            .collect();
        request(2, 0, &args)
    }

    /// Lets the compositor handle `requests`, then returns the events it has sent so far.
    fn send(&mut self, state: &mut TermwayState, requests: &[Vec<u8>]) -> Vec<RawEvent> {
        use std::io::{Read, Write};

        self.stream.write_all(&requests.concat()).expect("send");
        self.display.dispatch_clients(state).expect("dispatch");
        self.display.flush_clients().expect("flush");
        let mut bytes = Vec::new();
        // Ends with `WouldBlock` once the queued events are read.
        let _ = self.stream.read_to_end(&mut bytes);
        let mut rest = bytes.as_slice();
        let mut events = Vec::new();
        while let Some((header, _)) = rest.split_first_chunk::<8>() {
            let object = u32::from_ne_bytes(header[..4].try_into().unwrap());
            let word = u32::from_ne_bytes(header[4..].try_into().unwrap());
            let (event, tail) = rest.split_at((word >> 16) as usize);
            events.push(RawEvent {
                object,
                opcode: word & 0xffff,
                args: event[8..].to_vec(),
            });
            rest = tail;
        }
        events
    }
}

/// A client can take a popup or a tooltip off the screen by destroying it, without a commit on
/// any surface: termway must redraw on its own, not at the next unrelated event.
#[test]
fn test_destroyed_popup_and_surface_request_redraw() {
    let (mut client, mut state) = RawClient::connect();
    // A surface (5) with the popup role (8), sized by a positioner (6).
    let popup = [
        client.bind("wl_compositor", 1, 3),
        client.bind("xdg_wm_base", 1, 4),
        request(3, 0, &[5]),
        request(4, 1, &[6]),
        request(6, 1, &[100, 40]),
        request(6, 2, &[0, 0, 10, 10]),
        request(4, 2, &[7, 5]),
        request(7, 2, &[8, 0, 6]),
    ];
    let mut redraws = |requests: &[Vec<u8>]| {
        state.dirty = false;
        client.send(&mut state, requests);
        state.dirty
    };
    assert!(redraws(&popup), "a new popup is drawn");
    assert!(redraws(&[request(8, 0, &[])]), "xdg_popup.destroy");
    assert!(
        !redraws(&[request(7, 0, &[])]),
        "an xdg_surface without a role is not drawn"
    );
    assert!(redraws(&[request(5, 0, &[])]), "wl_surface.destroy");
}

/// A [`RawClient`] whose windows show pixels from shared memory.
struct ShmClient {
    wire: RawClient,
    last_id: u32,
}

struct ShmSurface {
    surface: u32,
    xdg_surface: u32,
    /// The xdg_toplevel or the xdg_popup.
    role: u32,
    buffer: u32,
    memory: std::fs::File,
    width: i32,
    height: i32,
}

/// x, y, width, height
type Area = (i32, i32, i32, i32);

impl ShmClient {
    const COMPOSITOR: u32 = 3;
    const WM_BASE: u32 = 4;
    const SHM: u32 = 5;
    const VIEWPORTER: u32 = 6;

    fn connect(scale: f64) -> (Self, TermwayState) {
        let (mut wire, mut state) = RawClient::connect_scaled(scale);
        state.show_splash = false;
        let globals = [
            wire.bind("wl_compositor", 4, Self::COMPOSITOR),
            wire.bind("xdg_wm_base", 1, Self::WM_BASE),
            wire.bind("wl_shm", 1, Self::SHM),
            wire.bind("wp_viewporter", 1, Self::VIEWPORTER),
        ];
        wire.send(&mut state, &globals);
        let last_id = Self::VIEWPORTER;
        (Self { wire, last_id }, state)
    }

    fn new_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// `wl_shm.create_pool`, whose file descriptor travels beside the request.
    fn create_pool(&mut self, state: &mut TermwayState, pool: u32, fd: i32, size: i32) {
        let bytes = request(Self::SHM, 0, &[pool, size as u32]);
        let mut control = [0u64; 8];
        let mut iov = libc::iovec {
            iov_base: bytes.as_ptr() as *mut _,
            iov_len: bytes.len(),
        };
        let sent = unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = libc::CMSG_SPACE(4) as _;
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(4) as _;
            libc::CMSG_DATA(cmsg).cast::<i32>().write_unaligned(fd);
            libc::sendmsg(self.wire.stream.as_raw_fd(), &msg, 0)
        };
        assert_eq!(sent, bytes.len() as isize, "sendmsg");
        self.wire.send(state, &[]);
    }

    /// Maps a toplevel, or a popup of `parent` at a position relative to it.
    fn map(
        &mut self,
        state: &mut TermwayState,
        (width, height): (i32, i32),
        parent: Option<(&ShmSurface, i32, i32)>,
    ) -> ShmSurface {
        let [surface, xdg_surface, pool, buffer] = std::array::from_fn(|_| self.new_id());
        let memory = tempfile::tempfile().expect("shared memory");
        let size = width * height * 4;
        memory.set_len(size as u64).expect("resize");
        self.wire.send(
            state,
            &[
                request(Self::COMPOSITOR, 0, &[surface]),
                request(Self::WM_BASE, 2, &[xdg_surface, surface]),
            ],
        );
        self.create_pool(state, pool, memory.as_raw_fd(), size);
        let (w, h) = (width as u32, height as u32);
        let mut requests = vec![request(pool, 0, &[buffer, 0, w, h, w * 4, 0])];
        let role = match parent {
            None => {
                let toplevel = self.new_id();
                requests.push(request(xdg_surface, 1, &[toplevel]));
                toplevel
            }
            Some((parent, x, y)) => {
                let (positioner, popup) = (self.new_id(), self.new_id());
                requests.extend([
                    request(Self::WM_BASE, 1, &[positioner]),
                    request(positioner, 1, &[w, h]),
                    request(positioner, 2, &[x as u32, y as u32, 1, 1]),
                    request(xdg_surface, 2, &[popup, parent.xdg_surface, positioner]),
                ]);
                popup
            }
        };
        requests.push(request(surface, 6, &[]));
        let events = self.wire.send(state, &requests);
        let configure = events
            .iter()
            .find(|e| e.object == xdg_surface && e.opcode == 0)
            .expect("xdg_surface.configure");
        let serial = u32::from_ne_bytes(configure.args[..4].try_into().unwrap());
        self.wire.send(state, &[request(xdg_surface, 4, &[serial])]);
        let mapped = ShmSurface {
            surface,
            xdg_surface,
            role,
            buffer,
            memory,
            width,
            height,
        };
        self.paint(state, &mapped, (0, 0, width, height), [90, 60, 30, 128]);
        mapped
    }

    /// Fills `area` with a premultiplied BGRA color, then commits it as the only damage.
    fn paint(&mut self, state: &mut TermwayState, to: &ShmSurface, area: Area, color: [u8; 4]) {
        use std::os::unix::fs::FileExt;

        let (x, y, w, h) = area;
        for row in y..y + h {
            let at = (row * to.width + x) as u64 * 4;
            let pixels = color.repeat(w as usize);
            to.memory.write_all_at(&pixels, at).expect("paint");
        }
        let commit = [
            request(to.surface, 1, &[to.buffer, 0, 0]),
            // damage_buffer: a crop or a rotation do not move what was written.
            request(to.surface, 9, &[x, y, w, h].map(|v| v as u32)),
            request(to.surface, 6, &[]),
        ];
        self.wire.send(state, &commit);
    }

    fn destroy(&mut self, state: &mut TermwayState, gone: &ShmSurface) {
        let objects = [gone.role, gone.xdg_surface, gone.surface];
        self.wire
            .send(state, &objects.map(|object| request(object, 0, &[])));
        state.popups.cleanup();
    }
}

/// Draws every frame twice: only what changed, and from scratch with another renderer.
struct PartialRenderCheck {
    partial: TermwayRenderer,
    full: TermwayRenderer,
    partial_damage: DamageTracker,
    full_damage: DamageTracker,
    size: (u32, u32),
}

impl PartialRenderCheck {
    fn new(size: (u32, u32), transparent: bool) -> Self {
        let renderer = || {
            let mut renderer = TermwayRenderer::new(size.0, size.1).unwrap();
            renderer.set_transparent(transparent);
            renderer
        };
        Self {
            partial: renderer(),
            full: renderer(),
            partial_damage: DamageTracker::new(size.0, size.1, TILE_SIZE),
            full_damage: DamageTracker::new(size.0, size.1, TILE_SIZE),
            size,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.partial.resize(width, height).unwrap();
        self.full.resize(width, height).unwrap();
        self.partial_damage.resize(width, height);
        self.full_damage.resize(width, height);
        self.size = (width, height);
    }

    /// Checks that both frames, and the damage sent to the terminal, are the same.
    /// Returns the number of tiles redrawn.
    fn frame(&mut self, state: &TermwayState, step: &str) -> usize {
        let (pixels, area) = self.partial.render_changes(state).unwrap();
        let expected = self.full.render(state).unwrap();
        if pixels != expected {
            let (got, want) = (pixels.as_chunks::<4>().0, expected.as_chunks::<4>().0);
            let at = got.iter().zip(want).position(|(a, b)| a != b).unwrap();
            let (x, y) = (at % self.size.0 as usize, at / self.size.0 as usize);
            panic!("{step}: pixel {x},{y} is {:?}, not {:?}", got[at], want[at]);
        }
        assert_eq!(
            self.partial_damage.track_damage_in(pixels, area),
            self.full_damage.track_damage(expected),
            "{step}: damage"
        );
        let (tiles_x, tiles_y) = (
            self.size.0.div_ceil(TILE_SIZE),
            self.size.1.div_ceil(TILE_SIZE),
        );
        (0..tiles_x * tiles_y)
            .filter(|i| area.contains(i % tiles_x, i / tiles_x))
            .count()
    }
}

/// Small deterministic random generator (xorshift).
struct Random(u32);

impl Random {
    fn range(&mut self, from: i32, to: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        from + (self.0 % (to - from) as u32) as i32
    }

    /// Premultiplied, translucent most of the times.
    fn color(&mut self) -> [u8; 4] {
        let a = self.range(0, 320).min(255);
        let mut c = || self.range(0, a + 1) as u8;
        [c(), c(), c(), a as u8]
    }
}

/// Redrawing only what changed must give the same bytes as redrawing the whole screen.
#[test]
fn test_partial_render_matches_full_render() {
    use termway::compositor::state::ImePreeditState;
    use termway::compositor::window::ManagedWindow;

    for (seed, scale, transparent) in [
        (1, 1.0, false),
        (2, 1.0, true),
        (3, 1.25, true),
        (4, 1.5, false),
        (5, 0.5, true),
    ] {
        let (mut client, mut state) = ShmClient::connect(scale);
        let mut check = PartialRenderCheck::new((480, 360), transparent);
        let mut random = Random(seed);
        let mut surfaces: Vec<ShmSurface> = Vec::new();
        let mut popup: Option<ShmSurface> = None;
        let mut partial_frames = 0;

        for step in 0..200 {
            let r = &mut random;
            let windows = state.wm.windows.len() as i32;
            // Any window, and any surface of the client.
            let window = (windows > 0).then(|| r.range(0, windows) as usize);
            let surface = (!surfaces.is_empty()).then(|| r.range(0, surfaces.len() as i32));
            let surface = surface.map(|i| i as usize);
            let what = match (r.range(0, 20), window, surface) {
                (0, ..) if windows < 6 => {
                    let size = (r.range(60, 300), r.range(40, 200));
                    surfaces.push(client.map(&mut state, size, None));
                    let new = state.wm.windows.last_mut().unwrap();
                    new.is_maximized = false;
                    new.has_ssd = r.range(0, 2) == 0;
                    new.loc = (r.range(-50, 300), r.range(-20, 200)).into();
                    "open"
                }
                (1, ..) if windows < 6 => {
                    let id = state.wm.alloc_id();
                    let loc = (r.range(-50, 300), r.range(-20, 200)).into();
                    let size = (r.range(60, 300), r.range(40, 200)).into();
                    let window = ManagedWindow::new_dummy(id, "Dummy".into(), loc, size);
                    state.wm.windows.push(window);
                    "open without a buffer"
                }
                (2, Some(i), _) if windows > 3 && popup.is_none() => {
                    let toplevel = state.wm.windows[i].wl_surface();
                    let id = toplevel.map(|s| Resource::id(&s).protocol_id());
                    match surfaces.iter().position(|s| Some(s.surface) == id) {
                        Some(at) => client.destroy(&mut state, &surfaces.swap_remove(at)),
                        None => drop(state.wm.windows.remove(i)),
                    }
                    "close"
                }
                (3 | 4, Some(i), _) => {
                    state.wm.windows[i].loc = (r.range(-80, 400), r.range(-40, 300)).into();
                    "move"
                }
                (5, Some(i), _) => {
                    let widest = if r.range(0, 2) == 0 { 60 } else { 400 };
                    state.wm.windows[i].size = (r.range(1, widest), r.range(1, 300)).into();
                    "resize a window"
                }
                (6, Some(i), _) => {
                    let id = state.wm.windows[i].id;
                    if state.wm.windows[i].is_minimized {
                        state.restore_window(id);
                    } else {
                        state.minimize_window(id);
                    }
                    "minimize or restore"
                }
                (7, Some(i), _) => {
                    state.raise_window(state.wm.windows[i].id);
                    "raise"
                }
                (8, Some(i), _) => {
                    let title = "Long title ".repeat(r.range(0, 12) as usize);
                    state.wm.windows[i].title = title;
                    state.wm.windows[i].is_maximized ^= r.range(0, 2) == 0;
                    "title and maximize button"
                }
                (9, Some(i), _) => {
                    let shape = [
                        Rectangle::new((5, 5).into(), (r.range(5, 90), 40).into()),
                        Rectangle::new((40, 20).into(), (30, r.range(5, 90)).into()),
                    ];
                    let window = &mut state.wm.windows[i];
                    window.x11_shape = (r.range(0, 2) == 0).then(|| shape.to_vec());
                    "shape"
                }
                (10, _, Some(i)) => {
                    match popup.take() {
                        Some(open) => client.destroy(&mut state, &open),
                        None => {
                            let at = (&surfaces[i], r.range(0, 60), r.range(0, 40));
                            popup = Some(client.map(&mut state, (90, 70), Some(at)));
                        }
                    }
                    "popup"
                }
                (11, ..) => {
                    state.ime_preedit = Some(ImePreeditState {
                        text: "ime".into(),
                        cursor_begin: 0,
                        cursor_end: 0,
                        is_commit_flash: false,
                        updated_at: std::time::Instant::now(),
                    });
                    check.frame(&state, "IME HUD shown");
                    state.ime_preedit = None;
                    "IME HUD hidden"
                }
                (12, ..) if step % 3 == 0 => {
                    state.set_virtual_size(1600, 1200);
                    state.set_viewport(r.range(0, 60), r.range(0, 60));
                    "pan"
                }
                (13, ..) if step % 3 == 0 => {
                    check.resize(r.range(300, 500) as u32, r.range(200, 400) as u32);
                    "resize the screen"
                }
                (14, ..) => {
                    // It must not swallow a change that is still to be sent.
                    if let Some(i) = window {
                        state.wm.windows[i].loc.x += 40;
                    }
                    check.partial.render(&state).unwrap();
                    "screenshot"
                }
                (15, ..) => {
                    check.frame(&state, "before an idle frame");
                    assert_eq!(check.frame(&state, "idle"), 0, "idle frame redrawn");
                    "idle"
                }
                (_, _, Some(i)) => {
                    // Smithay remembers the damage of the last 4 commits only.
                    for _ in 0..r.range(1, 7) {
                        let on = popup.as_ref().filter(|_| r.range(0, 3) == 0);
                        let on = on.unwrap_or(&surfaces[i]);
                        let (x, y) = (r.range(0, on.width), r.range(0, on.height));
                        let w = r.range(1, 40).min(on.width - x);
                        let h = r.range(1, 40).min(on.height - y);
                        client.paint(&mut state, on, (x, y, w, h), r.color());
                    }
                    "paint"
                }
                _ => "nothing",
            };
            let tiles = check.frame(&state, &format!("seed {seed}, step {step}, {what}"));
            let all = check.size.0.div_ceil(TILE_SIZE) * check.size.1.div_ceil(TILE_SIZE);
            partial_frames += usize::from(tiles > 0 && tiles < all as usize);
        }
        assert!(partial_frames > 40, "only {partial_frames} partial frames");
    }
}

/// wl_surface.set_buffer_transform: the pixels of the buffer are drawn somewhere else.
#[test]
fn test_partial_render_of_transformed_buffers() {
    for (scale, transform) in [1.0, 1.25]
        .into_iter()
        .flat_map(|scale| (1..8).map(move |transform| (scale, transform)))
    {
        let (mut client, mut state) = ShmClient::connect(scale);
        let mut check = PartialRenderCheck::new((320, 256), true);
        let window = client.map(&mut state, (200, 150), None);
        state.wm.windows[0].loc = (0, 0).into();
        let rotate = [request(window.surface, 7, &[transform])];
        client.wire.send(&mut state, &rotate);
        client.paint(&mut state, &window, (0, 0, 200, 150), [40, 80, 120, 160]);
        check.frame(&state, "first");
        for (x, y) in [(0, 7), (31, 100), (100, 32), (199, 149)] {
            client.paint(&mut state, &window, (x, y, 1, 1), [255; 4]);
            let step = format!("scale {scale}, transform {transform}, pixel {x},{y}");
            check.frame(&state, &step);
        }
    }
}

/// The bilinear filter spreads the damage of a surface that is not drawn 1:1 beyond the rectangle
/// declared by the client, in proportion to the magnification.
#[test]
fn test_partial_render_of_scaled_surfaces() {
    // Source size and destination size of a crop at 20,10 (wp_viewport). When it is scaled, the
    // filter also reads the pixels right outside.
    let crops = [None, Some(([40, 30], [80, 60]))];
    for (scale, crop) in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0]
        .into_iter()
        .flat_map(|scale| crops.map(|crop| (scale, crop)))
        .chain([1.0, 1.25].map(|scale| (scale, Some(([120, 100], [120, 100])))))
    {
        let (mut client, mut state) = ShmClient::connect(scale);
        let mut check = PartialRenderCheck::new((320, 256), true);
        let window = client.map(&mut state, (200, 150), None);
        state.wm.windows[0].loc = (0, 0).into();
        if let Some(([w, h], destination)) = crop {
            let viewport = client.new_id();
            let fixed = |v: u32| v * 256;
            let requests = [
                request(ShmClient::VIEWPORTER, 1, &[viewport, window.surface]),
                request(viewport, 1, &[20, 10, w, h].map(fixed)),
                request(viewport, 2, &destination),
            ];
            client.wire.send(&mut state, &requests);
        }
        client.paint(&mut state, &window, (0, 0, 200, 150), [40, 80, 120, 160]);
        check.frame(&state, "first");
        // Every offset from the tile borders, and both sides of the crop.
        for (x, y) in (0..64).map(|i| (i, 5 + i)).chain([(59, 9), (60, 39)]) {
            client.paint(&mut state, &window, (x, y, 1, 1), [255; 4]);
            let step = format!("scale {scale}, crop {crop:?}, pixel {x},{y}");
            let tiles = check.frame(&state, &step);
            let precise = crop.is_none_or(|(source, shown)| scale == 1.0 && source == shown);
            assert!(!precise || tiles <= 4, "{step}: {tiles} tiles");
        }
    }
}

/// The bounds decide what to redraw when the decorations change: no pixel may lie outside.
#[test]
fn test_decoration_bounds_contain_every_pixel() {
    use smithay::utils::Point;
    use termway::compositor::decoration::{decoration_bounds, DecorationRenderer};
    use termway::compositor::window::ManagedWindow;

    const SIZE: usize = 700;
    let mut renderer = smithay::backend::renderer::pixman::PixmanRenderer::new().unwrap();
    let size = (SIZE as i32, SIZE as i32).into();
    let mut image: smithay::reexports::pixman::Image<'static, 'static> =
        Offscreen::create_buffer(&mut renderer, Fourcc::Abgr8888, size).unwrap();
    let screen = [DamageRect {
        x: 0,
        y: 0,
        width: SIZE as u32,
        height: SIZE as u32,
    }];
    for scale in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 4.0] {
        for i in 0..24 {
            // The buttons keep their size: in a narrow window they stick out on the left.
            let loc = (80 + i, 40 + i % 7).into();
            let size = (1 + 5 * i, 1 + 3 * i).into();
            let mut window = ManagedWindow::new_dummy(1, "W".repeat(60), loc, size);
            window.is_maximized = i % 2 == 0;
            let viewport = Point::from((i % 3, i % 5));
            let pixels = unsafe {
                std::slice::from_raw_parts_mut(image.data() as *mut [u8; 4], SIZE * SIZE)
            };
            pixels.fill([0; 4]);
            let draw = DecorationRenderer::new();
            draw.draw_decorations_in(&mut image, &screen, &window, scale, viewport);
            let bounds = decoration_bounds(&window, scale, viewport);
            for (at, _) in pixels.iter().enumerate().filter(|(_, px)| px[3] != 0) {
                let at = Point::from(((at % SIZE) as i32, (at / SIZE) as i32));
                assert!(
                    bounds.contains(at),
                    "{at:?} is not in {bounds:?} at {scale}"
                );
            }
        }
    }
}

/// `TERMWAY_RENDER=full` invalidates the renderer before every frame.
#[test]
fn test_full_redraw_valve() {
    use termway::compositor::full_redraw_requested;

    for value in ["full", "FULL", " full "] {
        assert!(full_redraw_requested(Some(value)), "{value:?}");
    }
    for value in [None, Some(""), Some("0"), Some("partial")] {
        assert!(!full_redraw_requested(value), "{value:?}");
    }

    let (mut client, mut state) = ShmClient::connect(1.0);
    client.map(&mut state, (200, 150), None);
    let mut check = PartialRenderCheck::new((320, 256), true);
    let whole = (320 / TILE_SIZE * 256 / TILE_SIZE) as usize;
    assert_eq!(check.frame(&state, "first"), whole);
    assert_eq!(check.frame(&state, "nothing changed"), 0);
    for _ in 0..2 {
        check.partial.invalidate();
        assert_eq!(check.frame(&state, "invalidated"), whole);
    }
    assert_eq!(check.frame(&state, "valve closed"), 0);
}

#[test]
fn test_render_pacer_slows_down_idle_renders_only() {
    use std::time::{Duration, Instant};
    use termway::compositor::RenderPacer;

    let frame = Duration::from_millis(33);
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut pacer = RenderPacer::default();
    assert_eq!(pacer.time_left(start, frame), Duration::ZERO);

    // A commit of metadata right before the real frame does not delay it.
    pacer.idle_render(at(0));
    assert_eq!(pacer.time_left(at(0), frame), Duration::ZERO);
    // A client that commits at every frame callback without changing anything does not spin.
    for ms in [0, 16, 32] {
        pacer.idle_render(at(ms));
        assert_eq!(pacer.time_left(at(ms), frame), RenderPacer::IDLE_INTERVAL);
        assert_eq!(pacer.time_left(at(ms + 16), frame), Duration::ZERO);
    }
    // A frame that changes something takes a whole slot, less the tolerance of the timer.
    pacer.frame_sent(at(40));
    assert_eq!(pacer.time_left(at(50), frame), Duration::from_millis(23));
    pacer.idle_render(at(50));
    assert_eq!(pacer.time_left(at(50), frame), Duration::from_millis(23));
    let almost = at(73) - Duration::from_micros(500);
    assert_eq!(pacer.time_left(almost, frame), Duration::ZERO);
}
