//! Kubeconfig files added in Settings, and how each context looks: a display name and a squircle
//! icon (a provider's mark on its colour, a plain glyph, or a picture). Contexts nobody has set up
//! get a guess from their name and API server (an EKS ARN wears AWS's mark).

use crate::settings::AppSettings;
use crate::ssh::widgets::{HostPreset, host_squircle, parse_color};
use crate::workspace::Workspace;
use gpui::{AnyElement, Context, ObjectFit, div, img, prelude::*};
use qubit_kube::KubeContextInfo;
use qubit_ui::{QubitTheme, alpha, spx as px};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A context's own name and icon. Unset fields fall back to the context name and the guess.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClusterLook {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A glyph from `CLUSTER_PRESETS` or `CLUSTER_ICONS`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// `#rrggbb`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// A picture copied into the app's data folder; wins over the glyph.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

impl ClusterLook {
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.icon.is_none() && self.color.is_none() && self.image.is_none()
    }
}

const fn preset(glyph: &'static str, color: &'static str) -> HostPreset {
    HostPreset { glyph, color }
}

/// Where clusters run: each provider's mark on its brand colour.
pub const CLUSTER_PRESETS: [HostPreset; 24] = [
    preset("os-kubernetes", "#326ce5"),
    preset("os-aws", "#ff9900"),
    preset("os-googlecloud", "#4285f4"),
    preset("brand-azure", "#0078d4"),
    preset("os-digitalocean", "#0080ff"),
    preset("os-akamai", "#0096d6"),
    preset("os-hetzner", "#d50c2d"),
    preset("os-vultr", "#007bfc"),
    preset("os-ovh", "#123f6d"),
    preset("os-scaleway", "#4f0599"),
    preset("os-civo", "#239dff"),
    preset("os-oracle", "#f80000"),
    preset("os-cloudflare", "#f38020"),
    preset("os-rancher", "#0075a8"),
    preset("os-openshift", "#ee0000"),
    preset("os-k3s", "#ffc61c"),
    preset("os-talos", "#ff7300"),
    preset("os-tailscale", "#3a3a3c"),
    preset("os-docker", "#2496ed"),
    preset("os-proxmox", "#e57000"),
    preset("os-vmware", "#607078"),
    preset("os-openstack", "#ed1944"),
    preset("os-raspberrypi", "#a22846"),
    preset("os-apple", "#3a3a3c"),
];

/// Plain glyphs, in the context's colour.
pub const CLUSTER_ICONS: [&str; 12] = [
    "cube", "server", "cloud", "database", "world", "rocket", "network", "shield-lock", "building", "layers", "cpu",
    "device-desktop",
];

/// The colours offered (the hosts' palette).
pub use crate::ssh::widgets::HOST_COLORS as CLUSTER_COLORS;

fn known_glyph(g: &str) -> Option<&'static str> {
    CLUSTER_PRESETS.iter().map(|p| p.glyph).chain(CLUSTER_ICONS).find(|x| *x == g)
}

/// The mark a context gets before anyone picks one, from its name and API server.
pub fn auto_look(info: &KubeContextInfo) -> (&'static str, Option<&'static str>) {
    let name = info.name.to_ascii_lowercase();
    let server = info.server.to_ascii_lowercase();
    let preset = |g: &str| CLUSTER_PRESETS.iter().find(|p| p.glyph == g).map(|p| (p.glyph, Some(p.color)));
    let pick = if info.is_demo {
        preset("os-kubernetes")
    } else if name.starts_with("arn:aws:eks") || server.contains(".eks.amazonaws.com") {
        preset("os-aws")
    } else if name.starts_with("gke_") || server.contains("container.googleapis") {
        preset("os-googlecloud")
    } else if server.contains(".azmk8s.io") {
        preset("brand-azure")
    } else if name.starts_with("do-") || server.contains("k8s.ondigitalocean.com") {
        preset("os-digitalocean")
    } else if server.contains("linodelke.net") || name.starts_with("lke") {
        preset("os-akamai")
    } else if server.contains("vultr") {
        preset("os-vultr")
    } else if server.contains(".ovh.") {
        preset("os-ovh")
    } else if server.contains("scw.cloud") {
        preset("os-scaleway")
    } else if server.contains("civo.com") {
        preset("os-civo")
    } else if server.contains("oraclecloud.com") {
        preset("os-oracle")
    } else if name.ends_with(".ts.net") || server.contains(".ts.net") {
        preset("os-tailscale")
    } else if name.starts_with("k3d-") || name.contains("k3s") {
        preset("os-k3s")
    } else if name == "docker-desktop" {
        preset("os-docker")
    } else {
        None
    };
    pick.unwrap_or(("os-kubernetes", None))
}

/// Read the added files from the settings into the kubeconfig loader.
pub fn load_added_kubeconfigs(prefs: &AppSettings) {
    qubit_kube::set_extra_kubeconfigs(prefs.kubeconfigs.iter().map(PathBuf::from).collect());
}

/// `~/…` for a path under the home folder.
pub fn tilde(path: &Path) -> String {
    let s = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}

/// A context's squircle: its picture, else its glyph on its colour.
pub fn squircle(info: &KubeContextInfo, look: Option<&ClusterLook>, size: f32, t: &QubitTheme) -> AnyElement {
    if let Some(path) = look.and_then(|l| l.image.as_deref()).filter(|p| Path::new(p).exists()) {
        return div()
            .size(px(size))
            .flex_shrink_0()
            .rounded(px(size * 0.3))
            .overflow_hidden()
            .bg(alpha(t.ink, 0.08))
            .child(img(PathBuf::from(path)).size_full().object_fit(ObjectFit::Cover))
            .into_any_element();
    }
    let (auto_glyph, auto_color) = auto_look(info);
    let chosen_icon = look.and_then(|l| l.icon.as_deref()).and_then(known_glyph);
    let chosen_color = look.and_then(|l| l.color.as_deref());
    let glyph = chosen_icon.unwrap_or(auto_glyph);
    // Picking a glyph or a colour takes over from the guess; picking only one leaves the other unset.
    let color = if chosen_icon.is_some() || chosen_color.is_some() { chosen_color } else { auto_color };
    host_squircle(glyph, parse_color(color), alpha(t.ink, 0.08), t.ink_soft, size).into_any_element()
}

impl Workspace {
    pub(crate) fn cluster_look(&self, name: &str) -> Option<&ClusterLook> {
        self.settings.prefs.cluster_looks.get(name)
    }

    /// What the app calls a context: its display name, else its kubeconfig name.
    pub(crate) fn context_label(&self, name: &str) -> String {
        self.cluster_look(name)
            .and_then(|l| l.name.as_deref())
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| name.to_string())
    }

    pub(crate) fn context_squircle(&self, idx: usize, size: f32, t: &QubitTheme) -> AnyElement {
        match self.contexts.get(idx) {
            Some(info) => squircle(info, self.cluster_look(&info.name), size, t),
            None => div().size(px(size)).into_any_element(),
        }
    }

    /// Change one context's look and save it.
    pub(crate) fn set_cluster_look(&mut self, name: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut ClusterLook)) {
        let name = name.to_string();
        self.settings_set(cx, move |p| {
            let look = p.cluster_looks.entry(name.clone()).or_default();
            f(look);
            if look.is_empty() {
                p.cluster_looks.remove(&name);
            }
        });
    }

    /// Read the contexts again (after a kubeconfig file was added or removed), staying on the
    /// open one when it's still there.
    pub(crate) fn reload_contexts(&mut self, cx: &mut Context<Self>) {
        load_added_kubeconfigs(&self.settings.prefs);
        self.refresh_kube_files();
        let active = self.contexts.get(self.active_context_idx).map(|c| c.name.clone());
        let old = std::mem::replace(&mut self.contexts, qubit_kube::list_contexts());
        if self.mesh.active() {
            self.mesh_remap(&old);
            if self.mesh.active() {
                cx.notify();
                return;
            }
        }
        match active.and_then(|n| self.contexts.iter().position(|c| c.name == n)) {
            Some(i) => self.active_context_idx = i,
            None => {
                self.active_context_idx = usize::MAX;
                let i = self.contexts.iter().position(|c| c.is_current).unwrap_or(0);
                self.switch_context(i, cx);
            }
        }
        cx.notify();
    }

    /// Pick kubeconfig files to add.
    pub(crate) fn add_kubeconfigs(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| ws.add_kubeconfig_paths(paths, cx));
        })
        .detach();
    }

    pub(crate) fn add_kubeconfig_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let before = self.contexts.len();
        let known = qubit_kube::kubeconfig_paths();
        let mut added = Vec::new();
        for path in paths {
            let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            match qubit_kube::contexts_in(&path) {
                Some(c) if !c.is_empty() => {
                    if !known.contains(&path) {
                        added.push(path.display().to_string());
                    }
                }
                Some(_) => self.show_toast(format!("{file} has no contexts"), cx),
                None => self.show_toast(format!("{file} isn't a kubeconfig"), cx),
            }
        }
        if added.is_empty() {
            return;
        }
        self.settings_set(cx, |p| p.kubeconfigs.extend(added));
        self.reload_contexts(cx);
        let n = self.contexts.len().saturating_sub(before);
        self.show_toast(format!("Added {n} context{}", if n == 1 { "" } else { "s" }), cx);
    }

    pub(crate) fn remove_kubeconfig(&mut self, path: &str, cx: &mut Context<Self>) {
        let path = path.to_string();
        self.settings_set(cx, |p| p.kubeconfigs.retain(|k| *k != path));
        self.reload_contexts(cx);
    }

    /// Pick a picture for a context's icon. It's copied into the data folder, so moving or
    /// deleting the original doesn't lose it.
    pub(crate) fn pick_cluster_image(&mut self, name: String, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(src) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |ws, cx| match copy_image(&name, &src) {
                Ok(dest) => {
                    let old = ws.cluster_look(&name).and_then(|l| l.image.clone());
                    ws.set_cluster_look(&name, cx, |l| l.image = Some(dest.display().to_string()));
                    if let Some(old) = old {
                        let _ = std::fs::remove_file(old);
                    }
                }
                Err(e) => ws.show_toast(e, cx),
            });
        })
        .detach();
    }

    pub(crate) fn clear_cluster_image(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(old) = self.cluster_look(name).and_then(|l| l.image.clone()) {
            let _ = std::fs::remove_file(old);
        }
        self.set_cluster_look(name, cx, |l| l.image = None);
    }
}

fn copy_image(context: &str, src: &Path) -> Result<PathBuf, String> {
    let ext = src.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg") {
        return Err("Pick a PNG, JPEG, GIF, WebP or SVG".into());
    }
    let size = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    if size > 8 * 1024 * 1024 {
        return Err("Pick a picture under 8 MB".into());
    }
    let dir = qubit_vault::QubitVault::default_data_dir().join("cluster-icons");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the picture: {e}"))?;
    let safe: String = context.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let stamp = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    // A new name each time, so the image cache never shows the old picture.
    let dest = dir.join(format!("{safe}-{stamp}.{ext}"));
    std::fs::copy(src, &dest).map_err(|e| format!("Couldn't save the picture: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(name: &str, server: &str) -> KubeContextInfo {
        KubeContextInfo {
            name: name.into(),
            cluster: String::new(),
            user: String::new(),
            namespace: None,
            server: server.into(),
            is_current: false,
            is_demo: false,
        }
    }

    #[test]
    fn guesses_the_provider() {
        assert_eq!(auto_look(&ctx("arn:aws:eks:us-west-1:1:cluster/x", "")).0, "os-aws");
        assert_eq!(auto_look(&ctx("prod", "https://x.gr7.us-east-1.eks.amazonaws.com")).0, "os-aws");
        assert_eq!(auto_look(&ctx("gke_p_z_c", "https://1.2.3.4")).0, "os-googlecloud");
        assert_eq!(auto_look(&ctx("aks", "https://a.hcp.westeurope.azmk8s.io:443")).0, "brand-azure");
        assert_eq!(auto_look(&ctx("k8s-operator.tail1.ts.net", "")).0, "os-tailscale");
        assert_eq!(auto_look(&ctx("whatever", "https://10.0.0.1")), ("os-kubernetes", None));
    }

    #[test]
    fn every_preset_and_glyph_is_known() {
        for p in &CLUSTER_PRESETS {
            assert_eq!(known_glyph(p.glyph), Some(p.glyph));
        }
        let (g, _) = auto_look(&ctx("arn:aws:eks:x", ""));
        assert!(known_glyph(g).is_some());
    }

    #[test]
    fn an_unset_look_saves_as_nothing() {
        assert_eq!(serde_json::to_string(&ClusterLook::default()).unwrap(), "{}");
        let l: ClusterLook = serde_json::from_str(r##"{"name":"Prod","color":"#3b6ff5"}"##).unwrap();
        assert_eq!(l.name.as_deref(), Some("Prod"));
        assert!(!l.is_empty());
    }
}
