use smithay::{
    backend::input::{Axis, AxisSource, ButtonState, KeyState, Keycode},
    input::{
        keyboard::FilterResult,
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, Size, SERIAL_COUNTER},
    wayland::{
        compositor::{RectangleKind, RegionAttributes},
        pointer_constraints::{with_pointer_constraint, PointerConstraint},
    },
};
use std::process::Child;

use super::state::{ImePreeditState, TermwayState};
use super::window::{ManagedWindow, WindowDragState, WindowSurface};
use crate::protocol::{KeyCode, MouseAction, MouseButton, MouseEvent};

/// Map KeyCode / Char to Linux evdev scancode and modifier requirements (need_shift, need_ctrl).
pub fn map_keycode_to_evdev(code: KeyCode) -> Option<(u32, bool, bool)> {
    let result = match code {
        KeyCode::Char(c) => match c {
            'a'..='z' => {
                let ev = match c {
                    'a' => 30,
                    'b' => 48,
                    'c' => 46,
                    'd' => 32,
                    'e' => 18,
                    'f' => 33,
                    'g' => 34,
                    'h' => 35,
                    'i' => 23,
                    'j' => 36,
                    'k' => 37,
                    'l' => 38,
                    'm' => 50,
                    'n' => 49,
                    'o' => 24,
                    'p' => 25,
                    'q' => 16,
                    'r' => 19,
                    's' => 31,
                    't' => 20,
                    'u' => 22,
                    'v' => 47,
                    'w' => 17,
                    'x' => 45,
                    'y' => 21,
                    'z' => 44,
                    _ => unreachable!(),
                };
                (ev, false, false)
            }
            'A'..='Z' => {
                let ev = match c.to_ascii_lowercase() {
                    'a' => 30,
                    'b' => 48,
                    'c' => 46,
                    'd' => 32,
                    'e' => 18,
                    'f' => 33,
                    'g' => 34,
                    'h' => 35,
                    'i' => 23,
                    'j' => 36,
                    'k' => 37,
                    'l' => 38,
                    'm' => 50,
                    'n' => 49,
                    'o' => 24,
                    'p' => 25,
                    'q' => 16,
                    'r' => 19,
                    's' => 31,
                    't' => 20,
                    'u' => 22,
                    'v' => 47,
                    'w' => 17,
                    'x' => 45,
                    'y' => 21,
                    'z' => 44,
                    _ => unreachable!(),
                };
                (ev, true, false)
            }
            '1' => (2, false, false),
            '2' => (3, false, false),
            '3' => (4, false, false),
            '4' => (5, false, false),
            '5' => (6, false, false),
            '6' => (7, false, false),
            '7' => (8, false, false),
            '8' => (9, false, false),
            '9' => (10, false, false),
            '0' => (11, false, false),
            '!' => (2, true, false),
            '@' => (3, true, false),
            '#' => (4, true, false),
            '$' => (5, true, false),
            '%' => (6, true, false),
            '^' => (7, true, false),
            '&' => (8, true, false),
            '*' => (9, true, false),
            '(' => (10, true, false),
            ')' => (11, true, false),
            '-' => (12, false, false),
            '_' => (12, true, false),
            '=' => (13, false, false),
            '+' => (13, true, false),
            '[' => (26, false, false),
            '{' => (26, true, false),
            ']' => (27, false, false),
            '}' => (27, true, false),
            '\\' => (43, false, false),
            '|' => (43, true, false),
            ';' => (39, false, false),
            ':' => (39, true, false),
            '\'' => (40, false, false),
            '"' => (40, true, false),
            '`' => (41, false, false),
            '~' => (41, true, false),
            ',' => (51, false, false),
            '<' => (51, true, false),
            '.' => (52, false, false),
            '>' => (52, true, false),
            '/' => (53, false, false),
            '?' => (53, true, false),
            ' ' => (57, false, false),
            '\n' | '\r' => (28, false, false),
            '\t' => (15, false, false),
            _ => return None,
        },
        KeyCode::Enter => (28, false, false),
        KeyCode::Backspace => (14, false, false),
        KeyCode::Tab => (15, false, false),
        KeyCode::Escape => (1, false, false),
        KeyCode::Up => (103, false, false),
        KeyCode::Down => (108, false, false),
        KeyCode::Left => (105, false, false),
        KeyCode::Right => (106, false, false),
        KeyCode::Home => (102, false, false),
        KeyCode::End => (107, false, false),
        KeyCode::PageUp => (104, false, false),
        KeyCode::PageDown => (109, false, false),
        KeyCode::Delete => (111, false, false),
        KeyCode::F11 => (87, false, false),
        KeyCode::F12 => (88, false, false),
        KeyCode::Ctrl(c) => {
            let (sc, _, _) = map_keycode_to_evdev(KeyCode::Char(c.to_ascii_lowercase()))?;
            (sc, false, true)
        }
        KeyCode::CtrlShift(c) => {
            let (sc, _, _) = map_keycode_to_evdev(KeyCode::Char(c.to_ascii_lowercase()))?;
            (sc, true, true)
        }
        // Alt and Super themselves are pressed by dispatch_key_event
        KeyCode::ModChar {
            ch, shift, ctrl, ..
        } => {
            let (sc, char_shift, _) = map_keycode_to_evdev(KeyCode::Char(ch))?;
            (sc, shift || char_shift, ctrl)
        }
        KeyCode::ModKey {
            ev, shift, ctrl, ..
        } => (ev, shift, ctrl),
        KeyCode::CtrlTab => (15, false, true),
        KeyCode::CtrlShiftTab => (15, true, true),
        KeyCode::ShiftEnter => (28, true, false),
        KeyCode::CtrlEnter => (28, false, true),
        KeyCode::CtrlShiftEnter => (28, true, true),
        KeyCode::ShiftBackspace => (14, true, false),
        KeyCode::CtrlBackspace => (14, false, true),
        KeyCode::ShiftUp => (103, true, false),
        KeyCode::ShiftDown => (108, true, false),
        KeyCode::ShiftLeft => (105, true, false),
        KeyCode::ShiftRight => (106, true, false),
        KeyCode::ShiftHome => (102, true, false),
        KeyCode::ShiftEnd => (107, true, false),
        KeyCode::ShiftPageUp => (104, true, false),
        KeyCode::ShiftPageDown => (109, true, false),
        KeyCode::ShiftDelete => (111, true, false),
        KeyCode::ShiftTab => (15, true, false),
        KeyCode::CtrlUp => (103, false, true),
        KeyCode::CtrlDown => (108, false, true),
        KeyCode::CtrlLeft => (105, false, true),
        KeyCode::CtrlRight => (106, false, true),
        KeyCode::CtrlHome => (102, false, true),
        KeyCode::CtrlEnd => (107, false, true),
        KeyCode::CtrlShiftUp => (103, true, true),
        KeyCode::CtrlShiftDown => (108, true, true),
        KeyCode::CtrlShiftLeft => (105, true, true),
        KeyCode::CtrlShiftRight => (106, true, true),
        KeyCode::CtrlShiftHome => (102, true, true),
        KeyCode::CtrlShiftEnd => (107, true, true),
        KeyCode::Ignore => return None,
    };
    Some(result)
}

/// Dispatches a key event to the compositor's seat keyboard.
pub fn dispatch_key_event(state: &mut TermwayState, code: KeyCode) {
    let (evdev_code, need_shift, need_ctrl) = match map_keycode_to_evdev(code) {
        Some(mapping) => mapping,
        None => return,
    };

    let mut time = state.start_time.elapsed().as_millis() as u32;

    // Smithay Keycode expects XKB keycode (evdev scancode + 8).
    let key = Keycode::new(evdev_code + 8);
    let shift_key = Keycode::new(42 + 8); // KEY_LEFTSHIFT = 42
    let ctrl_key = Keycode::new(29 + 8); // KEY_LEFTCTRL = 29
    let alt_key = Keycode::new(56 + 8); // KEY_LEFTALT = 56
    let logo_key = Keycode::new(125 + 8); // KEY_LEFTMETA = 125
    let (need_alt, need_logo) = match code {
        KeyCode::ModChar { alt, logo, .. } | KeyCode::ModKey { alt, logo, .. } => (alt, logo),
        _ => (false, false),
    };
    let keyboard = state.keyboard.clone();

    if need_logo {
        let logo_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            logo_key,
            KeyState::Pressed,
            logo_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    if need_alt {
        let alt_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            alt_key,
            KeyState::Pressed,
            alt_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    if need_shift {
        let shift_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            shift_key,
            KeyState::Pressed,
            shift_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    if need_ctrl {
        let ctrl_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            ctrl_key,
            KeyState::Pressed,
            ctrl_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    // Send Press then Release
    let press_serial = SERIAL_COUNTER.next_serial();
    keyboard.input::<(), _>(
        state,
        key,
        KeyState::Pressed,
        press_serial,
        time,
        |_, _, _| FilterResult::Forward,
    );
    time += 1;

    let release_serial = SERIAL_COUNTER.next_serial();
    keyboard.input::<(), _>(
        state,
        key,
        KeyState::Released,
        release_serial,
        time,
        |_, _, _| FilterResult::Forward,
    );
    time += 1;

    if need_ctrl {
        let ctrl_release_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            ctrl_key,
            KeyState::Released,
            ctrl_release_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    if need_shift {
        let shift_release_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            shift_key,
            KeyState::Released,
            shift_release_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    if need_alt {
        let alt_release_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            alt_key,
            KeyState::Released,
            alt_release_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
        time += 1;
    }

    if need_logo {
        let logo_release_serial = SERIAL_COUNTER.next_serial();
        keyboard.input::<(), _>(
            state,
            logo_key,
            KeyState::Released,
            logo_release_serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
    }
}

/// Patches the `xkb_symbols` section of a `KEYMAP_FORMAT_TEXT_V1` keymap string
/// with `override key <NAME> { [ UXXXX ] };` entries for each active [`super::state::UnicodeKeySlot`].
pub fn build_patched_xkb_keymap(
    base_keymap: &str,
    slots: &[super::state::UnicodeKeySlot],
) -> Option<String> {
    use std::fmt::Write as _;
    let sym_start = base_keymap.find("xkb_symbols")?;
    let mut brace_depth = 0usize;
    let mut seen_open = false;
    let mut close_brace_idx = None;

    for (offset, ch) in base_keymap[sym_start..].char_indices() {
        if ch == '{' {
            brace_depth += 1;
            seen_open = true;
        } else if ch == '}' {
            brace_depth = brace_depth.saturating_sub(1);
            if seen_open && brace_depth == 0 {
                close_brace_idx = Some(sym_start + offset);
                break;
            }
        }
    }

    let insert_pos = close_brace_idx?;
    let mut overrides = String::new();
    for slot in slots {
        if let Some(ch) = slot.mapped_char {
            let _ = writeln!(
                overrides,
                "    override key <{}> {{ [ U{:04X} ] }};",
                slot.xkb_name, ch as u32
            );
        }
    }

    let mut out = String::with_capacity(base_keymap.len() + overrides.len() + 2);
    out.push_str(&base_keymap[..insert_pos]);
    out.push('\n');
    out.push_str(&overrides);
    out.push_str(&base_keymap[insert_pos..]);
    Some(out)
}

/// Updates active composition preedit via `zwp_text_input_v3` and stores HUD state.
pub fn set_preedit_via_text_input_v3(
    state: &mut TermwayState,
    text: &str,
    cursor_begin: i32,
    cursor_end: i32,
) -> bool {
    use smithay::reexports::wayland_server::Resource;
    state.text_inputs.retain(|ti| ti.instance.is_alive());
    let Some(ref focus) = state.focused_surface else {
        return false;
    };
    if !focus.is_alive() {
        return false;
    }
    let focus_id = focus.id();
    let mut updated = false;
    for ti in &state.text_inputs {
        if ti.instance.id().same_client_as(&focus_id)
            && (ti.enabled || ti.pending_enable == Some(true))
        {
            ti.instance.preedit_string(
                (!text.is_empty()).then(|| text.to_string()),
                cursor_begin,
                cursor_end,
            );
            ti.instance.done(ti.serial);
            updated = true;
        }
    }
    if updated {
        state.ime_preedit = if text.is_empty() {
            None
        } else {
            Some(ImePreeditState {
                text: text.to_string(),
                cursor_begin,
                cursor_end,
                is_commit_flash: false,
                updated_at: std::time::Instant::now(),
            })
        };
        state.dirty = true;
    }
    updated
}

/// Attempts to commit `text` directly via Wayland `zwp_text_input_v3` if the focused client
/// has an enabled `ZwpTextInputV3` instance.
pub fn commit_via_text_input_v3(state: &mut TermwayState, text: &str) -> bool {
    use smithay::reexports::wayland_server::Resource;
    state.text_inputs.retain(|ti| ti.instance.is_alive());
    let Some(ref focus) = state.focused_surface else {
        return false;
    };
    if !focus.is_alive() {
        return false;
    }
    let had_preedit = state
        .ime_preedit
        .as_ref()
        .is_some_and(|p| !p.is_commit_flash);
    let focus_id = focus.id();
    let mut committed = false;
    for ti in &state.text_inputs {
        if ti.instance.id().same_client_as(&focus_id)
            && (ti.enabled || ti.pending_enable == Some(true))
        {
            if had_preedit {
                ti.instance.preedit_string(None, 0, 0);
            }
            ti.instance.commit_string(Some(text.to_string()));
            ti.instance.done(ti.serial);
            committed = true;
        }
    }
    if committed {
        state.ime_preedit = Some(ImePreeditState {
            text: text.to_string(),
            cursor_begin: 0,
            cursor_end: 0,
            is_commit_flash: true,
            updated_at: std::time::Instant::now(),
        });
        state.dirty = true;
    }
    committed
}

/// Dispatches a UTF-8 string (such as Japanese IME output from the host terminal) to the
/// currently focused window.
///
/// 1. First tries native Wayland `zwp_text_input_v3` (`commit_string` + `done`) if the focused
///    Wayland client has enabled text input.
/// 2. Otherwise dynamically maps spare XKB keycodes to `Uxxxx` Unicode keysyms on the seat's
///    `wl_keyboard` and synthesizes key presses, which works across both Wayland and XWayland
///    (X11) applications (including Firefox, XTerm, GTK/Qt apps).
pub fn dispatch_utf8_text(state: &mut TermwayState, text: &str) {
    if text.is_empty() {
        return;
    }

    // 1. Try native Wayland zwp_text_input_v3 first
    if commit_via_text_input_v3(state, text) {
        crate::compositor::log_line(format!(
            "[input] Committed UTF-8 text via zwp_text_input_v3 ({} bytes)",
            text.len()
        ));
        state.dirty = true;
        return;
    }

    // 2. Fallback: dynamic XKB Unicode keymap typing (works for both XWayland and Wayland)
    let num_slots = state.unicode_key_slots.len();
    if num_slots == 0 || state.base_keymap_string.is_empty() {
        for c in text.chars() {
            if c.is_ascii() {
                dispatch_key_event(state, KeyCode::Char(c));
            }
        }
        return;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut idx = 0;
    let keyboard = state.keyboard.clone();

    while idx < chars.len() {
        let mut batch_actions: Vec<Result<u32, char>> = Vec::new();
        let mut used_slots_in_batch: Vec<usize> = Vec::new();
        let mut keymap_dirty = false;

        while idx < chars.len() {
            let c = chars[idx];
            if c.is_ascii() {
                batch_actions.push(Err(c));
                idx += 1;
                continue;
            }

            if let Some(slot_idx) = state
                .unicode_key_slots
                .iter()
                .position(|s| s.mapped_char == Some(c))
            {
                if !used_slots_in_batch.contains(&slot_idx) {
                    used_slots_in_batch.push(slot_idx);
                }
                batch_actions.push(Ok(state.unicode_key_slots[slot_idx].keycode));
                idx += 1;
                continue;
            }

            if used_slots_in_batch.len() >= num_slots {
                // Flush current batch before reallocating slots
                break;
            }

            // Find next slot not used in the current batch
            let mut chosen_slot = None;
            for offset in 0..num_slots {
                let candidate = (state.unicode_slot_cursor + offset) % num_slots;
                if !used_slots_in_batch.contains(&candidate) {
                    chosen_slot = Some(candidate);
                    state.unicode_slot_cursor = (candidate + 1) % num_slots;
                    break;
                }
            }

            if let Some(slot_idx) = chosen_slot {
                state.unicode_key_slots[slot_idx].mapped_char = Some(c);
                used_slots_in_batch.push(slot_idx);
                batch_actions.push(Ok(state.unicode_key_slots[slot_idx].keycode));
                keymap_dirty = true;
                idx += 1;
            } else {
                break;
            }
        }

        if keymap_dirty {
            if let Some(patched) =
                build_patched_xkb_keymap(&state.base_keymap_string, &state.unicode_key_slots)
            {
                let _ = keyboard.set_keymap_from_string(state, patched);
            }
        }

        let mut time = state.start_time.elapsed().as_millis() as u32;
        for action in batch_actions {
            match action {
                Err(ascii_ch) => {
                    dispatch_key_event(state, KeyCode::Char(ascii_ch));
                    time += 2;
                }
                Ok(kc) => {
                    let key = Keycode::new(kc);
                    let press_serial = SERIAL_COUNTER.next_serial();
                    keyboard.input::<(), _>(
                        state,
                        key,
                        KeyState::Pressed,
                        press_serial,
                        time,
                        |_, _, _| FilterResult::Forward,
                    );
                    time += 1;
                    let release_serial = SERIAL_COUNTER.next_serial();
                    keyboard.input::<(), _>(
                        state,
                        key,
                        KeyState::Released,
                        release_serial,
                        time,
                        |_, _, _| FilterResult::Forward,
                    );
                    time += 1;
                }
            }
        }
    }

    crate::compositor::log_line(format!(
        "[input] Dispatched UTF-8 text via XKB Unicode keymap ({} chars)",
        chars.len()
    ));
    state.dirty = true;
}

/// Helper to find any active popup at loc_i32 (Wayland XDG popups or unmanaged X11 popups)
fn find_popup_focus(
    state: &TermwayState,
    loc_i32: Point<i32, Logical>,
) -> Option<(WlSurface, Point<f64, Logical>)> {
    // 1. Wayland XDG popups (topmost)
    for win in state.wm.windows.iter().rev() {
        if let WindowSurface::Wayland(ref toplevel) = win.surface {
            for (popup, popup_offset) in
                smithay::desktop::PopupManager::popups_for_surface(toplevel.wl_surface())
            {
                let popup_loc = Point::from((
                    win.loc.x + popup_offset.x - popup.geometry().loc.x,
                    win.loc.y + popup_offset.y - popup.geometry().loc.y,
                ));
                if let Some((surf, pt)) = smithay::desktop::utils::under_from_surface_tree(
                    popup.wl_surface(),
                    loc_i32.to_f64(),
                    popup_loc,
                    smithay::desktop::WindowSurfaceType::ALL,
                ) {
                    return Some((surf, pt.to_f64()));
                }
                let bbox =
                    smithay::desktop::utils::bbox_from_surface_tree(popup.wl_surface(), (0, 0));
                let popup_geo = Rectangle::new(popup_loc, bbox.size);
                if popup_geo.contains(loc_i32) {
                    return Some((
                        popup.wl_surface().clone(),
                        Point::from((popup_loc.x as f64, popup_loc.y as f64)),
                    ));
                }
            }
        }
    }

    // 2. Unmanaged X11 override-redirect popups (topmost)
    for xwin in state.x11_windows.iter().rev() {
        let is_managed = state
            .wm
            .windows
            .iter()
            .any(|mw| matches!(&mw.surface, WindowSurface::X11(w) if w == xwin));
        if !is_managed {
            let geo = xwin.geometry();
            if geo.contains(loc_i32) {
                if let Some(s) = state.surface_for_x11(xwin) {
                    return Some((s, Point::from((geo.loc.x as f64, geo.loc.y as f64))));
                }
            }
        }
    }

    None
}

/// Helper to find pointer focus across popups, managed windows, and unassociated surfaces
fn find_pointer_focus(
    state: &TermwayState,
    loc_i32: Point<i32, Logical>,
) -> Option<(WlSurface, Point<f64, Logical>)> {
    if let Some(popup) = find_popup_focus(state, loc_i32) {
        return Some(popup);
    }

    // Check managed windows content
    for win in state.wm.windows.iter().rev() {
        if win.is_minimized {
            continue;
        }
        // If the pointer is on a decoration (titlebar, buttons, or resize border),
        // it is interacting with the window manager frame, NOT client content.
        let on_decoration = (win.has_ssd && win.titlebar_geometry().contains(loc_i32))
            || win
                .resize_edge_at_margin(loc_i32, state.resize_margin)
                .is_some();
        if on_decoration {
            continue;
        }
        let content_geo = win.content_geometry();
        if content_geo.contains(loc_i32) {
            if let WindowSurface::Wayland(ref toplevel) = win.surface {
                let surface_loc = Point::from((win.loc.x, win.loc.y));
                if let Some((surf, pt)) = smithay::desktop::utils::under_from_surface_tree(
                    toplevel.wl_surface(),
                    loc_i32.to_f64(),
                    surface_loc,
                    smithay::desktop::WindowSurfaceType::ALL,
                ) {
                    return Some((surf, pt.to_f64()));
                }
            }
            if let Some(surface) = state.surface_for_managed_window(win) {
                return Some((surface, Point::from((win.loc.x as f64, win.loc.y as f64))));
            }
        }
    }

    // Fallback: unassociated surfaces (do not focus if all managed windows are minimized)
    let any_managed = !state.wm.windows.is_empty();
    let all_managed_minimized = any_managed && state.wm.windows.iter().all(|w| w.is_minimized);
    if !all_managed_minimized {
        let minimized_surfaces: Vec<WlSurface> = state
            .wm
            .windows
            .iter()
            .filter(|w| w.is_minimized)
            .filter_map(|w| state.surface_for_managed_window(w))
            .collect();

        if let Some(surface) = state
            .unassociated_surfaces
            .iter()
            .rev()
            .find(|s| !minimized_surfaces.contains(s))
        {
            return Some((surface.clone(), Point::from((0.0, 0.0))));
        }
    }

    None
}

/// Returns `true` if `pointer.motion()` would change the focused surface, its origin,
/// or the global pointer location.
///
/// Avoiding redundant no-op `wl_pointer.motion` frames prevents Xwayland from alternating
/// between `xwayland-pointer` (motion) and `xwayland-relative-pointer` (wheel axis) on every
/// scroll notch, which emits `XI_DeviceChanged` and causes Chromium Ozone/X11's
/// `DeviceDataManagerX11` to invalidate its scroll valuator baseline (yielding zero deltas).
fn pointer_motion_needed(
    pointer: &smithay::input::pointer::PointerHandle<TermwayState>,
    state: &TermwayState,
    focus: &Option<(WlSurface, Point<f64, Logical>)>,
    loc: Point<f64, Logical>,
) -> bool {
    let new_surface = focus.as_ref().map(|(s, _)| s);
    let new_origin = focus.as_ref().map(|(_, origin)| *origin);
    pointer.current_focus().as_ref() != new_surface
        || state.last_pointer_surface_origin != new_origin
        || pointer.current_location() != loc
}

/// Clamps `point` (virtual desktop logical coords) to a pointer confinement region or surface bounds.
pub fn clamp_point_to_confinement(
    point: Point<f64, Logical>,
    surface_origin: Point<f64, Logical>,
    surface_size: Size<i32, Logical>,
    region: Option<&RegionAttributes>,
) -> Point<f64, Logical> {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut has_add = false;

    if let Some(reg) = region {
        for (kind, rect) in &reg.rects {
            if matches!(kind, RectangleKind::Add) && rect.size.w > 0 && rect.size.h > 0 {
                has_add = true;
                min_x = min_x.min(rect.loc.x);
                min_y = min_y.min(rect.loc.y);
                max_x = max_x.max(rect.loc.x + rect.size.w);
                max_y = max_y.max(rect.loc.y + rect.size.h);
            }
        }
    }

    if !has_add {
        min_x = 0;
        min_y = 0;
        max_x = surface_size.w.max(1);
        max_y = surface_size.h.max(1);
    }

    let local_x = (point.x - surface_origin.x).clamp(min_x as f64, (max_x - 1).max(min_x) as f64);
    let local_y = (point.y - surface_origin.y).clamp(min_y as f64, (max_y - 1).max(min_y) as f64);
    Point::from((surface_origin.x + local_x, surface_origin.y + local_y))
}

/// Sends `pointer.motion` and keeps `state.last_pointer_surface_origin` synchronized.
fn send_pointer_motion(
    pointer: &smithay::input::pointer::PointerHandle<TermwayState>,
    state: &mut TermwayState,
    focus: Option<(WlSurface, Point<f64, Logical>)>,
    motion: &MotionEvent,
) {
    state.last_pointer_surface_origin = focus.as_ref().map(|(_, origin)| *origin);
    pointer.motion(state, focus, motion);
}

/// Dispatches a mouse event (motion, press, release) to the compositor.
pub fn dispatch_mouse_event(
    state: &mut TermwayState,
    renderer_width: u32,
    renderer_height: u32,
    term_cols: u16,
    avail_rows: u16,
    ev: &MouseEvent,
    _client_child: &mut Option<Child>,
) {
    let serial = SERIAL_COUNTER.next_serial();
    let time = state.start_time.elapsed().as_millis() as u32;

    let (px, py) = if state.pixel_mouse {
        state.resize_margin = crate::compositor::window::DEFAULT_RESIZE_MARGIN;
        (
            ev.col.saturating_sub(1) as f64,
            ev.row.saturating_sub(1) as f64,
        )
    } else {
        let cell_w = renderer_width as f64 / term_cols.max(1) as f64;
        let cell_h = renderer_height as f64 / avail_rows.max(1) as f64;
        // Cell-quantized pointer: because inner penetration is kept thin (1-4px) to protect
        // the 22px titlebar and client content, the outer resize band must span a full cell
        // (`cell_h / scale`) so at least one cell center is guaranteed to land in it.
        let full_cell = (cell_w.max(cell_h) / state.scale.max(0.1)).ceil() as i32;
        state.resize_margin = full_cell.max(crate::compositor::window::DEFAULT_RESIZE_MARGIN);
        (
            (ev.col.saturating_sub(1)) as f64 * cell_w + (cell_w * 0.5),
            (ev.row.saturating_sub(1)) as f64 * cell_h + (cell_h * 0.5),
        )
    };

    let scale = state.scale.max(0.1);
    let screen_loc_x = px / scale;
    let screen_loc_y = py / scale;
    let loc_x = screen_loc_x + state.viewport_x as f64;
    let loc_y = screen_loc_y + state.viewport_y as f64;
    let loc: Point<f64, Logical> = Point::from((loc_x, loc_y));
    let loc_i32 = Point::<i32, Logical>::from((loc_x as i32, loc_y as i32));

    let pointer = state.pointer.clone();
    let keyboard = state.keyboard.clone();

    match ev.action {
        MouseAction::Move | MouseAction::Drag => {
            // 1. Process active window dragging (Moving or Resizing)
            match state.wm.drag_state {
                WindowDragState::Moving {
                    start_cursor,
                    start_window_pos,
                } => {
                    state.update_cursor_shape("grabbing");
                    let dx = (loc_x - start_cursor.0).round() as i32;
                    let dy = (loc_y - start_cursor.1).round() as i32;
                    if dx.abs() > 3 || dy.abs() > 3 {
                        state.wm.last_titlebar_click = None;
                    }
                    if let Some(top_win) = state.wm.windows.last_mut() {
                        let new_loc = ManagedWindow::clamp_content_loc(
                            Point::from(((start_window_pos.0 + dx), (start_window_pos.1 + dy))),
                            top_win.size,
                            top_win.has_ssd,
                            state.width,
                            state.height,
                        );
                        top_win.set_loc(new_loc);
                        state.dirty = true;
                    }
                    return;
                }
                WindowDragState::Resizing {
                    edge,
                    start_cursor,
                    start_window_geo,
                } => {
                    state.update_cursor_shape(edge.cursor_shape());
                    let dx = (loc_x - start_cursor.0).round() as i32;
                    let dy = (loc_y - start_cursor.1).round() as i32;
                    if let Some(top_win) = state.wm.windows.last_mut() {
                        let (start_x, start_y) = (start_window_geo.loc.x, start_window_geo.loc.y);
                        let (start_w, start_h) = (start_window_geo.size.w, start_window_geo.size.h);
                        let anchor_right = start_x + start_w;
                        let anchor_bottom = start_y + start_h;

                        const MIN_W: i32 = 100;
                        const MIN_H: i32 = 60;

                        use crate::compositor::window::ResizeEdge;
                        let (mut new_x, mut new_w) = match edge {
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

                        let (mut new_y, mut new_h) = match edge {
                            ResizeEdge::Bottom
                            | ResizeEdge::BottomLeft
                            | ResizeEdge::BottomRight => {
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

                        let clamped_loc = ManagedWindow::clamp_content_loc(
                            Point::from((new_x, new_y)),
                            Size::from((new_w, new_h)),
                            top_win.has_ssd,
                            state.width,
                            state.height,
                        );

                        // If the left or top edge was clamped by screen boundaries, adjust width/height
                        // so the opposite anchor edge (right or bottom) remains fixed in place.
                        if matches!(
                            edge,
                            ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft
                        ) {
                            new_x = clamped_loc.x;
                            new_w = (anchor_right - new_x).max(MIN_W);
                        }
                        if matches!(
                            edge,
                            ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight
                        ) {
                            new_y = clamped_loc.y;
                            new_h = (anchor_bottom - new_y).max(MIN_H);
                        }

                        top_win.configure_geometry(Point::from((new_x, new_y)), new_w, new_h);
                        state.dirty = true;
                    }
                    return;
                }
                WindowDragState::Panning {
                    start_screen_cursor,
                    start_viewport,
                } => {
                    state.update_cursor_shape("grabbing");
                    let dx = (screen_loc_x - start_screen_cursor.0).round() as i32;
                    let dy = (screen_loc_y - start_screen_cursor.1).round() as i32;
                    state.set_viewport(start_viewport.0 - dx, start_viewport.1 - dy);
                    return;
                }
                WindowDragState::None => {
                    let mut cursor_shape = "default";
                    let mut on_decoration = false;
                    for win in state.wm.windows.iter().rev() {
                        if win.is_minimized {
                            continue;
                        }
                        if win.has_ssd {
                            if win.close_button_hit_geometry().contains(loc_i32)
                                || win.maximize_button_hit_geometry().contains(loc_i32)
                                || win.minimize_button_hit_geometry().contains(loc_i32)
                            {
                                cursor_shape = "pointer";
                                on_decoration = true;
                                break;
                            }
                            if let Some(edge) =
                                win.resize_edge_at_margin(loc_i32, state.resize_margin)
                            {
                                cursor_shape = edge.cursor_shape();
                                on_decoration = true;
                                break;
                            }
                            if win.titlebar_geometry().contains(loc_i32) {
                                cursor_shape = "grab";
                                on_decoration = true;
                                break;
                            }
                        } else if state.enable_wm && !win.is_maximized {
                            if let Some(edge) =
                                win.resize_edge_at_margin(loc_i32, state.resize_margin)
                            {
                                cursor_shape = edge.cursor_shape();
                                on_decoration = true;
                                break;
                            }
                        }
                        if win.content_geometry().contains(loc_i32) {
                            cursor_shape = "default";
                            break;
                        }
                    }
                    // Must be set BEFORE pointer.motion(): smithay invokes cursor_image() from
                    // inside motion() (on focus leave) and that must not override our shape.
                    state.pointer_on_decoration = on_decoration;
                    state.update_cursor_shape(cursor_shape);
                }
            }

            // 2. Normal pointer motion: check active pointer constraints, relative motion, and focus
            let raw_delta = state
                .last_raw_pointer_loc
                .map(|prev| Point::from((loc.x - prev.x, loc.y - prev.y)));
            state.last_raw_pointer_loc = Some(loc);
            let utime = state.start_time.elapsed().as_micros() as u64;
            let has_delta = raw_delta.is_some_and(|d| d.x != 0.0 || d.y != 0.0);

            enum ConstraintAction {
                None,
                Locked(WlSurface),
                Confined(Point<f64, Logical>),
            }

            let constraint_action = if let Some(cur_surface) = pointer.current_focus() {
                let cur_origin = state
                    .last_pointer_surface_origin
                    .unwrap_or_else(|| Point::from((0.0, 0.0)));
                let cur_size = state
                    .wm
                    .windows
                    .iter()
                    .find(|w| state.surface_for_managed_window(w).as_ref() == Some(&cur_surface))
                    .map(|w| w.size)
                    .unwrap_or_else(|| Size::from((state.width as i32, state.height as i32)));
                with_pointer_constraint(&cur_surface, &pointer, |constraint| match constraint {
                    Some(c) if c.is_active() => match &*c {
                        PointerConstraint::Locked(_) => {
                            ConstraintAction::Locked(cur_surface.clone())
                        }
                        PointerConstraint::Confined(confined) => {
                            ConstraintAction::Confined(clamp_point_to_confinement(
                                loc,
                                cur_origin,
                                cur_size,
                                confined.region(),
                            ))
                        }
                    },
                    _ => ConstraintAction::None,
                })
            } else {
                ConstraintAction::None
            };

            let focus = match constraint_action {
                ConstraintAction::Locked(locked_surf) => {
                    if let Some(d) = raw_delta.filter(|_| has_delta) {
                        let rel = RelativeMotionEvent {
                            delta: d,
                            delta_unaccel: d,
                            utime,
                        };
                        let locked_origin = state
                            .last_pointer_surface_origin
                            .unwrap_or_else(|| Point::from((0.0, 0.0)));
                        pointer.relative_motion(state, Some((locked_surf, locked_origin)), &rel);
                        pointer.frame(state);
                    }
                    return;
                }
                ConstraintAction::Confined(clamped_loc) => {
                    let clamped_i32 =
                        Point::<i32, Logical>::from((clamped_loc.x as i32, clamped_loc.y as i32));
                    let focus = find_pointer_focus(state, clamped_i32);
                    let motion_needed = pointer_motion_needed(&pointer, state, &focus, clamped_loc);
                    if motion_needed || has_delta {
                        if let Some(d) = raw_delta.filter(|_| has_delta) {
                            let rel = RelativeMotionEvent {
                                delta: d,
                                delta_unaccel: d,
                                utime,
                            };
                            pointer.relative_motion(state, focus.clone(), &rel);
                        }
                        if motion_needed {
                            let motion = MotionEvent {
                                location: clamped_loc,
                                serial,
                                time,
                            };
                            send_pointer_motion(&pointer, state, focus.clone(), &motion);
                        }
                        pointer.frame(state);
                    }
                    focus
                }
                ConstraintAction::None => {
                    let focus = find_pointer_focus(state, loc_i32);
                    if let Some((ref f_surf, _)) = focus {
                        with_pointer_constraint(f_surf, &pointer, |constraint| {
                            if let Some(c) = constraint {
                                if !c.is_active() {
                                    c.activate();
                                }
                            }
                        });
                    }
                    let motion_needed = pointer_motion_needed(&pointer, state, &focus, loc);
                    if motion_needed || has_delta {
                        if let Some(d) = raw_delta.filter(|_| has_delta) {
                            let rel = RelativeMotionEvent {
                                delta: d,
                                delta_unaccel: d,
                                utime,
                            };
                            pointer.relative_motion(state, focus.clone(), &rel);
                        }
                        if motion_needed {
                            let motion = MotionEvent {
                                location: loc,
                                serial,
                                time,
                            };
                            send_pointer_motion(&pointer, state, focus.clone(), &motion);
                        }
                        pointer.frame(state);
                    }
                    focus
                }
            };

            if crate::trace::input_enabled() {
                let coords = (((loc_x as i32) as u32) << 16) | (((loc_y as i32) as u32) & 0xFFFF);
                if focus.is_some() {
                    crate::trace::instant(
                        crate::trace::ThreadRole::Main,
                        crate::trace::EventId::InputMotionCoalesce,
                        crate::trace::now_us(),
                        0,
                        1,
                        coords,
                        0,
                    );
                } else {
                    crate::trace::instant(
                        crate::trace::ThreadRole::Main,
                        crate::trace::EventId::InputMotionSkip,
                        crate::trace::now_us(),
                        0,
                        1,
                        coords,
                        0,
                    );
                }
            }
        }

        MouseAction::Press => {
            if crate::trace::input_enabled() {
                let coords = (((loc_x as i32) as u32) << 16) | (((loc_y as i32) as u32) & 0xFFFF);
                let btn_num = match ev.button {
                    MouseButton::Left => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Right => 3,
                    MouseButton::WheelUp => 4,
                    MouseButton::WheelDown => 5,
                    MouseButton::WheelLeft => 6,
                    MouseButton::WheelRight => 7,
                    _ => 0,
                };
                crate::trace::instant(
                    crate::trace::ThreadRole::Main,
                    crate::trace::EventId::InputMouse,
                    crate::trace::now_us(),
                    0,
                    btn_num,
                    coords,
                    1, // Press
                );
            }

            // Handle mouse wheel scrolling (Wayland pointer axis scroll events)
            if matches!(
                ev.button,
                MouseButton::WheelUp
                    | MouseButton::WheelDown
                    | MouseButton::WheelLeft
                    | MouseButton::WheelRight
            ) {
                let focus = find_pointer_focus(state, loc_i32);
                if pointer_motion_needed(&pointer, state, &focus, loc) {
                    let motion = MotionEvent {
                        location: loc,
                        serial,
                        time,
                    };
                    send_pointer_motion(&pointer, state, focus, &motion);
                    pointer.frame(state);
                }

                let (axis, value, v120) = match ev.button {
                    MouseButton::WheelUp => (Axis::Vertical, -15.0, -120),
                    MouseButton::WheelDown => (Axis::Vertical, 15.0, 120),
                    MouseButton::WheelLeft => (Axis::Horizontal, -15.0, -120),
                    MouseButton::WheelRight => (Axis::Horizontal, 15.0, 120),
                    _ => unreachable!(),
                };

                let frame = AxisFrame::new(time)
                    .source(AxisSource::Wheel)
                    .value(axis, value)
                    .v120(axis, v120);
                pointer.axis(state, frame);
                pointer.frame(state);
                state.dirty = true;
                return;
            }

            if state.is_virtual_panning() && ev.shift && matches!(ev.button, MouseButton::Middle) {
                state.wm.drag_state = WindowDragState::Panning {
                    start_screen_cursor: (screen_loc_x, screen_loc_y),
                    start_viewport: (state.viewport_x, state.viewport_y),
                };
                state.update_cursor_shape("grabbing");
                state.dirty = true;
                return;
            }

            let is_left = matches!(ev.button, MouseButton::Left);

            // 0. Check popups first (topmost over all windows)
            if let Some((popup_surface, origin)) = find_popup_focus(state, loc_i32) {
                let focus = Some((popup_surface.clone(), origin));
                let motion = MotionEvent {
                    location: loc,
                    serial,
                    time,
                };
                send_pointer_motion(&pointer, state, focus.clone(), &motion);

                let btn = match ev.button {
                    MouseButton::Left => 0x110,
                    MouseButton::Middle => 0x112,
                    MouseButton::Right => 0x111,
                    _ => 0x110,
                };
                let btn_ev = ButtonEvent {
                    serial,
                    time,
                    button: btn,
                    state: ButtonState::Pressed,
                };
                pointer.button(state, &btn_ev);
                pointer.frame(state);

                // NOTE: Do not move keyboard focus to xdg_popup or X11 override-redirect popup surfaces.
                // Qt/GTK/Chromium menus expect keyboard focus to stay on the parent toplevel;
                // moving focus to the popup causes the parent to lose active focus (FocusOut),
                // triggering spontaneous menu dismissal.
                // Non-xdg/managed popups (e.g. text input / IME candidate windows) retain focus transfer.
                let is_xdg_popup = smithay::wayland::compositor::get_role(&popup_surface)
                    == Some(smithay::wayland::shell::xdg::XDG_POPUP_ROLE);
                let is_x11_or_popup = state.x11_windows.iter().any(|x| {
                    x.is_override_redirect()
                        && (x.wl_surface().as_ref() == Some(&popup_surface)
                            || state.surface_for_x11(x).as_ref() == Some(&popup_surface))
                });
                if !is_xdg_popup && !is_x11_or_popup {
                    keyboard.set_focus(state, Some(popup_surface), serial);
                }
                return;
            }

            // Clicked outside popups: dismiss any active Wayland popups
            for win in &state.wm.windows {
                if let WindowSurface::Wayland(ref toplevel) = win.surface {
                    for (popup, _) in
                        smithay::desktop::PopupManager::popups_for_surface(toplevel.wl_surface())
                    {
                        if let smithay::desktop::PopupKind::Xdg(ref p) = popup {
                            p.send_popup_done();
                        }
                    }
                }
            }

            // Hit test managed windows from front to back
            let mut hit_window_id = None;
            let mut clicked_close = false;
            let mut clicked_maximize = false;
            let mut clicked_minimize = false;
            let mut clicked_titlebar = false;
            let mut clicked_resize = None;
            let mut clicked_content = false;
            let mut win_loc = Point::from((0, 0));
            let mut win_geo = smithay::utils::Rectangle::new((0, 0).into(), (0, 0).into());

            for win in state.wm.windows.iter().rev() {
                if win.is_minimized {
                    continue;
                }
                if state.enable_wm {
                    if win.has_ssd {
                        if is_left && win.close_button_hit_geometry().contains(loc_i32) {
                            hit_window_id = Some(win.id);
                            clicked_close = true;
                            break;
                        }
                        if is_left && win.maximize_button_hit_geometry().contains(loc_i32) {
                            hit_window_id = Some(win.id);
                            clicked_maximize = true;
                            break;
                        }
                        if is_left && win.minimize_button_hit_geometry().contains(loc_i32) {
                            hit_window_id = Some(win.id);
                            clicked_minimize = true;
                            break;
                        }
                    }
                    if is_left && !win.is_maximized {
                        if let Some(edge) = win.resize_edge_at_margin(loc_i32, state.resize_margin)
                        {
                            hit_window_id = Some(win.id);
                            clicked_resize = Some(edge);
                            win_geo = win.content_geometry();
                            break;
                        }
                    }
                    if win.has_ssd && win.titlebar_geometry().contains(loc_i32) {
                        hit_window_id = Some(win.id);
                        clicked_titlebar = true;
                        win_loc = win.loc;
                        break;
                    }
                }
                if win.content_geometry().contains(loc_i32) {
                    hit_window_id = Some(win.id);
                    clicked_content = true;
                    win_loc = win.loc;
                    break;
                }
            }

            if let Some(id) = hit_window_id {
                if clicked_close {
                    // Request graceful close; client handles WM_DELETE_WINDOW / xdg_toplevel.close
                    // and exits cleanly without immediate SIGKILL corruption (e.g. Chrome session state).
                    crate::compositor::log_line(format!(
                        "[input] Close button clicked for window {}",
                        id
                    ));
                    if let Some(win) = state.wm.get(id) {
                        win.close();
                        state.dirty = true;
                    }
                    return;
                }

                if clicked_maximize {
                    let w = state.width;
                    let h = state.height;
                    if let Some(win) = state.wm.windows.iter_mut().find(|w_elem| w_elem.id == id) {
                        win.toggle_maximize(w, h);
                    }
                    state.raise_window(id);
                    state.dirty = true;
                    return;
                }

                if clicked_minimize {
                    state.minimize_window(id);
                    return;
                }

                // Raise clicked window to top of Z-order & activate
                state.raise_window(id);

                if clicked_titlebar && is_left {
                    // Check titlebar double-click for maximize/restore toggle
                    let now = std::time::Instant::now();
                    if let Some((last_time, last_id)) = state.wm.last_titlebar_click {
                        if last_id == id && now.duration_since(last_time).as_millis() < 400 {
                            let w = state.width;
                            let h = state.height;
                            if let Some(win) =
                                state.wm.windows.iter_mut().find(|w_elem| w_elem.id == id)
                            {
                                win.toggle_maximize(w, h);
                            }
                            state.wm.last_titlebar_click = None;
                            state.wm.drag_state = WindowDragState::None;
                            state.dirty = true;
                            return;
                        }
                    }
                    state.wm.last_titlebar_click = Some((now, id));

                    // Begin window drag/move only if not maximized
                    let is_max = state
                        .wm
                        .windows
                        .iter()
                        .find(|w| w.id == id)
                        .map(|w| w.is_maximized)
                        .unwrap_or(false);
                    if !is_max {
                        state.wm.drag_state = WindowDragState::Moving {
                            start_cursor: (loc_x, loc_y),
                            start_window_pos: (win_loc.x, win_loc.y),
                        };
                        state.update_cursor_shape("grabbing");
                    }
                    state.dirty = true;
                    return;
                }

                if let Some(edge) = clicked_resize {
                    if is_left {
                        state.wm.drag_state = WindowDragState::Resizing {
                            edge,
                            start_cursor: (loc_x, loc_y),
                            start_window_geo: win_geo,
                        };
                        state.update_cursor_shape(edge.cursor_shape());
                        state.dirty = true;
                        return;
                    }
                }

                if clicked_content {
                    // Forward press to client surface
                    if let Some(win) = state.wm.windows.last() {
                        let focus = state
                            .surface_for_managed_window(win)
                            .map(|s| (s, Point::from((win.loc.x as f64, win.loc.y as f64))));

                        let motion = MotionEvent {
                            location: loc,
                            serial,
                            time,
                        };
                        send_pointer_motion(&pointer, state, focus.clone(), &motion);

                        let btn = match ev.button {
                            MouseButton::Left => 0x110,
                            MouseButton::Middle => 0x112,
                            MouseButton::Right => 0x111,
                            _ => 0x110,
                        };
                        let btn_ev = ButtonEvent {
                            serial,
                            time,
                            button: btn,
                            state: ButtonState::Pressed,
                        };
                        pointer.button(state, &btn_ev);
                        pointer.frame(state);

                        if let Some((s, _)) = focus {
                            keyboard.set_focus(state, Some(s), serial);
                        }
                    }
                    return;
                }
            }

            // Fallback: outside managed windows
            let focus = find_pointer_focus(state, loc_i32);
            let motion = MotionEvent {
                location: loc,
                serial,
                time,
            };
            send_pointer_motion(&pointer, state, focus.clone(), &motion);
            let btn = match ev.button {
                MouseButton::Left => 0x110,
                MouseButton::Middle => 0x112,
                MouseButton::Right => 0x111,
                _ => 0x110,
            };
            let btn_ev = ButtonEvent {
                serial,
                time,
                button: btn,
                state: ButtonState::Pressed,
            };
            pointer.button(state, &btn_ev);
            pointer.frame(state);

            if let Some((s, _)) = focus {
                keyboard.set_focus(state, Some(s), serial);
            }
        }

        MouseAction::Release => {
            if crate::trace::input_enabled() {
                let coords = (((loc_x as i32) as u32) << 16) | (((loc_y as i32) as u32) & 0xFFFF);
                let btn_num = match ev.button {
                    MouseButton::Left => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Right => 3,
                    _ => 0,
                };
                crate::trace::instant(
                    crate::trace::ThreadRole::Main,
                    crate::trace::EventId::InputMouse,
                    crate::trace::now_us(),
                    0,
                    btn_num,
                    coords,
                    0, // Release
                );
            }

            if matches!(
                ev.button,
                MouseButton::WheelUp
                    | MouseButton::WheelDown
                    | MouseButton::WheelLeft
                    | MouseButton::WheelRight
            ) {
                return;
            }

            let was_dragging = !matches!(state.wm.drag_state, WindowDragState::None);
            state.wm.drag_state = WindowDragState::None;

            if was_dragging {
                // If the drag was initiated by a client via `xdg_toplevel.move`/`resize`
                // after a pointer button press, Smithay's `ClickGrab` is still active on
                // `pointer` with the button recorded as pressed. Release it cleanly so
                // subsequent clicks and moves are not stuck in the old grab.
                if pointer.is_grabbed() {
                    let btn = match ev.button {
                        MouseButton::Left => 0x110,
                        MouseButton::Middle => 0x112,
                        MouseButton::Right => 0x111,
                        _ => 0x110,
                    };
                    let btn_ev = ButtonEvent {
                        serial,
                        time,
                        button: btn,
                        state: ButtonState::Released,
                    };
                    pointer.button(state, &btn_ev);
                    pointer.frame(state);
                    let focus = find_pointer_focus(state, loc_i32);
                    let motion = MotionEvent {
                        location: loc,
                        serial,
                        time,
                    };
                    send_pointer_motion(&pointer, state, focus, &motion);
                    pointer.frame(state);
                }
                state.update_cursor_shape("default");
                state.dirty = true;
                return;
            }

            // Forward normal release event
            let focus = find_pointer_focus(state, loc_i32);
            let motion = MotionEvent {
                location: loc,
                serial,
                time,
            };
            send_pointer_motion(&pointer, state, focus, &motion);
            let btn = match ev.button {
                MouseButton::Left => 0x110,
                MouseButton::Middle => 0x112,
                MouseButton::Right => 0x111,
                _ => 0x110,
            };
            let btn_ev = ButtonEvent {
                serial,
                time,
                button: btn,
                state: ButtonState::Released,
            };
            pointer.button(state, &btn_ev);
            pointer.frame(state);
        }
    }
}
