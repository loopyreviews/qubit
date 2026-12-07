//! A tiny DNS responder for `.qubit` names, so `java-lb.amc-production.qubit` reaches its forward.
//!
//! macOS sends every `*.qubit` lookup here once `/etc/resolver/qubit` points at
//! `127.0.0.1:` [`DNS_PORT`] (see [`crate::loopback`]). It answers A records from the live table
//! of forwards and NXDOMAIN for everything else; nothing leaves the machine.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock};
#[cfg(not(target_arch = "wasm32"))]
use tokio::net::UdpSocket;
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::dns::*;

pub const DNS_PORT: u16 = if cfg!(windows) { 53 } else { 53535 };

/// Where the responder listens: 127.0.0.1 on macOS (`/etc/resolver` names the port); on Windows
/// an address of its own on port 53, since an NRPT rule can only name a server.
pub const DNS_ADDR: Ipv4Addr = if cfg!(windows) { Ipv4Addr::new(127, 77, 1, 53) } else { Ipv4Addr::LOCALHOST };

/// `host → address` for every running forward, shared between the UI and the responder.
#[derive(Clone, Default)]
pub struct DnsTable(Arc<RwLock<HashMap<String, Ipv4Addr>>>);

impl DnsTable {
    pub fn set(&self, host: &str, ip: Ipv4Addr) {
        self.0.write().unwrap().insert(host.trim_end_matches('.').to_ascii_lowercase(), ip);
    }
    pub fn remove(&self, host: &str) {
        self.0.write().unwrap().remove(&host.trim_end_matches('.').to_ascii_lowercase());
    }
    fn get(&self, host: &str) -> Option<Ipv4Addr> {
        self.0.read().unwrap().get(host).copied()
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Answer `.qubit` queries on 127.0.0.1:[`DNS_PORT`] until the task is dropped. Must run on Tokio.
pub async fn serve_dns(table: DnsTable) -> std::io::Result<()> {
    let sock = UdpSocket::bind((DNS_ADDR, DNS_PORT)).await?;
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf).await else { continue };
        if let Some(resp) = answer(&buf[..n], &table) {
            let _ = sock.send_to(&resp, from).await;
        }
    }
}

/// Build the response to one query, or `None` for a packet that isn't one.
pub fn answer(q: &[u8], table: &DnsTable) -> Option<Vec<u8>> {
    if q.len() < 12 || q[2] & 0x80 != 0 || u16::from_be_bytes([q[4], q[5]]) != 1 {
        return None;
    }
    // The question: labels, then type and class.
    let mut i = 12;
    let mut labels = Vec::new();
    loop {
        let len = *q.get(i)? as usize;
        i += 1;
        if len == 0 {
            break;
        }
        if len > 63 {
            return None;
        }
        labels.push(std::str::from_utf8(q.get(i..i + len)?).ok()?.to_ascii_lowercase());
        i += len;
    }
    let qtype = u16::from_be_bytes([*q.get(i)?, *q.get(i + 1)?]);
    let question_end = i + 4;
    q.get(..question_end)?;
    let host = labels.join(".");
    let ip = table.get(&host);

    let mut r = Vec::with_capacity(question_end + 16);
    r.extend_from_slice(&q[0..2]); // id
    let rd = q[2] & 0x01;
    // QR + AA + the client's RD; RA; NXDOMAIN when the name isn't one of ours.
    r.push(0x84 | rd);
    r.push(0x80 | if ip.is_none() { 3 } else { 0 });
    let answers: u16 = if ip.is_some() && qtype == 1 { 1 } else { 0 };
    r.extend_from_slice(&[0, 1]);
    r.extend_from_slice(&answers.to_be_bytes());
    r.extend_from_slice(&[0, 0, 0, 0]);
    r.extend_from_slice(&q[12..question_end]);
    if let (Some(ip), 1) = (ip, answers) {
        r.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1]); // pointer to the name, A, IN
        r.extend_from_slice(&5u32.to_be_bytes()); // a short TTL: forwards come and go
        r.extend_from_slice(&[0, 4]);
        r.extend_from_slice(&ip.octets());
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut q = vec![0xab, 0xcd, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.split('.') {
            q.push(l.len() as u8);
            q.extend_from_slice(l.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&[0, 1]);
        q
    }

    #[test]
    fn answers_forwards_and_refuses_the_rest() {
        let t = DnsTable::default();
        t.set("java-lb.amc-production.qubit", Ipv4Addr::new(127, 77, 0, 2));
        let r = answer(&query("Java-LB.amc-production.qubit", 1), &t).unwrap();
        assert_eq!(&r[0..2], &[0xab, 0xcd]);
        assert_eq!(r[3] & 0x0f, 0);
        assert_eq!(u16::from_be_bytes([r[6], r[7]]), 1);
        assert_eq!(&r[r.len() - 4..], &[127, 77, 0, 2]);
        // AAAA for a known name: no error, no answer.
        let r = answer(&query("java-lb.amc-production.qubit", 28), &t).unwrap();
        assert_eq!((r[3] & 0x0f, u16::from_be_bytes([r[6], r[7]])), (0, 0));
        let r = answer(&query("nope.qubit", 1), &t).unwrap();
        assert_eq!(r[3] & 0x0f, 3);
        assert!(answer(&[0; 5], &t).is_none());
    }
}
