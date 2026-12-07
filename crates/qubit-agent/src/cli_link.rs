//! The `qubit` command as a link in a folder every shell searches (`/usr/local/bin/qubit`) to the
//! binary inside the app (`Qubit.app/Contents/Resources/bin/qubit`). A link, not a copy, so an
//! app update is a command update. Where the owner can't write (the usual `/usr/local/bin`), the
//! link is made through macOS's administrator prompt; nothing of Qubit's runs as root but
//! `mkdir` and `ln`. The link on disk is the state, read every time, never remembered.
//!
//! On Windows there is no link: the app's `bin` folder goes on the user's `PATH` (the registry's
//! `HKCU\Environment`), and "the link" is whichever `qubit.exe` that `PATH` finds first.
//!
//! On Linux the install folder (`/opt/qubit`: `Qubit`, `bin/qubit`, `agents/`, `VERSION`) is the
//! bundle. The `.deb` ships `/usr/bin/qubit` itself; otherwise the link is `~/.local/bin/qubit`,
//! which needs no administrator. An AppImage's files vanish when it exits, so its command and
//! agents are mirrored into `~/.local/share/qubit/appimage` and linked from there.

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;


/// Where the link goes (on Windows, the name `PATH` is searched for).
pub fn standard_link() -> PathBuf {
    if cfg!(windows) {
        return PathBuf::from("qubit");
    }
    if cfg!(target_os = "macos") {
        return PathBuf::from("/usr/local/bin/qubit");
    }
    // The package's own link, when this machine has it.
    let packaged = Path::new("/usr/bin/qubit");
    if std::fs::symlink_metadata(packaged).is_ok() {
        return packaged.to_path_buf();
    }
    home().join(".local/bin/qubit")
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

const OS: &str = if cfg!(windows) {
    "Windows"
} else if cfg!(target_os = "macos") {
    "macOS"
} else {
    "Linux"
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    NotInstalled,
    Installed,
    /// Something else holds the link's place: another program, or another copy of Qubit.
    Taken,
    /// This copy has no command to link, or will be gone later (a build folder, a disk image).
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallResult {
    Installed,
    /// The owner closed the password prompt. Nothing changed, nothing is wrong.
    Cancelled,
    Refused(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkError {
    NeedsAdministrator,
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::NeedsAdministrator => f.write_str("needs an administrator"),
            LinkError::Cancelled => f.write_str("cancelled"),
            LinkError::Failed(d) => f.write_str(d),
        }
    }
}

/// The file system as the link needs it: the real one with macOS's prompt, or a fake in tests.
pub trait Links {
    /// Whether anything is at the path, a link whose target is gone included.
    fn has_entry(&self, path: &Path) -> bool;
    /// Where the link at the path points, or `None` when it isn't a link.
    fn destination(&self, path: &Path) -> Option<PathBuf>;
    fn link(&self, path: &Path, target: &Path) -> Result<(), LinkError>;
    fn link_as_administrator(&self, path: &Path, target: &Path) -> Result<(), LinkError>;
}

/// Why a copy of the app can't offer the command: a link into a disk image or a translocated
/// copy would dangle once it's gone, and a build folder isn't an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationProblem {
    NotAppBundle,
    Translocated,
    ReadOnlyVolume,
}

pub fn location_problem(bundle: &Path) -> Option<LocationProblem> {
    if cfg!(windows) {
        return None;
    }
    if !cfg!(target_os = "macos") {
        return (!bundle.join("VERSION").is_file()).then_some(LocationProblem::NotAppBundle);
    }
    if bundle.extension().and_then(|e| e.to_str()) != Some("app") {
        return Some(LocationProblem::NotAppBundle);
    }
    if bundle.to_string_lossy().contains("/AppTranslocation/") {
        return Some(LocationProblem::Translocated);
    }
    if is_read_only_volume(bundle) {
        return Some(LocationProblem::ReadOnlyVolume);
    }
    None
}

#[cfg(unix)]
fn is_read_only_volume(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a properly sized out-parameter.
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
    rc == 0 && (st.f_flag & libc::ST_RDONLY) != 0
}

#[cfg(not(unix))]
fn is_read_only_volume(_: &Path) -> bool {
    false
}

/// The `.app` folder around a running executable, if it runs from one. On Windows, the install
/// folder holding `Qubit.exe`; on Linux, the one holding `Qubit` and `VERSION` (for an AppImage,
/// its stable mirror).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        return exe.parent().map(Path::to_path_buf);
    }
    if !cfg!(target_os = "macos") {
        let dir = exe.parent()?;
        if !dir.join("VERSION").is_file() {
            return None;
        }
        let appdir = std::env::var_os("APPDIR").filter(|d| !d.is_empty()).map(PathBuf::from);
        if appdir.is_some_and(|a| dir.starts_with(a)) {
            return appimage_mirror(dir).ok();
        }
        return Some(dir.to_path_buf());
    }
    exe.ancestors().find(|p| p.extension().and_then(|e| e.to_str()) == Some("app")).map(Path::to_path_buf)
}

/// The command inside a bundle.
pub fn command_in(bundle: &Path) -> PathBuf {
    if cfg!(windows) {
        return bundle.join("bin").join("qubit.exe");
    }
    if !cfg!(target_os = "macos") {
        return bundle.join("bin/qubit");
    }
    bundle.join("Contents/Resources/bin/qubit")
}

/// The folder of things a bundle ships beside the app (`agents`, `bin`).
pub fn resources_in(bundle: &Path) -> PathBuf {
    if !cfg!(target_os = "macos") {
        return bundle.to_path_buf();
    }
    bundle.join("Contents/Resources")
}

/// Copies an AppImage's `bin/qubit`, `agents` and `VERSION` to `~/.local/share/qubit/appimage`
/// (again whenever the version changes) and notes the AppImage's path in `APPIMAGE` there, so
/// the command can start the app. Answers the mirror.
pub fn appimage_mirror(dir: &Path) -> std::io::Result<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"));
    let mirror = data.join("qubit").join("appimage");
    let version = std::fs::read_to_string(dir.join("VERSION"))?;
    let current = std::fs::read_to_string(mirror.join("VERSION")).unwrap_or_default();
    if current != version || !mirror.join("bin/qubit").is_file() {
        let fresh = data.join("qubit").join(format!(".appimage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&fresh);
        copy_tree(dir.join("bin"), &fresh.join("bin"))?;
        if dir.join("agents").is_dir() {
            copy_tree(dir.join("agents"), &fresh.join("agents"))?;
        }
        std::fs::write(fresh.join("VERSION"), &version)?;
        let _ = std::fs::remove_dir_all(&mirror);
        std::fs::rename(&fresh, &mirror)?;
    }
    if let Some(image) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) {
        let noted = mirror.join("APPIMAGE");
        let image = image.to_string_lossy().into_owned();
        if std::fs::read_to_string(&noted).ok().as_deref() != Some(image.as_str()) {
            std::fs::write(noted, image)?;
        }
    }
    Ok(mirror)
}

fn copy_tree(from: PathBuf, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(&from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        // Follows links: the mirror must not point back into the AppImage.
        if std::fs::metadata(entry.path())?.is_dir() {
            copy_tree(entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

pub struct CommandLineTool<'a> {
    links: &'a dyn Links,
    command: Option<PathBuf>,
    link: PathBuf,
}

impl<'a> CommandLineTool<'a> {
    pub fn new(links: &'a dyn Links, bundle: Option<&Path>, link: PathBuf) -> Self {
        let command = bundle
            .filter(|b| location_problem(b).is_none())
            .map(command_in)
            .filter(|c| c.exists());
        Self { links, command, link }
    }

    /// For tests and builds that carry the command somewhere other than a bundle.
    pub fn with_command(links: &'a dyn Links, command: Option<PathBuf>, link: PathBuf) -> Self {
        Self { links, command, link }
    }

    pub fn link_path(&self) -> &Path {
        &self.link
    }

    pub fn state(&self) -> LinkState {
        let Some(command) = &self.command else {
            return LinkState::Unavailable;
        };
        if !self.links.has_entry(&self.link) {
            return LinkState::NotInstalled;
        }
        let Some(dest) = self.links.destination(&self.link) else {
            return LinkState::Taken;
        };
        if normal(&dest) == normal(command) {
            return LinkState::Installed;
        }
        // A link to nothing is what a moved or deleted copy of Qubit leaves; it is replaced.
        if self.links.has_entry(&dest) { LinkState::Taken } else { LinkState::NotInstalled }
    }

    /// Links without asking where the owner may write, through macOS's prompt where not.
    pub fn install(&self) -> InstallResult {
        match self.state() {
            LinkState::Installed => InstallResult::Installed,
            LinkState::Unavailable => InstallResult::Refused(if cfg!(target_os = "macos") {
                "This copy of Qubit has no command to install. Move Qubit to Applications first.".into()
            } else {
                "This copy of Qubit has no command to install. Install Qubit first.".into()
            }),
            LinkState::Taken => InstallResult::Refused(format!(
                "{} is another program. Remove it, then install again.",
                self.link.display()
            )),
            LinkState::NotInstalled => {
                let command = self.command.clone().expect("state checked");
                match self.links.link(&self.link, &command) {
                    Ok(()) => InstallResult::Installed,
                    Err(LinkError::NeedsAdministrator) => match self.links.link_as_administrator(&self.link, &command) {
                        Ok(()) => InstallResult::Installed,
                        Err(LinkError::Cancelled) => InstallResult::Cancelled,
                        Err(e) => InstallResult::Refused(format!("{OS} didn't install the qubit command. {e}")),
                    },
                    Err(LinkError::Cancelled) => InstallResult::Cancelled,
                    Err(e) => InstallResult::Refused(format!("{OS} didn't install the qubit command. {e}")),
                }
            }
        }
    }
}

fn normal(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// What `osascript` says when the owner closes the password prompt.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const CANCELLED_MARKER: &str = "(-128)";
/// How the script ends when something appeared at the link's path since it was checked.
#[cfg_attr(windows, allow(dead_code))]
const TAKEN_STATUS: i32 = 73;

/// An AppleScript string literal. The shell's own quoting is AppleScript's `quoted form of`, so a
/// path with a space or a quote stays one argument.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn literal(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The AppleScript that makes the link as an administrator. The path is checked again as root:
/// the prompt can wait minutes, and `ln -f` would replace a program installed meanwhile.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn administrator_script(link: &Path, target: &Path) -> String {
    let link_s = link.to_string_lossy();
    let folder = link.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| "/".into());
    let refuse_taken = format!(
        "\"if [ -e \" & quoted form of {} & \" ]; then exit {TAKEN_STATUS}; fi; \"",
        literal(&link_s)
    );
    let make_folder = format!("\"/bin/mkdir -p \" & quoted form of {}", literal(&folder));
    let make_link = format!(
        "\"/bin/ln -sfn \" & quoted form of {} & \" \" & quoted form of {}",
        literal(&target.to_string_lossy()),
        literal(&link_s)
    );
    let prompt = literal(&format!("Qubit wants to install the qubit command in {folder}."));
    format!(
        "do shell script {refuse_taken} & {make_folder} & \" && \" & {make_link} with prompt {prompt} with administrator privileges"
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn administrator_outcome(code: Option<i32>, stderr: &str) -> Result<(), LinkError> {
    if code == Some(0) {
        return Ok(());
    }
    if stderr.contains(CANCELLED_MARKER) {
        return Err(LinkError::Cancelled);
    }
    if stderr.contains(&format!("({TAKEN_STATUS})")) {
        return Err(LinkError::Failed("Another program is there now. Remove it, then install again.".into()));
    }
    Err(LinkError::Failed(stderr.trim().to_string()))
}

/// The real file system and macOS's password prompt (on Windows, the user's `PATH`).
pub struct SystemLinks;

#[cfg(unix)]
use std::os::unix::fs::symlink;

/// The browser (wasm) has no file system to link in.
#[cfg(not(any(unix, windows)))]
fn symlink(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "the qubit command needs the Qubit desktop app"))
}

#[cfg(not(windows))]
impl Links for SystemLinks {
    fn has_entry(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    fn destination(&self, path: &Path) -> Option<PathBuf> {
        let dest = std::fs::read_link(path).ok()?;
        Some(if dest.is_absolute() { dest } else { path.parent().unwrap_or(Path::new("/")).join(dest) })
    }

    fn link(&self, path: &Path, target: &Path) -> Result<(), LinkError> {
        let perm = |e: &std::io::Error| {
            matches!(e.kind(), std::io::ErrorKind::PermissionDenied) || e.raw_os_error() == Some(1)
        };
        let map = |e: std::io::Error| if perm(&e) { LinkError::NeedsAdministrator } else { LinkError::Failed(e.to_string()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(map)?;
        }
        if self.has_entry(path) {
            std::fs::remove_file(path).map_err(map)?;
        }
        symlink(target, path).map_err(map)
    }

    #[cfg(not(target_os = "macos"))]
    fn link_as_administrator(&self, path: &Path, target: &Path) -> Result<(), LinkError> {
        let folder = path.parent().unwrap_or(Path::new("/"));
        let out = Command::new("pkexec")
            .args(["/bin/sh", "-c", &format!(r#"if [ -e "$1" ]; then exit {TAKEN_STATUS}; fi; mkdir -p "$2" && ln -sfn "$3" "$1""#), "sh"])
            .arg(path)
            .arg(folder)
            .arg(target)
            .output()
            .map_err(|e| LinkError::Failed(e.to_string()))?;
        match out.status.code() {
            Some(0) => Ok(()),
            Some(126) | Some(127) => Err(LinkError::Cancelled),
            Some(TAKEN_STATUS) => Err(LinkError::Failed("Another program is there now. Remove it, then install again.".into())),
            _ => Err(LinkError::Failed(String::from_utf8_lossy(&out.stderr).trim().to_string())),
        }
    }

    #[cfg(target_os = "macos")]
    fn link_as_administrator(&self, path: &Path, target: &Path) -> Result<(), LinkError> {
        let out = Command::new("/usr/bin/osascript")
            .args(["-e", &administrator_script(path, target)])
            .output()
            .map_err(|e| LinkError::Failed(e.to_string()))?;
        administrator_outcome(out.status.code(), &String::from_utf8_lossy(&out.stderr))
    }
}

#[cfg(windows)]
mod windows_path {
    use super::LinkError;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// Runs a PowerShell snippet and answers its trimmed output.
    fn powershell(script: &str) -> Result<String, LinkError> {
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| LinkError::Failed(e.to_string()))?;
        if !out.status.success() {
            return Err(LinkError::Failed(String::from_utf8_lossy(&out.stderr).trim().to_string()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// The `PATH` a new terminal gets: the machine's, then the user's.
    pub fn fresh_path() -> String {
        powershell("[Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')")
            .unwrap_or_default()
    }

    /// The first `<name>.exe` a new terminal's `PATH` finds.
    pub fn find(name: &str) -> Option<PathBuf> {
        fresh_path()
            .split(';')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d.trim_matches('"')).join(format!("{name}.exe")))
            .find(|p| p.is_file())
    }

    /// Takes `dir` off the user's `PATH`.
    pub fn remove(dir: &Path) -> Result<(), LinkError> {
        let dir = dir.to_string_lossy().replace('\'', "''");
        powershell(&format!(
            "$p=[Environment]::GetEnvironmentVariable('Path','User'); if ($p) {{ \
             [Environment]::SetEnvironmentVariable('Path', (($p.Split(';') | Where-Object {{ $_ -and $_ -ne '{dir}' }}) -join ';'), 'User') }}"
        ))
        .map(|_| ())
    }

    /// Appends `dir` to the user's `PATH` (Windows tells running programs it changed).
    pub fn add(dir: &Path) -> Result<(), LinkError> {
        let dir = dir.to_string_lossy().replace('\'', "''");
        powershell(&format!(
            "$p=[Environment]::GetEnvironmentVariable('Path','User'); \
             $parts=@(); if ($p) {{ $parts=$p.Split(';') | Where-Object {{ $_ -and $_ -ne '{dir}' }} }}; \
             [Environment]::SetEnvironmentVariable('Path', (($parts + '{dir}') -join ';'), 'User')"
        ))
        .map(|_| ())
    }
}

/// On Windows the "link" is the user's `PATH`: `path` is the name it searches for.
#[cfg(windows)]
impl Links for SystemLinks {
    fn has_entry(&self, path: &Path) -> bool {
        windows_path::find(&path.to_string_lossy()).is_some()
    }

    fn destination(&self, path: &Path) -> Option<PathBuf> {
        windows_path::find(&path.to_string_lossy())
    }

    fn link(&self, _path: &Path, target: &Path) -> Result<(), LinkError> {
        let dir = target.parent().ok_or_else(|| LinkError::Failed("the command has no folder".into()))?;
        windows_path::add(dir)
    }

    fn link_as_administrator(&self, path: &Path, target: &Path) -> Result<(), LinkError> {
        self.link(path, target)
    }
}

/// Removes the link when it is this copy's (never another program).
pub fn remove(links: &dyn Links, link: &Path, command: &Path) -> Result<()> {
    #[cfg(windows)]
    if let Some(dir) = command.parent() {
        return windows_path::remove(dir).map_err(|e| anyhow::anyhow!("{e}"));
    }
    match links.destination(link) {
        Some(d) if normal(&d) == normal(command) => Ok(std::fs::remove_file(link)?),
        Some(_) | None if links.has_entry(link) => bail!("{} isn't Qubit's; left alone", link.display()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeLinks {
        files: RefCell<HashMap<PathBuf, Option<PathBuf>>>,
        writable: bool,
        admin: RefCell<Vec<PathBuf>>,
        admin_answer: Option<LinkError>,
    }

    impl Links for FakeLinks {
        fn has_entry(&self, p: &Path) -> bool {
            self.files.borrow().contains_key(p)
        }
        fn destination(&self, p: &Path) -> Option<PathBuf> {
            self.files.borrow().get(p).cloned().flatten()
        }
        fn link(&self, p: &Path, t: &Path) -> Result<(), LinkError> {
            if !self.writable {
                return Err(LinkError::NeedsAdministrator);
            }
            self.files.borrow_mut().insert(p.into(), Some(t.into()));
            Ok(())
        }
        fn link_as_administrator(&self, p: &Path, t: &Path) -> Result<(), LinkError> {
            self.admin.borrow_mut().push(p.into());
            if let Some(LinkError::Cancelled) = &self.admin_answer {
                return Err(LinkError::Cancelled);
            }
            self.files.borrow_mut().insert(p.into(), Some(t.into()));
            Ok(())
        }
    }

    const LINK: &str = "/usr/local/bin/qubit";
    const CMD: &str = "/Applications/Qubit.app/Contents/Resources/bin/qubit";

    fn tool(links: &FakeLinks) -> CommandLineTool<'_> {
        CommandLineTool::with_command(links, Some(CMD.into()), LINK.into())
    }

    #[test]
    fn states() {
        let links = FakeLinks { writable: true, ..Default::default() };
        assert_eq!(CommandLineTool::with_command(&links, None, LINK.into()).state(), LinkState::Unavailable);
        assert_eq!(tool(&links).state(), LinkState::NotInstalled);
        links.files.borrow_mut().insert(LINK.into(), Some(CMD.into()));
        assert_eq!(tool(&links).state(), LinkState::Installed);
        // A link to a moved copy, now gone: replaced.
        links.files.borrow_mut().insert(LINK.into(), Some("/Old/Qubit.app/Contents/Resources/bin/qubit".into()));
        assert_eq!(tool(&links).state(), LinkState::NotInstalled);
        // A link to something that exists, or a plain file: taken.
        links.files.borrow_mut().insert("/opt/other/qubit".into(), None);
        links.files.borrow_mut().insert(LINK.into(), Some("/opt/other/qubit".into()));
        assert_eq!(tool(&links).state(), LinkState::Taken);
        links.files.borrow_mut().insert(LINK.into(), None);
        assert_eq!(tool(&links).state(), LinkState::Taken);
        assert!(matches!(tool(&links).install(), InstallResult::Refused(m) if m.contains("another program")));
    }

    #[test]
    fn installs_directly_or_through_the_prompt() {
        let links = FakeLinks { writable: true, ..Default::default() };
        assert_eq!(tool(&links).install(), InstallResult::Installed);
        assert!(links.admin.borrow().is_empty());

        let links = FakeLinks::default();
        assert_eq!(tool(&links).install(), InstallResult::Installed);
        assert_eq!(links.admin.borrow().len(), 1);
        assert_eq!(tool(&links).state(), LinkState::Installed);

        let links = FakeLinks { admin_answer: Some(LinkError::Cancelled), ..Default::default() };
        assert_eq!(tool(&links).install(), InstallResult::Cancelled);
        assert_eq!(tool(&links).state(), LinkState::NotInstalled);
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn linux_bundle_is_the_folder_with_version() {
        let dir = std::env::temp_dir().join(format!("qubit-bundle-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        assert_eq!(location_problem(&dir), Some(LocationProblem::NotAppBundle));
        assert_eq!(bundle_of(&dir.join("Qubit")), None);
        std::fs::write(dir.join("VERSION"), "1.0.0").unwrap();
        assert_eq!(location_problem(&dir), None);
        assert_eq!(bundle_of(&dir.join("Qubit")), Some(dir.clone()));
        assert_eq!(command_in(&dir), dir.join("bin/qubit"));
        assert_eq!(resources_in(&dir), dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn bundle_locations() {
        assert_eq!(location_problem(Path::new("/x/target/debug")), Some(LocationProblem::NotAppBundle));
        assert_eq!(
            location_problem(Path::new("/private/var/folders/x/AppTranslocation/1/d/Qubit.app")),
            Some(LocationProblem::Translocated)
        );
        assert_eq!(
            bundle_of(Path::new("/Applications/Qubit.app/Contents/MacOS/qubit")),
            Some(PathBuf::from("/Applications/Qubit.app"))
        );
        assert_eq!(bundle_of(Path::new("/x/target/debug/qubit")), None);
    }

    #[test]
    fn administrator_script_quotes_paths_and_rechecks() {
        let s = administrator_script(Path::new("/usr/local/bin/qubit"), Path::new("/Apps/My \"Q\".app/Contents/Resources/bin/qubit"));
        assert!(s.contains(r#"quoted form of "/usr/local/bin/qubit""#), "{s}");
        assert!(s.contains(r#"My \"Q\".app"#), "{s}");
        assert!(s.contains("exit 73"));
        assert!(s.contains("with administrator privileges"));
        assert!(s.contains(r#"with prompt "Qubit wants to install the qubit command in /usr/local/bin.""#));
        assert_eq!(administrator_outcome(Some(1), "execution error: User canceled. (-128)"), Err(LinkError::Cancelled));
        assert!(matches!(administrator_outcome(Some(1), "error (73)"), Err(LinkError::Failed(m)) if m.contains("Another")));
        assert_eq!(administrator_outcome(Some(0), ""), Ok(()));
    }

    #[test]
    #[cfg(unix)]
    fn real_links_in_a_temp_folder() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = dir.path().join("Qubit.app/Contents/Resources/bin/qubit");
        std::fs::create_dir_all(cmd.parent().unwrap()).unwrap();
        std::fs::write(&cmd, "#!/bin/sh\n").unwrap();
        let link = dir.path().join("bin/qubit");
        let t = CommandLineTool::with_command(&SystemLinks, Some(cmd.clone()), link.clone());
        assert_eq!(t.state(), LinkState::NotInstalled);
        assert_eq!(t.install(), InstallResult::Installed);
        assert_eq!(t.state(), LinkState::Installed);
        remove(&SystemLinks, &link, &cmd).unwrap();
        assert_eq!(t.state(), LinkState::NotInstalled);
    }
}
