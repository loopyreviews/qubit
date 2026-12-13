//! End-to-end: the real server in-process (temp SQLite, random port) driven by real `QubitVault`
//! clients over HTTP.

use std::collections::BTreeMap;

use qubit_model::*;
use qubit_server::{App, Config};
use qubit_vault::proto::{self, KdfParams, PullResponse, PushRequest, PushResponse};
use qubit_vault::{QubitVault, crypto, server_error};
use ssh_key::private::{Ed25519Keypair, PrivateKey};
use tokio::net::TcpListener;
use uuid::Uuid;

struct Server {
    url: String,
    metrics_url: String,
    _dir: tempfile::TempDir,
}

async fn start_server(database_url: Option<String>) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let url = database_url.unwrap_or_else(|| format!("sqlite://{}/qubit.db", dir.path().display()));
    let cfg = Config::for_database(url);
    let app = App::new(cfg).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let metrics = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let metrics_url = format!("http://{}/metrics", metrics.local_addr().unwrap());
    tokio::spawn(app.serve(listener, Some(metrics), std::future::pending()));
    Server { url, metrics_url, _dir: dir }
}

fn fast_kdf() -> KdfParams {
    KdfParams {
        algorithm: "argon2id".into(),
        memory_kib: 19 * 1024,
        iterations: 2,
        parallelism: 1,
    }
}

fn client(dir: &tempfile::TempDir) -> QubitVault {
    let v = QubitVault::open(dir.path().to_path_buf()).unwrap();
    v.set_kdf_params(fast_kdf()).unwrap();
    v
}

fn account(v: &QubitVault) -> Account {
    match v.state() {
        VaultState::Unlocked(a) => a,
        s => panic!("expected unlocked, got {s:?}"),
    }
}

fn host(label: &str, password: &str) -> VaultItem {
    VaultItem::Host(Host {
        label: label.into(),
        address: format!("{label}.example.com"),
        username: "deploy".into(),
        password: Some(password.into()),
        ..Default::default()
    })
}

fn code_of(e: &anyhow::Error) -> (u16, String) {
    let s = server_error(e).unwrap_or_else(|| panic!("expected a server error, got {e:#}"));
    (s.status, s.code.clone())
}

async fn raw_pull(url: &str, token: &str) -> PullResponse {
    reqwest::Client::new()
        .post(format!("{url}/api/v1/sync/pull"))
        .bearer_auth(token)
        .json(&proto::PullRequest { cursors: BTreeMap::new(), limit: Some(1000) })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_users_org_lifecycle() {
    lifecycle(None).await;
}

/// The same flow on PostgreSQL. Opt-in: set `QUBIT_TEST_POSTGRES_URL` to an EMPTY database, e.g.
/// `docker run --rm -e POSTGRES_PASSWORD=pw -p 5432:5432 postgres:17` and
/// `QUBIT_TEST_POSTGRES_URL=postgres://postgres:pw@127.0.0.1:5432/postgres`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_users_org_lifecycle_postgres() {
    match std::env::var("QUBIT_TEST_POSTGRES_URL") {
        Ok(url) if !url.is_empty() => lifecycle(Some(url)).await,
        _ => eprintln!("QUBIT_TEST_POSTGRES_URL not set; skipping the PostgreSQL run"),
    }
}

async fn lifecycle(database_url: Option<String>) {
    let srv = start_server(database_url).await;
    let http = reqwest::Client::new();

    // Health endpoints; metrics only on the metrics listener.
    assert_eq!(http.get(format!("{}/healthz", srv.url)).send().await.unwrap().status(), 200);
    assert_eq!(http.get(format!("{}/readyz", srv.url)).send().await.unwrap().status(), 200);
    assert_eq!(http.get(format!("{}/metrics", srv.url)).send().await.unwrap().status(), 404);

    // --- Sign up A and B -------------------------------------------------------------------------
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (client(&da), client(&db));
    let kit_a = a.sign_up(&srv.url, "Alice", "alice@example.com", "alice master pw").await.unwrap();
    let kit_b = b.sign_up(&srv.url, "Bob", "bob@example.com", "bob master pw 1").await.unwrap();
    let (acct_a, acct_b) = (account(&a), account(&b));
    assert!(kit_a.recovery_key.starts_with("QBT1-"));
    assert_eq!(acct_a.server_url.as_deref(), Some(srv.url.as_str()));
    let dup = client(&tempfile::tempdir().unwrap());
    let e = dup.sign_up(&srv.url, "X", "ALICE@example.com", "whatever pw").await.unwrap_err();
    assert_eq!(code_of(&e), (409, "conflict".into()));

    // Personal vault syncs.
    let personal_a = a.vaults()[0].id;
    a.save_item(personal_a, None, host("laptop", "pw-personal")).await.unwrap();
    assert_eq!(a.pending_changes(), 1);
    let r = a.sync().await.unwrap();
    assert_eq!((r.pushed, r.conflicts), (1, 0));
    assert_eq!(a.pending_changes(), 0);

    // --- Org, invite, accept, confirm ------------------------------------------------------------
    let org = a.create_org("Acme Ops").await.unwrap();
    assert_eq!(org.my_role, Role::Owner);
    let shared = a
        .vaults()
        .into_iter()
        .find(|v| v.owner == VaultOwner::Org(org.id))
        .expect("shared vault")
        .id;
    let inv = a.invite(org.id, "Bob@Example.com", Role::Member).await.unwrap();
    assert!(inv.token.starts_with("qbi_"));
    assert_eq!(a.pending_invites(org.id).await.unwrap()[0].token, inv.token, "admins can re-copy");
    let link = a.invite_link(&inv);
    assert!(link.starts_with("qubit://invite/qbi_"));

    // B cannot read the audit log or invite people.
    let joined = b.accept_invite(&link).await.unwrap();
    assert_eq!((joined.id, joined.my_role), (org.id, Role::Member));
    assert!(b.vaults().iter().all(|v| v.owner == VaultOwner::Personal), "no keys before confirmation");
    let e = b.accept_invite(&inv.token).await.unwrap_err();
    assert_eq!(code_of(&e).0, 409, "single use");

    let members = a.members(org.id).await.unwrap();
    let bob = members.iter().find(|m| m.user_id == acct_b.user_id).unwrap();
    assert_eq!(bob.status, MemberStatus::Accepted);
    assert_eq!(bob.key_fingerprint, acct_b.key_fingerprint, "client recomputes the same fingerprint");
    let e = a.confirm_member(org.id, acct_b.user_id, "QBT-0000-0000-0000-0000-0000").await.unwrap_err();
    assert!(e.to_string().contains("fingerprint mismatch"), "{e:#}");
    a.confirm_member(org.id, acct_b.user_id, &acct_b.key_fingerprint.to_lowercase()).await.unwrap();

    // --- Shared item: A writes, B decrypts ------------------------------------------------------
    let item_id = a.save_item(shared, None, host("db1", "shared-secret-1")).await.unwrap();
    a.sync().await.unwrap();
    let mut changes = b.changes();
    changes.borrow_and_update();
    let r = b.sync().await.unwrap();
    assert_eq!(r.pulled, 1);
    assert!(changes.has_changed().unwrap(), "sync that pulls bumps changes()");
    let got = b.item(item_id).expect("B decrypts the shared item");
    assert_eq!(got.item, host("db1", "shared-secret-1"));
    let b_shared = b.vaults().into_iter().find(|v| v.id == shared).unwrap();
    assert_eq!((b_shared.my_role, b_shared.key_generation), (Role::Member, 1));

    // B edits, A pulls; then a concurrent edit conflicts and the server version wins.
    b.save_item(shared, Some(item_id), host("db1", "edited-by-bob")).await.unwrap();
    assert_eq!(b.sync().await.unwrap().pushed, 1);
    a.save_item(shared, Some(item_id), host("db1", "stale-edit-by-alice")).await.unwrap();
    let r = a.sync().await.unwrap();
    assert_eq!(r.conflicts, 1);
    assert_eq!(a.item(item_id).unwrap().item, host("db1", "edited-by-bob"));

    // --- Authorization: a Member cannot manage roles ---------------------------------------------
    let e = b.set_role(org.id, acct_a.user_id, Role::ReadOnly).await.unwrap_err();
    assert_eq!(code_of(&e).0, 403);
    let e = b.set_role(org.id, acct_b.user_id, Role::Admin).await.unwrap_err();
    assert_eq!(code_of(&e).0, 403);
    let e = b.invite(org.id, "eve@example.com", Role::Admin).await.unwrap_err();
    assert_eq!(code_of(&e).0, 403);
    assert_eq!(code_of(&b.audit_log(org.id).await.unwrap_err()).0, 403);
    // The last owner cannot demote themselves.
    let e = a.set_role(org.id, acct_a.user_id, Role::Admin).await.unwrap_err();
    assert_eq!(code_of(&e), (409, "last_owner".into()));

    // ReadOnly: refused locally and by the server.
    a.set_role(org.id, acct_b.user_id, Role::ReadOnly).await.unwrap();
    b.sync().await.unwrap();
    assert!(b.save_item(shared, None, host("x", "y")).await.is_err());
    let token_b = b.debug_session_token().unwrap();
    let key1 = b.debug_vault_key(shared, 1).expect("B holds generation 1");
    let forged_id = Uuid::new_v4();
    let forged = crypto::encrypt_item(&key1, forged_id, shared, 1, &host("forged", "x")).unwrap();
    let resp: PushResponse = http
        .post(format!("{}/api/v1/sync/push", srv.url))
        .bearer_auth(&token_b)
        .json(&PushRequest {
            changes: vec![proto::ItemChange {
                id: forged_id,
                vault_id: shared,
                kind: ItemKind::Host,
                base_revision: 0,
                key_generation: 1,
                ciphertext: forged,
                deleted: false,
            }],
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(resp.accepted.is_empty());
    assert_eq!(resp.conflicts[0].reason, "forbidden");
    a.set_role(org.id, acct_b.user_id, Role::Member).await.unwrap();

    // --- Remove B: key rotation ------------------------------------------------------------------
    a.remove_member(org.id, acct_b.user_id).await.unwrap();
    let a_shared = a.vaults().into_iter().find(|v| v.id == shared).unwrap();
    assert_eq!(a_shared.key_generation, 2, "rotated");
    assert_eq!(a.item(item_id).unwrap().item, host("db1", "edited-by-bob"), "A still reads rotated items");
    let new_id = a.save_item(shared, None, host("db2", "after-removal-secret")).await.unwrap();
    a.sync().await.unwrap();

    b.sync().await.unwrap();
    assert!(b.vaults().iter().all(|v| v.id != shared), "B lost the vault");
    assert!(b.item(item_id).is_none() && b.item(new_id).is_none(), "B's copies are purged");
    assert!(b.orgs().await.unwrap().is_empty());
    // Even with the old key B kept, nothing current decrypts.
    let token_a = a.debug_session_token().unwrap();
    let pulled = raw_pull(&srv.url, &token_a).await;
    let env_new = &pulled.items.iter().find(|p| p.envelope.id == new_id).unwrap().envelope;
    let env_old = &pulled.items.iter().find(|p| p.envelope.id == item_id).unwrap().envelope;
    assert_eq!((env_new.key_generation, env_old.key_generation), (2, 2));
    assert!(crypto::decrypt_item(&key1, env_new).is_err());
    assert!(crypto::decrypt_item(&key1, env_old).is_err());
    let key2 = a.debug_vault_key(shared, 2).unwrap();
    assert_eq!(crypto::decrypt_item(&key2, env_new).unwrap(), host("db2", "after-removal-secret"));
    // And the server never saw plaintext.
    assert!(!env_new.ciphertext.contains("after-removal"));
    // B's session can no longer pull the org vault.
    let pulled_b = raw_pull(&srv.url, &token_b).await;
    assert!(pulled_b.items.iter().all(|p| p.envelope.vault_id != shared));

    // --- Audit -----------------------------------------------------------------------------------
    let audit = a.audit_log(org.id).await.unwrap();
    let actions: Vec<&str> = audit.iter().map(|e| e.action.as_str()).collect();
    for want in [
        "org.created",
        "member.invited",
        "member.accepted",
        "member.confirmed",
        "member.role_changed",
        "item.updated",
        "vault.key_rotated",
        "member.removed",
    ] {
        assert!(actions.contains(&want), "missing {want} in {actions:?}");
    }
    assert!(audit.iter().all(|e| e.ip.as_deref() == Some("127.0.0.1")));

    // --- SSH certificate authority ---------------------------------------------------------------
    let ca_line = a.org_ca_public_key(org.id).await.unwrap();
    assert!(ca_line.starts_with("ssh-ed25519 "));
    let public_ca: String = http
        .get(format!("{}/api/v1/orgs/{}/ca.pub", srv.url, org.id))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(public_ca.trim(), ca_line);
    let policy = a
        .save_access_policy(AccessPolicy {
            id: Uuid::nil(),
            org_id: org.id,
            name: "prod deploy".into(),
            roles: vec![Role::Owner, Role::Admin],
            principals: vec!["deploy".into()],
            host_patterns: vec!["*.prod.example.com".into()],
            max_ttl_secs: 3600,
        })
        .await
        .unwrap();
    assert!(!policy.id.is_nil());
    assert_eq!(a.access_policies(org.id).await.unwrap().len(), 1);

    let user_key = PrivateKey::from(Ed25519Keypair::from_seed(&[7u8; 32]));
    let user_pub = user_key.public_key().to_openssh().unwrap();
    let issued = a
        .request_certificate(org.id, &user_pub, "deploy", "web1.prod.example.com")
        .await
        .unwrap();
    let cert = ssh_key::Certificate::from_openssh(&issued.certificate).unwrap();
    let ca_fp = ssh_key::PublicKey::from_openssh(&ca_line)
        .unwrap()
        .fingerprint(ssh_key::HashAlg::Sha256);
    let now = chrono::Utc::now().timestamp() as u64;
    cert.validate_at(now, [&ca_fp]).expect("cert verifies against the org CA");
    assert_eq!(cert.valid_principals(), ["deploy".to_string()]);
    assert_eq!(cert.key_id(), "alice@example.com");
    assert_eq!(cert.serial(), issued.serial);
    assert_eq!(cert.public_key(), user_key.public_key().key_data());
    let ttl = cert.valid_before() - now;
    assert!((3590..=3600).contains(&ttl), "TTL capped by the policy, got {ttl}");
    assert!(cert.validate_at(now + 3700, [&ca_fp]).is_err(), "expired after the TTL");
    assert_eq!(issued.principals, vec!["deploy".to_string()]);

    for (principal, host) in [("root", "web1.prod.example.com"), ("deploy", "db.staging.example.com")] {
        let e = a.request_certificate(org.id, &user_pub, principal, host).await.unwrap_err();
        assert_eq!(code_of(&e), (403, "policy_denied".into()), "{principal}@{host}");
    }
    let audit = a.audit_log(org.id).await.unwrap();
    assert!(audit.iter().any(|e| e.action == "ssh_cert.issued" && e.target.contains("deploy@web1.prod.example.com")));
    assert!(audit.iter().any(|e| e.action == "ssh_cert.denied"));
    a.delete_access_policy(policy.id).await.unwrap();
    assert!(a.access_policies(org.id).await.unwrap().is_empty());

    // --- New device sign-in, offline unlock, TOTP ------------------------------------------------
    let (otpauth, secret_b32) = a.begin_totp().await.unwrap();
    assert!(otpauth.starts_with("otpauth://totp/Qubit:"));
    let secret = data_encoding::BASE32_NOPAD.decode(secret_b32.as_bytes()).unwrap();
    let now = chrono::Utc::now().timestamp() as u64;
    a.confirm_totp(&crypto::totp::code_at(&secret, now)).await.unwrap();
    assert!(account(&a).totp_enabled);

    let dc = tempfile::tempdir().unwrap();
    let c = client(&dc);
    let e = c.sign_in(&srv.url, "alice@example.com", "alice master pw", None).await.unwrap_err();
    assert_eq!(code_of(&e), (401, "totp_required".into()));
    let e = c.sign_in(&srv.url, "alice@example.com", "wrong password", None).await.unwrap_err();
    assert_eq!(code_of(&e), (401, "invalid_credentials".into()));
    // The code used to enrol is spent; the next step's code is fresh.
    let next = crypto::totp::code_at(&secret, now + 30);
    c.sign_in(&srv.url, "alice@example.com", "alice master pw", Some(&next)).await.unwrap();
    assert_eq!(account(&c).key_fingerprint, acct_a.key_fingerprint);
    assert_eq!(c.item(item_id).unwrap().item, host("db1", "edited-by-bob"));
    assert_eq!(c.item(new_id).unwrap().item, host("db2", "after-removal-secret"));
    assert!(c.items().iter().any(|i| i.item.label() == "laptop"));
    // Offline unlock of a synced account (no server round-trip needed).
    c.lock();
    assert!(c.items().is_empty());
    let e = c.unlock("nope nope nope").await.unwrap_err();
    assert!(e.to_string().contains("wrong master password"));
    c.unlock("alice master pw").await.unwrap();
    assert_eq!(c.items().len(), a.items().len());

    // --- Server-side recovery for B ---------------------------------------------------------------
    let dd = tempfile::tempdir().unwrap();
    let d = client(&dd);
    let e = d.recover(Some(&srv.url), "bob@example.com", &kit_a.recovery_key, "new bob pw 22").await.unwrap_err();
    assert_eq!(code_of(&e).0, 401, "Alice's recovery key does not open Bob's account");
    d.recover(Some(&srv.url), "bob@example.com", &kit_b.recovery_key, "new bob pw 22").await.unwrap();
    assert_eq!(account(&d).user_id, acct_b.user_id);
    let de = tempfile::tempdir().unwrap();
    let e2 = client(&de);
    assert!(e2.sign_in(&srv.url, "bob@example.com", "bob master pw 1", None).await.is_err());
    e2.sign_in(&srv.url, "bob@example.com", "new bob pw 22", None).await.unwrap();
    // B's old device: the old session was revoked; unlocking with the new password falls back to
    // the server and refreshes the local copy.
    b.lock();
    b.unlock("new bob pw 22").await.unwrap();
    b.sync().await.unwrap();

    // --- Pre-login does not reveal which emails exist; logins are rate limited ------------------
    let prelogin = |email: &'static str| {
        let http = http.clone();
        let url = srv.url.clone();
        async move {
            http.post(format!("{url}/api/v1/auth/prelogin"))
                .json(&proto::PreloginRequest { email: email.into() })
                .send()
                .await
                .unwrap()
                .json::<proto::PreloginResponse>()
                .await
                .unwrap()
        }
    };
    let (x1, x2, y) = (prelogin("ghost@example.com").await, prelogin("Ghost@example.com").await, prelogin("other@example.com").await);
    assert_eq!(x1.kdf_salt, x2.kdf_salt);
    assert_ne!(x1.kdf_salt, y.kdf_salt);
    assert_eq!(x1.kdf, KdfParams::default_v1());
    let mut statuses = Vec::new();
    for _ in 0..12 {
        let r = http
            .post(format!("{}/api/v1/auth/login", srv.url))
            .json(&proto::LoginRequest {
                email: "ghost@example.com".into(),
                auth_key: proto::b64e([0u8; 32]),
                totp: None,
                device: None,
            })
            .send()
            .await
            .unwrap();
        statuses.push(r.status().as_u16());
    }
    assert_eq!(&statuses[..10], &[401; 10]);
    assert_eq!(&statuses[10..], &[429, 429]);

    let metrics = http.get(&srv.metrics_url).send().await.unwrap().text().await.unwrap();
    assert!(metrics.contains("qubit_ssh_certificates_total{result=\"issued\"} 1"), "{metrics}");
    assert!(metrics.contains("qubit_key_rotations_total 1"));
    assert!(metrics.contains("qubit_db_up 1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_secret_key_fails_readiness_and_rotation_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}/qubit.db", dir.path().display());
    let mut cfg = Config::for_database(url.clone());
    let old = cfg.secret_key;

    // First start writes the key check; an org gets a CA key sealed under the old key.
    let app = App::new(cfg.clone()).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(app.serve(listener, None, std::future::pending()));
    let da = tempfile::tempdir().unwrap();
    let a = client(&da);
    a.sign_up(&base, "Alice", "alice@example.com", "alice master pw").await.unwrap();
    let org = a.create_org("Acme").await.unwrap();
    a.invite(org.id, "bob@example.com", Role::Member).await.unwrap();
    let (_, secret) = a.begin_totp().await.unwrap();
    let secret = data_encoding::BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
    a.confirm_totp(&crypto::totp::code_at(&secret, chrono::Utc::now().timestamp() as u64)).await.unwrap();

    // A different key: the server starts but is not ready.
    cfg.secret_key = [42u8; 32];
    let app = App::new(cfg.clone()).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base2 = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(app.serve(listener, None, std::future::pending()));
    let http = reqwest::Client::new();
    assert_eq!(http.get(format!("{base2}/healthz")).send().await.unwrap().status(), 200);
    assert_eq!(http.get(format!("{base2}/readyz")).send().await.unwrap().status(), 503);
    assert!(qubit_server::rotate_secret_key(&cfg).await.is_err(), "cannot rotate without the old key");

    // New key + previous key: ready again, and rotation re-encrypts everything.
    cfg.previous_secret_keys = vec![old];
    let db = qubit_server::db::Db::connect(&url, 1).await.unwrap();
    let ring = qubit_server::state::Keyring::new(&cfg.secret_key, &cfg.previous_secret_keys);
    assert!(qubit_server::check_secret_key(&db, &ring).await.unwrap());
    let report = qubit_server::rotate_secret_key(&cfg).await.unwrap();
    assert_eq!(
        report,
        qubit_server::RotationReport { ca_keys: 1, invites: 1, totp_secrets: 1, settings: 0 }
    );

    // The new key alone now opens everything.
    let only_new = qubit_server::state::Keyring::new(&cfg.secret_key, &[]);
    assert!(qubit_server::check_secret_key(&db, &only_new).await.unwrap());
    let sealed: String = sqlx::query_scalar("SELECT ca_private_key FROM orgs WHERE id = $1")
        .bind(org.id.to_string())
        .fetch_one(&db.pool)
        .await
        .unwrap();
    qubit_server::ca::load(&only_new, org.id, &sealed).expect("CA key re-encrypted under the new key");
    let old_only = qubit_server::state::Keyring::new(&old, &[]);
    assert!(qubit_server::ca::load(&old_only, org.id, &sealed).is_err());
}

#[tokio::test]
async fn account_picture_follows_the_server_and_is_available_while_locked() {
    // Two different single-pixel PNGs.
    const BLUE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgmPkOAAIkAYiF+OGbAAAAAElFTkSuQmCC";
    const ORANGE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGN4N5MBAAQAAYglMuRMAAAAAElFTkSuQmCC";
    let server = start_server(None).await;
    let dir = tempfile::tempdir().unwrap();
    let vault = client(&dir);
    vault.sign_up(&server.url, "Alice", "alice@example.com", "alice master pw").await.unwrap();
    let url = format!("{}/api/v1/account/avatar", server.url);
    let http = reqwest::Client::new();
    let token = vault.debug_session_token().unwrap();
    let upload = async |data: &str| {
        http.put(&url).bearer_auth(&token)
            .json(&serde_json::json!({"content_type": "image/png", "data": data}))
            .send().await.unwrap().error_for_status().unwrap();
    };
    vault.refresh_avatar().await.unwrap();
    assert!(vault.avatar_png().is_none());
    upload(BLUE).await;
    let mut changes = vault.changes();
    vault.refresh_avatar().await.unwrap();
    assert!(changes.has_changed().unwrap());
    let blue = vault.avatar_png().unwrap();
    assert_eq!(&blue[16..24], &[0, 0, 0, 96, 0, 0, 0, 96]);
    changes.borrow_and_update();
    vault.refresh_avatar().await.unwrap();
    assert!(!changes.has_changed().unwrap(), "unchanged version should not rewrite the vault");

    vault.lock();
    assert_eq!(vault.avatar_png(), Some(blue.clone()));
    let reopened = client(&dir);
    assert_eq!(reopened.avatar_png(), Some(blue.clone()));
    assert!(reopened.refresh_avatar().await.is_err());
    reopened.unlock("alice master pw").await.unwrap();
    upload(ORANGE).await;
    reopened.refresh_avatar().await.unwrap();
    assert_ne!(reopened.avatar_png().unwrap(), blue);

    http.delete(&url).bearer_auth(&token).send().await.unwrap().error_for_status().unwrap();
    reopened.refresh_avatar().await.unwrap();
    assert!(client(&dir).avatar_png().is_none());
    upload(BLUE).await;
    reopened.refresh_avatar().await.unwrap();
    reopened.sign_out().await.unwrap();
    assert!(reopened.avatar_png().is_none());
    assert!(client(&dir).avatar_png().is_none());
}
