use super::window::ManagedWindow;

#[derive(Debug, Clone)]
pub struct TaskbarChip {
    pub window_id: usize,
    pub start_col: u16,
    pub end_col: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarPanAction {
    Left,
    Right,
    Up,
    Down,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskbarPanControl {
    pub action: TaskbarPanAction,
    pub start_col: u16,
    pub end_col: u16,
}

#[derive(Debug, Clone, Default)]
pub struct Taskbar {
    pub chips: Vec<TaskbarChip>,
    pub pan_controls: Vec<TaskbarPanControl>,
}

impl Taskbar {
    /// Formats the right-aligned bottom row overlay status string (e.g. `[Kitty-JPEG] [F12: Shot] [Ctrl-Q: Exit]`).
    pub fn format_overlay_text(backend_name: &str) -> String {
        format!(" [{}] [F12: Shot] [Ctrl-Q: Exit]", backend_name)
    }

    /// Computes the terminal display column width of the overlay text.
    pub fn overlay_width(backend_name: &str) -> usize {
        crate::terminal::str_column_width(&Self::format_overlay_text(backend_name))
    }

    pub fn new() -> Self {
        Self {
            chips: Vec::new(),
            pan_controls: Vec::new(),
        }
    }

    /// Builds the bottom row taskbar chip string and records chip click bounds
    pub fn build(
        &mut self,
        windows: &[ManagedWindow],
        enable_wm: bool,
        backend_name: &str,
        term_cols: u16,
    ) -> Option<String> {
        self.build_with_viewport(windows, enable_wm, backend_name, term_cols, None)
    }

    /// Builds the bottom row taskbar string with optional virtual-desktop pan controls
    /// (`viewport_info = Some((viewport_x, viewport_y, virtual_w, virtual_h))`).
    pub fn build_with_viewport(
        &mut self,
        windows: &[ManagedWindow],
        enable_wm: bool,
        backend_name: &str,
        term_cols: u16,
        viewport_info: Option<(i32, i32, u32, u32)>,
    ) -> Option<String> {
        self.build_full(
            windows,
            enable_wm,
            backend_name,
            term_cols,
            viewport_info,
            None,
        )
    }

    /// Builds the bottom row taskbar string with optional virtual-desktop pan controls and
    /// active `zwp_text_input_v3` IME preedit indicator.
    pub fn build_full(
        &mut self,
        windows: &[ManagedWindow],
        enable_wm: bool,
        backend_name: &str,
        term_cols: u16,
        viewport_info: Option<(i32, i32, u32, u32)>,
        ime_preedit: Option<&str>,
    ) -> Option<String> {
        let show_windows = enable_wm && !windows.is_empty();
        let show_ime = ime_preedit.is_some_and(|s| !s.is_empty());
        if !show_windows && viewport_info.is_none() && !show_ime {
            self.chips.clear();
            self.pan_controls.clear();
            return None;
        }

        let overlay_len = Self::overlay_width(backend_name);
        let overlay_col = term_cols
            .saturating_sub(overlay_len as u16)
            .saturating_add(1)
            .max(1);
        let max_cols = overlay_col.saturating_sub(2);
        if max_cols < 6 {
            self.chips.clear();
            self.pan_controls.clear();
            return None;
        }

        let mut chips = Vec::new();
        let mut pan_controls = Vec::new();
        let mut out = String::new();
        let mut cur_col: u16 = 2;

        if let Some(raw_ime) = ime_preedit.filter(|s| !s.is_empty()) {
            let safe_ime = crate::terminal::sanitize_terminal_text(raw_ime.trim());
            if !safe_ime.is_empty() {
                let short_ime = crate::terminal::truncate_to_column_width(&safe_ime, 16);
                let ime_label = format!("[IME: {}]", short_ime);
                let ime_len = crate::terminal::str_column_width(&ime_label) as u16;
                if cur_col + ime_len <= max_cols {
                    out.push_str(&format!(" \x1b[43;30;1m{}\x1b[0m", ime_label));
                    cur_col += ime_len + 1;
                }
            }
        }

        if let Some((vx, vy, _vw, _vh)) = viewport_info {
            let status_label = format!("[Pan:{},{}]", vx, vy);
            let items: [(&str, TaskbarPanAction); 5] = [
                ("[<]", TaskbarPanAction::Left),
                ("[>]", TaskbarPanAction::Right),
                ("[^]", TaskbarPanAction::Up),
                ("[v]", TaskbarPanAction::Down),
                (&status_label, TaskbarPanAction::Reset),
            ];
            for (label, action) in items {
                let label_len = crate::terminal::str_column_width(label) as u16;
                if cur_col + label_len > max_cols {
                    break;
                }
                out.push_str(&format!(" \x1b[45;37;1m{}\x1b[0m", label));
                pan_controls.push(TaskbarPanControl {
                    action,
                    start_col: cur_col,
                    end_col: cur_col + label_len - 1,
                });
                cur_col += label_len + 1;
            }
        }

        if show_windows {
            let mut sorted_windows = windows.to_vec();
            sorted_windows.sort_by_key(|w| w.id);

            for win in &sorted_windows {
                let sanitized = crate::terminal::sanitize_terminal_text(win.title.trim());
                let raw_title = if sanitized.is_empty() {
                    "Window"
                } else {
                    &sanitized
                };
                // Limit title display width to 8 terminal columns (handles CJK wide characters accurately)
                let short_title = crate::terminal::truncate_to_column_width(raw_title, 8);
                let state_suffix = match (win.is_minimized, win.urgent && !win.active) {
                    (true, true) => " _!",
                    (true, false) => " _",
                    (false, true) => " !",
                    (false, false) => "",
                };
                let chip_label = format!("[{}: {}{}]", win.id, short_title, state_suffix);
                let chip_len = crate::terminal::str_column_width(&chip_label) as u16;

                if cur_col + chip_len > max_cols {
                    break;
                }

                // Colors:
                // Urgent (inactive/minimized): yellow bg (\x1b[43;30;1m)
                // Minimized: cyan bg (\x1b[46;30m)
                // Active: blue bg (\x1b[44;37;1m)
                // Inactive: dark gray bg (\x1b[100;37m)
                let color_code = if win.urgent && !win.active {
                    "\x1b[43;30;1m"
                } else if win.is_minimized {
                    "\x1b[46;30m"
                } else if win.active {
                    "\x1b[44;37;1m"
                } else {
                    "\x1b[100;37m"
                };

                out.push_str(&format!(" {}{}\x1b[0m", color_code, chip_label));

                chips.push(TaskbarChip {
                    window_id: win.id,
                    start_col: cur_col,
                    end_col: cur_col + chip_len - 1,
                });

                cur_col += chip_len + 1;
            }
        }

        self.chips = chips;
        self.pan_controls = pan_controls;
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }

    /// Finds the pan control clicked at `col`, if any.
    pub fn find_pan_action_at_col(&self, col: u16) -> Option<TaskbarPanAction> {
        self.pan_controls
            .iter()
            .find(|ctrl| col >= ctrl.start_col && col <= ctrl.end_col)
            .map(|ctrl| ctrl.action)
    }

    /// Finds the window ID of the taskbar chip clicked at `col`, if any.
    pub fn find_chip_at_col(&self, col: u16) -> Option<usize> {
        self.chips
            .iter()
            .find(|chip| col >= chip.start_col && col <= chip.end_col)
            .map(|chip| chip.window_id)
    }
}
