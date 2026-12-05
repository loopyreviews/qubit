//! A local pseudo-terminal for foreground plugins: the child gets its own session with the PTY
//! as controlling terminal, a reader thread forwards output, and dropping the handle hangs up the
//! whole process group.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

pub enum PtyEvent {
    Output(Vec<u8>),
}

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
