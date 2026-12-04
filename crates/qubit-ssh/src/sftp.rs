//! SFTP over an existing connection, with streamed (constant memory) transfers.

use crate::connect::Connection;
use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use qubit_model::RemoteEntry;
use russh_sftp::client::SftpSession as RawSftp;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

/// Transfer chunk: large enough to keep russh-sftp's 16 pipelined requests busy.
const CHUNK: usize = 256 * 1024;

pub(crate) async fn open(conn: Arc<Connection>) -> Result<crate::SftpSession> {
    let channel = conn
        .handle
        .channel_open_session()
        .await
        .map_err(|e| anyhow!("Could not open an SFTP channel: {e}"))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| anyhow!("Could not start the SFTP subsystem: {e}"))?;
    let config = russh_sftp::client::Config {
        request_timeout_secs: 30,
        ..Default::default()
    };
    let inner = RawSftp::new_with_config(channel.into_stream(), config)
        .await
        .map_err(|e| anyhow!("SFTP is not available on this server: {e}"))?;
    Ok(crate::SftpSession {
        inner: Arc::new(inner),
        _conn: conn,
    })
}

/// `ls -l` style permission string, e.g. `drwxr-xr-x`.
pub(crate) fn permission_string(mode: u32) -> String {
    let kind = match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        0o020000 => 'c',
        0o060000 => 'b',
        0o010000 => 'p',
        0o140000 => 's',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    let special = |exec: bool, special: bool, lower: char, upper: char| match (exec, special) {
        (true, true) => lower,
        (false, true) => upper,
        (true, false) => 'x',
        (false, false) => '-',
    };
    s.push(bit(0o400, 'r'));
    s.push(bit(0o200, 'w'));
    s.push(special(mode & 0o100 != 0, mode & 0o4000 != 0, 's', 'S'));
    s.push(bit(0o040, 'r'));
    s.push(bit(0o020, 'w'));
    s.push(special(mode & 0o010 != 0, mode & 0o2000 != 0, 's', 'S'));
    s.push(bit(0o004, 'r'));
    s.push(bit(0o002, 'w'));
    s.push(special(mode & 0o001 != 0, mode & 0o1000 != 0, 't', 'T'));
    s
}

fn to_entry(name: String, attrs: &FileAttributes) -> RemoteEntry {
    let mode = attrs.permissions.unwrap_or(0);
    RemoteEntry {
        name,
        is_dir: attrs.is_dir(),
        is_symlink: attrs.is_symlink(),
        size: attrs.size.unwrap_or(0),
        modified: attrs
            .mtime
            .and_then(|t| DateTime::<Utc>::from_timestamp(t as i64, 0)),
        permissions: permission_string(mode),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

impl crate::SftpSession {
    pub(crate) async fn home_dir_impl(&self) -> Result<String> {
        self.inner
            .canonicalize(".")
            .await
            .map_err(|e| anyhow!("SFTP realpath failed: {e}"))
    }

    pub(crate) async fn list_dir_impl(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        let rd = self
            .inner
            .read_dir(path)
            .await
            .map_err(|e| anyhow!("Cannot list {path}: {e}"))?;
        let mut entries: Vec<RemoteEntry> =
            rd.map(|e| to_entry(e.file_name(), &e.metadata())).collect();
        // Symlinks: report whether they point at a directory, so the UI can navigate into them.
        for entry in entries.iter_mut().filter(|e| e.is_symlink) {
            if let Ok(target) = self.inner.metadata(join(path, &entry.name)).await {
                entry.is_dir = target.is_dir();
            }
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    pub(crate) async fn download_impl(
        &self,
        remote: &str,
        local: &Path,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        let mut file = self
            .inner
            .open(remote)
            .await
            .map_err(|e| anyhow!("Cannot open {remote}: {e}"))?;
        let total = file.metadata().await.ok().and_then(|m| m.size).unwrap_or(0);
        let mut out = tokio::fs::File::create(local)
            .await
            .with_context(|| format!("Cannot create {}", local.display()))?;
        let _ = progress.send((0, total));
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            let n = file
                .read(&mut buf)
                .await
                .map_err(|e| anyhow!("Reading {remote} failed: {e}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .await
                .with_context(|| format!("Writing {} failed", local.display()))?;
            done += n as u64;
            let _ = progress.send((done, total.max(done)));
        }
        out.flush().await?;
        out.sync_all().await.ok();
        let _ = file.shutdown().await;
        Ok(())
    }

    pub(crate) async fn upload_impl(
        &self,
        local: &Path,
        remote: &str,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        let mut input = tokio::fs::File::open(local)
            .await
            .with_context(|| format!("Cannot open {}", local.display()))?;
        let total = input.metadata().await.map(|m| m.len()).unwrap_or(0);
        let mut attrs = FileAttributes::empty();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = input.metadata().await {
                attrs.permissions = Some(meta.permissions().mode() & 0o777);
            }
        }
        let mut file = self
            .inner
            .open_with_flags_and_attributes(
                remote,
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
                attrs,
            )
            .await
            .map_err(|e| anyhow!("Cannot create {remote}: {e}"))?;
        let _ = progress.send((0, total));
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            let n = input
                .read(&mut buf)
                .await
                .with_context(|| format!("Reading {} failed", local.display()))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .await
                .map_err(|e| anyhow!("Writing {remote} failed: {e}"))?;
            done += n as u64;
            let _ = progress.send((done, total.max(done)));
        }
        // Waits for every pipelined write to be acknowledged, then closes the handle.
        file.shutdown()
            .await
            .map_err(|e| anyhow!("Finishing {remote} failed: {e}"))?;
        Ok(())
    }

    pub(crate) async fn mkdir_impl(&self, path: &str) -> Result<()> {
        self.inner
            .create_dir(path)
            .await
            .map_err(|e| anyhow!("Cannot create directory {path}: {e}"))
    }

    pub(crate) async fn remove_impl(&self, path: &str, is_dir: bool) -> Result<()> {
        if !is_dir {
            return self
                .inner
                .remove_file(path)
                .await
                .map_err(|e| anyhow!("Cannot delete {path}: {e}"));
        }
        // Recursive, depth first, never following symlinks.
        let mut stack = vec![(path.to_string(), false)];
        while let Some((dir, visited)) = stack.pop() {
            if visited {
                self.inner
                    .remove_dir(&dir)
                    .await
                    .map_err(|e| anyhow!("Cannot delete {dir}: {e}"))?;
                continue;
            }
            stack.push((dir.clone(), true));
            let rd = self
                .inner
                .read_dir(&dir)
                .await
                .map_err(|e| anyhow!("Cannot list {dir}: {e}"))?;
            for entry in rd {
                let child = join(&dir, &entry.file_name());
                let meta = entry.metadata();
                if meta.is_dir() && !meta.is_symlink() {
                    stack.push((child, false));
                } else {
                    self.inner
                        .remove_file(&child)
                        .await
                        .map_err(|e| anyhow!("Cannot delete {child}: {e}"))?;
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn rename_impl(&self, from: &str, to: &str) -> Result<()> {
        self.inner
            .rename(from, to)
            .await
            .map_err(|e| anyhow!("Cannot rename {from} to {to}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::permission_string;

    #[test]
    fn permissions() {
        assert_eq!(permission_string(0o040755), "drwxr-xr-x");
        assert_eq!(permission_string(0o100644), "-rw-r--r--");
        assert_eq!(permission_string(0o120777), "lrwxrwxrwx");
        assert_eq!(permission_string(0o104755), "-rwsr-xr-x");
        assert_eq!(permission_string(0o041777), "drwxrwxrwt");
        assert_eq!(permission_string(0o100600), "-rw-------");
    }
}
