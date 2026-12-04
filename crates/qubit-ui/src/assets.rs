//! Embedded Suisse Intl fonts, the Qubit mark and wordmark, product logos and monochrome SVG icons.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((
                concat!("icons/", $name, ".svg"),
                include_bytes!(concat!("../assets/icons/", $name, ".svg")),
            )),*
        ];
    };
}

icons![
    "activity",
    "alert-octagon",
    "alert-triangle",
    "arrow-down",
    "arrow-left",
    "arrow-right",
    "arrow-up",
    "arrow-up-right",
    "arrows-exchange",
    "bell",
    "bolt",
    "box",
    "box-multiple",
    "brand-apple",
    "brand-debian",
    "brand-docker",
    "brand-kubernetes",
    "brand-kubernetes-fill",
    "brand-redhat",
    "brand-ubuntu",
    "brand-windows",
    "building",
    "certificate",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "circle-check",
    "circle-dot",
    "circle-x",
    "clock",
    "cloud",
    "code",
    "command",
    "copy",
    "corner-left-up",
    "cpu",
    "crown",
    "cube",
    "database",
    "device-desktop",
    "dots",
    "download",
    "eye",
    "eye-off",
    "file",
    "file-code",
    "file-text",
    "fingerprint",
    "folder",
    "folder-plus",
    "gauge",
    "grid-dots",
    "helm",
    "hierarchy-2",
    "history",
    "infinity",
    "info-circle",
    "key",
    "layers",
    "layout-grid",
    "layout-sidebar",
    "link",
    "list",
    "loader-2",
    "lock",
    "lock-open",
    "logout",
    "mail",
    "minus",
    "moon",
    "network",
    "package",
    "pencil",
    "player-play",
    "player-stop",
    "plug-connected",
    "plus",
    "radar",
    "refresh",
    "rocket",
    "rotate-clockwise-2",
    "route",
    "search",
    "selector",
    "server",
    "settings",
    "shield",
    "shield-check",
    "shield-lock",
    "slash",
    "stack-2",
    "sun",
    "table",
    "tag",
    "terminal",
    "trash",
    "upload",
    "user",
    "user-plus",
    "users",
    "world",
    "x",
];

/// Single-colour brand layers (scripts/brand.py writes them); GPUI tints each one.
const BRAND: &[(&str, &[u8])] = &[
    ("brand/mark-face.svg", include_bytes!("../assets/brand/mark-face.svg")),
    ("brand/mark-sliver.svg", include_bytes!("../assets/brand/mark-sliver.svg")),
    ("brand/wordmark.svg", include_bytes!("../assets/brand/wordmark.svg")),
    // Full-colour product logos, drawn with `img` (see `qubit_glyph`).
    ("logos/argocd.svg", include_bytes!("../assets/logos/argocd.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .chain(BRAND)
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let items: Vec<SharedString> = ICONS
            .iter()
            .chain(BRAND)
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect();
        Ok(items)
    }
}

/// Embedded Suisse Intl & Macintosh Skeletal Filled fonts for GPUI's text system
/// (monospace uses macOS system Menlo).
pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/SuisseIntl-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/SuisseIntl-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/MacintoshSkeletalFilled.otf").as_slice()),
    ]
}
