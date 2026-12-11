#![no_main]

use libfuzzer_sys::fuzz_target;
use termway::protocol::SgrMouseParser;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let mut rest = text;
        while let Some((_, consumed)) = SgrMouseParser::parse(rest) {
            if consumed == 0 || consumed > rest.len() {
                break;
            }
            rest = &rest[consumed..];
        }
    }
});
