//! Turns a vault `Host` into a ready-to-dial `SshConfig`: group defaults (walked up the parent
//! chain), identity / key / password auth, the ProxyJump chain (recursive, cycle-guarded), trusted
//! host keys, the startup snippet, and the list of org certificates still to be requested.

use anyhow::{Result, anyhow, bail};
use qubit_model::{
    DecryptedItem, Host, HostGroup, ItemId, KnownHost, OrgId, SshKey, VaultId, VaultItem,
    VaultOwner, VaultInfo,
};
use qubit_ssh::{SshAuth, SshConfig};
use std::collections::{HashMap, HashSet};

/// A certificate the connect flow must ask the org CA for before dialing.
#[derive(Clone, Debug, PartialEq)]
pub struct CertRequest {
    /// 0 = the target host, 1 = its jump host, 2 = the jump's jump, ...
    pub depth: usize,
    pub org_id: OrgId,
    pub public_key: String,
    pub principal: String,
    pub host: String,
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub config: SshConfig,
    pub certs: Vec<CertRequest>,
}

/// Read-only view over the decrypted vault used during resolution.
pub struct ItemIndex<'a> {
    by_id: HashMap<ItemId, &'a DecryptedItem>,
    vaults: &'a [VaultInfo],
    known_hosts: Vec<KnownHost>,
}

impl<'a> ItemIndex<'a> {
    pub fn new(items: &'a [DecryptedItem], vaults: &'a [VaultInfo]) -> Self {
        let by_id = items.iter().map(|i| (i.id, i)).collect();
        let known_hosts = items
            .iter()
            .filter_map(|i| match &i.item {
                VaultItem::KnownHost(k) => Some(k.clone()),
                _ => None,
            })
            .collect();
        Self { by_id, vaults, known_hosts }
    }

    fn host(&self, id: ItemId) -> Option<(&'a Host, VaultId)> {
        match self.by_id.get(&id).map(|i| (&i.item, i.vault_id)) {
            Some((VaultItem::Host(h), v)) => Some((h, v)),
            _ => None,
        }
    }

    fn group(&self, id: ItemId) -> Option<&'a HostGroup> {
        match self.by_id.get(&id).map(|i| &i.item) {
            Some(VaultItem::Group(g)) => Some(g),
            _ => None,
        }
    }

    fn key(&self, id: ItemId) -> Option<&'a SshKey> {
        match self.by_id.get(&id).map(|i| &i.item) {
            Some(VaultItem::SshKey(k)) => Some(k),
            _ => None,
        }
    }

    fn org_for_vault(&self, vault: VaultId) -> Option<OrgId> {
        self.vaults.iter().find(|v| v.id == vault).and_then(|v| match v.owner {
            VaultOwner::Org(o) => Some(o),
            VaultOwner::Personal => None,
        })
    }
}

/// Settings that apply when the host leaves a value unset.
#[derive(Clone, Debug)]
pub struct Defaults {
    pub cols: u16,
    pub rows: u16,
    /// Org used for `use_org_certificate` on hosts that live in a personal vault.
    pub fallback_org: Option<OrgId>,
}

/// The group chain from the host's own group upward, cycle-guarded.
fn group_chain<'a>(ix: &ItemIndex<'a>, start: Option<ItemId>) -> Vec<&'a HostGroup> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = start;
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let Some(g) = ix.group(id) else { break };
        out.push(g);
        cur = g.parent;
    }
    out
}

pub fn resolve(host_id: ItemId, ix: &ItemIndex<'_>, defaults: &Defaults) -> Result<Resolved> {
    let mut visiting = HashSet::new();
    let mut certs = Vec::new();
    let config = resolve_hop(host_id, ix, defaults, 0, &mut visiting, &mut certs)?;
    Ok(Resolved { config, certs })
}

fn resolve_hop(
    host_id: ItemId,
    ix: &ItemIndex<'_>,
    defaults: &Defaults,
    depth: usize,
    visiting: &mut HashSet<ItemId>,
    certs: &mut Vec<CertRequest>,
) -> Result<SshConfig> {
    if !visiting.insert(host_id) {
        bail!("jump host chain loops back on itself");
    }
    if depth > 8 {
        bail!("jump host chain is deeper than 8 hops");
    }
    let (host, vault_id) = ix
        .host(host_id)
        .ok_or_else(|| anyhow!("host no longer exists in the vault"))?;
    if host.address.trim().is_empty() {
        bail!("{} has no address", display_name(host));
    }
    let groups = group_chain(ix, host.group);

    let identity_id = host
        .identity
        .or_else(|| groups.iter().find_map(|g| g.identity));
    let identity = identity_id.and_then(|id| match ix.by_id.get(&id).map(|i| &i.item) {
        Some(VaultItem::Identity(i)) => Some(i),
        _ => None,
    });

    // Username: identity > host > nearest group.
    let username = identity
        .map(|i| i.username.trim().to_string())
        .filter(|u| !u.is_empty())
        .or_else(|| Some(host.username.trim().to_string()).filter(|u| !u.is_empty()))
        .or_else(|| {
            groups
                .iter()
                .find_map(|g| g.username.clone().filter(|u| !u.trim().is_empty()))
        })
        .ok_or_else(|| anyhow!("{} has no username", display_name(host)))?;

    // Auth, in the order the engine should try it.
    let mut auth = Vec::new();
    let mut auth_key: Option<&SshKey> = None;
    for key_id in [identity.and_then(|i| i.key), host.key].into_iter().flatten() {
        if let Some(k) = ix.key(key_id) {
            if auth_key.is_none() {
                auth_key = Some(k);
            }
            auth.push(SshAuth::Key {
                private_key: k.private_key.clone(),
                passphrase: k.passphrase.clone(),
                certificate: k.certificate.clone(),
            });
        }
    }
    for pw in [
        identity.and_then(|i| i.password.clone()),
        host.password.clone(),
    ]
    .into_iter()
    .flatten()
    {
        if !pw.is_empty() {
            auth.push(SshAuth::Password(pw));
        }
    }
    auth.push(SshAuth::Agent);

    if host.use_org_certificate {
        let key = auth_key.ok_or_else(|| {
            anyhow!(
                "{} uses an org certificate but has no key to sign",
                display_name(host)
            )
        })?;
        let org_id = ix
            .org_for_vault(vault_id)
            .or(defaults.fallback_org)
            .ok_or_else(|| anyhow!("org certificates need an organization"))?;
        certs.push(CertRequest {
            depth,
            org_id,
            public_key: key.public_key.clone(),
            principal: username.clone(),
            host: host.address.trim().to_string(),
        });
    }

    let jump_id = host.jump_host.or_else(|| groups.iter().find_map(|g| g.jump_host));
    let jump = match jump_id {
        Some(j) if j != host_id => Some(Box::new(resolve_hop(
            j,
            ix,
            defaults,
            depth + 1,
            visiting,
            certs,
        )?)),
        Some(_) => bail!("{} jumps through itself", display_name(host)),
        None => None,
    };

    let startup_command = host.startup_snippet.and_then(|sid| {
        match ix.by_id.get(&sid).map(|i| &i.item) {
            Some(VaultItem::Snippet(s)) if !s.script.trim().is_empty() => Some(s.script.clone()),
            _ => None,
        }
    });

    visiting.remove(&host_id);
    Ok(SshConfig {
        host: host.address.trim().to_string(),
        port: host.effective_port(),
        username,
        auth,
        jump,
        agent_forwarding: host.agent_forwarding,
        keepalive_secs: host.keepalive_secs,
        env: host.env.clone(),
        startup_command,
        term: "xterm-256color".into(),
        cols: defaults.cols,
        rows: defaults.rows,
        known_hosts: ix.known_hosts.clone(),
    })
}

/// Attach an issued certificate to the key auth of the hop at `depth`.
pub fn attach_certificate(config: &mut SshConfig, depth: usize, certificate: String) {
    let mut cur = config;
    for _ in 0..depth {
        match cur.jump.as_deref_mut() {
            Some(next) => cur = next,
            None => return,
        }
    }
    if let Some(SshAuth::Key { certificate: c, .. }) = cur
        .auth
        .iter_mut()
        .find(|a| matches!(a, SshAuth::Key { .. }))
    {
        *c = Some(certificate);
    }
}

pub fn display_name(h: &Host) -> String {
    if h.label.trim().is_empty() {
        h.address.clone()
    } else {
        h.label.clone()
    }
}

/// `ssh` command line equivalent of a host, for "Copy ssh command".
pub fn ssh_command(host_id: ItemId, ix: &ItemIndex<'_>) -> Option<String> {
    let (host, _) = ix.host(host_id)?;
    let groups = group_chain(ix, host.group);
    let user = Some(host.username.trim().to_string())
        .filter(|u| !u.is_empty())
        .or_else(|| groups.iter().find_map(|g| g.username.clone()));
    let mut cmd = String::from("ssh");
    if host.effective_port() != 22 {
        cmd.push_str(&format!(" -p {}", host.effective_port()));
    }
    if host.agent_forwarding {
        cmd.push_str(" -A");
    }
    let jump = host.jump_host.or_else(|| groups.iter().find_map(|g| g.jump_host));
    if let Some((j, _)) = jump.and_then(|j| ix.host(j)) {
        let ju = if j.username.is_empty() {
            String::new()
        } else {
            format!("{}@", j.username)
        };
        let jp = if j.effective_port() != 22 {
            format!(":{}", j.effective_port())
        } else {
            String::new()
        };
        cmd.push_str(&format!(" -J {ju}{}{jp}", j.address));
    }
    match user {
        Some(u) => cmd.push_str(&format!(" {u}@{}", host.address)),
        None => cmd.push_str(&format!(" {}", host.address)),
    }
    Some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use qubit_model::{Identity, Role, Snippet};
    use uuid::Uuid;

    fn di(vault: VaultId, item: VaultItem) -> DecryptedItem {
        DecryptedItem {
            id: Uuid::new_v4(),
            vault_id: vault,
            revision: 1,
            updated_at: Utc::now(),
            item,
        }
    }

    fn defaults() -> Defaults {
        Defaults { cols: 100, rows: 30, fallback_org: None }
    }

    fn vault(owner: VaultOwner) -> VaultInfo {
        VaultInfo {
            id: Uuid::new_v4(),
            name: "v".into(),
            owner,
            key_generation: 1,
            item_count: 0,
            my_role: Role::Owner,
        }
    }

    #[test]
    fn inherits_group_username_and_jump() {
        let v = vault(VaultOwner::Personal);
        let bastion = di(
            v.id,
            VaultItem::Host(Host {
                label: "bastion".into(),
                address: "bastion.example.com".into(),
                username: "ops".into(),
                ..Default::default()
            }),
        );
        let root = di(
            v.id,
            VaultItem::Group(HostGroup {
                name: "prod".into(),
                username: Some("deploy".into()),
                jump_host: Some(bastion.id),
                ..Default::default()
            }),
        );
        let child = di(
            v.id,
            VaultItem::Group(HostGroup {
                name: "web".into(),
                parent: Some(root.id),
                ..Default::default()
            }),
        );
        let web = di(
            v.id,
            VaultItem::Host(Host {
                label: "web-1".into(),
                address: "10.0.0.5".into(),
                port: 2222,
                group: Some(child.id),
                ..Default::default()
            }),
        );
        let items = vec![bastion.clone(), root, child, web.clone()];
        let vaults = vec![v];
        let ix = ItemIndex::new(&items, &vaults);
        let r = resolve(web.id, &ix, &defaults()).expect("resolves");
        assert_eq!(r.config.username, "deploy");
        assert_eq!(r.config.port, 2222);
        let jump = r.config.jump.expect("jump");
        assert_eq!(jump.host, "bastion.example.com");
        assert_eq!(jump.username, "ops");
        assert!(r.certs.is_empty());
    }

    #[test]
    fn identity_wins_and_auth_is_ordered() {
        let v = vault(VaultOwner::Personal);
        let key = di(
            v.id,
            VaultItem::SshKey(SshKey {
                label: "k".into(),
                private_key: "PRIV".into(),
                public_key: "ssh-ed25519 AAAA k".into(),
                ..Default::default()
            }),
        );
        let ident = di(
            v.id,
            VaultItem::Identity(Identity {
                label: "me".into(),
                username: "alice".into(),
                password: Some("pw".into()),
                key: Some(key.id),
            }),
        );
        let snip = di(
            v.id,
            VaultItem::Snippet(Snippet {
                label: "s".into(),
                script: "uptime".into(),
                tags: vec![],
            }),
        );
        let host = di(
            v.id,
            VaultItem::Host(Host {
                label: "h".into(),
                address: "h.example.com".into(),
                username: "bob".into(),
                identity: Some(ident.id),
                startup_snippet: Some(snip.id),
                ..Default::default()
            }),
        );
        let items = vec![key, ident, snip, host.clone()];
        let vaults = vec![v];
        let ix = ItemIndex::new(&items, &vaults);
        let r = resolve(host.id, &ix, &defaults()).expect("resolves");
        assert_eq!(r.config.username, "alice");
        assert!(matches!(r.config.auth[0], SshAuth::Key { .. }));
        assert!(matches!(r.config.auth[1], SshAuth::Password(_)));
        assert!(matches!(r.config.auth[2], SshAuth::Agent));
        assert_eq!(r.config.startup_command.as_deref(), Some("uptime"));
    }

    #[test]
    fn jump_cycle_is_an_error() {
        let v = vault(VaultOwner::Personal);
        let a_id = Uuid::new_v4();
        let b_id = Uuid::new_v4();
        let mut a = di(
            v.id,
            VaultItem::Host(Host {
                address: "a".into(),
                username: "u".into(),
                jump_host: Some(b_id),
                ..Default::default()
            }),
        );
        a.id = a_id;
        let mut b = di(
            v.id,
            VaultItem::Host(Host {
                address: "b".into(),
                username: "u".into(),
                jump_host: Some(a_id),
                ..Default::default()
            }),
        );
        b.id = b_id;
        let items = vec![a, b];
        let vaults = vec![v];
        let ix = ItemIndex::new(&items, &vaults);
        let err = resolve(a_id, &ix, &defaults()).unwrap_err().to_string();
        assert!(err.contains("loops"), "{err}");
    }

    #[test]
    fn org_certificate_requested_and_attached() {
        let org = Uuid::new_v4();
        let v = vault(VaultOwner::Org(org));
        let key = di(
            v.id,
            VaultItem::SshKey(SshKey {
                public_key: "ssh-ed25519 AAAA k".into(),
                private_key: "PRIV".into(),
                ..Default::default()
            }),
        );
        let host = di(
            v.id,
            VaultItem::Host(Host {
                address: "db.internal".into(),
                username: "dba".into(),
                key: Some(key.id),
                use_org_certificate: true,
                ..Default::default()
            }),
        );
        let items = vec![key, host.clone()];
        let vaults = vec![v];
        let ix = ItemIndex::new(&items, &vaults);
        let mut r = resolve(host.id, &ix, &defaults()).expect("resolves");
        assert_eq!(r.certs.len(), 1);
        assert_eq!(r.certs[0].org_id, org);
        assert_eq!(r.certs[0].principal, "dba");
        attach_certificate(&mut r.config, 0, "CERT".into());
        assert!(matches!(
            &r.config.auth[0],
            SshAuth::Key { certificate: Some(c), .. } if c == "CERT"
        ));
    }

    #[test]
    fn ssh_command_includes_port_and_jump() {
        let v = vault(VaultOwner::Personal);
        let j = di(
            v.id,
            VaultItem::Host(Host {
                address: "jump.example".into(),
                username: "ops".into(),
                ..Default::default()
            }),
        );
        let h = di(
            v.id,
            VaultItem::Host(Host {
                address: "app.example".into(),
                username: "deploy".into(),
                port: 2200,
                jump_host: Some(j.id),
                ..Default::default()
            }),
        );
        let items = vec![j, h.clone()];
        let vaults = vec![v];
        let ix = ItemIndex::new(&items, &vaults);
        assert_eq!(
            ssh_command(h.id, &ix).as_deref(),
            Some("ssh -p 2200 -J ops@jump.example deploy@app.example")
        );
    }
}
