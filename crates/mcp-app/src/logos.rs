use std::collections::HashMap;

use cpui::Bitmap;

pub fn app_icon() -> Option<Bitmap> {
    Bitmap::from_png(include_bytes!("../assets/icon.png")).ok()
}

struct BrandEntry {
    light: Option<Bitmap>,
    dark: Option<Bitmap>,
}

impl BrandEntry {
    fn single(png: &[u8]) -> Self {
        Self {
            light: Bitmap::from_png(png).ok(),
            dark: None,
        }
    }

    fn pair(light_png: &[u8], dark_png: &[u8]) -> Self {
        Self {
            light: Bitmap::from_png(light_png).ok(),
            dark: Bitmap::from_png(dark_png).ok(),
        }
    }

    fn select(&self, dark: bool) -> Option<&Bitmap> {
        if dark {
            self.dark.as_ref().or(self.light.as_ref())
        } else {
            self.light.as_ref()
        }
    }
}

pub struct AgentLogos {
    entries: HashMap<&'static str, BrandEntry>,
}

impl AgentLogos {
    pub fn load() -> Self {
        let mut entries = HashMap::with_capacity(10);
        entries.insert(
            "antigravity",
            BrandEntry::single(include_bytes!("../assets/logos/antigravity.png")),
        );
        entries.insert(
            "cursor",
            BrandEntry::pair(
                include_bytes!("../assets/logos/cursor.png"),
                include_bytes!("../assets/logos/cursor-dark.png"),
            ),
        );
        entries.insert(
            "claude",
            BrandEntry::single(include_bytes!("../assets/logos/claude.png")),
        );
        entries.insert(
            "openai",
            BrandEntry::pair(
                include_bytes!("../assets/logos/openai.png"),
                include_bytes!("../assets/logos/openai-dark.png"),
            ),
        );
        entries.insert(
            "vscode",
            BrandEntry::single(include_bytes!("../assets/logos/vscode.png")),
        );
        entries.insert(
            "windsurf",
            BrandEntry::pair(
                include_bytes!("../assets/logos/windsurf.png"),
                include_bytes!("../assets/logos/windsurf-dark.png"),
            ),
        );
        entries.insert(
            "gemini",
            BrandEntry::single(include_bytes!("../assets/logos/gemini.png")),
        );
        entries.insert(
            "zcode",
            BrandEntry::pair(
                include_bytes!("../assets/logos/zcode.png"),
                include_bytes!("../assets/logos/zcode-dark.png"),
            ),
        );
        entries.insert(
            "qoder",
            BrandEntry::pair(
                include_bytes!("../assets/logos/qoder.png"),
                include_bytes!("../assets/logos/qoder-dark.png"),
            ),
        );
        entries.insert(
            "deepseek",
            BrandEntry::single(include_bytes!("../assets/logos/deepseek.png")),
        );
        Self { entries }
    }

    pub fn for_brand(&self, brand_key: &str, dark: bool) -> Option<&Bitmap> {
        self.entries.get(brand_key)?.select(dark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAND_KEYS: &[&str] = &[
        "antigravity",
        "cursor",
        "claude",
        "openai",
        "vscode",
        "windsurf",
        "gemini",
        "zcode",
        "qoder",
        "deepseek",
    ];

    #[test]
    fn agent_logos_decode_all_brand_keys_for_light_and_dark() {
        let logos = AgentLogos::load();
        for key in BRAND_KEYS {
            let light = logos
                .for_brand(key, false)
                .unwrap_or_else(|| panic!("missing light logo for {key}"));
            let dark = logos
                .for_brand(key, true)
                .unwrap_or_else(|| panic!("missing dark logo for {key}"));
            assert_eq!(light.size(), (64, 64), "light size mismatch for {key}");
            assert_eq!(dark.size(), (64, 64), "dark size mismatch for {key}");
        }
        assert!(logos.for_brand("unknown-brand", false).is_none());
        assert!(logos.for_brand("unknown-brand", true).is_none());
    }

    #[test]
    fn monochrome_and_contrast_sensitive_logos_have_distinct_dark_variants() {
        let logos = AgentLogos::load();
        for key in ["cursor", "openai", "windsurf", "qoder", "zcode"] {
            let light = logos.for_brand(key, false).expect("light");
            let dark = logos.for_brand(key, true).expect("dark");
            assert_ne!(light, dark, "expected distinct dark variant for {key}");
        }
    }

    #[test]
    fn app_icon_png_and_ico_assets_are_valid() {
        let icon = app_icon().expect("app icon PNG must decode");
        assert_eq!(icon.size(), (256, 256));

        let ico: &[u8] = include_bytes!("../assets/icon.ico");
        assert!(ico.len() > 22, "icon.ico too short");
        // ICO header: reserved=0, type=1 (icon), count>=4
        assert_eq!(&ico[0..4], &[0, 0, 1, 0]);
        let count = u16::from_le_bytes([ico[4], ico[5]]);
        assert!(count >= 4, "expected multi-resolution ICO, got {count}");
    }
}
