//! SFTP over an existing connection, with streamed (constant memory) transfers.

use crate::connect::Connection;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use qubit_model::RemoteEntry;
use russh_sftp::client::SftpSession as RawSftp;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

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
        conn,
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

/// Files in flight at once during a batch: enough to hide round trips on small files.
const PARALLEL: usize = 4;

/// One file to copy.
struct Job {
    local: PathBuf,
    remote: String,
    size: u64,
}

/// Bytes done across a whole batch, shared by its parallel copies.
struct Progress {
    done: AtomicU64,
    total: u64,
    tx: mpsc::UnboundedSender<(u64, u64)>,
}

impl Progress {
    fn new(total: u64, tx: mpsc::UnboundedSender<(u64, u64)>) -> Arc<Self> {
        Arc::new(Self { done: AtomicU64::new(0), total, tx })
    }
    fn add(&self, n: u64) {
        let done = self.done.fetch_add(n, Ordering::Relaxed) + n;
        let _ = self.tx.send((done, self.total.max(done)));
    }
}

/// Run `f` on every job, [`PARALLEL`] at a time; the first error stops the rest.
async fn run_jobs<F, Fut>(jobs: Vec<Job>, f: F) -> Result<()>
where
    F: Fn(Job) -> Fut,
    Fut: std::future::Future<Output = Result<()>> + Send + 'static,
{
    let mut jobs = jobs.into_iter();
    let mut set = JoinSet::new();
    loop {
        while set.len() < PARALLEL {
            let Some(job) = jobs.next() else { break };
            set.spawn(f(job));
        }
        let Some(res) = set.join_next().await else { return Ok(()) };
        res.map_err(|e| anyhow!("Transfer task failed: {e}"))??;
    }
}

async fn get_file(inner: Arc<RawSftp>, job: Job, prog: Arc<Progress>) -> Result<()> {
    let Job { local, remote, .. } = job;
    let mut file = inner
        .open(&remote)
        .await
        .map_err(|e| anyhow!("Cannot open {remote}: {e}"))?;
    let mut out = tokio::fs::File::create(&local)
        .await
        .with_context(|| format!("Cannot create {}", local.display()))?;
    let mut buf = vec![0u8; CHUNK];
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
        prog.add(n as u64);
    }
    out.flush().await?;
    out.sync_all().await.ok();
    let _ = file.shutdown().await;
    Ok(())
}

async fn put_file(inner: Arc<RawSftp>, job: Job, prog: Arc<Progress>) -> Result<()> {
    let Job { local, remote, .. } = job;
    let mut input = tokio::fs::File::open(&local)
        .await
        .with_context(|| format!("Cannot open {}", local.display()))?;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut attrs = FileAttributes::empty();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = input.metadata().await {
            attrs.permissions = Some(meta.permissions().mode() & 0o777);
        }
    }
    let mut file = inner
        .open_with_flags_and_attributes(
            &remote,
            OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
            attrs,
        )
        .await
        .map_err(|e| anyhow!("Cannot create {remote}: {e}"))?;
    let mut buf = vec![0u8; CHUNK];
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
        prog.add(n as u64);
    }
    // Waits for every pipelined write to be acknowledged, then closes the handle.
    file.shutdown()
        .await
        .map_err(|e| anyhow!("Finishing {remote} failed: {e}"))?;
    Ok(())
}

/// Remote folders to create (parents first) and files to copy for an upload into `dir`.
/// Symlinked folders inside a dropped folder are skipped; symlinked files are copied.
fn plan_upload(locals: &[PathBuf], dir: &str) -> Result<(Vec<String>, Vec<Job>)> {
    let mut dirs = Vec::new();
    let mut jobs = Vec::new();
    for local in locals {
        let name = local
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow!("{} has no usable name", local.display()))?;
        let meta = std::fs::metadata(local).with_context(|| format!("Cannot read {}", local.display()))?;
        let remote = join(dir, name);
        if !meta.is_dir() {
            jobs.push(Job { local: local.clone(), remote, size: meta.len() });
            continue;
        }
        let mut queue = vec![(local.clone(), remote)];
        while let Some((ldir, rdir)) = queue.pop() {
            dirs.push(rdir.clone());
            let rd = std::fs::read_dir(&ldir).with_context(|| format!("Cannot read {}", ldir.display()))?;
            for entry in rd.flatten() {
                let Some(name) = entry.file_name().to_str().map(String::from) else { continue };
                let path = entry.path();
                let Ok(link) = entry.file_type() else { continue };
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                let r = join(&rdir, &name);
                if meta.is_dir() {
                    if !link.is_symlink() {
                        queue.push((path, r));
                    }
                } else if meta.is_file() {
                    jobs.push(Job { local: path, remote: r, size: meta.len() });
                }
            }
        }
    }
    Ok((dirs, jobs))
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
        // All the stats go out at once; one round trip each, in sequence, made big folders slow.
        let mut set = JoinSet::new();
        for (ix, entry) in entries.iter().enumerate().filter(|(_, e)| e.is_symlink) {
            let inner = self.inner.clone();
            let target = join(path, &entry.name);
            set.spawn(async move { (ix, inner.metadata(target).await.ok().map(|m| m.is_dir())) });
        }
        while let Some(res) = set.join_next().await {
            if let Ok((ix, Some(is_dir))) = res {
                entries[ix].is_dir = is_dir;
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
        let total = self.inner.metadata(remote).await.ok().and_then(|m| m.size).unwrap_or(0);
        let job = Job { local: local.to_path_buf(), remote: remote.to_string(), size: total };
        let _ = progress.send((0, total));
        get_file(self.inner.clone(), job, Progress::new(total, progress)).await
    }

    pub(crate) async fn upload_impl(
        &self,
        local: &Path,
        remote: &str,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        let total = tokio::fs::metadata(local).await.map(|m| m.len()).unwrap_or(0);
        let job = Job { local: local.to_path_buf(), remote: remote.to_string(), size: total };
        let _ = progress.send((0, total));
        put_file(self.inner.clone(), job, Progress::new(total, progress)).await
    }

    /// Upload local files and folders (recursively) into the remote directory `dir`, a few
    /// files at a time, reporting the bytes of the whole batch.
    pub(crate) async fn upload_many_impl(
        &self,
        locals: Vec<PathBuf>,
        dir: &str,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        let dir = dir.to_string();
        let (dirs, jobs) = tokio::task::spawn_blocking(move || plan_upload(&locals, &dir))
            .await
            .map_err(|e| anyhow!("Reading the files failed: {e}"))??;
        let total = jobs.iter().map(|j| j.size).sum();
        let _ = progress.send((0, total));
        for d in dirs {
            if let Err(e) = self.inner.create_dir(&d).await {
                let exists = self.inner.metadata(&d).await.is_ok_and(|m| m.is_dir());
                if !exists {
                    bail!("Cannot create directory {d}: {e}");
                }
            }
        }
        let prog = Progress::new(total, progress);
        run_jobs(jobs, |job| put_file(self.inner.clone(), job, prog.clone())).await
    }

    /// Download remote files and folders (recursively): each `(remote, local, is_dir)`.
    pub(crate) async fn download_many_impl(
        &self,
        items: Vec<(String, PathBuf, bool)>,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        let mut jobs = Vec::new();
        for (remote, local, is_dir) in items {
            if !is_dir {
                let size = self.inner.metadata(&remote).await.ok().and_then(|m| m.size).unwrap_or(0);
                jobs.push(Job { local, remote, size });
                continue;
            }
            // Breadth first; symlinked folders are skipped so a link loop can't run forever.
            let mut queue = vec![(remote, local)];
            while let Some((rdir, ldir)) = queue.pop() {
                tokio::fs::create_dir_all(&ldir)
                    .await
                    .with_context(|| format!("Cannot create {}", ldir.display()))?;
                let rd = self
                    .inner
                    .read_dir(&rdir)
                    .await
                    .map_err(|e| anyhow!("Cannot list {rdir}: {e}"))?;
                for entry in rd {
                    let name = entry.file_name();
                    let meta = entry.metadata();
                    let (r, l) = (join(&rdir, &name), ldir.join(&name));
                    if meta.is_dir() {
                        queue.push((r, l));
                    } else if !meta.is_symlink() {
                        jobs.push(Job { local: l, remote: r, size: meta.size.unwrap_or(0) });
                    }
                }
            }
        }
        let total = jobs.iter().map(|j| j.size).sum();
        let _ = progress.send((0, total));
        let prog = Progress::new(total, progress);
        run_jobs(jobs, |job| get_file(self.inner.clone(), job, prog.clone())).await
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

    pub(crate) async fn read_file_impl(&self, path: &str, limit: u64) -> Result<(Vec<u8>, u64)> {
        let total = self.inner.metadata(path).await.ok().and_then(|m| m.size).unwrap_or(0);
        let file = self
            .inner
            .open(path)
            .await
            .map_err(|e| anyhow!("Cannot open {path}: {e}"))?;
        let mut out = Vec::with_capacity(total.min(limit) as usize);
        let mut take = file.take(limit);
        take.read_to_end(&mut out)
            .await
            .map_err(|e| anyhow!("Reading {path} failed: {e}"))?;
        let _ = take.into_inner().shutdown().await;
        Ok((out, total))
    }

    pub(crate) async fn write_file_impl(&self, path: &str, bytes: Vec<u8>) -> Result<()> {
        let mut file = self
            .inner
            .open_with_flags(path, OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE)
            .await
            .map_err(|e| anyhow!("Cannot write {path}: {e}"))?;
        file.write_all(&bytes)
            .await
            .map_err(|e| anyhow!("Writing {path} failed: {e}"))?;
        file.shutdown()
            .await
            .map_err(|e| anyhow!("Finishing {path} failed: {e}"))?;
        Ok(())
    }

    pub(crate) async fn run_impl(&self, command: &str) -> Result<(Option<u32>, String, String)> {
        use russh::ChannelMsg;
        let mut channel = self
            .conn
            .handle
            .channel_open_session()
            .await
            .map_err(|e| anyhow!("Could not open a session channel: {e}"))?;
        channel
            .exec(true, command.as_bytes().to_vec())
            .await
            .map_err(|e| anyhow!("Could not run the command: {e}"))?;
        let _ = channel.eof().await;
        let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), None);
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => err.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok((
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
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
