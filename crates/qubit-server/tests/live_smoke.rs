//! Smoke test against a RUNNING server (Qubit Cloud or a self-hosted install), with real
//! `QubitVault` clients. Opt-in: set `QUBIT_SMOKE_URL`, e.g.
//!
//! ```sh
//! kubectl -n qubit port-forward svc/qubit-cloud 18787:8787 &
//! QUBIT_SMOKE_URL=http://127.0.0.1:18787 cargo test -p qubit-server --test live_smoke -- --nocapture
//! ```
//!
//! It signs up two throwaway accounts (`smoke-<run>@…`), creates an org, invites the second one
//! (the invitee address is `success@simulator.amazonses.com` unless `QUBIT_SMOKE_INVITEE` is set,
//! so an SES-backed server really sends the email without bouncing), confirms it by fingerprint,
//! shares a host, issues an SSH certificate and prints the ids so the rows can be deleted.

use qubit_model::*;
use qubit_vault::QubitVault;
use ssh_key::private::{Ed25519Keypair, PrivateKey};
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_server_smoke() {
    let Ok(url) = std::env::var("QUBIT_SMOKE_URL") else {
        eprintln!("QUBIT_SMOKE_URL not set; skipping");
        return;
    };
    let run = &Uuid::new_v4().simple().to_string()[..8];
    let invitee = std::env::var("QUBIT_SMOKE_INVITEE").unwrap_or_else(|_| "success@simulator.amazonses.com".into());
    let owner_email = format!("smoke-{run}@usequbit.app");
    let pw_a = format!("smoke owner {}", Uuid::new_v4());
    let pw_b = format!("smoke member {}", Uuid::new_v4());

    let http = reqwest::Client::new();
    let info: serde_json::Value = http.get(format!("{url}/api/v1/server")).send().await.unwrap().json().await.unwrap();
    eprintln!("server: {info}");

    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = QubitVault::open(da.path().to_path_buf()).unwrap();
    let b = QubitVault::open(db.path().to_path_buf()).unwrap();
    let kit = a.sign_up(&url, "Smoke Owner", &owner_email, &pw_a).await.unwrap();
    assert!(kit.recovery_key.starts_with("QBT1-"));
    b.sign_up(&url, "Smoke Member", &invitee, &pw_b).await.unwrap();
    let VaultState::Unlocked(acct_a) = a.state() else { panic!("A locked") };
    let VaultState::Unlocked(acct_b) = b.state() else { panic!("B locked") };
    eprintln!("users: {} {}", acct_a.user_id, acct_b.user_id);

    let org = a.create_org(&format!("Smoke {run}")).await.unwrap();
    eprintln!("org: {}", org.id);
    let shared = a.vaults().into_iter().find(|v| v.owner == VaultOwner::Org(org.id)).unwrap().id;

    let inv = a.invite(org.id, &invitee, Role::Member).await.unwrap();
    let joined = b.accept_invite(&a.invite_link(&inv)).await.unwrap();
    assert_eq!(joined.id, org.id);
    a.confirm_member(org.id, acct_b.user_id, &acct_b.key_fingerprint).await.unwrap();

    let item = VaultItem::Host(Host {
        label: "smoke".into(),
        address: "smoke.example.com".into(),
        username: "deploy".into(),
        password: Some(format!("secret {run}")),
        ..Default::default()
    });
    let id = a.save_item(shared, None, item.clone()).await.unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(b.item(id).expect("member decrypts the shared host").item, item);

    let ca = a.org_ca_public_key(org.id).await.unwrap();
    assert!(ca.starts_with("ssh-ed25519 "));
    a.save_access_policy(AccessPolicy {
        id: Uuid::nil(),
        org_id: org.id,
        name: "smoke".into(),
        roles: vec![Role::Owner],
        principals: vec!["deploy".into()],
        host_patterns: vec!["*.example.com".into()],
        max_ttl_secs: 600,
    })
    .await
    .unwrap();
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&[9u8; 32]));
    let cert = a
        .request_certificate(org.id, &key.public_key().to_openssh().unwrap(), "deploy", "smoke.example.com")
        .await
        .unwrap();
    let parsed = ssh_key::Certificate::from_openssh(&cert.certificate).unwrap();
    let ca_fp = ssh_key::PublicKey::from_openssh(&ca).unwrap().fingerprint(ssh_key::HashAlg::Sha256);
    parsed
        .validate_at(chrono::Utc::now().timestamp() as u64, [&ca_fp])
        .expect("certificate verifies against the org CA");

    let audit = a.audit_log(org.id).await.unwrap();
    for want in ["org.created", "member.invited", "member.confirmed", "ssh_cert.issued"] {
        assert!(audit.iter().any(|e| e.action == want), "missing {want}");
    }
    eprintln!("SMOKE OK run={run} org={} users={},{}", org.id, acct_a.user_id, acct_b.user_id);
}
