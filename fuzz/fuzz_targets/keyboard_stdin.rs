#![no_main]

use libfuzzer_sys::fuzz_target;
use termway::protocol::KeyboardParser;

fuzz_target!(|data: &[u8]| {
    let mut rest = data;
    while let Some((_, consumed)) = KeyboardParser::parse(rest) {
        if consumed == 0 || consumed > rest.len() {
            break;
        }
        rest = &rest[consumed..];
    }
});
