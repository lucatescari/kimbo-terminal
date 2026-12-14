//! Arbitrary output, resizes, compression, the link API and the input
//! encoders on one terminal. After every op: no panic, every dumped row
//! `cols` cells long, the cursor inside the grid, the storage's reference
//! counts consistent, and compression never changes the dump. Input format:
//! `kimbo_vt_fuzz::run_feed`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| kimbo_vt_fuzz::run_feed(data));
