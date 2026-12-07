//! In-app updates. The release pipeline publishes `latest.json` beside the download; Qubit reads it
//! on launch and every few hours, downloads a newer Qubit.app in the background, and swaps it in
//! when you restart (or the next time you quit).
//!
//! What the feed says is never trusted on its own. A download is installed only if its size and
//! SHA-256 match the feed, its Info.plist names this app at the feed's version, and Apple's code
//! signing check says Loopy's Developer ID team signed it and Gatekeeper accepts its notarization.
//!
//! On Windows the feed is `windows/latest.json` and the download a zip of the install folder
//! (`Qubit.exe`, `bin\qubit.exe`, `VERSION`). It installs only if its size and SHA-256 match the
//! feed and its `VERSION` is the feed's; when the release is Authenticode-signed, Windows must also
//! accept `Qubit.exe`'s signature. A detached PowerShell script swaps the folder after Qubit exits.
//!
//! On Linux only the AppImage updates itself: the feed is `linux/latest-<arch>.json` and the
//! download the new AppImage, installed over the old file if its size and SHA-256 match the feed and
//! the `VERSION` inside it is the feed's. A `.deb` install belongs to the package manager.

use crate::workspace::{Workspace, tokio_rt};
use gpui::{Context, Window};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(target_os = "macos")]
const FEED_URL: &str = "https://downloads.tryloopy.app/desktop/qubit/latest.json";
#[cfg(windows)]
const FEED_URL: &str = "https://downloads.tryloopy.app/desktop/qubit/windows/latest.json";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const FEED_URL: &str = "https://downloads.tryloopy.app/desktop/qubit/linux/latest-aarch64.json";
#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
const FEED_URL: &str = "https://downloads.tryloopy.app/desktop/qubit/linux/latest-x86_64.json";
/// The browser version is served by its host, which updates with the desktop app.
#[cfg(target_family = "wasm")]
const FEED_URL: &str = "";
const OS_NAME: &str = if cfg!(windows) {
    "Windows"
} else if cfg!(target_os = "macos") {
    "macOS"
} else {
    "Linux"
};
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const BUNDLE_ID: &str = "app.tryloopy.qubit";
/// The designated requirement of a release build: this bundle id, a Developer ID certificate,
/// issued to Loopy's team (A8X2693XRP).
#[cfg(target_os = "macos")]
const REQUIREMENT: &str = "identifier \"app.tryloopy.qubit\" and anchor apple generic \
    and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] \
    and certificate leaf[subject.OU] = \"A8X2693XRP\"";
/// First check shortly after launch, then on this interval.
const FIRST_CHECK: Duration = Duration::from_secs(8);
const INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);

/// The version this build was cut as (the repo's VERSION file, which also stamps Info.plist).
pub fn current_version() -> &'static str {
    include_str!("../../../VERSION").trim()
}

#[derive(Clone, Debug, Deserialize)]
struct Release {
    version: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String },
    /// Verified and staged; installs on restart or quit.
    Ready { version: String },
    Installing,
    Failed(String),
}

pub struct Updater {
    pub status: UpdateStatus,
    staged: Option<PathBuf>,
    feed: String,
    /// Local testing only: an overridden feed may serve unsigned builds when this is set.
    skip_signature: bool,
    /// Checks are off for snapshot runs and when QUBIT_NO_UPDATES is set.
    pub enabled: bool,
}

impl Updater {
    pub fn new(quiet: bool) -> Self {
        let feed = std::env::var("QUBIT_UPDATE_FEED").ok().filter(|s| !s.is_empty());
        let skip_signature =
            feed.is_some() && std::env::var("QUBIT_UPDATE_SKIP_SIGNATURE").as_deref() == Ok("1");
        Self {
            status: UpdateStatus::Idle,
            staged: None,
            feed: feed.unwrap_or_else(|| FEED_URL.to_string()),
            skip_signature,
            enabled: !quiet && std::env::var_os("QUBIT_NO_UPDATES").is_none(),
        }
    }

    pub fn ready_version(&self) -> Option<&str> {
        match &self.status {
            UpdateStatus::Ready { version } => Some(version),
            _ => None,
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self.status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Installing
        )
    }
}

enum Progress {
    Downloading(String),
    UpToDate,
    Ready(String, PathBuf),
    Failed(String),
}

impl Workspace {
    /// Checks now and then on an interval, and installs a staged update when the app quits.
    pub fn start_updater(&mut self, cx: &mut Context<Self>) {
        if !self.updater.enabled {
            return;
        }
        if self.settings.prefs.auto_update {
            self.start_update_loop(cx);
        }
        self._update_on_quit = Some(cx.on_app_quit(|ws, _| {
            if ws.updater.ready_version().is_some() {
                // Quitting is the restart: swap in the new app without opening it.
                let _ = ws.spawn_installer(false);
            }
            async {}
        }));
    }

    /// The automatic updates setting: start or stop the periodic check.
    pub fn set_auto_update(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings_set(cx, |p| p.auto_update = on);
        if !on {
            self._update_loop = None;
        } else if self.updater.enabled && self._update_loop.is_none() {
            self.start_update_loop(cx);
        }
    }

    fn start_update_loop(&mut self, cx: &mut Context<Self>) {
        self._update_loop = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                if this.update(cx, |ws, cx| ws.check_for_updates(false, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(INTERVAL).await;
            }
        }));
    }

    /// `manual` is the palette command: it reports every outcome in a toast. The automatic check
    /// stays quiet unless an update becomes ready.
    pub fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.updater.busy() {
            if manual {
                self.show_toast("Already checking for updates".into(), cx);
            }
            return;
        }
        if let Some(v) = self.updater.ready_version() {
            if manual {
                self.show_toast(format!("Qubit {v} is ready. Restart to update."), cx);
            }
            return;
        }
        if let Err(reason) = running_bundle() {
            if manual {
                self.show_toast(reason, cx);
            }
            return;
        }

        self.updater.status = UpdateStatus::Checking;
        if manual {
            self.show_toast("Checking for updates…".into(), cx);
        }
        cx.notify();

        let feed = self.updater.feed.clone();
        let skip_signature = self.updater.skip_signature;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio_rt().spawn(async move {
            let outcome = match fetch_and_stage(&feed, skip_signature, &tx).await {
                Ok(Some((version, app))) => Progress::Ready(version, app),
                Ok(None) => Progress::UpToDate,
                Err(e) => Progress::Failed(format!("{e:#}")),
            };
            let _ = tx.send(outcome);
        });

        cx.spawn(async move |this, cx| {
            while let Some(p) = rx.recv().await {
                let done = !matches!(p, Progress::Downloading(_));
                let _ = this.update(cx, |ws, cx| {
                    match p {
                        Progress::Downloading(version) => {
                            ws.updater.status = UpdateStatus::Downloading { version };
                        }
                        Progress::UpToDate => {
                            ws.updater.status = UpdateStatus::UpToDate;
                            if manual {
                                ws.show_toast(format!("Qubit {} is up to date", current_version()), cx);
                            }
                        }
                        Progress::Ready(version, app) => {
                            eprintln!("qubit update: {version} staged at {}", app.display());
                            ws.updater.staged = Some(app);
                            ws.updater.status = UpdateStatus::Ready { version: version.clone() };
                            ws.show_toast(format!("Qubit {version} is ready. Restart to update."), cx);
                        }
                        Progress::Failed(e) => {
                            eprintln!("qubit update: {e}");
                            ws.updater.status = UpdateStatus::Failed(e.clone());
                            if manual {
                                ws.show_toast(format!("Couldn't update: {e}"), cx);
                            }
                        }
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Replaces the running app with the staged one and opens it again.
    pub fn restart_to_update(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        match self.spawn_installer(true) {
            Ok(()) => {
                self.updater.status = UpdateStatus::Installing;
                cx.notify();
                cx.quit();
            }
            Err(e) => {
                self.updater.status = UpdateStatus::Failed(e.clone());
                self.show_toast(format!("Couldn't update: {e}"), cx);
            }
        }
    }

    /// Starts a detached helper that waits for this process to exit, moves the staged app into
    /// place (keeping the old one until the move succeeds) and, for a restart, opens it.
    fn spawn_installer(&mut self, relaunch: bool) -> Result<(), String> {
        let staged = self.updater.staged.take().ok_or("No update is ready")?;
        let bundle = running_bundle()?;
        let dir = staged
            .parent()
            .and_then(Path::parent)
            .ok_or("The staged update has no folder")?
            .to_path_buf();
        launch_installer(&dir, &bundle, &staged, relaunch)
    }
}

#[cfg(target_family = "wasm")]
fn launch_installer(_dir: &Path, _bundle: &Path, _staged: &Path, _relaunch: bool) -> Result<(), String> {
    Err("The web version updates with its host".into())
}

#[cfg(target_family = "wasm")]
fn running_bundle() -> Result<PathBuf, String> {
    Err("The web version updates with its host".into())
}

#[cfg(target_family = "wasm")]
async fn fetch_and_stage(
    _feed: &str,
    _skip_signature: bool,
    _tx: &tokio::sync::mpsc::UnboundedSender<Progress>,
) -> anyhow::Result<Option<(String, PathBuf)>> {
    anyhow::bail!("The web version updates with its host")
}

#[cfg(unix)]
fn launch_installer(dir: &Path, bundle: &Path, staged: &Path, relaunch: bool) -> Result<(), String> {
    {
        let script = dir.join("install.sh");
        std::fs::write(&script, INSTALL_SCRIPT).map_err(|e| format!("writing the installer: {e}"))?;

        use std::os::unix::process::CommandExt;
        Command::new("/bin/sh")
            .arg(&script)
            .arg(std::process::id().to_string())
            .arg(&bundle)
            .arg(&staged)
            .arg(if relaunch { "1" } else { "0" })
            .arg(dir.join("install.log"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // Its own process group, so it outlives the app it replaces.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("starting the installer: {e}"))?;
        Ok(())
    }
}

/// `install.ps1 <pid> <current folder> <new folder> <relaunch 0|1> <log>`: waits for Qubit to
/// exit (its files are locked until then), swaps the folders, and starts the new Qubit.exe.
#[cfg(windows)]
const INSTALL_PS1: &str = r#"param([int]$ProcId, [string]$Current, [string]$New, [string]$Relaunch, [string]$Log)
function Note($m) { Add-Content -Path $Log -Value "$(Get-Date -Format o) $m" }
Note "installing $New over $Current"
try { Wait-Process -Id $ProcId -Timeout 60 -ErrorAction Stop } catch { }
$old = "$Current.qubit-old"
if (Test-Path $old) { Remove-Item -Recurse -Force $old }
$moved = $false
for ($i = 0; $i -lt 50 -and -not $moved; $i++) {
  try { Rename-Item -Path $Current -NewName (Split-Path $old -Leaf) -ErrorAction Stop; $moved = $true } catch { Start-Sleep -Milliseconds 200 }
}
if (-not $moved) { Note "could not move the old app aside"; exit 1 }
try {
  Move-Item -Path $New -Destination $Current -ErrorAction Stop
  # Keep the installer's uninstaller, which lives in the install folder.
  Get-ChildItem -Path $old -Filter 'unins*' -File -ErrorAction SilentlyContinue | Copy-Item -Destination $Current
  Remove-Item -Recurse -Force $old -ErrorAction SilentlyContinue
  Note "installed"
} catch {
  Note "could not move the new app in; restoring: $_"
  Rename-Item -Path $old -NewName (Split-Path $Current -Leaf)
}
if ($Relaunch -eq '1') { Start-Process -FilePath (Join-Path $Current 'Qubit.exe') }
"#;

#[cfg(windows)]
fn launch_installer(dir: &Path, bundle: &Path, staged: &Path, relaunch: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = dir.join("install.ps1");
    std::fs::write(&script, INSTALL_PS1).map_err(|e| format!("writing the installer: {e}"))?;
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(&script)
        .arg(std::process::id().to_string())
        .arg(bundle)
        .arg(staged)
        .arg(if relaunch { "1" } else { "0" })
        .arg(dir.join("install.log"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("starting the installer: {e}"))?;
    Ok(())
}

/// `install.sh <pid> <current app> <new app> <relaunch 0|1> <log>`
#[cfg(target_os = "macos")]
const INSTALL_SCRIPT: &str = r#"#!/bin/sh
pid="$1"; current="$2"; new="$3"; relaunch="$4"; log="$5"
exec >>"$log" 2>&1
echo "$(date) installing $new over $current"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 600 ]; do sleep 0.1; i=$((i + 1)); done
old="$current.qubit-old"
rm -rf "$old"
if ! mv "$current" "$old"; then echo "could not move the old app aside"; exit 1; fi
if mv "$new" "$current"; then
  rm -rf "$old"
  echo "installed"
else
  echo "could not move the new app in; restoring"
  mv "$old" "$current"
fi
if [ "$relaunch" = 1 ]; then open "$current"; fi
"#;

/// `install.sh <pid> <current AppImage> <new AppImage> <relaunch 0|1> <log>`
#[cfg(all(unix, not(target_os = "macos")))]
const INSTALL_SCRIPT: &str = r#"#!/bin/sh
pid="$1"; current="$2"; new="$3"; relaunch="$4"; log="$5"
exec >>"$log" 2>&1
echo "$(date) installing $new over $current"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 600 ]; do sleep 0.1; i=$((i + 1)); done
chmod 755 "$new"
# Copy next to the old file first, so the final rename is atomic even across file systems.
next="$current.qubit-new"
if cp "$new" "$next" && mv -f "$next" "$current"; then
  rm -f "$new"
  echo "installed"
else
  rm -f "$next"
  echo "could not replace $current"
fi
if [ "$relaunch" = 1 ]; then setsid "$current" >/dev/null 2>&1 < /dev/null & fi
"#;

/// The install folder this process runs from (the one holding `Qubit.exe`), if it can replace
/// itself there.
#[cfg(windows)]
fn running_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("finding Qubit.exe: {e}"))?;
    let dir = exe.parent().ok_or("Qubit.exe has no folder")?.to_path_buf();
    if !dir.join("VERSION").is_file() {
        return Err("Updates install into an installed Qubit; this is a development build".into());
    }
    let parent = dir.parent().ok_or("Qubit's folder has no parent")?;
    let probe = parent.join(format!(".qubit-update-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(dir)
        }
        Err(_) => Err(format!(
            "Qubit can't replace itself in {}. Download the new version from usequbit.app.",
            parent.display()
        )),
    }
}

/// The AppImage this process runs from (`$APPIMAGE`), if it can replace it.
#[cfg(all(unix, not(target_os = "macos")))]
fn running_bundle() -> Result<PathBuf, String> {
    let Some(image) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()).map(PathBuf::from) else {
        let exe = std::env::current_exe().map_err(|e| format!("finding Qubit: {e}"))?;
        return Err(if exe.parent().is_some_and(|d| d.join("VERSION").is_file()) {
            "Install the new .deb from usequbit.app/download to update".into()
        } else {
            "Updates install into an installed Qubit; this is a development build".into()
        });
    };
    let parent = image.parent().ok_or("The AppImage has no folder")?;
    let probe = parent.join(format!(".qubit-update-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(image)
        }
        Err(_) => Err(format!(
            "Qubit can't replace itself in {}. Download the new version from usequbit.app.",
            parent.display()
        )),
    }
}

/// The Qubit.app this process runs from, if it can replace itself there.
#[cfg(target_os = "macos")]
fn running_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("finding Qubit.app: {e}"))?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let app = exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("Updates install into Qubit.app; this is a development build")?
        .to_path_buf();
    let shown = app.to_string_lossy();
    if shown.contains("/AppTranslocation/") || shown.starts_with("/Volumes/") {
        return Err("Move Qubit to your Applications folder to get updates".into());
    }
    let parent = app.parent().ok_or("Qubit.app has no folder")?;
    let probe = parent.join(format!(".qubit-update-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(app)
        }
        Err(_) => Err(format!(
            "Qubit can't replace itself in {}. Download the new version from usequbit.app.",
            parent.display()
        )),
    }
}

fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next().unwrap_or(Some(0))?, parts.next().unwrap_or(Some(0))?))
}

fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn updates_dir() -> PathBuf {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
        return local.join("Qubit").join("Updates");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        return home.join("Library/Caches").join(BUNDLE_ID).join("Updates");
    }
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache"))
        .join("qubit")
        .join("updates")
}

#[cfg(not(target_family = "wasm"))]
async fn fetch_and_stage(
    feed: &str,
    skip_signature: bool,
    tx: &tokio::sync::mpsc::UnboundedSender<Progress>,
) -> anyhow::Result<Option<(String, PathBuf)>> {
    use anyhow::{Context as _, bail};

    let client = reqwest::Client::builder()
        .user_agent(format!("Qubit/{} ({OS_NAME})", current_version()))
        .connect_timeout(Duration::from_secs(15))
        .build()?;
    let release: Release = client
        .get(feed)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .context("reaching the update feed")?
        .error_for_status()
        .context("reading the update feed")?
        .json()
        .await
        .context("reading the update feed")?;

    if !is_newer(&release.version, current_version()) {
        return Ok(None);
    }
    if parse_version(&release.version).is_none() || (!release.url.starts_with("https://") && !skip_signature) {
        bail!("the update feed lists an invalid release");
    }
    let _ = tx.send(Progress::Downloading(release.version.clone()));

    // One folder per version; older ones are leftovers from earlier runs.
    let root = updates_dir();
    let dir = root.join(&release.version);
    if let Ok(entries) = std::fs::read_dir(&root) {
        for e in entries.flatten() {
            if e.path() != dir && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).context("creating the update folder")?;

    let zip = dir.join("Qubit.zip");
    let mut resp = client
        .get(&release.url)
        .send()
        .await
        .context("downloading the update")?
        .error_for_status()
        .context("downloading the update")?;
    let mut hasher = Sha256::new();
    let mut bytes = Vec::with_capacity(release.size as usize);
    while let Some(chunk) = resp.chunk().await.context("downloading the update")? {
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > release.size {
            bail!("the download is larger than the feed says");
        }
    }
    if bytes.len() as u64 != release.size {
        bail!("the download is {} bytes, not {}", bytes.len(), release.size);
    }
    let digest = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    if !digest.eq_ignore_ascii_case(release.sha256.trim()) {
        bail!("the download does not match the feed's checksum");
    }
    std::fs::write(&zip, &bytes).context("saving the update")?;
    drop(bytes);

    let version = release.version.clone();
    let app = tokio::task::spawn_blocking(move || verify(&dir, &zip, &version, skip_signature)).await??;
    Ok(Some((release.version, app)))
}

/// Unpacks the zip and checks the folder inside before anything is allowed to run it.
#[cfg(windows)]
fn verify(dir: &Path, zip: &Path, version: &str, skip_signature: bool) -> anyhow::Result<PathBuf> {
    use anyhow::{Context as _, bail};

    let unpacked = dir.join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    // bsdtar ships with Windows 10 and later and reads zips.
    run("tar.exe", &["-xf", &zip.to_string_lossy(), "-C", &unpacked.to_string_lossy()])
        .context("unpacking the update")?;
    let _ = std::fs::remove_file(zip);
    let app = unpacked.join("Qubit");
    if !app.join("Qubit.exe").is_file() {
        bail!("the update has no Qubit.exe");
    }
    let shipped = std::fs::read_to_string(app.join("VERSION")).context("reading the update's version")?;
    if shipped.trim() != version {
        bail!("the update is version {}, not {version}", shipped.trim());
    }
    if !skip_signature {
        // Signed releases must stay signed: once this copy carries a valid signature, an update
        // without one (or with a broken one) is refused.
        let mine = std::env::current_exe()?;
        let status = |p: &Path| {
            run(
                "powershell.exe",
                &["-NoProfile", "-NonInteractive", "-Command", &format!(
                    "(Get-AuthenticodeSignature -LiteralPath '{}').Status",
                    p.to_string_lossy().replace('\'', "''")
                )],
            )
            .map(|s| s.trim().to_string())
        };
        if status(&mine).is_ok_and(|s| s == "Valid") && status(&app.join("Qubit.exe"))? != "Valid" {
            bail!("the update is not signed by Loopy");
        }
    }
    Ok(app)
}

/// Checks the downloaded AppImage: the `VERSION` packed inside it must be the feed's.
#[cfg(all(unix, not(target_os = "macos")))]
fn verify(dir: &Path, zip: &Path, version: &str, _skip_signature: bool) -> anyhow::Result<PathBuf> {
    use anyhow::{Context as _, bail};
    use std::os::unix::fs::PermissionsExt;

    let unpacked = dir.join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    let image = unpacked.join("Qubit.AppImage");
    std::fs::rename(zip, &image).context("saving the update")?;
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o755))?;
    // The AppImage runtime unpacks matching files into ./squashfs-root without starting Qubit
    // (and without FUSE). Its size and SHA-256 already matched the feed.
    let out = Command::new(&image)
        .args(["--appimage-extract", "usr/lib/qubit/VERSION"])
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("reading the update's version")?;
    let version_file = dir.join("squashfs-root/usr/lib/qubit/VERSION");
    let shipped = std::fs::read_to_string(&version_file).context("reading the update's version");
    let _ = std::fs::remove_dir_all(dir.join("squashfs-root"));
    let shipped = shipped?;
    if !out.success() || shipped.trim() != version {
        bail!("the update is version {}, not {version}", shipped.trim());
    }
    Ok(image)
}

/// Unpacks the zip and checks the app inside before anything is allowed to run it.
#[cfg(target_os = "macos")]
fn verify(dir: &Path, zip: &Path, version: &str, skip_signature: bool) -> anyhow::Result<PathBuf> {
    use anyhow::{Context as _, bail};

    let unpacked = dir.join("unpacked");
    run("ditto", &["-x", "-k", &zip.to_string_lossy(), &unpacked.to_string_lossy()])
        .context("unpacking the update")?;
    let _ = std::fs::remove_file(zip);
    let app = unpacked.join("Qubit.app");
    if !app.join("Contents/Info.plist").is_file() {
        bail!("the update has no Qubit.app");
    }

    let plist = app.join("Contents/Info.plist");
    let read = |key: &str| run("plutil", &["-extract", key, "raw", &plist.to_string_lossy()]);
    let id = read("CFBundleIdentifier")?;
    let shipped = read("CFBundleShortVersionString")?;
    if id.trim() != BUNDLE_ID {
        bail!("the update is a different app ({})", id.trim());
    }
    if shipped.trim() != version {
        bail!("the update is version {}, not {version}", shipped.trim());
    }

    if !skip_signature {
        let app_s = app.to_string_lossy();
        run("codesign", &["--verify", "--deep", "--strict", &format!("-R={REQUIREMENT}"), &app_s])
            .context("the update is not signed by Loopy")?;
        run("spctl", &["--assess", "--type", "execute", &app_s])
            .context("Gatekeeper rejected the update")?;
    }
    Ok(app)
}

#[cfg(any(target_os = "macos", windows))]
fn run(cmd: &str, args: &[&str]) -> anyhow::Result<String> {
    let mut command = Command::new(cmd);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = command.output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("{cmd} failed: {}", err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.2.0"));
    }

    #[test]
    fn version_file_parses() {
        assert!(parse_version(current_version()).is_some());
    }
}
