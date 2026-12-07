//! `QUBIT_SSH_DEMO=1`: a throwaway vault seeded through the public `QubitVault` API, for
//! screenshots and trying the UI without servers. `QUBIT_SSH_VIEW` picks the screen.
//!
//! Where the stand-in vault can't produce data (other members, audit events, the org CA key)
//! or a demo host can't be reached (terminal output, SFTP listing, live tunnels), the demo
//! fills the UI state directly. None of that runs outside demo mode.

use super::forwarding::ForwardRuntime;
use super::sftp::SftpState;
use super::terminal::{KeySource, PendingHostKey};
use super::{SshView, SshWorkspace};
use chrono::{Duration as ChronoDuration, Utc};
use gpui::{Context, Window};
use qubit_model::{
    AuditEvent, ForwardKind, Host, HostGroup, HostKeyInfo, Identity, Invite, KeyAlgorithm,
    KnownHost, Member, MemberStatus, PortForward, Role, Snippet, SshKey, SshStatus, VaultItem, VaultOwner,
};
use std::time::Duration;
use uuid::Uuid;

pub const DEMO_CA_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIK3vQ8m2u7Xr0dYQ4sWb6nTq1cZp9JfLhV2aE5yKx0oR acme-robotics-ca";

const DEMO_PASSWORD: &str = "correct-horse-battery";

fn host(label: &str, address: &str, user: &str, os: &str, color: Option<&str>, tags: &[&str]) -> Host {
    Host {
        label: label.into(),
        address: address.into(),
        port: 22,
        username: user.into(),
        os: Some(os.into()),
        color: color.map(String::from),
        tags: tags.iter().map(|s| s.to_string()).collect(),
        keepalive_secs: 30,
        ..Default::default()
    }
}

fn fake_key(label: &str, alg: KeyAlgorithm, fp: &str, pass: bool) -> SshKey {
    SshKey {
        label: label.into(),
        algorithm: alg,
        private_key: "-----BEGIN OPENSSH PRIVATE KEY-----\n(demo)\n-----END OPENSSH PRIVATE KEY-----".into(),
        passphrase: pass.then(|| "demo".into()),
        public_key: format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI{} {label}", &fp[7..30]),
        certificate: None,
        fingerprint: fp.into(),
    }
}

impl SshWorkspace {
    pub fn seed_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let which = std::env::var("QUBIT_SSH_VIEW").unwrap_or_default();
        if which == "onboarding" {
            self.settled = true;
            return;
        }
        let _ = window;
        // QUBIT_SSH_SERVER=http://127.0.0.1:8787 signs the demo up against a real qubit-server so
        // orgs, members, invites, the CA and the audit log are live. Without it the account is
        // local-only and organizations (which need a server) are skipped.
        let server = std::env::var("QUBIT_SSH_SERVER").ok().filter(|s| !s.trim().is_empty());
        self.with_vault(
            cx,
            move |v| async move {
                let org = match server.as_deref() {
                    Some(url) => {
                        v.sign_up(url, "Ada Lovelace", "ada@acme.dev", DEMO_PASSWORD).await?;
                        Some(v.create_org("Acme Robotics").await?)
                    }
                    None => {
                        v.create_local_account("Ada Lovelace", "ada@acme.dev", DEMO_PASSWORD).await?;
                        None
                    }
                };
                let vaults = v.vaults();
                let personal = vaults.iter().find(|x| x.owner == VaultOwner::Personal).map(|x| x.id).ok_or_else(|| anyhow::anyhow!("no personal vault"))?;
                let shared = org
                    .as_ref()
                    .and_then(|o| vaults.iter().find(|x| x.owner == VaultOwner::Org(o.id)).map(|x| x.id))
                    .unwrap_or(personal);
                if let Some(o) = &org {
                    v.create_vault(o.id, "Production").await?;
                }

                let save = |vault, item| {
                    let v = v.clone();
                    async move { v.save_item(vault, None, item).await }
                };
                let k_mac = save(personal, VaultItem::SshKey(fake_key("ada-macbook", KeyAlgorithm::Ed25519, "SHA256:Xk2pQ9vLr8sT3wYb7nM4cJ1hF6dA0eZuG5iKoP2qRsE", false))).await?;
                let _k_rsa = save(personal, VaultItem::SshKey(fake_key("legacy-rsa", KeyAlgorithm::Rsa4096, "SHA256:mB7tR2wQx9pL4kN8vJ3cH6fD1sA5eZyU0iGoT2qWrXc", true))).await?;
                let _k_ci = save(shared, VaultItem::SshKey(fake_key("ci-deploy", KeyAlgorithm::EcdsaP256, "SHA256:aQ3eR7tY1uI5oP9lK2jH6gF0dS4zX8cV3bN7mL1kJ5h", false))).await?;
                let id_deploy = save(shared, VaultItem::Identity(Identity { label: "Deploy".into(), username: "deploy".into(), password: None, key: Some(k_mac) })).await?;
                save(personal, VaultItem::Identity(Identity { label: "Break-glass root".into(), username: "root".into(), password: Some("demo".into()), key: None })).await?;

                let g_prod = save(shared, VaultItem::Group(HostGroup { name: "Production".into(), identity: Some(id_deploy), color: Some("#e5484d".into()), ..Default::default() })).await?;
                let g_db = save(shared, VaultItem::Group(HostGroup { name: "Databases".into(), parent: Some(g_prod), color: Some("#3b6ff5".into()), ..Default::default() })).await?;
                let g_stage = save(personal, VaultItem::Group(HostGroup { name: "Staging".into(), color: Some("#f5a524".into()), ..Default::default() })).await?;

                let mut bastion = host("bastion", "jump.acme.dev", "ops", "ubuntu", Some("#16a34a"), &["jump"]);
                bastion.port = 2222;
                bastion.group = Some(g_prod);
                bastion.use_org_certificate = true;
                let bastion_id = save(shared, VaultItem::Host(bastion)).await?;
                let mut ids = Vec::new();
                for (label, addr, os, tags) in [
                    ("api-1", "10.0.1.12", "ubuntu", &["api", "k8s"][..]),
                    ("api-2", "10.0.1.13", "ubuntu", &["api", "k8s"][..]),
                    ("worker-1", "10.0.2.21", "debian", &["queue"][..]),
                ] {
                    let mut h = host(label, addr, "", os, Some("#e5484d"), tags);
                    h.group = Some(g_prod);
                    h.jump_host = Some(bastion_id);
                    ids.push(save(shared, VaultItem::Host(h)).await?);
                }
                let mut db = host("db-primary", "10.0.3.5", "postgres", "debian", Some("#3b6ff5"), &["postgres"]);
                db.group = Some(g_db);
                db.jump_host = Some(bastion_id);
                let db_id = save(shared, VaultItem::Host(db)).await?;
                let mut replica = host("db-replica", "10.0.3.6", "postgres", "debian", Some("#3b6ff5"), &["postgres", "replica"]);
                replica.group = Some(g_db);
                replica.jump_host = Some(bastion_id);
                save(shared, VaultItem::Host(replica)).await?;
                let mut sw = host("staging-web", "stage.acme.dev", "deploy", "redhat", Some("#f5a524"), &["web"]);
                sw.group = Some(g_stage);
                save(personal, VaultItem::Host(sw)).await?;
                let mut edge = host("edge-cache", "edge.acme.dev", "root", "docker", Some("#f5a524"), &["cdn"]);
                edge.group = Some(g_stage);
                save(personal, VaultItem::Host(edge)).await?;
                save(personal, VaultItem::Host(host("build-mac", "build-mac.local", "ada", "macos", Some("#8e8e93"), &["ci"]))).await?;
                if let Ok(target) = std::env::var("QUBIT_SSH_CONNECT") {
                    // Real-engine check against a reachable sshd (QUBIT_SSH_CONNECT=host[:port]).
                    let (addr, port) = match target.rsplit_once(':') {
                        Some((a, p)) => (a.to_string(), p.parse().unwrap_or(22)),
                        None => (target.clone(), 22),
                    };
                    let mut h = host("local-sshd", &addr, &std::env::var("USER").unwrap_or_default(), "macos", Some("#16a34a"), &["live"]);
                    h.port = port;
                    save(personal, VaultItem::Host(h)).await?;
                }
                save(personal, VaultItem::Host(host("win-runner", "10.0.9.40", "Administrator", "windows", None, &["ci"]))).await?;

                let s_tail = save(shared, VaultItem::Snippet(Snippet { label: "Tail nginx errors".into(), script: "sudo tail -f /var/log/nginx/error.log".into(), tags: vec!["nginx".into(), "logs".into()] })).await?;
                save(shared, VaultItem::Snippet(Snippet { label: "Disk usage".into(), script: "df -h / && du -sh /var/log/* | sort -h | tail -5".into(), tags: vec!["ops".into()] })).await?;
                save(shared, VaultItem::Snippet(Snippet { label: "Restart API".into(), script: "cd /srv/api\ngit pull --ff-only\nsudo systemctl restart api\nsystemctl status api --no-pager".into(), tags: vec!["deploy".into()] })).await?;
                save(personal, VaultItem::Snippet(Snippet { label: "Containers".into(), script: "docker ps --format 'table {{.Names}}\\t{{.Status}}'".into(), tags: vec!["docker".into()] })).await?;
                let _ = s_tail;

                let pg = save(shared, VaultItem::PortForward(PortForward { label: "Postgres".into(), kind: ForwardKind::Local, host: Some(bastion_id), bind_address: "127.0.0.1".into(), bind_port: 5432, remote_host: "10.0.3.5".into(), remote_port: 5432, auto_start: true })).await?;
                save(shared, VaultItem::PortForward(PortForward { label: "Grafana".into(), kind: ForwardKind::Local, host: Some(bastion_id), bind_address: String::new(), bind_port: 3000, remote_host: "grafana.internal".into(), remote_port: 3000, auto_start: false })).await?;
                save(personal, VaultItem::PortForward(PortForward { label: "Office proxy".into(), kind: ForwardKind::Dynamic, host: Some(bastion_id), bind_address: String::new(), bind_port: 1080, remote_host: String::new(), remote_port: 0, auto_start: false })).await?;
                save(personal, VaultItem::PortForward(PortForward { label: "Webhook tunnel".into(), kind: ForwardKind::Remote, host: Some(ids[0]), bind_address: String::new(), bind_port: 8080, remote_host: "localhost".into(), remote_port: 3001, auto_start: false })).await?;

                for (h, kt, fp, days) in [
                    ("[jump.acme.dev]:2222", "ssh-ed25519", "SHA256:9fK2mQ7xLp3RtYv8Nc1Wb5Hd0SgZ4eJuA6iOo2qTrXs", 40),
                    ("10.0.1.12", "ssh-ed25519", "SHA256:Hc4tR1wQx8pL6kN2vJ9cB3fD7sA0eZyU5iGoT1qWmXa", 12),
                    ("10.0.1.13", "ecdsa-sha2-nistp256", "SHA256:Lp0eR3tY6uI1oP4lK8jH2gF5dS9zX7cV0bN3mL6kJ1q", 12),
                    ("10.0.3.5", "ssh-ed25519", "SHA256:Zt8yU2iO5pA1sD4fG7hJ0kL3zX6cV9bN2mQ5wE8rT1y", 3),
                    ("github.com", "ssh-ed25519", "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU", 200),
                ] {
                    save(personal, VaultItem::KnownHost(KnownHost { host: h.into(), key_type: kt.into(), public_key: String::new(), fingerprint: fp.into(), added_at: Some(Utc::now() - ChronoDuration::days(days)) })).await?;
                }
                if let Some(org) = &org {
                    v.save_access_policy(qubit_model::AccessPolicy { id: Uuid::nil(), org_id: org.id, name: "Production on-call".into(), roles: vec![Role::Owner, Role::Admin], principals: vec!["deploy".into(), "ops".into()], host_patterns: vec!["*.acme.dev".into(), "10.0.*".into()], max_ttl_secs: 8 * 3600 }).await?;
                    v.save_access_policy(qubit_model::AccessPolicy { id: Uuid::nil(), org_id: org.id, name: "Engineers read-only".into(), roles: vec![Role::Member], principals: vec!["readonly".into()], host_patterns: vec!["10.0.1.*".into()], max_ttl_secs: 4 * 3600 }).await?;
                }
                Ok((ids, db_id, bastion_id, pg))
            },
            move |s, res, cx| match res {
                Ok((ids, db_id, bastion_id, pg)) => {
                    let now = Utc::now();
                    s.prefs.last_connected.insert(ids[0], now - ChronoDuration::minutes(4));
                    s.prefs.last_connected.insert(bastion_id, now - ChronoDuration::hours(2));
                    s.prefs.last_connected.insert(db_id, now - ChronoDuration::days(1));
                    s.demo_ids = Some((ids, db_id, bastion_id, pg));
                    s.org.loaded_for = None;
                    s.load_orgs(cx);
                    // Let the change feed refresh and orgs load before staging the screen.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(250)).await;
                        let _ = this.update(cx, |s, cx| s.demo_stage(cx));
                    })
                    .detach();
                }
                Err(e) => {
                    s.toast(format!("Seeding the demo failed: {e:#}"), cx);
                    s.settled = true;
                }
            },
        );
    }

    /// Put the requested screen up (runs on the UI thread with a window from the root).
    fn demo_stage(&mut self, cx: &mut Context<Self>) {
        self.demo_pending_stage = true;
        cx.notify();
    }

    /// Called by the root workspace on render while a demo stage is pending.
    pub fn demo_stage_in_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.demo_trust_pending {
            self.demo_trust_pending = false;
            self.answer_host_key(true, window, cx);
        }
        if !self.demo_pending_stage {
            return;
        }
        self.demo_pending_stage = false;
        let which = std::env::var("QUBIT_SSH_VIEW").unwrap_or_default();
        let Some((ids, db_id, bastion_id, pg)) = self.demo_ids.clone() else { return };
        // Live tunnel.
        self.forwards.insert(
            pg,
            ForwardRuntime {
                handle: None,
                status: SshStatus::Connected,
                listening: Some("127.0.0.1:5432".into()),
                connections: 3,
                up: 1_284_311,
                down: 48_203_118,
                error: None,
                _task: None,
            },
        );
        // Sessions with a transcript.
        let mut first_tab = None;
        for (hid, transcript, latency) in [
            (ids[0], API_TRANSCRIPT, 23u64),
            (db_id, DB_TRANSCRIPT, 31),
            (bastion_id, "", 18),
        ] {
            let Some(h) = self.host(hid).cloned() else { continue };
            let title = super::resolve::display_name(&h);
            let color = super::widgets::parse_color(h.color.as_deref());
            let id = self.open_tab(Some(hid), title.into(), color, h.os.clone(), None, window, cx);
            first_tab.get_or_insert(id);
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                tab.status = SshStatus::Connected;
                tab.latency = Some(Duration::from_millis(latency));
                let text = if transcript.is_empty() { "ops@bastion:~$ ".to_string() } else { transcript.replace('\n', "\r\n") };
                tab.terminal.update(cx, |term, cx| term.feed_bytes(text.as_bytes(), cx));
            }
        }
        if let Some(id) = first_tab {
            self.active_tab = Some(id);
        }
        let live = self
            .all_of(qubit_model::ItemKind::Host)
            .find(|i| i.item.label() == "local-sshd")
            .map(|i| i.id);
        if let Some(live) = live {
            self.connect(live, true, window, cx);
            if std::env::var("QUBIT_SSH_TRUST").ok().as_deref() == Some("1") {
                cx.spawn(async move |this, cx| {
                    for _ in 0..50 {
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                        let done = this
                            .update(cx, |s, cx| {
                                if s.host_keys.is_empty() {
                                    return false;
                                }
                                let p = s.host_keys.pop_front();
                                if let Some(p) = p {
                                    s.host_keys.push_front(p);
                                }
                                s.demo_trust_pending = true;
                                cx.notify();
                                true
                            })
                            .unwrap_or(true);
                        if done {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        match which.as_str() {
            "unlock" => {
                self.lock(cx);
            }
            "hostkey" | "hostkey_changed" => {
                let (tx, _rx) = tokio::sync::oneshot::channel();
                std::mem::forget(_rx);
                self.host_keys.push_back(PendingHostKey {
                    source: KeySource::Tab(first_tab.unwrap_or(0)),
                    label: "api-1".into(),
                    info: HostKeyInfo {
                        host: "10.0.1.12".into(),
                        key_type: "ssh-ed25519".into(),
                        public_key: String::new(),
                        fingerprint: "SHA256:Qe7vB1nM4kL8pO2iU6yT0rE3wQ5aS9dF2gH7jK1lZxC".into(),
                        previous_fingerprint: (which == "hostkey_changed").then(|| "SHA256:Hc4tR1wQx8pL6kN2vJ9cB3fD7sA0eZyU5iGoT1qWmXa".into()),
                    },
                    reply: qubit_ssh::HostKeyReply::new(tx),
                });
                self.set_view(SshView::Terminal, window, cx);
            }
            "sftp" => {
                let tab = first_tab.unwrap_or(0);
                let mut st = SftpState::new(tab, "api-1".into());
                st.loading = false;
                st.fake = true;
                self.sftp = Some(st);
                self.fake_sftp(tab, cx);
                if let Some(st) = self.sftp.as_mut() {
                    st.selected = ["deploy.sh", "nginx.conf", "release-2026.12.03.tar.gz"].into_iter().map(String::from).collect();
                }
                // QUBIT_SFTP_OPEN=a,b opens those files in the split pane (the last one showing).
                if let Ok(names) = std::env::var("QUBIT_SFTP_OPEN") {
                    let entries: Vec<_> = self.sftp.as_ref().map(|st| st.entries.clone()).unwrap_or_default();
                    for name in names.split(',') {
                        if let Some(e) = entries.iter().find(|e| e.name == name) {
                            self.sftp_open_file(e, cx);
                        }
                    }
                    if let Some(st) = self.sftp.as_mut() {
                        st.selected = st.files.last().map(|f| f.name.clone()).into_iter().collect();
                    }
                    // QUBIT_SFTP_CLOSE_AT=<ms> closes every tab after that long (to catch the pane
                    // sliding shut in a snapshot).
                    if let Some(ms) = std::env::var("QUBIT_SFTP_CLOSE_AT").ok().and_then(|v| v.parse::<u64>().ok()) {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_millis(ms)).await;
                            let _ = this.update(cx, |s, cx| {
                                let ids: Vec<u64> = s.sftp.as_ref().map(|st| st.files.iter().map(|f| f.id).collect()).unwrap_or_default();
                                for id in ids {
                                    s.sftp_drop_file(id, cx);
                                }
                            });
                        })
                        .detach();
                    }
                    // QUBIT_SFTP_EDIT=1 leaves an unsaved edit in the showing file.
                    let edit = std::env::var("QUBIT_SFTP_EDIT").is_ok();
                    if let Some(super::sftp_view::FileBody::Text { editor, .. }) = self.sftp.as_ref().and_then(|st| st.files.last()).map(|f| &f.body).filter(|_| edit) {
                        {
                            editor.update(cx, |ed, _| {
                                ed.buf.move_to(crate::views::ka::code_editor::Pos { line: 2, col: 38 }, false);
                                ed.buf.insert("-rc1");
                                ed.version += 1;
                            });
                        }
                    }
                }
                let mut tr = super::sftp::Transfer::new(1, "release-2026.12.03.tar.gz".into(), false);
                (tr.done, tr.total) = (31_400_000, 48_302_112);
                tr.started = web_time::Instant::now() - std::time::Duration::from_secs(9);
                self.transfers.push(tr);
                let mut up = super::sftp::Transfer::new(2, "3 items".into(), true);
                (up.done, up.total, up.finished, up.dest) = (2_048_000, 2_048_000, true, "/home/deploy".into());
                self.transfers.push(up);
                self.set_view(SshView::Sftp, window, cx);
                // QUBIT_SFTP_PATH=<text> shows the path bar being typed in.
                if let Ok(typed) = std::env::var("QUBIT_SFTP_PATH") {
                    self.sftp_begin_path_edit(window, cx);
                    self.set_val(super::F::SftpPath, &typed, cx);
                }
            }
            "editor" => {
                self.set_view(SshView::Hosts, window, cx);
                self.select_host(db_id, cx);
            }
            other => {
                let v = SshView::parse(other).unwrap_or(SshView::Hosts);
                self.set_view(v, window, cx);
                if v == SshView::Hosts {
                    self.selected_host = Some(ids[0]);
                }
            }
        }
        if let Ok(m) = std::env::var("QUBIT_SSH_MODAL") {
            self.demo_modal(&m, window, cx);
        }
        if std::env::var("QUBIT_SSH_DROPDOWN").as_deref() == Ok("vaults") {
            self.dropdown = Some(super::Dropdown::VaultPicker);
        }
        let settle = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |s, cx| {
                s.settled = true;
                cx.notify();
            });
        });
        settle.detach();
    }

    fn demo_modal(&mut self, which: &str, window: &mut Window, cx: &mut Context<Self>) {
        use super::modal::Modal;
        let m = match which {
            "picker" => Modal::HostPicker,
            "generate" => Modal::GenerateKey { algorithm: KeyAlgorithm::Ed25519 },
            "import_key" => Modal::ImportKey,
            "invite" => Modal::Invite { role: Role::Member },
            "invite_created" => match self.org.invites.first().cloned() {
                Some(i) => Modal::InviteCreated(i),
                None => return,
            },
            "confirm_member" => match self.org.members.iter().find(|m| m.status == MemberStatus::Accepted).cloned() {
                Some(m) => Modal::ConfirmMember(m),
                None => return,
            },
            "forward" => Modal::Forward { id: None, kind: ForwardKind::Local, host: None, auto_start: false },
            "snippet" => Modal::Snippet { id: None },
            "join" => Modal::JoinOrg,
            "totp" => Modal::Totp { url: "otpauth://totp/Qubit:ada@acme.dev?secret=JBSWY3DPEHPK3PXP&issuer=Qubit".into(), secret: "JBSWY3DPEHPK3PXP".into() },
            _ => return,
        };
        self.open_modal(m, window, cx);
    }
}

/// Stand-in vault only knows its owner; give the demo org a team.
pub fn pad_org(s: &mut SshWorkspace) {
    let Some(org) = s.org.active else { return };
    let now = Utc::now();
    let member = |name: &str, email: &str, role, status, fp: &str, days| Member {
        user_id: Uuid::new_v4(),
        email: email.into(),
        name: name.into(),
        role,
        status,
        key_fingerprint: fp.into(),
        joined_at: now - ChronoDuration::days(days),
        avatar_url: None,
    };
    if s.org.members.len() <= 1 {
        s.org.members.extend([
            member("Grace Hopper", "grace@acme.dev", Role::Admin, MemberStatus::Confirmed, "QBT-2C9E-77A1-B04F-1D63", 120),
            member("Linus Torvalds", "linus@acme.dev", Role::Member, MemberStatus::Confirmed, "QBT-91B0-3E5D-C2A8-6F17", 64),
            member("Margaret Hamilton", "margaret@acme.dev", Role::Member, MemberStatus::Confirmed, "QBT-5A3F-0C81-E9D2-4B70", 30),
            member("Ken Thompson", "ken@acme.dev", Role::ReadOnly, MemberStatus::Confirmed, "QBT-E81D-6B2C-905A-3F4E", 9),
            member("Barbara Liskov", "barbara@acme.dev", Role::Member, MemberStatus::Accepted, "QBT-4D7A-B19E-02C6-F85B", 0),
        ]);
    }
    if s.org.invites.is_empty() {
        let org_name = s.active_org().map(|o| o.name.clone()).unwrap_or_default();
        s.org.invites.push(Invite {
            id: Uuid::new_v4(),
            org_id: org,
            org_name,
            email: "dennis@acme.dev".into(),
            role: Role::Member,
            token: "qbi_7f3a19c2e04b8d51".into(),
            expires_at: now + ChronoDuration::days(6),
            accepted: false,
        });
    }
    if s.org.audit.is_empty() {
        let ev = |actor: &str, action: &str, target: &str, ip: Option<&str>, mins| AuditEvent {
            id: Uuid::new_v4(),
            org_id: Some(org),
            actor_email: actor.into(),
            action: action.into(),
            target: target.into(),
            ip: ip.map(String::from),
            at: now - ChronoDuration::minutes(mins),
        };
        s.org.audit = vec![
            ev("ada@acme.dev", "cert_issued", "deploy@jump.acme.dev", Some("84.17.2.9"), 4),
            ev("barbara@acme.dev", "joined", "Acme Robotics", Some("62.4.18.77"), 38),
            ev("ada@acme.dev", "invite_sent", "dennis@acme.dev", Some("84.17.2.9"), 41),
            ev("grace@acme.dev", "role_changed", "ken@acme.dev → read only", Some("10.8.0.2"), 60 * 5),
            ev("grace@acme.dev", "item_updated", "Production / db-primary", Some("10.8.0.2"), 60 * 7),
            ev("linus@acme.dev", "cert_issued", "readonly@10.0.1.12", Some("91.6.22.140"), 60 * 20),
            ev("ada@acme.dev", "vault_created", "Production", Some("84.17.2.9"), 60 * 26),
            ev("grace@acme.dev", "member_removed", "intern@acme.dev", Some("10.8.0.2"), 60 * 24 * 3),
            ev("ada@acme.dev", "policy_saved", "Production on-call", Some("84.17.2.9"), 60 * 24 * 4),
        ];
    }
}

const API_TRANSCRIPT: &str = "Welcome to Ubuntu 24.04.1 LTS (GNU/Linux 6.8.0-49-generic x86_64)\n\n  System load:  0.21              Processes:             184\n  Usage of /:   38.4% of 77.35GB   Users logged in:       1\n  Memory usage: 41%               IPv4 address for ens5: 10.0.1.12\n\nLast login: Thu Dec  3 21:14:08 2026 from 10.0.0.4\n\x1b[1;32mdeploy@api-1\x1b[0m:\x1b[1;34m~\x1b[0m$ systemctl status api --no-pager\n\x1b[1;32m●\x1b[0m api.service - Acme API\n     Loaded: loaded (/etc/systemd/system/api.service; enabled)\n     Active: \x1b[1;32mactive (running)\x1b[0m since Thu 2026-12-03 18:02:11 UTC; 3h 12min ago\n   Main PID: 48211 (api)\n      Tasks: 23 (limit: 9387)\n     Memory: 412.6M\n        CPU: 18min 4.112s\n\nDec 03 21:13:58 api-1 api[48211]: GET /v1/robots 200 4.1ms\nDec 03 21:14:02 api-1 api[48211]: POST /v1/jobs 201 11.8ms\nDec 03 21:14:05 api-1 api[48211]: GET /healthz 200 0.3ms\n\x1b[1;32mdeploy@api-1\x1b[0m:\x1b[1;34m~\x1b[0m$ df -h /\nFilesystem      Size  Used Avail Use% Mounted on\n/dev/nvme0n1p1   78G   30G   48G  39% /\n\x1b[1;32mdeploy@api-1\x1b[0m:\x1b[1;34m~\x1b[0m$ ";

const DB_TRANSCRIPT: &str = "postgres@db-primary:~$ psql -c 'select count(*) from jobs'\n count\n--------\n 184302\n(1 row)\n\npostgres@db-primary:~$ ";
