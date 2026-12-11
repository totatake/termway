#![no_main]

use libfuzzer_sys::fuzz_target;
use termway::session::secret_bridge::{is_allowed_secret_call, Message};

fuzz_target!(|data: &[u8]| {
    if let Ok(msg) = Message::decode(data) {
        let _ = msg.body_string_array();
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let mut parts = text.splitn(3, '\0');
        let path = parts.next().unwrap_or("");
        let iface = parts.next().unwrap_or("");
        let member = parts.next().unwrap_or("");
        let _ = is_allowed_secret_call(path, iface, member);
    }
});
