//! Fuzz the `{{ }}` template parser.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = ironpipe_script::parse_template_for_fuzz(text);
    }
});
