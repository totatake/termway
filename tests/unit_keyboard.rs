use termway::protocol::{KeyCode, KeyboardParser};

#[test]
fn test_keyboard_characters() {
    let (ev, len) = KeyboardParser::parse(b"hello").expect("parse char");
    assert_eq!(len, 1);
    assert_eq!(ev.code, KeyCode::Char('h'));

    let (ev, len) = KeyboardParser::parse("あ".as_bytes()).expect("parse utf8");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::Char('あ'));
}

#[test]
fn test_keyboard_arrow_keys() {
    let (ev, len) = KeyboardParser::parse(b"\x1b[A").expect("parse Up");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::Up);

    let (ev, len) = KeyboardParser::parse(b"\x1b[B").expect("parse Down");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::Down);

    let (ev, len) = KeyboardParser::parse(b"\x1b[C").expect("parse Right");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::Right);

    let (ev, len) = KeyboardParser::parse(b"\x1b[D").expect("parse Left");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::Left);
}

#[test]
fn test_keyboard_special_keys() {
    let (ev, len) = KeyboardParser::parse(b"\r").expect("parse Enter");
    assert_eq!(len, 1);
    assert_eq!(ev.code, KeyCode::Enter);

    let (ev, len) = KeyboardParser::parse(b"\x1b").expect("parse Esc");
    assert_eq!(len, 1);
    assert_eq!(ev.code, KeyCode::Escape);

    let (ev, len) = KeyboardParser::parse(&[0x03]).expect("parse Ctrl+C");
    assert_eq!(len, 1);
    assert_eq!(ev.code, KeyCode::Ctrl('c'));

    let (ev, len) = KeyboardParser::parse(&[0x16]).expect("parse Ctrl+V");
    assert_eq!(len, 1);
    assert_eq!(ev.code, KeyCode::Ctrl('v'));

    let (ev, len) = KeyboardParser::parse(b"\x1b[24~").expect("parse F12");
    assert_eq!(len, 5);
    assert_eq!(ev.code, KeyCode::F12);
}

#[test]
fn test_keyboard_modified_arrow_and_selection_keys() {
    // Shift + Arrows (xterm CSI 1;2<A/B/C/D>)
    let (ev, len) = KeyboardParser::parse(b"\x1b[1;2A").expect("parse Shift+Up");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftUp);

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;2B").expect("parse Shift+Down");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftDown);

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;2C").expect("parse Shift+Right");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftRight);

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;2D").expect("parse Shift+Left");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftLeft);

    // Shift + Home / End
    let (ev, len) = KeyboardParser::parse(b"\x1b[1;2H").expect("parse Shift+Home");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftHome);

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;2F").expect("parse Shift+End");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftEnd);

    // Shift + Tab (BackTab: \x1b[Z)
    let (ev, len) = KeyboardParser::parse(b"\x1b[Z").expect("parse Shift+Tab");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::ShiftTab);

    // Ctrl + Arrows (xterm CSI 1;5<A/B/C/D>)
    let (ev, len) = KeyboardParser::parse(b"\x1b[1;5C").expect("parse Ctrl+Right");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::CtrlRight);

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;5D").expect("parse Ctrl+Left");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::CtrlLeft);

    // Ctrl + Shift + Arrows (xterm CSI 1;6<A/B/C/D>)
    let (ev, len) = KeyboardParser::parse(b"\x1b[1;6C").expect("parse Ctrl+Shift+Right");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::CtrlShiftRight);

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;6D").expect("parse Ctrl+Shift+Left");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::CtrlShiftLeft);

    // Shift modified tilde keys
    let (ev, len) = KeyboardParser::parse(b"\x1b[3;2~").expect("parse Shift+Delete");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftDelete);

    let (ev, len) = KeyboardParser::parse(b"\x1b[5;2~").expect("parse Shift+PageUp");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftPageUp);

    let (ev, len) = KeyboardParser::parse(b"\x1b[6;2~").expect("parse Shift+PageDown");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::ShiftPageDown);

    // rxvt shifted arrow keys
    let (ev, len) = KeyboardParser::parse(b"\x1b[a").expect("parse rxvt Shift+Up");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::ShiftUp);

    let (ev, len) = KeyboardParser::parse(b"\x1b[d").expect("parse rxvt Shift+Left");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::ShiftLeft);

    // Unrecognized CSI sequence consumed gracefully without residue
    let (ev, len) = KeyboardParser::parse(b"\x1b[?2004h").expect("parse unrecognized CSI");
    assert_eq!(len, 8);
    assert_eq!(ev.code, KeyCode::Ignore);

    // Incomplete escape sequence waits for more bytes
    assert!(KeyboardParser::parse(b"\x1b[1;").is_none());
}

#[test]
fn test_keyboard_japanese_utf8_and_partial_sequences() {
    let text = "日本語テスト";
    let mut buf = text.as_bytes().to_vec();
    // Append an incomplete trailing UTF-8 byte (e.g., first byte of 'あ' = 0xE3)
    buf.push(0xE3);

    let mut parsed_chars = Vec::new();
    while let Some((ev, consumed)) = KeyboardParser::parse(&buf) {
        if let KeyCode::Char(c) = ev.code {
            parsed_chars.push(c);
        }
        buf.drain(..consumed);
    }

    let result: String = parsed_chars.into_iter().collect();
    assert_eq!(result, "日本語テスト");
    // Only the incomplete 1-byte prefix of 'あ' remains waiting for the next read
    assert_eq!(buf, vec![0xE3]);

    // Once the remaining 2 bytes of 'あ' (0x81, 0x82) arrive, it parses cleanly
    buf.extend_from_slice(&[0x81, 0x82]);
    let (ev, consumed) = KeyboardParser::parse(&buf).expect("parse completed 'あ'");
    assert_eq!(consumed, 3);
    assert_eq!(ev.code, KeyCode::Char('あ'));
}

#[test]
fn test_kitty_keyboard_protocol() {
    use termway::compositor::input::map_keycode_to_evdev;

    // Ctrl+Tab (\x1b[9;5u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[9;5u").expect("parse Ctrl+Tab");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::CtrlTab);
    assert!(ev.is_press);
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Ctrl+Tab");
    assert_eq!(sc, 15);
    assert!(!shift);
    assert!(ctrl);

    // Ctrl+Shift+Tab (\x1b[9;6u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[9;6u").expect("parse Ctrl+Shift+Tab");
    assert_eq!(len, 6);
    assert_eq!(ev.code, KeyCode::CtrlShiftTab);
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Ctrl+Shift+Tab");
    assert_eq!(sc, 15);
    assert!(shift);
    assert!(ctrl);

    // Shift+Enter (\x1b[13;2u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[13;2u").expect("parse Shift+Enter");
    assert_eq!(len, 7);
    assert_eq!(ev.code, KeyCode::ShiftEnter);
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Shift+Enter");
    assert_eq!(sc, 28);
    assert!(shift);
    assert!(!ctrl);

    // Ctrl+Enter (\x1b[13;5u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[13;5u").expect("parse Ctrl+Enter");
    assert_eq!(len, 7);
    assert_eq!(ev.code, KeyCode::CtrlEnter);
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Ctrl+Enter");
    assert_eq!(sc, 28);
    assert!(!shift);
    assert!(ctrl);

    // Ctrl+Shift+P (\x1b[112;6u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[112;6u").expect("parse Ctrl+Shift+P");
    assert_eq!(len, 8);
    assert_eq!(ev.code, KeyCode::CtrlShift('p'));
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Ctrl+Shift+P");
    assert_eq!(sc, 25); // KEY_P
    assert!(shift);
    assert!(ctrl);

    // Ctrl+; (\x1b[59;5u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[59;5u").expect("parse Ctrl+;");
    assert_eq!(len, 7);
    assert_eq!(ev.code, KeyCode::Ctrl(';'));
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Ctrl+;");
    assert_eq!(sc, 39); // KEY_SEMICOLON
    assert!(!shift);
    assert!(ctrl);

    // Ctrl+/ (\x1b[47;5u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[47;5u").expect("parse Ctrl+/");
    assert_eq!(len, 7);
    assert_eq!(ev.code, KeyCode::Ctrl('/'));
    let (sc, shift, ctrl) = map_keycode_to_evdev(ev.code).expect("map Ctrl+/");
    assert_eq!(sc, 53); // KEY_SLASH
    assert!(!shift);
    assert!(ctrl);

    // Release event with event_type = 3 (\x1b[112;6:3u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[112;6:3u").expect("parse release");
    assert_eq!(len, 10);
    assert_eq!(ev.code, KeyCode::CtrlShift('p'));
    assert!(!ev.is_press);
}

#[test]
fn test_alt_super_modifiers_and_legacy_alt() {
    use termway::compositor::input::map_keycode_to_evdev;

    // Kitty CSI u: Super+q (\x1b[113;9u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[113;9u").expect("parse Super+q");
    assert_eq!(len, 8);
    assert!(ev.is_press);
    assert_eq!(
        ev.code,
        KeyCode::ModChar {
            ch: 'q',
            shift: false,
            ctrl: false,
            alt: false,
            logo: true,
        }
    );
    assert_eq!(map_keycode_to_evdev(ev.code), Some((16, false, false)));

    // Kitty CSI u: Alt+Super+a release (\x1b[97;11:3u)
    let (ev, len) = KeyboardParser::parse(b"\x1b[97;11:3u").expect("parse Alt+Super+a release");
    assert_eq!(len, 10);
    assert!(!ev.is_press);
    assert_eq!(
        ev.code,
        KeyCode::ModChar {
            ch: 'a',
            shift: false,
            ctrl: false,
            alt: true,
            logo: true,
        }
    );

    // Kitty CSI u special keys with Alt/Super, including F11/F12 (57386/57387)
    let (ev, len) = KeyboardParser::parse(b"\x1b[9;3u").expect("parse Alt+Tab");
    assert_eq!(len, 6);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 15,
            shift: false,
            ctrl: false,
            alt: true,
            logo: false
        }
    );

    let (ev, len) = KeyboardParser::parse(b"\x1b[13;9u").expect("parse Super+Enter");
    assert_eq!(len, 7);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 28,
            shift: false,
            ctrl: false,
            alt: false,
            logo: true
        }
    );

    let (ev, len) = KeyboardParser::parse(b"\x1b[57386;3u").expect("parse Alt+F11");
    assert_eq!(len, 10);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 87,
            shift: false,
            ctrl: false,
            alt: true,
            logo: false
        }
    );

    let (ev, len) = KeyboardParser::parse(b"\x1b[57387;9u").expect("parse Super+F12");
    assert_eq!(len, 10);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 88,
            shift: false,
            ctrl: false,
            alt: false,
            logo: true
        }
    );

    // CSI 1;<mods>[:<event_type>] navigation/function keys
    let (ev, len) = KeyboardParser::parse(b"\x1b[1;9A").expect("parse Super+Up");
    assert_eq!(len, 6);
    assert!(ev.is_press);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 103,
            shift: false,
            ctrl: false,
            alt: false,
            logo: true
        }
    );

    let (ev, len) = KeyboardParser::parse(b"\x1b[1;3:3P").expect("parse Alt+F1 release");
    assert_eq!(len, 8);
    assert!(!ev.is_press);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 59,
            shift: false,
            ctrl: false,
            alt: true,
            logo: false
        }
    );

    // CSI <num>;<mods> ~ with Alt/Super
    let (ev, len) = KeyboardParser::parse(b"\x1b[15;3~").expect("parse Alt+F5");
    assert_eq!(len, 7);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 63,
            shift: false,
            ctrl: false,
            alt: true,
            logo: false
        }
    );

    // Legacy ESC+char Alt sequences
    let (ev, len) = KeyboardParser::parse(b"\x1bx").expect("parse legacy Alt+x");
    assert_eq!(len, 2);
    assert_eq!(
        ev.code,
        KeyCode::ModChar {
            ch: 'x',
            shift: false,
            ctrl: false,
            alt: true,
            logo: false
        }
    );

    let (ev, len) = KeyboardParser::parse(b"\x1b\x03").expect("parse legacy Ctrl+Alt+c");
    assert_eq!(len, 2);
    assert_eq!(
        ev.code,
        KeyCode::ModChar {
            ch: 'c',
            shift: false,
            ctrl: true,
            alt: true,
            logo: false
        }
    );

    let (ev, len) = KeyboardParser::parse(b"\x1b\r").expect("parse legacy Alt+Enter");
    assert_eq!(len, 2);
    assert_eq!(
        ev.code,
        KeyCode::ModKey {
            ev: 28,
            shift: false,
            ctrl: false,
            alt: true,
            logo: false
        }
    );

    // Terminal reply introducers must NOT be parsed as legacy Alt+char
    for seq in [b"\x1b]".as_slice(), b"\x1bP", b"\x1b\\"] {
        let (ev, len) = KeyboardParser::parse(seq).expect("parse escape fallback");
        assert_eq!(len, 1);
        assert_eq!(ev.code, KeyCode::Escape);
    }

    // Unterminated CSI >= 16 bytes must NOT fall through to legacy Alt+'['
    let (ev, len) =
        KeyboardParser::parse(b"\x1b[1234567890123456").expect("consume unterminated CSI");
    assert_eq!(len, 2);
    assert_eq!(ev.code, KeyCode::Ignore);
}

#[test]
fn test_invalid_utf8_lead_byte_recovers_immediately() {
    // Lone continuation bytes, 0xFF, and overlong 0xC0 must consume 1 byte as Ignore
    // immediately so following keystrokes never stall.
    for &(input, expected_char) in &[
        (b"\x80a".as_slice(), 'a'),
        (b"\xffb".as_slice(), 'b'),
        (b"\xc0c".as_slice(), 'c'),
    ] {
        let (ev1, len1) = KeyboardParser::parse(input).expect("discard invalid UTF-8 byte");
        assert_eq!(len1, 1);
        assert_eq!(ev1.code, KeyCode::Ignore);

        let (ev2, len2) = KeyboardParser::parse(&input[len1..]).expect("parse trailing ASCII");
        assert_eq!(len2, 1);
        assert_eq!(ev2.code, KeyCode::Char(expected_char));
    }

    // Genuinely incomplete valid 3-byte Japanese UTF-8 sequence ("あ" = E3 81 82)
    // must still return None until the 3rd byte arrives.
    let full = "あ".as_bytes();
    assert_eq!(KeyboardParser::parse(&full[..2]), None);
    let (ev, len) = KeyboardParser::parse(full).expect("parse complete UTF-8");
    assert_eq!(len, 3);
    assert_eq!(ev.code, KeyCode::Char('あ'));
}

#[test]
fn test_malformed_csi_recovers_and_preserves_following_escape() {
    // Second ESC interrupting an incomplete CSI discards the broken prefix cleanly.
    let buf = b"\x1b[\x1b[A";
    let (ev1, len1) = KeyboardParser::parse(buf).expect("discard broken CSI prefix");
    assert_eq!(len1, 2);
    assert_eq!(ev1.code, KeyCode::Ignore);
    let (ev2, len2) = KeyboardParser::parse(&buf[len1..]).expect("parse Up arrow");
    assert_eq!(len2, 3);
    assert_eq!(ev2.code, KeyCode::Up);

    // High byte inside CSI discards CSI prefix + high byte, then parses 'a'.
    let buf2 = b"\x1b[\xffa";
    let (ev1, len1) = KeyboardParser::parse(buf2).expect("discard broken CSI");
    assert_eq!(len1, 2);
    assert_eq!(ev1.code, KeyCode::Ignore);
    let (ev2, len2) = KeyboardParser::parse(&buf2[len1..]).expect("discard invalid byte");
    assert_eq!(len2, 1);
    assert_eq!(ev2.code, KeyCode::Ignore);
    let (ev3, len3) = KeyboardParser::parse(&buf2[len1 + len2..]).expect("parse 'a'");
    assert_eq!(len3, 1);
    assert_eq!(ev3.code, KeyCode::Char('a'));

    // Stray DA1/DA2 responses ending in 'c' with params must be ignored, not ShiftRight.
    for da in [b"\x1b[?62;4c".as_slice(), b"\x1b[>1;10;0c".as_slice()] {
        let (ev, len) = KeyboardParser::parse(da).expect("consume stray DA");
        assert_eq!(len, da.len());
        assert_eq!(ev.code, KeyCode::Ignore);
    }
}

/// Key sequence as kitty writes it: without modifiers the parameter is omitted, and so is the
/// number 1 of the letter forms.
fn csi(number: u32, final_byte: char, bits: u32) -> String {
    match (number, bits) {
        (1, 0) if final_byte.is_ascii_uppercase() => format!("\x1b[{final_byte}"),
        (_, 0) => format!("\x1b[{number}{final_byte}"),
        _ => format!("\x1b[{number};{}{final_byte}", bits + 1),
    }
}

fn parse_whole(seq: &str) -> (KeyCode, bool) {
    let (ev, len) = KeyboardParser::parse(seq.as_bytes()).expect("parse sequence");
    assert_eq!(len, seq.len(), "bytes consumed for {seq:?}");
    (ev.code, ev.is_press)
}

/// Caps Lock (64), Num Lock (128) and both do not change the key, with every combination of
/// Shift, Alt, Ctrl and Super.
fn assert_locks_ignored(number: u32, final_byte: char) {
    for bits in 0..16 {
        let unlocked = parse_whole(&csi(number, final_byte, bits));
        for lock in [64, 128, 64 | 128] {
            let seq = csi(number, final_byte, bits | lock);
            assert_eq!(parse_whole(&seq), unlocked, "{seq:?}");
        }
    }
}

/// With Alt and/or Super the key is its evdev code with every active modifier.
fn assert_alt_super_key(number: u32, final_byte: char, ev: u32) {
    for bits in (0..16).filter(|bits| bits & (2 | 8) != 0) {
        let code = KeyCode::ModKey {
            ev,
            shift: bits & 1 != 0,
            ctrl: bits & 4 != 0,
            alt: bits & 2 != 0,
            logo: bits & 8 != 0,
        };
        let seq = csi(number, final_byte, bits);
        assert_eq!(parse_whole(&seq), (code, true), "{seq:?}");
    }
}

#[test]
fn test_alt_super_keys_keep_their_evdev_code() {
    for (final_byte, ev) in [
        ('A', 103),
        ('B', 108),
        ('C', 106),
        ('D', 105),
        ('H', 102),
        ('F', 107),
        ('P', 59),
        ('Q', 60),
        ('R', 61),
        ('S', 62),
    ] {
        assert_alt_super_key(1, final_byte, ev);
    }
    for (number, ev) in [
        (1, 102),
        (2, 110),
        (3, 111),
        (4, 107),
        (5, 104),
        (6, 109),
        (7, 102),
        (8, 107),
        (15, 63),
        (17, 64),
        (18, 65),
        (19, 66),
        (20, 67),
        (21, 68),
        (23, 87),
        (24, 88),
    ] {
        assert_alt_super_key(number, '~', ev);
    }
}

#[test]
fn test_lock_bits_do_not_change_arrows_home_and_end() {
    use KeyCode::*;

    // Expected codes: alone, Shift (1), Ctrl (4), Ctrl+Shift (5)
    for (final_byte, expected) in [
        ('A', [Up, ShiftUp, CtrlUp, CtrlShiftUp]),
        ('B', [Down, ShiftDown, CtrlDown, CtrlShiftDown]),
        ('C', [Right, ShiftRight, CtrlRight, CtrlShiftRight]),
        ('D', [Left, ShiftLeft, CtrlLeft, CtrlShiftLeft]),
        ('H', [Home, ShiftHome, CtrlHome, CtrlShiftHome]),
        ('F', [End, ShiftEnd, CtrlEnd, CtrlShiftEnd]),
    ] {
        for (bits, code) in [0, 1, 4, 5].into_iter().zip(expected) {
            assert_eq!(parse_whole(&csi(1, final_byte, bits)), (code, true));
        }
        assert_locks_ignored(1, final_byte);
    }
}

#[test]
fn test_lock_bits_do_not_change_tilde_keys() {
    use KeyCode::*;

    // Expected codes: alone, Shift (1), Ctrl (4), Ctrl+Shift (5)
    for (number, expected) in [
        (1, [Home, ShiftHome, CtrlHome, CtrlShiftHome]),
        (2, [Ignore, Ignore, Ignore, Ignore]),
        (3, [Delete, ShiftDelete, Ignore, Ignore]),
        (4, [End, ShiftEnd, CtrlEnd, CtrlShiftEnd]),
        (5, [PageUp, ShiftPageUp, PageUp, Ignore]),
        (6, [PageDown, ShiftPageDown, PageDown, Ignore]),
        (23, [F11, F11, F11, F11]),
        (24, [F12, F12, F12, F12]),
    ] {
        for (bits, code) in [0, 1, 4, 5].into_iter().zip(expected) {
            let seq = csi(number, '~', bits);
            assert_eq!(parse_whole(&seq), (code, true), "{seq:?}");
        }
    }
    for number in 1..=24 {
        assert_locks_ignored(number, '~');
    }
}

#[test]
fn test_keypad_keys_match_the_main_keys() {
    for (keypad, number, final_byte) in [
        (57414, 13, 'u'), // Enter
        (57417, 1, 'D'),  // Left
        (57418, 1, 'C'),  // Right
        (57419, 1, 'A'),  // Up
        (57420, 1, 'B'),  // Down
        (57421, 5, '~'),  // Page Up
        (57422, 6, '~'),  // Page Down
        (57423, 1, 'H'),  // Home
        (57424, 1, 'F'),  // End
        (57425, 2, '~'),  // Insert
        (57426, 3, '~'),  // Delete
    ] {
        for bits in 0..16 {
            let main = parse_whole(&csi(number, final_byte, bits));
            let seq = csi(keypad, 'u', bits);
            assert_eq!(parse_whole(&seq), main, "{seq:?}");
        }
        assert_locks_ignored(keypad, 'u');
    }

    assert_eq!(parse_whole("\x1b[57414u"), (KeyCode::Enter, true));
    assert_eq!(parse_whole("\x1b[57420u"), (KeyCode::Down, true));
    assert_eq!(parse_whole("\x1b[57420;130u"), (KeyCode::ShiftDown, true));
    assert_eq!(parse_whole("\x1b[57426;129u"), (KeyCode::Delete, true));
    // Insert has no KeyCode: ignored like the main key, never typed as text
    assert_eq!(parse_whole("\x1b[57425u"), (KeyCode::Ignore, true));
    // A release stays a release
    assert_eq!(parse_whole("\x1b[57420;1:3u"), (KeyCode::Down, false));
}

#[test]
fn test_numeric_modifiers_keep_the_other_sequences() {
    // F11 and F12 accept any modifier except Alt and Super
    assert_eq!(parse_whole("\x1b[24;5~").0, KeyCode::F12);
    assert_eq!(parse_whole("\x1b[23;6~").0, KeyCode::F11);
    // Ctrl+Space and Ctrl+Q with Num Lock
    assert_eq!(parse_whole("\x1b[32;133u").0, KeyCode::Ctrl(' '));
    assert_eq!(parse_whole("\x1b[113;133u").0, KeyCode::Ctrl('q'));
    // BackTab ignores its parameters
    assert_eq!(parse_whole("\x1b[1;5Z").0, KeyCode::ShiftTab);
    // An explicit "no modifiers" parameter
    assert_eq!(parse_whole("\x1b[6;1~").0, KeyCode::PageDown);
    // Keypad 5 without Num Lock, F1, cell size reply, xterm modifyOtherKeys, stray paste end
    for seq in [
        "\x1b[E",
        "\x1b[1;129E",
        "\x1b[1;129P",
        "\x1b[6;20;10t",
        "\x1b[27;5;13~",
        "\x1b[201~",
    ] {
        assert_eq!(parse_whole(seq).0, KeyCode::Ignore, "{seq:?}");
    }
    // Only `CSI u` has a third field, the text of the key: anything else is not a key
    for seq in [
        "\x1b[24;5;7~",
        "\x1b[3;1;9~",
        "\x1b[3;3;9~",
        "\x1b[1;3;5R",
        "\x1b[1;2;5A",
    ] {
        assert_eq!(parse_whole(seq).0, KeyCode::Ignore, "{seq:?}");
    }
    assert_eq!(parse_whole("\x1b[97;5;97u").0, KeyCode::Ctrl('a'));
    assert_eq!(parse_whole("\x1b[57426;1;97u").0, KeyCode::Delete);
}
