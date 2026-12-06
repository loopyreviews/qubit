//! Handing paths to the operating system: Finder on macOS, Explorer on Windows.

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
    #[cfg(not(windows))]
    let _ = Command::new("open").arg(path).spawn();
}

/// Shows a file selected in its folder.
pub fn reveal_path(path: &Path) {
    #[cfg(windows)]
    let _ = Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(not(windows))]
    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
}

/// Opens a file in the app Windows has for its type (Windows asks when it has none).
#[cfg(windows)]
pub fn open_file(path: &Path) -> std::io::Result<()> {
    let st = hidden(Command::new("cmd.exe").args(["/C", "start", ""]).arg(path)).status()?;
    if st.success() { Ok(()) } else { Err(std::io::Error::other("couldn't open an editor")) }
}

#[cfg(not(windows))]
pub fn open_file(path: &Path) -> std::io::Result<()> {
    let st = Command::new("open").arg(path).status()?;
    if st.success() { Ok(()) } else { Err(std::io::Error::other("couldn't open an editor")) }
}
