//! The command's side of the socket: plain blocking I/O, so `qubit` starts in a few milliseconds.

use crate::proto::{self, ClientFrame, Frame, Request};
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    pub fn connect(socket: &Path) -> std::io::Result<Self> {
        let stream = UnixStream::connect(socket)?;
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
