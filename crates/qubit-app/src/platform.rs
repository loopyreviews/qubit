//! Handing paths to the operating system: Finder on macOS, Explorer on Windows, the desktop's
//! file manager and default apps (xdg-open) on Linux.

use std::path::Path;
use std::process::Command;

#[cfg(windows)]
fn hidden(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
}

/// Opens a folder (or a file in its app).
pub fn open_path(path: &Path) {
    #[cfg(windows)]
    let _ = Command::new("explorer.exe").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

/// Shows a file selected in its folder.
pub fn reveal_path(path: &Path) {
    #[cfg(windows)]
    let _ = Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // The freedesktop FileManager1 interface selects the file (Nautilus, Dolphin, Nemo…);
        // without one, open the folder it's in.
        let uri = format!("file://{}", path.display());
        let shown = Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !shown {
            open_path(path.parent().unwrap_or(path));
        }
    }
}

/// Opens a file in the app Windows has for its type (Windows asks when it has none).
#[cfg(windows)]
pub fn open_file(path: &Path) -> std::io::Result<()> {
    let st = hidden(Command::new("cmd.exe").args(["/C", "start", ""]).arg(path)).status()?;
    if st.success() { Ok(()) } else { Err(std::io::Error::other("couldn't open an editor")) }
}

#[cfg(target_family = "wasm")]
pub fn open_file(_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Files open in the Qubit desktop app"))
}

#[cfg(target_os = "macos")]
pub fn open_file(path: &Path) -> std::io::Result<()> {
    let st = Command::new("open").arg(path).status()?;
    if st.success() { Ok(()) } else { Err(std::io::Error::other("couldn't open an editor")) }
}

/// Opens a file in its default app; `.yaml` and other text types land in the text editor.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn open_file(path: &Path) -> std::io::Result<()> {
    let st = Command::new("xdg-open").arg(path).status()?;
    if st.success() { Ok(()) } else { Err(std::io::Error::other("couldn't open an editor")) }
}

/// Run blocking work off the UI thread. The browser has no threads to spare, and what this runs
/// there (file and process lookups) fails at once, so it runs in place.
pub fn spawn_thread(f: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_family = "wasm"))]
    std::thread::spawn(f);
    #[cfg(target_family = "wasm")]
    f();
}

/// This process's environment; the browser has none (and `std::env::vars` panics there).
pub fn env_vars() -> std::collections::HashMap<String, String> {
    #[cfg(not(target_family = "wasm"))]
    return std::env::vars().collect();
    #[cfg(target_family = "wasm")]
    return std::collections::HashMap::new();
}

/// The temp folder. The browser has no filesystem (and `std::env::temp_dir` panics there); the
/// path it gets back names nowhere, and writing to it fails like any file write in the browser.
pub fn temp_dir() -> std::path::PathBuf {
    #[cfg(not(target_family = "wasm"))]
    return std::env::temp_dir();
    #[cfg(target_family = "wasm")]
    return std::path::PathBuf::from("/tmp");
}

/// This process's id, for unique temp names; 0 in the browser, where `std::process::id` panics.
pub fn process_id() -> u32 {
    #[cfg(not(target_family = "wasm"))]
    return std::process::id();
    #[cfg(target_family = "wasm")]
    return 0;
}
