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

/// kitty reports Caps Lock (64) and Num Lock (128) as modifiers of the keys that do not produce
/// text. A lock never selects another key, so its bit is dropped before the comparison.
const LOCK_BITS: u32 = 64 | 128;

/// Translates a keypad key that does not produce text (kitty reports it as `CSI <codepoint> u`) to
/// the `CSI <number> <terminator>` of the equivalent main key. Other keys are returned unchanged.
fn keypad_main_key(key: (u32, u8)) -> (u32, u8) {
    match key {
        (57414, b'u') => (13, b'u'), // Enter
        (57417, b'u') => (1, b'D'),  // Left
        (57418, b'u') => (1, b'C'),  // Right
        (57419, b'u') => (1, b'A'),  // Up
        (57420, b'u') => (1, b'B'),  // Down
        (57421, b'u') => (5, b'~'),  // Page Up
        (57422, b'u') => (6, b'~'),  // Page Down
        (57423, b'u') => (1, b'H'),  // Home
        (57424, b'u') => (1, b'F'),  // End
        (57425, b'u') => (2, b'~'),  // Insert
        (57426, b'u') => (3, b'~'),  // Delete
        _ => key,
    }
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
                    let params = std::str::from_utf8(&bytes[2..term_idx]).unwrap_or("");
                    let total_len = term_idx + 1;

                    // Key sequences: CSI <number> [; <modifiers> [: <event_type>]] <terminator>
                    let mut fields = params.split(';');
                    let number: u32 = fields.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                    let (number, term_char) = keypad_main_key((number, bytes[term_idx]));
                    let mut mod_parts = fields.next().unwrap_or("1").split(':');
                    // Only `CSI u` has a third field (the text of the key): any other sequence
                    // with more than two fields is not a key
                    if bytes[term_idx] != b'u' && fields.next().is_some() {
                        return Some((
                            KeyEvent {
                                code: KeyCode::Ignore,
                                is_press: true,
                            },
                            total_len,
                        ));
                    }
                    let mods: u32 = mod_parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
                    let event_type: u32 =
                        mod_parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
                    let is_press = event_type != 3;
                    let bits = mods.saturating_sub(1) & !LOCK_BITS;
                    let shift = bits & 1 != 0;
                    let alt = bits & 2 != 0;
                    let ctrl = bits & 4 != 0;
                    let logo = bits & 8 != 0;
                    let mod_key = |ev| KeyCode::ModKey {
                        ev,
                        shift,
                        ctrl,
                        alt,
                        logo,
                    };

                    // Navigation keys with Alt/Super: CSI 1;<modifiers>[:<event_type>] A/B/C/D/H/F/P/Q/R/S
                    if number == 1 && (alt || logo) {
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
                        if let Some(ev) = ev {
                            return Some((
                                KeyEvent {
                                    code: mod_key(ev),
                                    is_press,
                                },
                                total_len,
                            ));
                        }
                    }

                    let code = match term_char {
                        b'A' => match bits {
                            1 => KeyCode::ShiftUp,
                            4 => KeyCode::CtrlUp,
                            5 => KeyCode::CtrlShiftUp,
                            _ => KeyCode::Up,
                        },
                        b'B' => match bits {
                            1 => KeyCode::ShiftDown,
                            4 => KeyCode::CtrlDown,
                            5 => KeyCode::CtrlShiftDown,
                            _ => KeyCode::Down,
                        },
                        b'C' => match bits {
                            1 => KeyCode::ShiftRight,
                            4 => KeyCode::CtrlRight,
                            5 => KeyCode::CtrlShiftRight,
                            _ => KeyCode::Right,
                        },
                        b'D' => match bits {
                            1 => KeyCode::ShiftLeft,
                            4 => KeyCode::CtrlLeft,
                            5 => KeyCode::CtrlShiftLeft,
                            _ => KeyCode::Left,
                        },
                        b'H' => match bits {
                            1 => KeyCode::ShiftHome,
                            4 => KeyCode::CtrlHome,
                            5 => KeyCode::CtrlShiftHome,
                            _ => KeyCode::Home,
                        },
                        b'F' => match bits {
                            1 => KeyCode::ShiftEnd,
                            4 => KeyCode::CtrlEnd,
                            5 => KeyCode::CtrlShiftEnd,
                            _ => KeyCode::End,
                        },
                        b'Z' => KeyCode::ShiftTab,
                        // rxvt shifted cursor keys (only without params so stray DA replies are ignored)
                        b'a' if params.is_empty() => KeyCode::ShiftUp,
                        b'b' if params.is_empty() => KeyCode::ShiftDown,
                        b'c' if params.is_empty() => KeyCode::ShiftRight,
                        b'd' if params.is_empty() => KeyCode::ShiftLeft,
                        b'~' => {
                            let tilde_ev = match number {
                                1 | 7 => Some(102),
                                2 => Some(110),
                                3 => Some(111),
                                4 | 8 => Some(107),
                                5 => Some(104),
                                6 => Some(109),
                                15 => Some(63),
                                17 => Some(64),
                                18 => Some(65),
                                19 => Some(66),
                                20 => Some(67),
                                21 => Some(68),
                                23 => Some(87),
                                24 => Some(88),
                                _ => None,
                            };
                            // Function/editing keys with Alt/Super: CSI <number>;<modifiers> ~
                            if let (Some(ev), true) = (tilde_ev, alt || logo) {
                                mod_key(ev)
                            } else {
                                match (number, bits) {
                                    (1, 0) => KeyCode::Home,
                                    (3, 0) => KeyCode::Delete,
                                    (4, 0) => KeyCode::End,
                                    (5, 0) => KeyCode::PageUp,
                                    (6, 0) => KeyCode::PageDown,
                                    (1, 1) => KeyCode::ShiftHome,
                                    (3, 1) => KeyCode::ShiftDelete,
                                    (4, 1) => KeyCode::ShiftEnd,
                                    (5, 1) => KeyCode::ShiftPageUp,
                                    (6, 1) => KeyCode::ShiftPageDown,
                                    (1, 4) => KeyCode::CtrlHome,
                                    (4, 4) => KeyCode::CtrlEnd,
                                    (5, 4) => KeyCode::PageUp,
                                    (6, 4) => KeyCode::PageDown,
                                    (1, 5) => KeyCode::CtrlShiftHome,
                                    (4, 5) => KeyCode::CtrlShiftEnd,
                                    (23, _) => KeyCode::F11,
                                    (24, _) => KeyCode::F12,
                                    _ => KeyCode::Ignore,
                                }
                            }
                        }
                        // Kitty Keyboard Protocol keys with Alt/Super
                        b'u' if alt || logo => match number {
                            9 => mod_key(15),
                            13 => mod_key(28),
                            27 => mod_key(1),
                            127 => mod_key(14),
                            57386 => mod_key(87),
                            57387 => mod_key(88),
                            _ => match char::from_u32(number) {
                                Some(ch) => KeyCode::ModChar {
                                    ch,
                                    shift,
                                    ctrl,
                                    alt,
                                    logo,
                                },
                                None => KeyCode::Ignore,
                            },
                        },
                        b'u' => {
                            // Kitty Keyboard Protocol: CSI <codepoint> [; <modifiers> [: <event_type>]] u
                            match number {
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
                                    if let Some(ch) = char::from_u32(number) {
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
                            }
                        }
                        _ => KeyCode::Ignore,
                    };

                    return Some((KeyEvent { code, is_press }, total_len));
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
