//! The version this app reports, read from its own bundle.

/// What the running bundle says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: String,
    pub build_id: Option<String>,
}

/// Name of the app menu and of its About and Quit items, the window
/// titles and every other place the app names itself.
pub const APP_NAME: &str = "Kimbo";

/// The HTTP user agent (update feed, theme gallery).
pub const USER_AGENT: &str = "Kimbo";

/// Kimbo's website.
pub const WEBSITE_URL: &str = "https://kimbo.tescari.dev";

/// Kimbo's repository on GitHub; its pages are paths under it.
pub const REPO_URL: &str = "https://github.com/lucatescari/kimbo-terminal";

/// Version reported when the bundle has none (`cargo run`, tests).
pub const DEV_VERSION: &str = "0.0.0-dev";

/// The main bundle's `CFBundleShortVersionString` and `KimboBuildId`.
/// Without a bundle (`cargo run`) the keys are absent.
pub fn current() -> BuildInfo {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSBundle, NSString};
        let info = NSBundle::mainBundle().infoDictionary();
        from_keys(|key| {
            let info = info.as_ref()?;
            let value = info.objectForKey(&NSString::from_str(key))?;
            value
                .downcast::<NSString>()
                .ok()
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
        })
    }
    #[cfg(not(target_os = "macos"))]
    from_keys(|_| None)
}

/// Builds the info from a key lookup (pure, for tests).
pub fn from_keys(get: impl Fn(&str) -> Option<String>) -> BuildInfo {
    BuildInfo {
        version: get("CFBundleShortVersionString").unwrap_or_else(|| DEV_VERSION.to_string()),
        build_id: get("KimboBuildId"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_fall_back_to_dev() {
        assert_eq!(from_keys(|_| None).version, "0.0.0-dev");
    }

    #[test]
    fn bundle_keys_are_read() {
        let b = from_keys(|k| match k {
            "CFBundleShortVersionString" => Some("0.1.4".into()),
            "KimboBuildId" => Some("a2fnd4f".into()),
            _ => None,
        });
        assert_eq!(
            (b.version.as_str(), b.build_id.as_deref()),
            ("0.1.4", Some("a2fnd4f"))
        );
    }
}
