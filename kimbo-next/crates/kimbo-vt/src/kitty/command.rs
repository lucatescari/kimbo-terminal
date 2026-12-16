// Ported from Ghostty (MIT), src/terminal/kitty/graphics_command.zig at
// 573c4a2.

//! The kitty graphics command in an APC: `ESC _ G <control> ; <payload>
//! ESC \`. The control data is `key=value` pairs separated by commas;
//! every key is one ASCII letter and every value either one printable
//! character (stored as its ASCII code) or a 32-bit integer. The payload
//! is base64.
//!
//! As in Ghostty: an unknown key is ignored, a key longer than one letter
//! or a value longer than 11 characters is skipped, a value that is not a
//! valid number makes the whole command invalid, and so does a payload
//! that is not strict base64. `z`, `H` and `V` are signed.

use crate::osc::decode_base64;

/// The control data's values, by key letter (`a` to `z`, then `A` to `Z`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kv {
    values: [u32; 52],
    present: u64,
}

impl Default for Kv {
    fn default() -> Self {
        Kv {
            values: [0; 52],
            present: 0,
        }
    }
}

impl Kv {
    fn index(key: u8) -> Option<usize> {
        match key {
            b'a'..=b'z' => Some(usize::from(key - b'a')),
            b'A'..=b'Z' => Some(26 + usize::from(key - b'A')),
            _ => None,
        }
    }

    pub(crate) fn get(&self, key: u8) -> Option<u32> {
        let i = Self::index(key)?;
        (self.present & (1 << i) != 0).then_some(self.values[i])
    }

    fn put(&mut self, key: u8, value: u32) {
        if let Some(i) = Self::index(key) {
            self.values[i] = value;
            self.present |= 1 << i;
        }
    }

    fn or(&self, key: u8, default: u32) -> u32 {
        self.get(key).unwrap_or(default)
    }
}

/// Why a command did not parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParseError {
    /// No `;` and no control data, or a number that does not fit.
    InvalidFormat,
    /// The payload is not base64.
    InvalidData,
}

/// The `q` key: which responses the program wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Quiet {
    /// Every response.
    #[default]
    No,
    /// Errors only.
    Ok,
    /// None.
    Failures,
}

/// The pixel format (`f`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// 24-bit RGB, 3 bytes a pixel (`f=24`).
    Rgb,
    /// 32-bit RGBA, 4 bytes a pixel (`f=32`, the default).
    Rgba,
    /// A whole PNG file (`f=100`).
    Png,
}

impl Format {
    /// Bytes a pixel takes; `None` for PNG.
    pub fn bpp(self) -> Option<usize> {
        match self {
            Format::Rgb => Some(3),
            Format::Rgba => Some(4),
            Format::Png => None,
        }
    }
}

/// Where the data comes from (`t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Medium {
    Direct,
    File,
    TemporaryFile,
    SharedMemory,
}

/// The transmission keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transmission {
    pub format: Option<Format>,
    pub medium: Option<Medium>,
    pub width: u32,
    pub height: u32,
    pub size: u32,
    pub offset: u32,
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    pub zlib: bool,
    pub more_chunks: bool,
}

impl Transmission {
    fn parse(kv: &Kv) -> Self {
        // Ghostty: 0 and 32 are RGBA; an unknown value is rejected when the
        // command runs (so the error carries the image id).
        let format = match kv.or(b'f', 32) {
            0 | 32 => Some(Format::Rgba),
            24 => Some(Format::Rgb),
            100 => Some(Format::Png),
            _ => None,
        };
        let medium = match kv.or(b't', u32::from(b'd')) {
            v if v == u32::from(b'd') => Some(Medium::Direct),
            v if v == u32::from(b'f') => Some(Medium::File),
            v if v == u32::from(b't') => Some(Medium::TemporaryFile),
            v if v == u32::from(b's') => Some(Medium::SharedMemory),
            _ => None,
        };
        // `m` only means something for direct data.
        let more_chunks = medium == Some(Medium::Direct) && kv.or(b'm', 0) > 0;
        Transmission {
            format,
            medium,
            width: kv.or(b's', 0),
            height: kv.or(b'v', 0),
            size: kv.or(b'S', 0),
            offset: kv.or(b'O', 0),
            image_id: kv.or(b'i', 0),
            image_number: kv.or(b'I', 0),
            placement_id: kv.or(b'p', 0),
            zlib: kv.get(b'o') == Some(u32::from(b'z')),
            more_chunks,
        }
    }
}

/// The display (placement) keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Display {
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    /// The source rectangle in the image, in pixels (`x`, `y`, `w`, `h`;
    /// 0 width or height is the whole image).
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Pixels from the top left of the first cell (`X`, `Y`).
    pub x_offset: u32,
    pub y_offset: u32,
    /// Size in cells (`c`, `r`); 0 is from the image.
    pub columns: u32,
    pub rows: u32,
    /// `C=1`: the cursor does not move.
    pub cursor_stays: bool,
    /// `U=1`: a virtual placement for Unicode placeholders.
    pub virtual_placement: bool,
    pub z: i32,
    /// `P`: a relative placement's parent image.
    pub parent_id: u32,
}

impl Display {
    fn parse(kv: &Kv) -> Self {
        Display {
            image_id: kv.or(b'i', 0),
            image_number: kv.or(b'I', 0),
            placement_id: kv.or(b'p', 0),
            x: kv.or(b'x', 0),
            y: kv.or(b'y', 0),
            width: kv.or(b'w', 0),
            height: kv.or(b'h', 0),
            x_offset: kv.or(b'X', 0),
            y_offset: kv.or(b'Y', 0),
            columns: kv.or(b'c', 0),
            rows: kv.or(b'r', 0),
            cursor_stays: kv.or(b'C', 0) > 0,
            virtual_placement: kv.or(b'U', 0) > 0,
            z: kv.or(b'z', 0) as i32,
            parent_id: kv.or(b'P', 0),
        }
    }
}

/// What a delete selects (`d`). Lowercase removes placements, uppercase
/// also frees the images left without one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeleteWhat {
    /// `a`: every placement on screen.
    All,
    /// `i`: by image id (and placement id, when given).
    Id { image_id: u32, placement_id: u32 },
    /// `n`: the newest image with this number.
    Newest {
        image_number: u32,
        placement_id: u32,
    },
    /// `c`: placements under the cursor.
    Cursor,
    /// `p`: placements over cell `x`, `y` (1-based).
    Cell { x: u32, y: u32 },
    /// `q`: as `p`, with z-index `z`.
    CellZ { x: u32, y: u32, z: i32 },
    /// `x`: placements over column `x` (1-based).
    Column(u32),
    /// `y`: placements over row `y` (1-based).
    Row(u32),
    /// `z`: placements with z-index `z`.
    Z(i32),
    /// `r`: images with ids from `x` to `y`.
    Range { first: u32, last: u32 },
    /// Animation frames (`f`) and anything unknown: nothing.
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Delete {
    pub what: DeleteWhat,
    /// The uppercase form.
    pub free: bool,
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
}

impl Delete {
    fn parse(kv: &Kv) -> Self {
        let d = kv.or(b'd', u32::from(b'a'));
        let letter = u8::try_from(d).unwrap_or(0);
        let free = letter.is_ascii_uppercase();
        let (x, y) = (kv.or(b'x', 0), kv.or(b'y', 0));
        let image_id = kv.or(b'i', 0);
        let image_number = kv.or(b'I', 0);
        let placement_id = kv.or(b'p', 0);
        let what = match letter.to_ascii_lowercase() {
            b'a' => DeleteWhat::All,
            b'i' => DeleteWhat::Id {
                image_id,
                placement_id,
            },
            b'n' => DeleteWhat::Newest {
                image_number,
                placement_id,
            },
            b'c' => DeleteWhat::Cursor,
            b'p' => DeleteWhat::Cell { x, y },
            b'q' => DeleteWhat::CellZ {
                x,
                y,
                z: kv.or(b'z', 0) as i32,
            },
            b'x' => DeleteWhat::Column(x),
            b'y' => DeleteWhat::Row(y),
            b'z' => DeleteWhat::Z(kv.or(b'z', 0) as i32),
            b'r' => DeleteWhat::Range { first: x, last: y },
            _ => DeleteWhat::Ignored,
        };
        Delete {
            what,
            free,
            image_id,
            image_number,
            placement_id,
        }
    }
}

/// The action (`a`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// `q`: load as `t` would, answer, keep nothing.
    Query(Transmission),
    /// `t`, the default.
    Transmit(Transmission),
    /// `T`.
    TransmitDisplay(Transmission, Display),
    /// `p`.
    Display(Display),
    /// `d`.
    Delete(Delete),
    /// Animation (`f`, `a`, `c`): not supported, answered with an error.
    Animation {
        image_id: u32,
        image_number: u32,
        placement_id: u32,
    },
}

/// One parsed command.
#[derive(Debug)]
pub(crate) struct Command {
    pub action: Action,
    pub quiet: Quiet,
    /// The decoded payload.
    pub data: Vec<u8>,
}

impl Command {
    /// The image id, number and placement id, whatever the action.
    pub(crate) fn identifiers(&self) -> (u32, u32, u32) {
        match &self.action {
            Action::Query(t) | Action::Transmit(t) | Action::TransmitDisplay(t, _) => {
                (t.image_id, t.image_number, t.placement_id)
            }
            Action::Display(d) => (d.image_id, d.image_number, d.placement_id),
            Action::Delete(d) => (d.image_id, d.image_number, d.placement_id),
            Action::Animation {
                image_id,
                image_number,
                placement_id,
            } => (*image_id, *image_number, *placement_id),
        }
    }

    #[cfg(test)]
    pub(crate) fn transmission(&self) -> Option<&Transmission> {
        match &self.action {
            Action::Query(t) | Action::Transmit(t) | Action::TransmitDisplay(t, _) => Some(t),
            _ => None,
        }
    }
}

/// Parses the bytes after `G` (the control data, `;`, the payload).
pub(crate) fn parse(bytes: &[u8]) -> Result<Command, ParseError> {
    let (control, payload) = match bytes.iter().position(|&b| b == b';') {
        Some(i) => (&bytes[..i], &bytes[i + 1..]),
        None => (bytes, &[][..]),
    };
    if control.is_empty() {
        return Err(ParseError::InvalidFormat);
    }
    let mut kv = Kv::default();
    for pair in control.split(|&b| b == b',') {
        let Some(eq) = pair.iter().position(|&b| b == b'=') else {
            // A key with no value: nothing to keep.
            continue;
        };
        let (key, value) = (&pair[..eq], &pair[eq + 1..]);
        // Keys are one letter; values at most 11 characters (a sign and
        // ten digits). Anything else is skipped, as Ghostty does.
        if key.len() != 1 || value.is_empty() || value.len() > 11 {
            continue;
        }
        let key = key[0];
        if value.len() == 1 && !value[0].is_ascii_digit() {
            kv.put(key, u32::from(value[0]));
            continue;
        }
        let text = std::str::from_utf8(value).map_err(|_| ParseError::InvalidFormat)?;
        let v = match key {
            b'z' | b'H' | b'V' => {
                text.parse::<i32>().map_err(|_| ParseError::InvalidFormat)? as u32
            }
            _ => text.parse::<u32>().map_err(|_| ParseError::InvalidFormat)?,
        };
        kv.put(key, v);
    }
    let action = match u8::try_from(kv.or(b'a', u32::from(b't'))).unwrap_or(0) {
        b'q' => Action::Query(Transmission::parse(&kv)),
        b't' => Action::Transmit(Transmission::parse(&kv)),
        b'T' => Action::TransmitDisplay(Transmission::parse(&kv), Display::parse(&kv)),
        b'p' => Action::Display(Display::parse(&kv)),
        b'd' => Action::Delete(Delete::parse(&kv)),
        b'f' | b'a' | b'c' => Action::Animation {
            image_id: kv.or(b'i', 0),
            image_number: kv.or(b'I', 0),
            placement_id: kv.or(b'p', 0),
        },
        _ => return Err(ParseError::InvalidFormat),
    };
    let quiet = match kv.get(b'q') {
        None | Some(0) => Quiet::No,
        Some(1) => Quiet::Ok,
        Some(_) => Quiet::Failures,
    };
    let data = if payload.is_empty() {
        Vec::new()
    } else {
        decode_base64(payload).ok_or(ParseError::InvalidData)?
    };
    Ok(Command {
        action,
        quiet,
        data,
    })
}

/// A response: `ESC _ G i=<id>[,I=<number>][,p=<placement>] ; <message>
/// ESC \`. Nothing is sent without an id or a number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Response {
    pub id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    pub message: String,
}

impl Response {
    pub(crate) fn new(id: u32, image_number: u32, placement_id: u32) -> Self {
        Response {
            id,
            image_number,
            placement_id,
            message: "OK".into(),
        }
    }

    pub(crate) fn ok(&self) -> bool {
        self.message == "OK"
    }

    pub(crate) fn empty(&self) -> bool {
        self.id == 0 && self.image_number == 0
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        if self.empty() {
            return;
        }
        let mut keys = Vec::new();
        if self.id > 0 {
            keys.push(format!("i={}", self.id));
        }
        if self.image_number > 0 {
            keys.push(format!("I={}", self.image_number));
        }
        if self.placement_id > 0 {
            keys.push(format!("p={}", self.placement_id));
        }
        out.extend_from_slice(b"\x1b_G");
        out.extend_from_slice(keys.join(",").as_bytes());
        out.push(b';');
        out.extend_from_slice(self.message.as_bytes());
        out.extend_from_slice(b"\x1b\\");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ghostty: graphics_command.zig "transmission command".
    #[test]
    fn transmission_command() {
        let cmd = parse(b"f=24,s=10,v=20").unwrap();
        let Action::Transmit(t) = cmd.action else {
            panic!("not a transmit: {:?}", cmd.action);
        };
        assert_eq!(t.format, Some(Format::Rgb));
        assert_eq!((t.width, t.height), (10, 20));
    }

    // Ghostty: "query command".
    #[test]
    fn query_command() {
        let cmd = parse(b"i=31,s=1,v=1,a=q,t=d,f=24;AAAA").unwrap();
        let Action::Query(t) = cmd.action else {
            panic!("not a query");
        };
        assert_eq!(t.image_id, 31);
        assert_eq!(t.medium, Some(Medium::Direct));
        assert_eq!(cmd.data, vec![0, 0, 0]);
        assert_eq!(cmd.quiet, Quiet::No);
    }

    // Ghostty: "transmission ignores 'm' if medium is not direct" and
    // "transmission respects 'm' if medium is direct".
    #[test]
    fn more_chunks_only_for_direct() {
        let Action::Transmit(t) = parse(b"a=t,t=t,m=1").unwrap().action else {
            panic!()
        };
        assert!(!t.more_chunks);
        let Action::Transmit(t) = parse(b"a=t,t=d,m=1").unwrap().action else {
            panic!()
        };
        assert!(t.more_chunks);
    }

    // Ghostty: "display command".
    #[test]
    fn display_command() {
        let Action::Display(d) = parse(b"a=p,U=1,i=31,c=80,r=120").unwrap().action else {
            panic!()
        };
        assert!(d.virtual_placement);
        assert_eq!((d.image_id, d.columns, d.rows), (31, 80, 120));
    }

    // Ghostty: "delete command".
    #[test]
    fn delete_command() {
        let Action::Delete(d) = parse(b"a=d,d=p,x=3,y=4").unwrap().action else {
            panic!()
        };
        assert_eq!(d.what, DeleteWhat::Cell { x: 3, y: 4 });
        assert!(!d.free);
        let Action::Delete(d) = parse(b"a=d,d=I,i=7").unwrap().action else {
            panic!()
        };
        assert!(d.free);
        assert_eq!(
            d.what,
            DeleteWhat::Id {
                image_id: 7,
                placement_id: 0
            }
        );
    }

    // Ghostty: "no control data", "ignore unknown keys", "ignore very long
    // values", "ensure proper overflow error for u32/i32".
    #[test]
    fn malformed_control_data() {
        assert_eq!(parse(b";AAAA").unwrap_err(), ParseError::InvalidFormat);
        let cmd = parse(b"a=p,i=1,ab=5,c=123456789012").unwrap();
        let Action::Display(d) = cmd.action else {
            panic!()
        };
        assert_eq!((d.image_id, d.columns), (1, 0));
        assert_eq!(
            parse(b"a=p,i=4294967296").unwrap_err(),
            ParseError::InvalidFormat
        );
        assert_eq!(
            parse(b"a=p,z=-2147483649").unwrap_err(),
            ParseError::InvalidFormat
        );
        let Action::Display(d) = parse(b"a=p,z=-5").unwrap().action else {
            panic!()
        };
        assert_eq!(d.z, -5);
        assert_eq!(parse(b"a=t;!!!!").unwrap_err(), ParseError::InvalidData);
    }

    // Ghostty: "quiet value above two suppresses all responses", "zero
    // format value is rgba", "unknown format value is deferred".
    #[test]
    fn quiet_and_format_values() {
        assert_eq!(parse(b"a=t,q=5").unwrap().quiet, Quiet::Failures);
        assert_eq!(
            parse(b"a=t,f=0").unwrap().transmission().unwrap().format,
            Some(Format::Rgba)
        );
        assert_eq!(
            parse(b"a=t,f=7").unwrap().transmission().unwrap().format,
            None
        );
    }

    // Ghostty: "response: encode ...".
    #[test]
    fn response_encoding() {
        let mut out = Vec::new();
        Response::new(0, 0, 0).encode(&mut out);
        assert!(out.is_empty(), "no id, no number: nothing");
        Response::new(4, 0, 0).encode(&mut out);
        assert_eq!(out, b"\x1b_Gi=4;OK\x1b\\");
        out.clear();
        Response::new(4, 9, 2).encode(&mut out);
        assert_eq!(out, b"\x1b_Gi=4,I=9,p=2;OK\x1b\\");
    }
}
