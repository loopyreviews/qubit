//! A local pseudo-terminal for foreground plugins: the child gets its own session with the PTY
//! as controlling terminal, a reader thread forwards output, and dropping the handle hangs up the
//! whole process group.

pub enum PtyEvent {
    Output(Vec<u8>),
}

pub use imp::LocalPty;

/// The browser runs no local programs.
#[cfg(target_family = "wasm")]
mod imp {
    use super::PtyEvent;
    use std::ffi::OsString;
    use std::sync::mpsc::Sender;

    pub struct LocalPty;

    impl LocalPty {
        pub fn spawn(
            _program: &str,
            _args: &[String],
            _env: &[(String, OsString)],
            _cwd: Option<&std::path::Path>,
            _cols: u16,
            _rows: u16,
            _tx: Sender<PtyEvent>,
        ) -> std::io::Result<Self> {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Plugins run in the Qubit desktop app"))
        }

        pub fn write(&mut self, _bytes: &[u8]) {}

        pub fn resize(&self, _cols: u16, _rows: u16) {}

        pub fn try_wait(&mut self) -> Option<Option<i32>> {
            Some(None)
        }

        pub fn kill(&mut self) {}
    }
}
#[cfg(windows)]
pub use imp::fresh_path;

#[cfg(unix)]
mod imp {
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::Sender;

    use super::PtyEvent;

    pub struct LocalPty {
        master: File,
        child: Option<Child>,
        pid: i32,
    }

    fn winsize(cols: u16, rows: u16) -> libc::winsize {
        libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 }
    }

    impl LocalPty {
        /// Spawn `program args` on a new PTY of `cols`×`rows`; output and exit go to `tx`.
        pub fn spawn(
            program: &str,
            args: &[String],
            env: &[(String, OsString)],
            cwd: Option<&std::path::Path>,
            cols: u16,
            rows: u16,
            tx: Sender<PtyEvent>,
        ) -> std::io::Result<Self> {
            let mut master_fd: libc::c_int = -1;
            let mut slave_fd: libc::c_int = -1;
            let mut ws = winsize(cols, rows);
            // SAFETY: openpty writes two fds; we check the return value before using them.
            let rc = unsafe { libc::openpty(&mut master_fd, &mut slave_fd, std::ptr::null_mut(), std::ptr::null_mut(), &mut ws) };
            if rc != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: both fds were just returned by openpty and are owned by us.
            let master = unsafe { OwnedFd::from_raw_fd(master_fd) };
            let slave = unsafe { OwnedFd::from_raw_fd(slave_fd) };
            // SAFETY: fcntl on a valid fd.
            unsafe {
                libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            }

            let mut cmd = Command::new(program);
            cmd.args(args)
                .stdin(Stdio::from(slave.try_clone()?))
                .stdout(Stdio::from(slave.try_clone()?))
                .stderr(Stdio::from(slave.try_clone()?))
                .env("TERM", "xterm-256color")
                .env("COLORTERM", "truecolor");
            for (k, v) in env {
                cmd.env(k, v);
            }
            if let Some(dir) = cwd {
                cmd.current_dir(dir);
            }
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn()?;
            drop(slave);
            let pid = child.id() as i32;

            let master = File::from(master);
            let mut reader = master.try_clone()?;
            let out_tx = tx.clone();
            std::thread::Builder::new().name("qubit-plugin-pty".into()).spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if out_tx.send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        // EIO once the child side is closed.
                        Err(_) => break,
                    }
                }
            })?;

            Ok(Self { master, child: Some(child), pid })
        }

        pub fn write(&mut self, bytes: &[u8]) {
            let _ = self.master.write_all(bytes);
        }

        pub fn resize(&self, cols: u16, rows: u16) {
            let ws = winsize(cols, rows);
            // SAFETY: TIOCSWINSZ on our master fd with a valid winsize.
            unsafe {
                libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws);
            }
        }

        /// Exit status if the child has finished.
        pub fn try_wait(&mut self) -> Option<Option<i32>> {
            let child = self.child.as_mut()?;
            match child.try_wait() {
                Ok(Some(st)) => {
                    self.child = None;
                    Some(st.code())
                }
                _ => None,
            }
        }

        pub fn kill(&mut self) {
            if self.child.is_some() {
                // SAFETY: signalling our own child's process group.
                unsafe {
                    libc::kill(-self.pid, libc::SIGHUP);
                }
            }
        }
    }

    impl Drop for LocalPty {
        fn drop(&mut self) {
            self.kill();
            if let Some(mut c) = self.child.take() {
                std::thread::spawn(move || {
                    let _ = c.wait();
                });
            }
        }
    }
}

/// ConPTY via portable-pty: the same spawn/write/resize/wait/kill shape as the Unix PTY.
#[cfg(windows)]
mod imp {
    use super::PtyEvent;
    use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::sync::mpsc::Sender;

    pub struct LocalPty {
        master: Box<dyn MasterPty + Send>,
        writer: Box<dyn Write + Send>,
        child: Option<Box<dyn Child + Send + Sync>>,
    }

    fn size(cols: u16, rows: u16) -> PtySize {
        PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 }
    }

    fn io(e: impl std::fmt::Display) -> std::io::Error {
        std::io::Error::other(e.to_string())
    }

    /// `PATH` as a new Windows Terminal tab gets it: the machine's then the user's, read now, so
    /// tools installed after Qubit started (its own `qubit` command among them) are found.
    pub fn fresh_path() -> Option<String> {
        use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        use windows::core::{PCWSTR, w};
        // RRF_RT_REG_SZ also takes REG_EXPAND_SZ values, expanded.
        fn read(root: HKEY, key: PCWSTR) -> Option<String> {
            let mut len = 0u32;
            unsafe { RegGetValueW(root, key, w!("Path"), RRF_RT_REG_SZ, None, None, Some(&mut len)) }.ok().ok()?;
            let mut buf = vec![0u16; (len as usize).div_ceil(2)];
            unsafe { RegGetValueW(root, key, w!("Path"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) }
                .ok()
                .ok()?;
            buf.truncate(len as usize / 2);
            while buf.last() == Some(&0) {
                buf.pop();
            }
            Some(String::from_utf16_lossy(&buf))
        }
        let machine = read(HKEY_LOCAL_MACHINE, w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"))?;
        let user = read(HKEY_CURRENT_USER, w!("Environment")).unwrap_or_default();
        Some(if user.is_empty() { machine } else { format!("{};{user}", machine.trim_end_matches(';')) })
    }

    impl LocalPty {
        pub fn spawn(
            program: &str,
            args: &[String],
            env: &[(String, OsString)],
            cwd: Option<&std::path::Path>,
            cols: u16,
            rows: u16,
            tx: Sender<PtyEvent>,
        ) -> std::io::Result<Self> {
            let pair = native_pty_system().openpty(size(cols, rows)).map_err(io)?;
            let mut cmd = CommandBuilder::new(program);
            cmd.args(args);
            cmd.env("TERM", "xterm-256color");
            cmd.env("COLORTERM", "truecolor");
            for (k, v) in env {
                cmd.env(k, v);
            }
            if let Some(dir) = cwd {
                cmd.cwd(dir);
            }
            let child = pair.slave.spawn_command(cmd).map_err(io)?;
            drop(pair.slave);
            let mut reader = pair.master.try_clone_reader().map_err(io)?;
            let writer = pair.master.take_writer().map_err(io)?;
            std::thread::Builder::new().name("qubit-plugin-pty".into()).spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tx.send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })?;
            Ok(Self { master: pair.master, writer, child: Some(child) })
        }

        pub fn write(&mut self, bytes: &[u8]) {
            let _ = self.writer.write_all(bytes);
            let _ = self.writer.flush();
        }

        pub fn resize(&self, cols: u16, rows: u16) {
            let _ = self.master.resize(size(cols, rows));
        }

        pub fn try_wait(&mut self) -> Option<Option<i32>> {
            let child = self.child.as_mut()?;
            match child.try_wait() {
                Ok(Some(st)) => {
                    self.child = None;
                    Some(Some(st.exit_code() as i32))
                }
                _ => None,
            }
        }

        pub fn kill(&mut self) {
            if let Some(c) = self.child.as_mut() {
                let _ = c.kill();
            }
        }
    }

    impl Drop for LocalPty {
        fn drop(&mut self) {
            self.kill();
        }
    }
}
