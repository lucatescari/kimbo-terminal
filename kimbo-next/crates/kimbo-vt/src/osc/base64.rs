// Ported from Ghostty (MIT), src/simd/base64.zig at vt-1.0.2.

//! Base64 for OSC 52: Ghostty's strict decode (standard alphabet, padding
//! optional but, when present, completing a four-byte group; any other
//! character, whitespace included, rejects the whole payload) and the
//! standard padded encoding Ghostty's replies use.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn value(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

/// Decodes `input` as Ghostty's `decodeStrict(.optional)` does. `None` if
/// it is not valid base64.
pub fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut pad = 0;
    if input.last() == Some(&b'=') {
        pad += 1;
        if input.len() > 1 && input[input.len() - 2] == b'=' {
            pad += 1;
        }
    }
    if pad > 0 {
        if !input.len().is_multiple_of(4) {
            return None;
        }
    } else if input.len() % 4 == 1 {
        return None;
    }
    let data = &input[..input.len() - pad];
    let mut out = Vec::with_capacity(data.len() / 4 * 3 + 2);
    for chunk in data.chunks(4) {
        let mut acc = 0u32;
        for &c in chunk {
            acc = acc << 6 | value(c)?;
        }
        match chunk.len() {
            4 => out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]),
            3 => out.extend_from_slice(&[(acc >> 10) as u8, (acc >> 2) as u8]),
            2 => out.push((acc >> 4) as u8),
            _ => return None,
        }
    }
    Some(out)
}

/// Standard base64 with padding.
pub fn encode_base64(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63]);
        out.push(ALPHABET[(n >> 12) as usize & 63]);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for s in [
            "",
            "f",
            "fo",
            "foo",
            "foob",
            "fooba",
            "foobar",
            "hello\nworld",
        ] {
            let e = encode_base64(s.as_bytes());
            assert_eq!(decode_base64(&e).as_deref(), Some(s.as_bytes()), "{s}");
        }
        assert_eq!(encode_base64(b"hello"), b"aGVsbG8=");
    }

    #[test]
    fn strict_decode() {
        assert_eq!(decode_base64(b"aGVsbG8").as_deref(), Some(&b"hello"[..]));
        assert_eq!(decode_base64(b"aGVsbG8=").as_deref(), Some(&b"hello"[..]));
        // Partial padding, a lone extra character, whitespace and other
        // alphabets are rejected.
        assert_eq!(decode_base64(b"aGVsbG8=="), None);
        assert_eq!(decode_base64(b"aGVsb"), None);
        assert_eq!(decode_base64(b"aGVs bG8="), None);
        assert_eq!(decode_base64(b"aGV=bG8="), None);
        assert_eq!(decode_base64(b"a-_b"), None);
    }
}
