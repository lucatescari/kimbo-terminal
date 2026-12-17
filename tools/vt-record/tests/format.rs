//! The `.kvtrec` recording format.

use vt_record::format::{self, Frame, Recording};

fn sample() -> Recording {
    Recording {
        cols: 80,
        rows: 24,
        frames: vec![
            Frame::Output(b"hello\r\n".to_vec()),
            // Bytes that look like frame headers, a newline at the end, NUL
            // and invalid UTF-8 must survive untouched.
            Frame::Output(b"O 3\nR 1 2\n\x00\xff\xfe\x1b[0m\n".to_vec()),
            Frame::Resize(100, 30),
            Frame::Output(Vec::new()),
            Frame::Resize(1, 1),
        ],
    }
}

#[test]
fn kvtrec_round_trip() {
    let rec = sample();
    let bytes = format::encode(&rec);
    assert!(bytes.starts_with(b"kvtrec 1 80 24\nO 7\nhello\r\nO 18\n"));
    assert_eq!(format::decode(&bytes).unwrap(), rec);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.kvtrec");
    format::write(&path, &rec).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(format::read(&path).unwrap(), rec);
}

#[test]
fn the_exact_layout() {
    let rec = Recording {
        cols: 3,
        rows: 2,
        frames: vec![Frame::Output(b"ab".to_vec()), Frame::Resize(4, 5)],
    };
    assert_eq!(format::encode(&rec), b"kvtrec 1 3 2\nO 2\nabR 4 5\n");
}

#[test]
fn the_streaming_writer_writes_the_same_bytes() {
    let rec = sample();
    let mut out = Vec::new();
    let mut w = format::Writer::new(&mut out, rec.cols, rec.rows).unwrap();
    for f in &rec.frames {
        match f {
            Frame::Output(b) => w.output(b).unwrap(),
            Frame::Resize(c, r) => w.resize(*c, *r).unwrap(),
        }
    }
    w.finish().unwrap();
    assert_eq!(out, format::encode(&rec));
}

#[test]
fn malformed_input_is_an_error() {
    for bad in [
        &b""[..],
        b"kvtrec 2 80 24\n",
        b"kvtrec 1 80\n",
        b"kvtrec 1 80 24",
        b"kvtrec 1 0 24\n",
        b"kvtrec 1 80 24\nO 5\nabc",
        b"kvtrec 1 80 24\nO x\nabc",
        b"kvtrec 1 80 24\nR 80\n",
        b"kvtrec 1 80 24\nR 0 5\n",
        b"kvtrec 1 80 24\nX 1\n",
        b"kvtrec 1 80 24\nO 1",
    ] {
        assert!(
            format::decode(bad).is_err(),
            "accepted {:?}",
            String::from_utf8_lossy(bad)
        );
    }
}
