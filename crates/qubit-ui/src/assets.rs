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
    "agent-claude",
    "agent-codex",
    "agent-muse",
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
    "player-pause",
    "player-stop",
    "plug-connected",
    "plus",
    "radar",
    "refresh",
    "rocket",
    "rotate-clockwise-2",
    "robot",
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
    // Logs toolbar and Helm history (KC)
    "text-wrap",
    "filter",
    "eraser",
    "arrow-back-up",
    // Brand marks for host icons, from Simple Icons (CC0 1.0), simple-icons@16.38.1.
    "os-ubuntu",
    "os-debian",
    "os-redhat",
    "os-fedora",
    "os-archlinux",
    "os-alpinelinux",
    "os-centos",
    "os-rockylinux",
    "os-linuxmint",
    "os-nixos",
    "os-freebsd",
    "os-raspberrypi",
    "os-linux",
    "os-apple",
    "os-docker",
    "os-kubernetes",
    "os-proxmox",
    "os-postgresql",
    "os-redis",
    "os-mongodb",
    "os-nginx",
    "os-cloudflare",
    "os-digitalocean",
    "os-hetzner",
    "os-homeassistant",
    "os-truenas",
    "os-googlecloud",
    // Hosting providers for cluster icons, Simple Icons (CC0 1.0) simple-icons@16.38.1; AWS and
    // Oracle from simple-icons@13.21.0, the last release with them. Azure is Tabler's outline.
    "os-aws",
    "os-oracle",
    "os-akamai",
    "os-vultr",
    "os-ovh",
    "os-scaleway",
    "os-civo",
    "os-rancher",
    "os-openshift",
    "os-k3s",
    "os-talos",
    "os-tailscale",
    "os-openstack",
    "os-vmware",
    "brand-azure",
];

/// Single-colour brand layers (scripts/brand.py writes them); GPUI tints each one.
const BRAND: &[(&str, &[u8])] = &[
    ("brand/mark-face.svg", include_bytes!("../assets/brand/mark-face.svg")),
    ("brand/mark-sliver.svg", include_bytes!("../assets/brand/mark-sliver.svg")),
    ("brand/wordmark.svg", include_bytes!("../assets/brand/wordmark.svg")),
    // Full-colour product logos, drawn with `img` (see `qubit_glyph`).
    ("logos/argocd.svg", include_bytes!("../assets/logos/argocd.svg")),
];

/// The welcome tour's art (scripts/onboarding-art.py), drawn with `img`.
const ONBOARDING: &[(&str, &[u8])] = &[
    ("onboarding/step1-light.jpg", include_bytes!("../assets/onboarding/step1-light.jpg")),
    ("onboarding/step1-dark.jpg", include_bytes!("../assets/onboarding/step1-dark.jpg")),
    ("onboarding/step2-light.jpg", include_bytes!("../assets/onboarding/step2-light.jpg")),
    ("onboarding/step2-dark.jpg", include_bytes!("../assets/onboarding/step2-dark.jpg")),
    ("onboarding/step3-light.jpg", include_bytes!("../assets/onboarding/step3-light.jpg")),
    ("onboarding/step3-dark.jpg", include_bytes!("../assets/onboarding/step3-dark.jpg")),
    ("onboarding/step4-light.jpg", include_bytes!("../assets/onboarding/step4-light.jpg")),
    ("onboarding/step4-dark.jpg", include_bytes!("../assets/onboarding/step4-dark.jpg")),
    ("onboarding/step5-light.jpg", include_bytes!("../assets/onboarding/step5-light.jpg")),
    ("onboarding/step5-dark.jpg", include_bytes!("../assets/onboarding/step5-dark.jpg")),
    ("onboarding/step6-light.jpg", include_bytes!("../assets/onboarding/step6-light.jpg")),
    ("onboarding/step6-dark.jpg", include_bytes!("../assets/onboarding/step6-dark.jpg")),
    // The sign-in screen's art (scripts/login-art.py).
    ("login/art-light.jpg", include_bytes!("../assets/login/art-light.jpg")),
    ("login/art-dark.jpg", include_bytes!("../assets/login/art-dark.jpg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .chain(BRAND)
            .chain(ONBOARDING)
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let items: Vec<SharedString> = ICONS
            .iter()
            .chain(BRAND)
            .chain(ONBOARDING)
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
        // File and folder icons (file_icons.rs).
        Cow::Borrowed(include_bytes!("../assets/fonts/file-icons/file-icons.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/file-icons/fontawesome.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/file-icons/mfizz.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/file-icons/devopicons.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/file-icons/octicons.ttf").as_slice()),
        // The browser has no system monospace face (OFL, from Zed's assets).
        #[cfg(target_family = "wasm")]
        Cow::Borrowed(include_bytes!("../assets/fonts/lilex/Lilex-Regular.ttf").as_slice()),
        #[cfg(target_family = "wasm")]
        Cow::Borrowed(include_bytes!("../assets/fonts/lilex/Lilex-Bold.ttf").as_slice()),
    ]
}
