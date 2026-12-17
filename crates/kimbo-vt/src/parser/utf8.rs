// Ported from Ghostty (MIT), src/terminal/UTF8Decoder.zig at vt-1.0.2.

//! DFA-based, non-allocating, error-replacing UTF-8 decoder.
//!
//! Based on Bjoern Hoehrmann's decoder (<http://bjoern.hoehrmann.de/utf-8/decoder/dfa>,
//! MIT), with the same error-replacement rules as Ghostty: an ill-formed
//! sequence yields one U+FFFD for its maximal valid prefix, and the byte
//! that broke it is then decoded again from a clean state.

#[rustfmt::skip]
static CHAR_CLASSES: [u8; 256] = [
    0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
    0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
    0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
    0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
    1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,  9,9,9,9,9,9,9,9,9,9,9,9,9,9,9,9,
    7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,  7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,
    8,8,2,2,2,2,2,2,2,2,2,2,2,2,2,2,  2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,
   10,3,3,3,3,3,3,3,3,3,3,3,3,4,3,3, 11,6,6,6,5,8,8,8,8,8,8,8,8,8,8,8,
];

#[rustfmt::skip]
static TRANSITIONS: [u8; 108] = [
     0,12,24,36,60,96,84,12,12,12,48,72, 12,12,12,12,12,12,12,12,12,12,12,12,
    12, 0,12,12,12,12,12, 0,12, 0,12,12, 12,24,12,12,12,12,12,24,12,24,12,12,
    12,12,12,12,12,12,12,24,12,12,12,12, 12,24,12,12,12,12,12,12,12,24,12,12,
    12,12,12,12,12,12,12,36,12,36,12,12, 12,36,12,12,12,12,12,36,12,36,12,12,
    12,36,12,12,12,12,12,12,12,12,12,12,
];

const ACCEPT: u8 = 0;
const REJECT: u8 = 12;

/// The U+FFFD replacement character as a code point.
pub(crate) const REPLACEMENT: u32 = 0xFFFD;

/// Incremental UTF-8 decoder. One per parser; holds no allocation.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Utf8Decoder {
    accumulator: u32,
    state: u8,
}

impl Utf8Decoder {
    pub(crate) const fn new() -> Self {
        Utf8Decoder {
            accumulator: 0,
            state: ACCEPT,
        }
    }

    /// True when the decoder is between code points.
    #[inline]
    pub(crate) fn is_idle(&self) -> bool {
        self.state == ACCEPT
    }

    /// Feed one byte. Returns the code point it completed (a real one or
    /// [`REPLACEMENT`]) and whether the byte was consumed.
    ///
    /// The byte is not consumed only when it broke an in-progress sequence:
    /// a replacement is emitted and the caller must feed the same byte again.
    #[inline]
    pub(crate) fn next(&mut self, byte: u8) -> (Option<u32>, bool) {
        let class = CHAR_CLASSES[byte as usize];
        let initial = self.state;

        if self.state != ACCEPT {
            self.accumulator = (self.accumulator << 6) | u32::from(byte & 0x3F);
        } else {
            self.accumulator = (0xFFu32 >> class) & u32::from(byte);
        }

        self.state = TRANSITIONS[usize::from(self.state) + usize::from(class)];

        if self.state == ACCEPT {
            let cp = self.accumulator;
            self.accumulator = 0;
            (Some(cp), true)
        } else if self.state == REJECT {
            self.accumulator = 0;
            self.state = ACCEPT;
            // A rejected first byte was consumed; a rejected continuation
            // was not and must be decoded again.
            (Some(REPLACEMENT), initial == ACCEPT)
        } else {
            (None, true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode `input` with the retry protocol and return the code points.
    fn decode(input: &[u8]) -> Vec<u32> {
        let mut d = Utf8Decoder::default();
        let mut out = Vec::new();
        for &byte in input {
            loop {
                let (cp, consumed) = d.next(byte);
                out.extend(cp);
                if consumed {
                    break;
                }
            }
        }
        out
    }

    #[test]
    fn ascii() {
        let out: Vec<u32> = "Hello, World!".bytes().map(u32::from).collect();
        assert_eq!(decode(b"Hello, World!"), out);
    }

    #[test]
    fn well_formed() {
        // 4 bytes, 3 bytes, 2 bytes, 1 byte.
        assert_eq!(
            decode("😄✤ÁA".as_bytes()),
            vec![0x1F604, 0x2724, 0xC1, 0x41]
        );
    }

    #[test]
    fn partially_invalid() {
        // Truncated sequence, valid sequence, then an encoded surrogate.
        let mut input = vec![0xF0, 0x9F];
        input.extend("😄".bytes());
        input.extend([0xED, 0xA0, 0x80]);
        assert_eq!(
            decode(&input),
            vec![0xFFFD, 0x1F604, 0xFFFD, 0xFFFD, 0xFFFD]
        );
    }

    #[test]
    fn unconsumed_byte_is_reported() {
        let mut d = Utf8Decoder::default();
        assert_eq!(d.next(0xE2), (None, true));
        // ESC cannot continue a sequence: replacement, byte not consumed.
        assert_eq!(d.next(0x1B), (Some(REPLACEMENT), false));
        assert!(d.is_idle());
        assert_eq!(d.next(0x1B), (Some(0x1B), true));
    }

    #[test]
    fn stray_continuation_byte_is_consumed_replacement() {
        let mut d = Utf8Decoder::default();
        assert_eq!(d.next(0x80), (Some(REPLACEMENT), true));
    }

    #[test]
    fn matches_std_for_valid_and_invalid_input() {
        // Every two-byte pair and a spread of three-byte inputs: the number
        // of replacements must equal what std's lossy decoder produces,
        // since both follow the maximal-subpart rule.
        for a in 0..=255u8 {
            for b in [
                0x00u8, 0x41, 0x7F, 0x80, 0x8F, 0x9F, 0xA0, 0xBF, 0xC0, 0xE0, 0xFF,
            ] {
                for c in [0x41u8, 0x80, 0xA0, 0xBF] {
                    // The trailing 'A' flushes any sequence still in progress.
                    let input = [a, b, c, 0x41];
                    let expected: Vec<u32> = String::from_utf8_lossy(&input)
                        .chars()
                        .map(u32::from)
                        .collect();
                    assert_eq!(decode(&input), expected, "input {input:02x?}");
                }
            }
        }
    }
}
