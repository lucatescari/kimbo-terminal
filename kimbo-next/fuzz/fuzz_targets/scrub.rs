//! Arbitrary output with a made-up identity spliced in at random offsets,
//! scrubbed as `vt-record scrub` does. No panic, the byte length of every
//! frame kept, and either the self-check fails (the CLI writes nothing) or
//! an independent replay of the output shows no literal and no piece of
//! one. Input format: `kimbo_vt_fuzz::run_scrub`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    kimbo_vt_fuzz::run_scrub(data);
});
