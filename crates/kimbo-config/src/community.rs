//! Community theme manifest: parses `index.json` from the kimbo-themes repo.

use serde::{Deserialize, Serialize};

/// Root of the generated `index.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommunityIndex {
    pub generated: String,
    pub themes: Vec<CommunityThemeEntry>,
}

/// One theme entry in `index.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommunityThemeEntry {
    pub slug: String,
    pub name: String,
    #[serde(rename = "type")]
    pub theme_type: String,
    pub author: String,
    pub version: String,
    pub swatches: ManifestSwatches,
    pub download_url: String,
}

/// Swatches embedded in the manifest, for the theme gallery's previews.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestSwatches {
    pub background: String,
    pub foreground: String,
    pub accent: String,
    pub cursor: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_community_index() {
        let json = r##"{
            "generated": "2026-04-17T00:00:00Z",
            "themes": [
              {
                "slug": "catppuccin-mocha",
                "name": "Catppuccin Mocha",
                "type": "dark",
                "author": "lucatescari",
                "version": "1.0.0",
                "swatches": {
                  "background": "#1e1e2e",
                  "foreground": "#cdd6f4",
                  "accent": "#89b4fa",
                  "cursor": "#f5e0dc"
                },
                "download_url": "https://example.invalid/mocha.json"
              }
            ]
          }"##;
        let idx: CommunityIndex = serde_json::from_str(json).unwrap();
        assert_eq!(idx.themes.len(), 1);
        assert_eq!(idx.themes[0].slug, "catppuccin-mocha");
        assert_eq!(idx.themes[0].author, "lucatescari");
        assert_eq!(idx.themes[0].swatches.accent, "#89b4fa");
    }
}
