//! Embedded Suisse Intl, JetBrains Mono fonts, Qubit brand mark, and monochrome SVG icons.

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
    "bell",
    "bolt",
    "box",
    "box-multiple",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "circle-check",
    "circle-dot",
    "circle-x",
    "clock",
    "command",
    "copy",
    "cpu",
    "cube",
    "database",
    "dots",
    "download",
    "eye",
    "eye-off",
    "file",
    "file-code",
    "file-text",
    "folder",
    "gauge",
    "grid-dots",
    "helm",
    "hierarchy-2",
    "history",
    "infinity",
    "info-circle",
    "layers",
    "layout-sidebar",
    "link",
    "loader-2",
    "lock",
    "minus",
    "moon",
    "network",
    "package",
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
    "slash",
    "stack-2",
    "sun",
    "table",
    "terminal",
    "trash",
    "x",
];

const QUBIT_ICON_PNG: &[u8] = include_bytes!("../assets/qubit-icon.png");
const QUBIT_ORB_44_PNG: &[u8] = include_bytes!("../assets/qubit-orb-44.png");
const QUBIT_ORB_128_PNG: &[u8] = include_bytes!("../assets/qubit-orb-128.png");

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match path {
            "images/qubit-icon.png" => return Ok(Some(Cow::Borrowed(QUBIT_ICON_PNG))),
            "images/qubit-orb-44.png" => return Ok(Some(Cow::Borrowed(QUBIT_ORB_44_PNG))),
            "images/qubit-orb-128.png" => return Ok(Some(Cow::Borrowed(QUBIT_ORB_128_PNG))),
            _ => {}
        }
        Ok(ICONS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut items: Vec<SharedString> = ICONS
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect();
        for img_path in [
            "images/qubit-icon.png",
            "images/qubit-orb-44.png",
            "images/qubit-orb-128.png",
        ] {
            if img_path.starts_with(path) {
                items.push(SharedString::from(img_path));
            }
        }
        Ok(items)
    }
}

/// Embedded Suisse Intl & JetBrains Mono fonts for GPUI's text system.
pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/SuisseIntl-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/SuisseIntl-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf").as_slice()),
    ]
}
