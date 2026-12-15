/// Parsed keyboard key event
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    F11,
    F12,
    Ctrl(char),

    // Shift modified navigation keys
    ShiftUp,
    ShiftDown,
    ShiftRight,
    ShiftLeft,
    ShiftHome,
    ShiftEnd,
    ShiftPageUp,
    ShiftPageDown,
    ShiftDelete,
    ShiftTab,

    // Ctrl modified navigation keys
    CtrlUp,
    CtrlDown,
    CtrlRight,
    CtrlLeft,
    CtrlHome,
    CtrlEnd,

    // Ctrl + Shift modified navigation keys
    CtrlShiftUp,
    CtrlShiftDown,
    CtrlShiftRight,
    CtrlShiftLeft,
    CtrlShiftHome,
    CtrlShiftEnd,

    // Kitty Keyboard Protocol extended modifier keys
    CtrlShift(char),
    // Character with Alt and/or Super (logo), plus optional Shift/Ctrl
    // (an uppercase letter also implies Shift)
    ModChar {
        ch: char,
        shift: bool,
        ctrl: bool,
        alt: bool,
        logo: bool,
    },
    // Non-character key (Linux evdev scancode: Enter, Tab, arrows, ...) with Alt and/or Super
    ModKey {
        ev: u32,
        shift: bool,
        ctrl: bool,
        alt: bool,
        logo: bool,
    },
    CtrlTab,
    CtrlShiftTab,
    CtrlEnter,
    ShiftEnter,
    CtrlShiftEnter,
    CtrlBackspace,
    ShiftBackspace,

    // Internal ignored/consumed key (for unrecognized escape sequences)
    Ignore,
}

/// Keyboard event
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub is_press: bool,
}

pub struct KeyboardParser;

impl KeyboardParser {
    /// Parse next key event from input byte slice.
    /// Returns `Some((key_event, bytes_consumed))`.
    pub fn parse(bytes: &[u8]) -> Option<(KeyEvent, usize)> {
        if bytes.is_empty() {
            return None;
        }

        // Multi-byte escape sequences
        if bytes[0] == 0x1b {
            if bytes.len() == 1 {
                return Some((
                    KeyEvent {
                        code: KeyCode::Escape,
                        is_press: true,
                    },
                    1,
                ));
            }

            if bytes[1] == b'[' {
                // Scan ECMA-48 CSI bytes: params/intermediates (0x20..=0x3F), terminator (0x40..=0x7E)
                let mut term_idx = None;
                let mut malformed_idx = None;
                for (rel_idx, &b) in bytes[2..].iter().enumerate() {
                    if (0x40..=0x7e).contains(&b) {
                        term_idx = Some(2 + rel_idx);
                        break;
                    }
                    if !(0x20..=0x3f).contains(&b) {
                        malformed_idx = Some(2 + rel_idx);
                        break;
                    }
                }

                if let Some(bad_idx) = malformed_idx {
                    // Malformed or interrupted CSI sequence (e.g. second ESC before terminator):
                    // consume up to the bad byte so following valid sequences are preserved.
                    return Some((
                        KeyEvent {
                            code: KeyCode::Ignore,
                            is_press: true,
                        },
                        bad_idx,
                    ));
                }

                if let Some(term_idx) = term_idx {
                    let term_char = bytes[term_idx];
                    let params = std::str::from_utf8(&bytes[2..term_idx]).unwrap_or("");
                    let total_len = term_idx + 1;

                    // Navigation keys with Alt/Super: CSI 1;<modifiers>[:<event_type>] A/B/C/D/H/F/P/Q/R/S
                    if let Some(mod_str) = params.strip_prefix("1;") {
                        let mut mod_parts = mod_str.split(':');
                        if let Some(mods) = mod_parts.next().and_then(|s| s.parse::<u32>().ok()) {
                            let event_type: u32 =
                                mod_parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
                            let is_press = event_type != 3;
                            let bits = mods.saturating_sub(1);
                            let ev = match term_char {
                                b'A' => Some(103),
                                b'B' => Some(108),
                                b'C' => Some(106),
                                b'D' => Some(105),
                                b'H' => Some(102),
                                b'F' => Some(107),
                                b'P' => Some(59),
                                b'Q' => Some(60),
                                b'R' => Some(61),
                                b'S' => Some(62),
                                _ => None,
                            };
                            if let (Some(ev), true) = (ev, bits & (2 | 8) != 0) {
                                return Some((
                                    KeyEvent {
                                        code: KeyCode::ModKey {
                                            ev,
                                            shift: bits & 1 != 0,
                                            ctrl: bits & 4 != 0,
                                            alt: bits & 2 != 0,
                                            logo: bits & 8 != 0,
                                        },
                                        is_press,
                                    },
                                    total_len,
                                ));
                            }
                        }
                    }

                    let code = match term_char {
                        b'A' => match params {
                            "" => KeyCode::Up,
                            "1;2" => KeyCode::ShiftUp,
                            "1;5" => KeyCode::CtrlUp,
                            "1;6" => KeyCode::CtrlShiftUp,
                            _ => KeyCode::Up,
                        },
                        b'B' => match params {
                            "" => KeyCode::Down,
                            "1;2" => KeyCode::ShiftDown,
                            "1;5" => KeyCode::CtrlDown,
                            "1;6" => KeyCode::CtrlShiftDown,
                            _ => KeyCode::Down,
                        },
                        b'C' => match params {
                            "" => KeyCode::Right,
                            "1;2" => KeyCode::ShiftRight,
                            "1;5" => KeyCode::CtrlRight,
                            "1;6" => KeyCode::CtrlShiftRight,
                            _ => KeyCode::Right,
                        },
                        b'D' => match params {
                            "" => KeyCode::Left,
                            "1;2" => KeyCode::ShiftLeft,
                            "1;5" => KeyCode::CtrlLeft,
                            "1;6" => KeyCode::CtrlShiftLeft,
                            _ => KeyCode::Left,
                        },
                        b'H' => match params {
                            "" => KeyCode::Home,
                            "1;2" => KeyCode::ShiftHome,
                            "1;5" => KeyCode::CtrlHome,
                            "1;6" => KeyCode::CtrlShiftHome,
                            _ => KeyCode::Home,
                        },
                        b'F' => match params {
                            "" => KeyCode::End,
                            "1;2" => KeyCode::ShiftEnd,
                            "1;5" => KeyCode::CtrlEnd,
                            "1;6" => KeyCode::CtrlShiftEnd,
                            _ => KeyCode::End,
                        },
                        b'Z' => KeyCode::ShiftTab,
                        // rxvt shifted cursor keys (only without params so stray DA replies are ignored)
                        b'a' if params.is_empty() => KeyCode::ShiftUp,
                        b'b' if params.is_empty() => KeyCode::ShiftDown,
                        b'c' if params.is_empty() => KeyCode::ShiftRight,
                        b'd' if params.is_empty() => KeyCode::ShiftLeft,
                        b'~' => {
                            let parts: Vec<&str> = params.split(';').collect();
                            // Function/editing keys with Alt/Super: CSI <number>;<modifiers> ~
                            let mod_bits = parts
                                .get(1)
                                .and_then(|s| s.split(':').next())
                                .and_then(|s| s.parse::<u32>().ok())
                                .map(|m| m.saturating_sub(1))
                                .unwrap_or(0);
                            let tilde_ev = match parts.first().copied() {
                                Some("1") | Some("7") => Some(102),
                                Some("2") => Some(110),
                                Some("3") => Some(111),
                                Some("4") | Some("8") => Some(107),
                                Some("5") => Some(104),
                                Some("6") => Some(109),
                                Some("15") => Some(63),
                                Some("17") => Some(64),
                                Some("18") => Some(65),
                                Some("19") => Some(66),
                                Some("20") => Some(67),
                                Some("21") => Some(68),
                                Some("23") => Some(87),
                                Some("24") => Some(88),
                                _ => None,
                            };
                            if let (Some(ev), true) = (tilde_ev, mod_bits & (2 | 8) != 0) {
                                KeyCode::ModKey {
                                    ev,
                                    shift: mod_bits & 1 != 0,
                                    ctrl: mod_bits & 4 != 0,
                                    alt: mod_bits & 2 != 0,
                                    logo: mod_bits & 8 != 0,
                                }
                            } else {
                                match parts.as_slice() {
                                    ["1"] => KeyCode::Home,
                                    ["3"] => KeyCode::Delete,
                                    ["4"] => KeyCode::End,
                                    ["5"] => KeyCode::PageUp,
                                    ["6"] => KeyCode::PageDown,
                                    ["1", "2"] => KeyCode::ShiftHome,
                                    ["3", "2"] => KeyCode::ShiftDelete,
                                    ["4", "2"] => KeyCode::ShiftEnd,
                                    ["5", "2"] => KeyCode::ShiftPageUp,
                                    ["6", "2"] => KeyCode::ShiftPageDown,
                                    ["1", "5"] => KeyCode::CtrlHome,
                                    ["4", "5"] => KeyCode::CtrlEnd,
                                    ["5", "5"] => KeyCode::PageUp,
                                    ["6", "5"] => KeyCode::PageDown,
                                    ["1", "6"] => KeyCode::CtrlShiftHome,
                                    ["4", "6"] => KeyCode::CtrlShiftEnd,
                                    ["23"] | ["23", _] => KeyCode::F11,
                                    ["24"] | ["24", _] => KeyCode::F12,
                                    _ => KeyCode::Ignore,
                                }
                            }
                        }
                        b'u' => {
                            // Kitty Keyboard Protocol: CSI <codepoint> [; <modifiers> [: <event_type>]] u
                            let mut parts = params.split(';');
                            let codepoint: u32 =
                                parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                            let mod_str = parts.next().unwrap_or("1");
                            let mut mod_parts = mod_str.split(':');
                            let mod_val: u32 =
                                mod_parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
                            let event_type: u32 =
                                mod_parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);

                            let is_press = event_type != 3;
                            let shift = if mod_val > 1 {
                                ((mod_val - 1) & 1) != 0
                            } else {
                                false
                            };
                            let ctrl = if mod_val > 1 {
                                ((mod_val - 1) & 4) != 0
                            } else {
                                false
                            };
                            let alt = if mod_val > 1 {
                                ((mod_val - 1) & 2) != 0
                            } else {
                                false
                            };
                            let logo = if mod_val > 1 {
                                ((mod_val - 1) & 8) != 0
                            } else {
                                false
                            };

                            if alt || logo {
                                let key = |ev| KeyCode::ModKey {
                                    ev,
                                    shift,
                                    ctrl,
                                    alt,
                                    logo,
                                };
                                let code = match codepoint {
                                    9 => key(15),
                                    13 => key(28),
                                    27 => key(1),
                                    127 => key(14),
                                    57386 => key(87),
                                    57387 => key(88),
                                    _ => match char::from_u32(codepoint) {
                                        Some(ch) => KeyCode::ModChar {
                                            ch,
                                            shift,
                                            ctrl,
                                            alt,
                                            logo,
                                        },
                                        None => KeyCode::Ignore,
                                    },
                                };
                                return Some((KeyEvent { code, is_press }, total_len));
                            }

                            let code = match codepoint {
                                9 => {
                                    if ctrl && shift {
                                        KeyCode::CtrlShiftTab
                                    } else if ctrl {
                                        KeyCode::CtrlTab
                                    } else if shift {
                                        KeyCode::ShiftTab
                                    } else {
                                        KeyCode::Tab
                                    }
                                }
                                13 => {
                                    if ctrl && shift {
                                        KeyCode::CtrlShiftEnter
                                    } else if ctrl {
                                        KeyCode::CtrlEnter
                                    } else if shift {
                                        KeyCode::ShiftEnter
                                    } else {
                                        KeyCode::Enter
                                    }
                                }
                                27 => KeyCode::Escape,
                                127 => {
                                    if ctrl {
                                        KeyCode::CtrlBackspace
                                    } else if shift {
                                        KeyCode::ShiftBackspace
                                    } else {
                                        KeyCode::Backspace
                                    }
                                }
                                57386 => KeyCode::F11,
                                57387 => KeyCode::F12,
                                _ => {
                                    if let Some(ch) = char::from_u32(codepoint) {
                                        if ctrl && shift {
                                            KeyCode::CtrlShift(ch.to_ascii_lowercase())
                                        } else if ctrl {
                                            KeyCode::Ctrl(ch.to_ascii_lowercase())
                                        } else if shift && ch.is_ascii_alphabetic() {
                                            KeyCode::Char(ch.to_ascii_uppercase())
                                        } else {
                                            KeyCode::Char(ch)
                                        }
                                    } else {
                                        KeyCode::Ignore
                                    }
                                }
                            };

                            return Some((KeyEvent { code, is_press }, total_len));
                        }
                        _ => KeyCode::Ignore,
                    };

                    return Some((
                        KeyEvent {
                            code,
                            is_press: true,
                        },
                        total_len,
                    ));
                } else {
                    // Sequence is incomplete if buffer is short
                    if bytes.len() < 16 {
                        return None;
                    }
                    // Consume the malformed/unterminated CSI prefix so it does not fall through
                    // to the legacy Alt handler (`ESC + '['`).
                    return Some((
                        KeyEvent {
                            code: KeyCode::Ignore,
                            is_press: true,
                        },
                        2,
                    ));
                }
            }

            // SS3 sequences: \x1bO<key>
            if bytes[1] == b'O' {
                if bytes.len() < 3 {
                    return None;
                }
                let code = match bytes[2] {
                    b'A' => KeyCode::Up,
                    b'B' => KeyCode::Down,
                    b'C' => KeyCode::Right,
                    b'D' => KeyCode::Left,
                    b'H' => KeyCode::Home,
                    b'F' => KeyCode::End,
                    b'a' => KeyCode::CtrlUp,
                    b'b' => KeyCode::CtrlDown,
                    b'c' => KeyCode::CtrlRight,
                    b'd' => KeyCode::CtrlLeft,
                    _ => KeyCode::Ignore,
                };
                return Some((
                    KeyEvent {
                        code,
                        is_press: true,
                    },
                    3,
                ));
            }

            // Legacy Alt encoding: ESC followed by a printable ASCII character, except the
            // introducers/terminator of OSC, DCS, APC, PM, SOS replies from the terminal
            // (and ESC followed by a control byte: Alt+Ctrl+letter, Alt+Enter/Tab/Backspace)
            let alt_key = |ev| KeyCode::ModKey {
                ev,
                shift: false,
                ctrl: false,
                alt: true,
                logo: false,
            };
            let legacy_alt = match bytes[1] {
                b if (0x20..=0x7e).contains(&b) && !b"]P_^X\\".contains(&b) => {
                    Some(KeyCode::ModChar {
                        ch: b as char,
                        shift: false,
                        ctrl: false,
                        alt: true,
                        logo: false,
                    })
                }
                b'\r' => Some(alt_key(28)),
                b'\t' => Some(alt_key(15)),
                0x7f => Some(alt_key(14)),
                b @ 1..=26 => Some(KeyCode::ModChar {
                    ch: (b + b'a' - 1) as char,
                    shift: false,
                    ctrl: true,
                    alt: true,
                    logo: false,
                }),
                _ => None,
            };
            if let Some(code) = legacy_alt {
                return Some((
                    KeyEvent {
                        code,
                        is_press: true,
                    },
                    2,
                ));
            }

            // Standalone escape or unrecognized escape
            return Some((
                KeyEvent {
                    code: KeyCode::Escape,
                    is_press: true,
                },
                1,
            ));
        }

        // Single byte control characters
        match bytes[0] {
            b'\r' | b'\n' => Some((
                KeyEvent {
                    code: KeyCode::Enter,
                    is_press: true,
                },
                1,
            )),
            b'\t' => Some((
                KeyEvent {
                    code: KeyCode::Tab,
                    is_press: true,
                },
                1,
            )),
            0x7f | 0x08 => Some((
                KeyEvent {
                    code: KeyCode::Backspace,
                    is_press: true,
                },
                1,
            )),
            1..=26 => {
                // Ctrl+A (1) through Ctrl+Z (26)
                let c = (bytes[0] + b'a' - 1) as char;
                Some((
                    KeyEvent {
                        code: KeyCode::Ctrl(c),
                        is_press: true,
                    },
                    1,
                ))
            }
            _ => {
                // UTF-8 character (at most 4 bytes for the first codepoint)
                let head = &bytes[..bytes.len().min(4)];
                let valid_str = match std::str::from_utf8(head) {
                    Ok(s) => s,
                    Err(e) if e.valid_up_to() > 0 => {
                        std::str::from_utf8(&head[..e.valid_up_to()]).ok()?
                    }
                    Err(e) if e.error_len().is_some() => {
                        // Invalid UTF-8 byte sequence: consume 1 byte immediately so valid
                        // subsequent keystrokes cannot stall behind corrupt bytes.
                        return Some((
                            KeyEvent {
                                code: KeyCode::Ignore,
                                is_press: true,
                            },
                            1,
                        ));
                    }
                    Err(_) => return None,
                };
                let ch = valid_str.chars().next()?;
                Some((
                    KeyEvent {
                        code: KeyCode::Char(ch),
                        is_press: true,
                    },
                    ch.len_utf8(),
                ))
            }
        }
    }
}
