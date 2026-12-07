//! The command's side of the socket: plain blocking I/O, so `qubit` starts in a few milliseconds.

use crate::proto::{self, ClientFrame, Frame, Request};
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;
/// The browser (wasm): no sockets; `open` always fails.
#[cfg(not(any(unix, windows)))]
type Stream = std::fs::File;

pub struct Client {
    reader: BufReader<Stream>,
    writer: Stream,
}

#[cfg(unix)]
fn open(socket: &Path) -> std::io::Result<Stream> {
    Stream::connect(socket)
}

#[cfg(not(any(unix, windows)))]
fn open(_socket: &Path) -> std::io::Result<Stream> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "the qubit command runs with the Qubit desktop app"))
}

/// Opens the app's named pipe, waiting briefly while every instance is busy.
#[cfg(windows)]
fn open(socket: &Path) -> std::io::Result<Stream> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut tries = 0;
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(socket) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 50 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

impl Client {
    pub fn connect(socket: &Path) -> std::io::Result<Self> {
        let stream = open(socket)?;
        let writer = stream.try_clone()?;
        Ok(Self { reader: BufReader::new(stream), writer })
    }

    pub fn send(&mut self, request: &Request) -> Result<()> {
        self.writer.write_all(&proto::encode(request)).context("sending the request to Qubit")?;
        Ok(())
    }

    pub fn send_frame(&mut self, frame: &ClientFrame) -> Result<()> {
        self.writer.write_all(&proto::encode(frame)).context("sending to Qubit")?;
        Ok(())
    }

    /// The next frame, or `None` when the app closed the connection.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        let mut line = Vec::new();
        let n = self.reader.read_until(b'\n', &mut line).context("reading from Qubit")?;
        if n == 0 {
            return Ok(None);
        }
        if line.len() > proto::MAX_LINE {
            bail!("Qubit sent a line longer than {} bytes", proto::MAX_LINE);
        }
        Ok(Some(proto::decode(&line)?))
    }
}
