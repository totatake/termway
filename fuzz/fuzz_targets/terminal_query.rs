#![no_main]

use libfuzzer_sys::fuzz_target;
use termway::terminal::{sanitize_terminal_text, str_column_width, truncate_to_column_width};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let sanitized = sanitize_terminal_text(text);
        let _ = str_column_width(&sanitized);
        let _ = truncate_to_column_width(&sanitized, 16);
    }
});
