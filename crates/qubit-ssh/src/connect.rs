//! Establishing an authenticated connection: DNS, TCP, ProxyJump chains, host-key verification
//! and the authentication method cascade. Shared by shells, SFTP and port forwards.

use crate::import::wildcard_match;
use crate::keys;
use crate::{ForwardEvent, HostKeyReply, SshAuth, SshConfig, SshEvent};
use anyhow::{Context, Result, anyhow, bail};
use qubit_model::{HostKeyInfo, KnownHost, SshStatus};
use russh::client::{self, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{Algorithm, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{Channel, MethodKind, MethodSet, client::AuthResult};
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};

const DNS_TIMEOUT: Duration = Duration::from_secs(10);
const TCP_TIMEOUT: Duration = Duration::from_secs(10);
/// SSH banner + key exchange, not counting time spent waiting on a host-key prompt.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Where connection progress goes: a terminal session or a port forward.
#[derive(Clone)]
pub(crate) enum Sink {
    Session(mpsc::UnboundedSender<SshEvent>),
    Forward(mpsc::UnboundedSender<ForwardEvent>),
    /// Nobody watches (`exec`, `connect_sftp`): unknown host keys are refused, never prompted.
    Unattended,
}

impl Sink {
    pub fn status(&self, status: SshStatus) {
        match self {
            Sink::Session(tx) => drop(tx.send(SshEvent::Status(status))),
            Sink::Forward(tx) => drop(tx.send(ForwardEvent::Status(status))),
            Sink::Unattended => {}
        }
    }

    fn host_key(&self, info: HostKeyInfo, reply: HostKeyReply) -> bool {
        match self {
            Sink::Session(tx) => tx.send(SshEvent::HostKey { info, reply }).is_ok(),
            Sink::Forward(tx) => tx.send(ForwardEvent::HostKey { info, reply }).is_ok(),
            Sink::Unattended => {
                drop(reply);
                false
            }
        }
    }

    fn prompt(&self, name: String, instructions: String, prompts: Vec<(String, bool)>) -> bool {
        match self {
            Sink::Session(tx) => tx
                .send(SshEvent::Prompt {
                    name,
                    instructions,
                    prompts,
                })
                .is_ok(),
            Sink::Forward(_) | Sink::Unattended => false,
        }
    }

    fn banner(&self, text: &str) {
        if let Sink::Session(tx) = self {
            let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            let _ = tx.send(SshEvent::Output(text.into_bytes()));
        }
    }
}

/// A remote-forward (`-R`) connection the server opened towards us.
pub(crate) struct ForwardedChannel {
    pub channel: Channel<client::Msg>,
    pub reply: client::ChannelOpenHandle,
}

/// `host` for port 22, `[host]:port` otherwise (the `known_hosts` convention).
pub fn host_label(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

fn effective_port(port: u16) -> u16 {
    if port == 0 { 22 } else { port }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Trusted,
    Unknown,
    /// Same key type, different key: carries the previously trusted fingerprint.
    Changed(String),
}

/// Does a `KnownHost.host` entry (possibly a comma list / wildcard pattern) name this host?
fn known_host_matches(entry: &str, host: &str, port: u16) -> bool {
    let label = host_label(host, port);
    let mut matched = false;
    for pattern in entry.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(neg) = pattern.strip_prefix('!') {
            if wildcard_match(neg, &label)
                || (port == 22 && wildcard_match(neg, &format!("[{host}]:22")))
            {
                return false;
            }
            continue;
        }
        if wildcard_match(pattern, &label) || (port == 22 && pattern == format!("[{host}]:22")) {
            matched = true;
        }
    }
    matched
}

pub(crate) fn verify_host_key(
    known: &[KnownHost],
    host: &str,
    port: u16,
    key: &PublicKey,
) -> Verdict {
    let algorithm = key.algorithm();
    let mut changed: Option<String> = None;
    for entry in known
        .iter()
        .filter(|k| known_host_matches(&k.host, host, port))
    {
        match keys::parse_public_key(&entry.key_type, &entry.public_key) {
            Some(known_key) => {
                if known_key.key_data() == key.key_data() {
                    return Verdict::Trusted;
                }
                if known_key.algorithm() == algorithm && changed.is_none() {
                    changed = Some(if entry.fingerprint.is_empty() {
                        keys::fingerprint(&known_key)
                    } else {
                        entry.fingerprint.clone()
                    });
                }
            }
            None => {
                // Unparseable stored key: fall back to comparing the stored text.
                if entry.key_type == algorithm.as_str() {
                    if entry.public_key == keys::public_key_base64(key) {
                        return Verdict::Trusted;
                    }
                    if changed.is_none() && !entry.fingerprint.is_empty() {
                        changed = Some(entry.fingerprint.clone());
                    }
                }
            }
        }
    }
    match changed {
        Some(old) => Verdict::Changed(old),
        None => Verdict::Unknown,
    }
}

/// Client handler shared by every connection in a chain.
pub(crate) struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: Arc<Vec<KnownHost>>,
    sink: Sink,
    /// Why the host key was refused, for the final status line.
    rejection: Arc<Mutex<Option<String>>>,
    /// Set while the user is looking at a host-key prompt (pauses the handshake timeout).
    prompting: Arc<AtomicBool>,
    agent_forwarding: bool,
    forwarded_tx: Option<mpsc::UnboundedSender<ForwardedChannel>>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key: Cow<'_, PublicKey> = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => Cow::Borrowed(key),
            // Host certificates: verify the certified key itself (no CA trust store yet).
            PublicKeyOrCertificate::Certificate(cert) => {
                Cow::Owned(PublicKey::new(cert.public_key().clone(), ""))
            }
        };
        let previous = match verify_host_key(&self.known_hosts, &self.host, self.port, &key) {
            Verdict::Trusted => return Ok(true),
            Verdict::Unknown => None,
            Verdict::Changed(old) => Some(old),
        };
        let label = host_label(&self.host, self.port);
        let fingerprint = keys::fingerprint(&key);
        let info = HostKeyInfo {
            host: label.clone(),
            key_type: key.algorithm().as_str().to_string(),
            public_key: keys::public_key_base64(&key),
            fingerprint: fingerprint.clone(),
            previous_fingerprint: previous.clone(),
        };
        let (tx, rx) = oneshot::channel();
        self.prompting.store(true, Ordering::SeqCst);
        self.sink.status(SshStatus::VerifyingHostKey);
        if matches!(self.sink, Sink::Unattended) {
            *self.rejection.lock().unwrap() = Some(match previous {
                Some(old) => format!(
                    "Host key for {label} CHANGED (was {old}, now {fingerprint}); not connecting"
                ),
                None => format!(
                    "Qubit doesn't trust {label}'s host key yet ({fingerprint}). Connect to it once in Qubit and trust the key"
                ),
            });
            return Ok(false);
        }
        if !self.sink.host_key(info, HostKeyReply::new(tx)) {
            *self.rejection.lock().unwrap() =
                Some("Host key not verified: nobody is listening for the prompt".into());
            return Ok(false);
        }
        let reason = match rx.await {
            Ok(true) => {
                self.sink.status(SshStatus::Connecting);
                return Ok(true);
            }
            Ok(false) => "rejected",
            Err(_) => "dismissed",
        };
        let msg = match previous {
            Some(old) => format!(
                "Host key for {label} CHANGED (was {old}, now {fingerprint}) and was {reason}; not connecting"
            ),
            None => format!("Host key for {label} ({fingerprint}) was {reason}; not connecting"),
        };
        *self.rejection.lock().unwrap() = Some(msg);
        Ok(false)
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.sink.banner(banner);
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if let Some(tx) = &self.forwarded_tx {
            // The forward task connects to the local target first, then accepts or rejects.
            let _ = tx.send(ForwardedChannel { channel, reply });
        }
        // Otherwise `reply` drops here, which rejects the channel.
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if !self.agent_forwarding {
            return Ok(()); // dropping `reply` rejects
        }
        tokio::spawn(async move {
            match agent_stream().await {
                Ok(mut agent) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut agent).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }
}

/// The local agent: `$SSH_AUTH_SOCK` on Unix; on Windows `$SSH_AUTH_SOCK` when set (a named
/// pipe), else Windows OpenSSH's agent pipe, else Pageant.
async fn connect_agent() -> Result<AgentClient<Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>>, russh::keys::Error> {
    #[cfg(unix)]
    {
        AgentClient::connect_env().await.map(AgentClient::dynamic)
    }
    #[cfg(windows)]
    {
        if let Ok(stream) = agent_stream().await {
            return Ok(AgentClient::connect(stream).dynamic());
        }
        AgentClient::connect_pageant().await.map(AgentClient::dynamic)
    }
}

#[cfg(windows)]
const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// A raw connection to the local agent, for agent forwarding.
#[cfg(unix)]
async fn agent_stream() -> std::io::Result<tokio::net::UnixStream> {
    let sock = std::env::var_os("SSH_AUTH_SOCK").ok_or_else(|| std::io::Error::other("SSH_AUTH_SOCK isn't set"))?;
    tokio::net::UnixStream::connect(&sock).await
}

#[cfg(windows)]
async fn agent_stream() -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let pipe = std::env::var_os("SSH_AUTH_SOCK")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| OPENSSH_AGENT_PIPE.into());
    for _ in 0..50 {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(&pipe) {
            Err(e) if e.raw_os_error() == Some(231) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
            other => return other,
        }
    }
    Err(std::io::Error::other("the ssh-agent pipe stayed busy"))
}

/// A live, authenticated connection. Holds the jump-host connections it tunnels through.
pub(crate) struct Connection {
    pub handle: Handle<ClientHandler>,
    _via: Option<Arc<Connection>>,
}

impl Connection {
    pub async fn disconnect(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
        if let Some(via) = &self._via {
            Box::pin(via.disconnect()).await;
        }
    }
}

/// Options that only apply to the final hop.
#[derive(Default)]
pub(crate) struct ConnectOptions {
    pub forwarded_tx: Option<mpsc::UnboundedSender<ForwardedChannel>>,
    /// Enables russh's own keepalives (used by port forwards to detect dead links).
    pub keepalive_secs: u32,
}

fn client_config(config: &SshConfig, keepalive_secs: u32) -> Arc<client::Config> {
    let mut preferred = russh::Preferred::default();
    // Ask for host-key types we already trust first (as OpenSSH does), so a known host does not
    // look "unknown" just because it also offers a newer key type.
    let port = effective_port(config.port);
    let known_types: Vec<Algorithm> = config
        .known_hosts
        .iter()
        .filter(|k| known_host_matches(&k.host, &config.host, port))
        .filter_map(|k| Algorithm::new(&k.key_type).ok())
        .collect();
    if !known_types.is_empty() {
        let mut keys: Vec<Algorithm> = Vec::new();
        for alg in preferred.key.iter() {
            let known = known_types.iter().any(|k| match (k, alg) {
                (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
                (a, b) => a == b,
            });
            if known {
                keys.push(alg.clone());
            }
        }
        for alg in preferred.key.iter() {
            if !keys.contains(alg) {
                keys.push(alg.clone());
            }
        }
        preferred.key = Cow::Owned(keys);
    }
    // AES-GCM is hardware accelerated on Apple Silicon and x86 (AES-NI): prefer it.
    preferred.cipher = Cow::Owned(vec![
        russh::cipher::AES_256_GCM,
        russh::cipher::AES_128_GCM,
        russh::cipher::CHACHA20_POLY1305,
        russh::cipher::AES_256_CTR,
        russh::cipher::AES_192_CTR,
        russh::cipher::AES_128_CTR,
    ]);
    Arc::new(client::Config {
        client_id: russh::SshId::Standard(Cow::Borrowed(concat!(
            "SSH-2.0-Qubit_",
            env!("CARGO_PKG_VERSION")
        ))),
        preferred,
        // Large receive window: bulk output (and SFTP) is never throttled by flow control on
        // high bandwidth-delay links.
        window_size: 16 * 1024 * 1024,
        maximum_packet_size: 32768,
        channel_buffer_size: 512,
        inactivity_timeout: None,
        keepalive_interval: (keepalive_secs > 0)
            .then(|| Duration::from_secs(keepalive_secs as u64)),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    })
}

/// DNS + TCP with timeouts, trying every resolved address in order.
async fn tcp_connect(host: &str, port: u16, sink: &Sink) -> Result<TcpStream> {
    sink.status(SshStatus::Resolving);
    let addrs: Vec<std::net::SocketAddr> = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => vec![std::net::SocketAddr::new(ip, port)],
        Err(_) => tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| anyhow!("Could not resolve {host}: DNS lookup timed out"))?
            .map_err(|e| anyhow!("Could not resolve {host}: {e}"))?
            .collect(),
    };
    if addrs.is_empty() {
        bail!("Could not resolve {host}: no addresses");
    }
    sink.status(SshStatus::Connecting);
    let mut last_err = None;
    for addr in &addrs {
        match tokio::time::timeout(TCP_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(e)) => last_err = Some(format!("{addr}: {e}")),
            Err(_) => {
                last_err = Some(format!(
                    "{addr}: timed out after {}s",
                    TCP_TIMEOUT.as_secs()
                ))
            }
        }
    }
    bail!(
        "Could not connect to {host}:{port} ({})",
        last_err.unwrap_or_default()
    )
}

fn describe_russh_error(e: &russh::Error, label: &str) -> String {
    match e {
        russh::Error::ConnectionTimeout => format!("Connection to {label} timed out"),
        russh::Error::Disconnect | russh::Error::HUP => format!("{label} closed the connection"),
        russh::Error::NoCommonAlgo { kind, ours, theirs } => {
            format!(
                "No common {kind:?} algorithm with {label} (ours: {ours:?}, theirs: {theirs:?})"
            )
        }
        russh::Error::IO(io) => format!("Connection to {label} failed: {io}"),
        other => format!("SSH handshake with {label} failed: {other}"),
    }
}

/// Connect (through any jump hosts), verify the host key and authenticate.
pub(crate) async fn connect(
    config: &SshConfig,
    sink: &Sink,
    mut prompts: Option<&mut mpsc::UnboundedReceiver<Vec<String>>>,
    options: ConnectOptions,
) -> Result<Arc<Connection>> {
    if config.host.trim().is_empty() {
        bail!("No host address configured");
    }
    if config.username.trim().is_empty() {
        bail!("No username configured for {}", config.host);
    }
    let port = effective_port(config.port);
    let label = host_label(&config.host, port);
    let rejection = Arc::new(Mutex::new(None));
    let prompting = Arc::new(AtomicBool::new(false));
    let handler = ClientHandler {
        host: config.host.clone(),
        port,
        known_hosts: Arc::new(config.known_hosts.clone()),
        sink: sink.clone(),
        rejection: rejection.clone(),
        prompting: prompting.clone(),
        agent_forwarding: config.agent_forwarding,
        forwarded_tx: options.forwarded_tx,
    };
    let russh_config = client_config(config, options.keepalive_secs);

    let (via, handshake) = match &config.jump {
        Some(jump) => {
            let jump_conn = Box::pin(connect(
                jump,
                sink,
                prompts.as_deref_mut(),
                ConnectOptions::default(),
            ))
            .await
            .with_context(|| {
                format!(
                    "Jump host {}",
                    host_label(&jump.host, effective_port(jump.port))
                )
            })?;
            sink.status(SshStatus::Connecting);
            let channel = jump_conn
                .handle
                .channel_open_direct_tcpip(config.host.clone(), port as u32, "127.0.0.1", 0)
                .await
                .map_err(|e| anyhow!("Jump host could not reach {label}: {e}"))?;
            let fut = client::connect_stream(russh_config, channel.into_stream(), handler);
            (
                Some(jump_conn),
                with_handshake_timeout(fut, &prompting).await,
            )
        }
        None => {
            let tcp = tcp_connect(&config.host, port, sink).await?;
            let fut = client::connect_stream(russh_config, tcp, handler);
            (None, with_handshake_timeout(fut, &prompting).await)
        }
    };
    let mut handle = match handshake {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            if let Some(reason) = rejection.lock().unwrap().take() {
                bail!(reason);
            }
            bail!(describe_russh_error(&e, &label));
        }
        Err(()) => bail!(
            "SSH handshake with {label} timed out after {}s",
            HANDSHAKE_TIMEOUT.as_secs()
        ),
    };

    sink.status(SshStatus::Authenticating);
    authenticate(&mut handle, config, &label, sink, prompts).await?;
    Ok(Arc::new(Connection { handle, _via: via }))
}

/// Run the SSH handshake with a timeout that stops counting once a host-key prompt is shown.
async fn with_handshake_timeout<F, T>(fut: F, prompting: &AtomicBool) -> Result<T, ()>
where
    F: std::future::Future<Output = T>,
{
    tokio::pin!(fut);
    let deadline = tokio::time::sleep(HANDSHAKE_TIMEOUT);
    tokio::pin!(deadline);
    let mut deadline_armed = true;
    loop {
        tokio::select! {
            out = &mut fut => return Ok(out),
            _ = &mut deadline, if deadline_armed => {
                if prompting.load(Ordering::SeqCst) {
                    deadline_armed = false; // the user is deciding: wait as long as they need
                } else {
                    return Err(());
                }
            }
        }
    }
}

fn method_name(m: &MethodKind) -> &'static str {
    m.into()
}

struct AuthState {
    tried: Vec<String>,
    allowed: Option<MethodSet>,
}

impl AuthState {
    fn allows(&self, m: MethodKind) -> bool {
        self.allowed.as_ref().is_none_or(|set| set.contains(&m))
    }

    /// Record a result; returns true on success.
    fn record(&mut self, result: AuthResult) -> bool {
        match result {
            AuthResult::Success => true,
            AuthResult::Failure {
                remaining_methods, ..
            } => {
                self.allowed = Some(remaining_methods);
                false
            }
        }
    }
}

async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    config: &SshConfig,
    label: &str,
    sink: &Sink,
    prompts: Option<&mut mpsc::UnboundedReceiver<Vec<String>>>,
) -> Result<()> {
    let user = config.username.as_str();
    let mut st = AuthState {
        tried: Vec::new(),
        allowed: None,
    };
    let lost = |e: russh::Error| anyhow!("Connection lost during authentication: {e}");
    let mut password_for_kbd: Option<&str> = None;

    for auth in &config.auth {
        match auth {
            SshAuth::Password(password) => {
                password_for_kbd.get_or_insert(password.as_str());
                if !st.allows(MethodKind::Password) {
                    continue;
                }
                st.tried.push("password".into());
                if st.record(
                    handle
                        .authenticate_password(user, password.clone())
                        .await
                        .map_err(lost)?,
                ) {
                    return Ok(());
                }
            }
            SshAuth::Key {
                private_key,
                passphrase,
                certificate,
            } => {
                if !st.allows(MethodKind::PublicKey) {
                    continue;
                }
                // bcrypt-pbkdf for encrypted keys is deliberately slow: keep it off the runtime.
                let (pem, pass) = (private_key.clone(), passphrase.clone());
                let decoded = tokio::task::spawn_blocking(move || {
                    keys::decode_private_key(&pem, pass.as_deref())
                })
                .await
                .unwrap_or_else(|e| Err(anyhow!("key decoding panicked: {e}")));
                let key = match decoded {
                    Ok(k) => Arc::new(k),
                    Err(e) => {
                        st.tried.push(format!("publickey (key unusable: {e})"));
                        continue;
                    }
                };
                if let Some(cert_text) = certificate.as_deref().filter(|c| !c.trim().is_empty()) {
                    match keys::parse_certificate(cert_text) {
                        Ok(cert) => {
                            st.tried.push(format!("certificate ({})", cert.key_id()));
                            let r = handle
                                .authenticate_openssh_cert(user, key.clone(), cert)
                                .await
                                .map_err(lost)?;
                            if st.record(r) {
                                return Ok(());
                            }
                        }
                        Err(e) => st.tried.push(format!("certificate (unusable: {e})")),
                    }
                    if !st.allows(MethodKind::PublicKey) {
                        continue;
                    }
                }
                st.tried
                    .push(format!("publickey ({})", keys::describe(key.public_key())));
                let hash = if key.algorithm().is_rsa() {
                    handle
                        .best_supported_rsa_hash()
                        .await
                        .ok()
                        .flatten()
                        .flatten()
                } else {
                    None
                };
                let r = handle
                    .authenticate_publickey(user, PrivateKeyWithHashAlg::new(key, hash))
                    .await
                    .map_err(lost)?;
                if st.record(r) {
                    return Ok(());
                }
            }
            SshAuth::Agent => {
                if !st.allows(MethodKind::PublicKey) {
                    continue;
                }
                let mut agent = match connect_agent().await {
                    Ok(a) => a,
                    Err(e) => {
                        st.tried.push(format!("ssh-agent (unavailable: {e})"));
                        continue;
                    }
                };
                if let Some(binding) = handle.agent_session_binding().cloned() {
                    let _ = agent.bind_session(&binding, false).await;
                }
                let identities = match agent.request_identities().await {
                    Ok(ids) => ids,
                    Err(e) => {
                        st.tried.push(format!("ssh-agent (error: {e})"));
                        continue;
                    }
                };
                st.tried
                    .push(format!("ssh-agent ({} keys)", identities.len()));
                let rsa_hash = if identities
                    .iter()
                    .any(|i| i.public_key().algorithm().is_rsa())
                {
                    handle
                        .best_supported_rsa_hash()
                        .await
                        .ok()
                        .flatten()
                        .flatten()
                } else {
                    None
                };
                for identity in identities {
                    if !st.allows(MethodKind::PublicKey) {
                        break;
                    }
                    let hash = if identity.public_key().algorithm().is_rsa() {
                        rsa_hash
                    } else {
                        None
                    };
                    let r = match identity {
                        AgentIdentity::PublicKey { key, .. } => {
                            handle
                                .authenticate_publickey_with(user, key, hash, &mut agent)
                                .await
                        }
                        AgentIdentity::Certificate { certificate, .. } => {
                            handle
                                .authenticate_certificate_with(user, certificate, hash, &mut agent)
                                .await
                        }
                    };
                    match r {
                        Ok(r) => {
                            if st.record(r) {
                                return Ok(());
                            }
                        }
                        Err(russh::AgentAuthError::Send(_)) => {
                            bail!("Connection lost during authentication")
                        }
                        Err(_) => {} // the agent refused to sign with this key; try the next
                    }
                }
            }
        }
    }

    // Keyboard-interactive last: answers a lone password prompt with the configured password,
    // forwards everything else (OTP codes, ...) to the user.
    let can_prompt = matches!(sink, Sink::Session(_)) && prompts.is_some();
    if st.allows(MethodKind::KeyboardInteractive) && (can_prompt || password_for_kbd.is_some()) {
        st.tried.push("keyboard-interactive".into());
        if keyboard_interactive(handle, user, sink, prompts, password_for_kbd, &mut st).await? {
            return Ok(());
        }
    }

    let tried = if st.tried.is_empty() {
        "nothing (no credentials configured)".to_string()
    } else {
        st.tried.join(", ")
    };
    let allowed = match &st.allowed {
        Some(set) if !set.is_empty() => set.iter().map(method_name).collect::<Vec<_>>().join(", "),
        Some(_) => "none".into(),
        None => "unknown".into(),
    };
    bail!("Authentication failed for {user}@{label}. Tried: {tried}. Server accepts: {allowed}")
}

async fn keyboard_interactive(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    sink: &Sink,
    mut prompts_rx: Option<&mut mpsc::UnboundedReceiver<Vec<String>>>,
    mut password: Option<&str>,
    st: &mut AuthState,
) -> Result<bool> {
    let lost = |e: russh::Error| anyhow!("Connection lost during authentication: {e}");
    let mut resp = handle
        .authenticate_keyboard_interactive_start(user, None)
        .await
        .map_err(lost)?;
    loop {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods, ..
            } => {
                st.allowed = Some(remaining_methods);
                return Ok(false);
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let answers = if prompts.is_empty() {
                    Vec::new()
                } else if prompts.len() == 1
                    && !prompts[0].echo
                    && prompts[0].prompt.to_ascii_lowercase().contains("password")
                    && let Some(pw) = password.take()
                {
                    vec![pw.to_string()]
                } else {
                    let Some(rx) = prompts_rx.as_deref_mut() else {
                        return Ok(false);
                    };
                    let n = prompts.len();
                    let shown = prompts.into_iter().map(|p| (p.prompt, p.echo)).collect();
                    if !sink.prompt(name, instructions, shown) {
                        return Ok(false);
                    }
                    let closed = async {
                        while !handle.is_closed() {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    };
                    tokio::select! {
                        answers = rx.recv() => match answers {
                            Some(mut answers) => {
                                answers.resize(n, String::new());
                                answers
                            }
                            None => bail!("Authentication cancelled"),
                        },
                        _ = closed => bail!("The server closed the connection while waiting for an answer to its prompt"),
                    }
                };
                resp = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(lost)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ED: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJqEFygCOshGVndcj8dVwTO8Li1wCU2VqtKjpHkKDlor";

    fn kh(host: &str, key_type: &str, key: &str) -> KnownHost {
        KnownHost {
            host: host.into(),
            key_type: key_type.into(),
            public_key: key.into(),
            fingerprint: keys::fingerprint_of(key_type, key).unwrap_or_default(),
            added_at: None,
        }
    }

    #[test]
    fn labels() {
        assert_eq!(host_label("example.com", 22), "example.com");
        assert_eq!(host_label("example.com", 2222), "[example.com]:2222");
    }

    #[test]
    fn host_key_verdicts() {
        let key = keys::parse_public_key("ssh-ed25519", ED).unwrap();
        let other = crate::generate_key(qubit_model::KeyAlgorithm::Ed25519, "o", None).unwrap();
        let other_b64 = other
            .public_key
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_string();
        let ecdsa = crate::generate_key(qubit_model::KeyAlgorithm::EcdsaP256, "e", None).unwrap();
        let ecdsa_b64 = ecdsa
            .public_key
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_string();

        let known = vec![kh("a.example.com", "ssh-ed25519", ED)];
        assert_eq!(
            verify_host_key(&known, "a.example.com", 22, &key),
            Verdict::Trusted
        );
        // Port 2222 needs a `[host]:2222` entry.
        assert_eq!(
            verify_host_key(&known, "a.example.com", 2222, &key),
            Verdict::Unknown
        );
        let known_port = vec![kh("[a.example.com]:2222", "ssh-ed25519", ED)];
        assert_eq!(
            verify_host_key(&known_port, "a.example.com", 2222, &key),
            Verdict::Trusted
        );
        assert_eq!(
            verify_host_key(&known_port, "a.example.com", 22, &key),
            Verdict::Unknown
        );
        // `[host]:22` is equivalent to `host`.
        let known_22 = vec![kh("[a.example.com]:22", "ssh-ed25519", ED)];
        assert_eq!(
            verify_host_key(&known_22, "a.example.com", 22, &key),
            Verdict::Trusted
        );
        // Comma lists and wildcards.
        let known_list = vec![
            kh("x,a.example.com", "ssh-ed25519", ED),
            kh("*.wild.com", "ssh-ed25519", ED),
        ];
        assert_eq!(
            verify_host_key(&known_list, "a.example.com", 22, &key),
            Verdict::Trusted
        );
        assert_eq!(
            verify_host_key(&known_list, "q.wild.com", 22, &key),
            Verdict::Trusted
        );

        // Same type, different key -> changed, with the old fingerprint.
        let changed = vec![kh("a.example.com", "ssh-ed25519", &other_b64)];
        assert_eq!(
            verify_host_key(&changed, "a.example.com", 22, &key),
            Verdict::Changed(other.fingerprint.clone())
        );
        // Different key type only -> unknown (not a change).
        let other_type = vec![kh("a.example.com", "ecdsa-sha2-nistp256", &ecdsa_b64)];
        assert_eq!(
            verify_host_key(&other_type, "a.example.com", 22, &key),
            Verdict::Unknown
        );
        // Match among several entries wins over a changed one.
        let mixed = vec![changed[0].clone(), known[0].clone()];
        assert_eq!(
            verify_host_key(&mixed, "a.example.com", 22, &key),
            Verdict::Trusted
        );
    }
}
