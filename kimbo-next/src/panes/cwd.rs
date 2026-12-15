//! The folder a shell reports with OSC 7, where a new pane starts.

use std::path::PathBuf;

/// The path in an OSC 7 value (`file://host/path`). Only `file://` URLs
/// count; the host is ignored; the path must start with `/` and is
/// percent-decoded (bytes first, then lossy UTF-8).
pub fn osc7_path(value: &str) -> Option<PathBuf> {
    let rest = value.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_path_decodes_file_urls() {
        assert_eq!(
            osc7_path("file://host/Users/a/my%20dir"),
            Some(PathBuf::from("/Users/a/my dir"))
        );
        assert_eq!(osc7_path("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(osc7_path("file://h/"), Some(PathBuf::from("/")));
        assert_eq!(osc7_path("http://x/y"), None);
        assert_eq!(osc7_path(""), None);
        assert_eq!(osc7_path("file://host"), None);
        assert_eq!(osc7_path("/plain/path"), None);
    }

    #[test]
    fn osc7_path_decodes_utf8_and_keeps_stray_percent() {
        assert_eq!(
            osc7_path("file://h/a/%C3%A9"),
            Some(PathBuf::from("/a/\u{e9}"))
        );
        assert_eq!(osc7_path("file://h/a%"), Some(PathBuf::from("/a%")));
        assert_eq!(osc7_path("file://h/a%zz"), Some(PathBuf::from("/a%zz")));
    }
}
