//! Fuzz public webhook body parsing for every supported content type.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let kind = data.first().copied().unwrap_or(0);
    let body = if data.is_empty() { data } else { &data[1..] };
    let content_type = match kind % 6 {
        0 => None,
        1 => Some("application/json"),
        2 => Some("application/problem+json; charset=utf-8"),
        3 => Some("application/x-www-form-urlencoded"),
        4 => Some("text/plain; charset=utf-8"),
        _ => Some("application/octet-stream"),
    };
    let _ = ironpipe_server::parse_webhook_body_for_fuzz(content_type, body);
});
