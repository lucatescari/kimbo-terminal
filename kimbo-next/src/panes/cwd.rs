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

/// [`osc7_path`] for a folder on this Mac only: `None` when the URL names
/// another host (a shell over ssh reports the remote folder). An empty
/// host, `localhost` and this machine's name (with or without its domain,
/// any case) are local.
pub fn local_osc7_path(value: &str) -> Option<PathBuf> {
    let rest = value.strip_prefix("file://")?;
    let host = &rest[..rest.find('/')?];
    if !is_local_host(host, this_host()) {
        return None;
    }
    osc7_path(value)
}

fn is_local_host(host: &str, this: &str) -> bool {
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let short = |h: &str| h.split('.').next().unwrap_or(h).to_ascii_lowercase();
    !this.is_empty() && (host.eq_ignore_ascii_case(this) || short(host) == short(this))
}

/// This machine's host name (`gethostname`), read once.
fn this_host() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        extern "C" {
            fn gethostname(name: *mut std::ffi::c_char, len: usize) -> std::ffi::c_int;
        }
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is writable for its whole length; the result
        // is read up to the first NUL only.
        let ok = unsafe { gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
        if !ok {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_osc7_hosts_are_ignored() {
        assert_eq!(local_osc7_path("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(
            local_osc7_path("file://LocalHost/tmp"),
            Some(PathBuf::from("/tmp"))
        );
        let me = this_host();
        assert!(!me.is_empty(), "gethostname gave nothing");
        assert_eq!(
            local_osc7_path(&format!("file://{me}/tmp")),
            Some(PathBuf::from("/tmp"))
        );
        assert_eq!(local_osc7_path("file://remotehost.example/tmp"), None);
        assert!(is_local_host("mac.local", "Mac"));
        assert!(is_local_host("MAC", "mac.local"));
        assert!(!is_local_host("other", "mac.local"));
        assert!(!is_local_host("other", ""));
    }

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
