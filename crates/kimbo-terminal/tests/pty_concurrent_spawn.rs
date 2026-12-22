//! Many threads opening PTYs at once must all succeed.
//!
//! Kimbo spawns panes from several windows, and its tests run many app
//! instances in one process. macOS `forkpty` is built on `openpty`, which uses
//! the non-reentrant `ptsname`; spawning from two threads at the same moment
//! used to fail now and then with "forkpty failed". Each terminal stays out of
//! the programs the app starts itself.

use kimbo_terminal::{PtyOptions, PtySession};
use std::sync::{Arc, Barrier};

#[test]
fn concurrent_spawns_all_succeed() {
    const THREADS: usize = 16;
    const ROUNDS: usize = 12;
    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut failures = Vec::new();
                for _ in 0..ROUNDS {
                    barrier.wait();
                    match PtySession::with_options(PtyOptions {
                        shell: Some("/bin/sh".into()),
                        ..PtyOptions::default()
                    }) {
                        Ok(session) => {
                            // SAFETY: `F_GETFD` takes only the descriptor, which
                            // `session` keeps open.
                            let flags =
                                unsafe { libc::fcntl(session.master_raw_fd(), libc::F_GETFD) };
                            if flags & libc::FD_CLOEXEC == 0 {
                                failures.push("inherited by helper programs".into());
                            }
                        }
                        Err(error) => failures.push(format!("{error:#}")),
                    }
                }
                failures
            })
        })
        .collect();
    let failures: Vec<String> = handles
        .into_iter()
        .flat_map(|h| h.join().expect("spawn thread"))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} spawns failed: {:?}",
        failures.len(),
        THREADS * ROUNDS,
        failures.first()
    );
}
