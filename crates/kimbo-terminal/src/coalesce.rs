//! Coalesced PTY reads.
//!
//! macOS hands a pty master about 1 KB per `read()` once the consumer is
//! slower than the writer (the tty output queue is that small), so a 100 MB
//! `cat` became 100k separate reads, each one an event for the UI. A reader that
//! has just seen a bulk-sized chunk waits a moment for the next one and
//! returns them together, up to the buffer size. Small interactive output
//! (a keystroke echo, a prompt) is returned at once.

use std::io;
use std::os::unix::io::RawFd;
use std::time::Duration;

/// A first read at least this large means bulk output; smaller reads are
/// interactive and go out immediately.
const BULK_THRESHOLD: usize = 1024;

/// How often bulk output is read again at once when nothing is there yet.
/// The writer is usually about to add more, and sleeping in `poll` for it
/// costs more than asking again.
const EMPTY_READS: u32 = 16;

/// Read of a non-blocking `fd` into `buf` that, after a bulk-sized first
/// chunk, keeps appending whatever arrives within `settle` of the previous
/// chunk, until `buf` is full or the stream goes quiet. It never changes the
/// fd's flags: they belong to the open file, so a writer on another thread
/// would see a blocking fd and could hang on a PTY whose program reads no
/// input. Call it once [`wait_readable`] says there is something to read.
/// `WouldBlock` when there was nothing after all, 0 at end of stream.
pub fn read_coalesced_nonblocking(
    fd: RawFd,
    buf: &mut [u8],
    settle: Duration,
) -> io::Result<usize> {
    // SAFETY: `buf` is a live, exclusively borrowed slice and the length passed is `buf.len()`, so
    // `read` writes only inside it. A bad `fd` yields an error return, not UB.
    let first = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    if first < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut total = first as usize;
    if total == 0 || total < BULK_THRESHOLD {
        return Ok(total);
    }
    let mut empty_reads = 0;
    while total < buf.len() {
        // SAFETY: The destination is `buf[total..]` and the length is `buf.len() - total` (total <
        // buf.len() by the loop condition), so the write stays inside `buf`.
        let n = unsafe {
            libc::read(
                fd,
                buf[total..].as_mut_ptr() as *mut libc::c_void,
                buf.len() - total,
            )
        };
        if n > 0 {
            total += n as usize;
            empty_reads = 0;
            continue;
        }
        // End of stream or an error: hand back what we have; the next call
        // sees the condition.
        if n == 0 || io::Error::last_os_error().kind() != io::ErrorKind::WouldBlock {
            break;
        }
        empty_reads += 1;
        if empty_reads <= EMPTY_READS {
            std::hint::spin_loop();
        } else if !matches!(wait_readable(fd, settle), Ok(true)) {
            break;
        }
    }
    Ok(total)
}

/// Wait up to `timeout` for `fd` to have something to read: data, end of
/// stream or an error (a PTY master whose slave side closed). `Ok(false)`
/// when the time ran out. Lets a reader thread notice that it should stop
/// without blocking in `read` forever.
pub fn wait_readable(fd: RawFd, timeout: Duration) -> io::Result<bool> {
    Ok(wait_readable_any([fd], timeout)?[0])
}

/// [`wait_readable`] for several fds at once: which of them have something
/// to read, all `false` when the time ran out. A reader polls its PTY
/// together with a wake-up pipe this way. The timeout is rounded up to
/// whole milliseconds, so a short wait never turns into a busy poll.
pub fn wait_readable_any<const N: usize>(
    fds: [RawFd; N],
    timeout: Duration,
) -> io::Result<[bool; N]> {
    let mut pfds = fds.map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    let ms = timeout
        .as_nanos()
        .div_ceil(1_000_000)
        .min(libc::c_int::MAX as u128) as libc::c_int;
    // SAFETY: `pfds` is a live array of exactly N `pollfd` and N is passed as the count.
    let ready = unsafe { libc::poll(pfds.as_mut_ptr(), N as libc::nfds_t, ms) };
    if ready < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pfds.map(|p| p.revents != 0))
}

/// What [`wait_ready_any`] found for one fd.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FdReady {
    /// Something to read, or the fd hung up or failed (a read tells which).
    pub readable: bool,
    /// A write would not block. Only for fds asked to wait for writing.
    pub writable: bool,
}

/// [`wait_readable_any`] that can also wait for an fd to become writable:
/// each entry is an fd and whether to wait for writing too. A reader that
/// holds input for its PTY polls for both this way. The timeout is rounded
/// up to whole milliseconds.
pub fn wait_ready_any<const N: usize>(
    fds: [(RawFd, bool); N],
    timeout: Duration,
) -> io::Result<[FdReady; N]> {
    let mut pfds = fds.map(|(fd, write)| libc::pollfd {
        fd,
        events: libc::POLLIN | if write { libc::POLLOUT } else { 0 },
        revents: 0,
    });
    let ms = timeout
        .as_nanos()
        .div_ceil(1_000_000)
        .min(libc::c_int::MAX as u128) as libc::c_int;
    // SAFETY: `pfds` is a live array of exactly N `pollfd` and N is passed as the count.
    let ready = unsafe { libc::poll(pfds.as_mut_ptr(), N as libc::nfds_t, ms) };
    if ready < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pfds.map(|p| FdReady {
        readable: p.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0,
        writable: p.revents & libc::POLLOUT != 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::io::FromRawFd;
    use std::thread;
    use std::time::{Duration, Instant};

    fn pipe() -> (std::os::unix::io::RawFd, std::fs::File) {
        let mut fds = [0i32; 2];
        // SAFETY: `fds` is a two-element array, which is what `pipe` fills in.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: `fds[1]` is the write end `pipe` just returned; nothing else owns it, so the
        // `File` takes over a valid, unshared fd.
        (fds[0], unsafe { std::fs::File::from_raw_fd(fds[1]) })
    }

    #[test]
    fn small_output_is_returned_without_waiting() {
        let (rfd, mut w) = nonblocking_pipe();
        w.write_all(b"hello").unwrap();
        let mut buf = [0u8; 65536];
        let started = Instant::now();
        let n = read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(20)).unwrap();
        assert_eq!(&buf[..n], b"hello");
        assert!(started.elapsed() < Duration::from_millis(10));
    }

    #[test]
    fn bulk_chunks_arriving_in_quick_succession_are_returned_together() {
        let (rfd, mut w) = nonblocking_pipe();
        let writer = thread::spawn(move || {
            for i in 0..8u8 {
                w.write_all(&[i; 4096]).unwrap();
                thread::sleep(Duration::from_micros(200));
            }
        });
        let mut buf = [0u8; 65536];
        assert!(wait_readable(rfd, Duration::from_secs(5)).unwrap());
        let n = read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(5)).unwrap();
        writer.join().unwrap();
        assert!(
            n > 4096,
            "expected several 4 KB writes in one read, got {n}"
        );
        assert_eq!(n % 4096, 0);
    }

    #[test]
    fn a_lone_bulk_chunk_returns_once_the_settle_window_passes() {
        let (rfd, mut w) = nonblocking_pipe();
        w.write_all(&[7u8; 8192]).unwrap();
        let mut buf = [0u8; 65536];
        let started = Instant::now();
        let n = read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(5)).unwrap();
        assert_eq!(n, 8192);
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn end_of_stream_is_zero() {
        let (rfd, w) = nonblocking_pipe();
        drop(w);
        let mut buf = [0u8; 65536];
        assert_eq!(
            read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(5)).unwrap(),
            0
        );
    }

    #[test]
    fn wait_readable_times_out_on_a_quiet_fd() {
        let (rfd, _w) = pipe();
        let started = Instant::now();
        assert!(!wait_readable(rfd, Duration::from_millis(30)).unwrap());
        assert!(started.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn wait_readable_sees_data() {
        let (rfd, mut w) = pipe();
        w.write_all(b"x").unwrap();
        assert!(wait_readable(rfd, Duration::from_secs(5)).unwrap());
    }

    #[test]
    fn wait_readable_sees_the_writer_go_away() {
        let (rfd, w) = pipe();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            drop(w);
        });
        let started = Instant::now();
        assert!(wait_readable(rfd, Duration::from_secs(5)).unwrap());
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    fn nonblocking_pipe() -> (std::os::unix::io::RawFd, std::fs::File) {
        let (rfd, w) = pipe();
        // SAFETY: `rfd` is the read end of a pipe created in this test and still open.
        let flags = unsafe { libc::fcntl(rfd, libc::F_GETFL) };
        // SAFETY: `rfd` is the read end of a pipe created in this test and still open.
        unsafe { libc::fcntl(rfd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        (rfd, w)
    }

    #[test]
    fn nonblocking_read_of_an_empty_fd_would_block() {
        let (rfd, _w) = nonblocking_pipe();
        let mut buf = [0u8; 65536];
        let err = read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(5)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn nonblocking_read_never_changes_the_fd_flags() {
        let (rfd, mut w) = nonblocking_pipe();
        // SAFETY: `rfd` is the read end of a pipe created in this test and still open.
        let before = unsafe { libc::fcntl(rfd, libc::F_GETFL) };
        let writer = thread::spawn(move || {
            for i in 0..8u8 {
                w.write_all(&[i; 4096]).unwrap();
                // Another thread sees the flags the whole time.
                thread::sleep(Duration::from_micros(200));
            }
        });
        let mut buf = [0u8; 65536];
        let mut seen = Vec::new();
        let mut total = 0;
        while total < 8 * 4096 {
            assert!(wait_readable(rfd, Duration::from_secs(5)).unwrap());
            match read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(5)) {
                Ok(n) => total += n,
                Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
            }
            // SAFETY: `rfd` is the read end of a pipe created in this test and still open.
            seen.push(unsafe { libc::fcntl(rfd, libc::F_GETFL) });
        }
        writer.join().unwrap();
        assert!(seen.iter().all(|f| *f == before));
    }

    #[test]
    fn nonblocking_read_coalesces_bulk_chunks() {
        let (rfd, mut w) = nonblocking_pipe();
        w.write_all(&[1u8; 4096]).unwrap();
        let writer = thread::spawn(move || {
            for i in 0..7u8 {
                thread::sleep(Duration::from_micros(200));
                w.write_all(&[i; 4096]).unwrap();
            }
        });
        let mut buf = [0u8; 65536];
        let n = read_coalesced_nonblocking(rfd, &mut buf, Duration::from_millis(5)).unwrap();
        writer.join().unwrap();
        assert!(
            n > 4096,
            "expected several 4 KB writes in one read, got {n}"
        );
    }

    #[test]
    fn wait_readable_waits_out_a_sub_millisecond_timeout() {
        let (rfd, _w) = pipe();
        let started = Instant::now();
        assert!(!wait_readable(rfd, Duration::from_micros(400)).unwrap());
        assert!(
            started.elapsed() >= Duration::from_micros(400),
            "returned after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn wait_readable_any_says_which_fd_is_ready() {
        let (a, _wa) = pipe();
        let (b, mut wb) = pipe();
        wb.write_all(b"x").unwrap();
        assert_eq!(
            wait_readable_any([a, b], Duration::from_secs(5)).unwrap(),
            [false, true]
        );
        assert_eq!(
            wait_readable_any([a], Duration::from_millis(5)).unwrap(),
            [false]
        );
    }
}

#[cfg(test)]
mod ready_tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::io::FromRawFd;
    use std::time::Duration;

    #[test]
    fn wait_ready_any_reports_read_and_write_readiness() {
        let mut fds = [0i32; 2];
        // SAFETY: `fds` is a two-element array, which is what `pipe` fills in.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        // An empty pipe: its write end is writable, its read end is not
        // readable.
        let [rr, ww] = wait_ready_any([(r, false), (w, true)], Duration::ZERO).unwrap();
        assert_eq!(rr, FdReady::default());
        assert!(ww.writable);
        // SAFETY: `w` is the write end `pipe` just returned; nothing else owns it, so the `File`
        // takes over a valid, unshared fd.
        let mut writer = unsafe { std::fs::File::from_raw_fd(w) };
        writer.write_all(b"x").unwrap();
        let [rr] = wait_ready_any([(r, false)], Duration::from_millis(100)).unwrap();
        assert!(rr.readable);
        assert!(!rr.writable, "not asked to wait for writing");
        // SAFETY: `r` is the read end from `pipe`, closed exactly once here and not used
        // afterwards.
        unsafe { libc::close(r) };
    }
}
