//! Fuzz the cURL command parser used by `/api/import/curl`.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = ironpipe_nodes::import_curl(text);
    }
});
