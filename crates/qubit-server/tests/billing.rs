//! Billing end to end against a stub Stripe: the free plan's member limit, Checkout, the signed
//! webhook mirroring the subscription, cancellation, a plan given by hand, and a server with
//! billing off (self-hosted) never limiting anything.

use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use qubit_model::*;
use qubit_server::config::BillingConfig;
use qubit_server::{App, Config};
use qubit_vault::proto::KdfParams;
use qubit_vault::{QubitVault, crypto, server_error};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const WHSEC: &str = "whsec_test_secret";
const LOOKUP: &str = "qubit_business_monthly";

#[derive(Default)]
struct Stub {
    customers: Vec<Value>,
    checkouts: Vec<Vec<(String, String)>>,
    subs: Vec<Value>,
}
type Shared = Arc<Mutex<Stub>>;

async fn stub_stripe() -> (String, Shared) {
    let st: Shared = Arc::default();
    let app = Router::new()
        .route(
            "/v1/prices",
            get(|| async {
                Json(json!({"data":[{"id":"price_biz","unit_amount":6000,"currency":"usd","lookup_key":LOOKUP}]}))
            }),
        )
        .route(
            "/v1/customers",
            post(|State(st): State<Shared>, axum::Form(f): axum::Form<Vec<(String, String)>>| async move {
                let mut s = st.lock().unwrap();
                let id = format!("cus_{}", s.customers.len() + 1);
                s.customers.push(json!({"id": id, "form": f}));
                Json(json!({"id": id}))
            }),
        )
        .route(
            "/v1/checkout/sessions",
            post(|State(st): State<Shared>, axum::Form(f): axum::Form<Vec<(String, String)>>| async move {
                st.lock().unwrap().checkouts.push(f);
                Json(json!({"url":"https://checkout.stripe.test/c/1"}))
            }),
        )
        .route(
            "/v1/billing_portal/sessions",
            post(|| async { Json(json!({"url":"https://billing.stripe.test/p/1"})) }),
        )
        .route(
            "/v1/subscriptions",
            get(|State(st): State<Shared>| async move { Json(json!({"data": st.lock().unwrap().subs.clone()})) }),
        )
        .route(
            "/v1/subscriptions/{id}",
            get(|State(st): State<Shared>, Path(id): Path<String>| async move {
                let s = st.lock().unwrap();
                Json(s.subs.iter().find(|x| x["id"] == id.as_str()).cloned().unwrap_or(json!({})))
            }),
        )
        .with_state(st.clone());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, st)
}

fn sub(id: &str, customer: &str, status: &str, lookup: &str) -> Value {
    json!({"id": id, "object": "subscription", "customer": customer, "status": status,
        "cancel_at_period_end": false, "cancel_at": null,
        "items": {"data": [{"current_period_end": 1_900_000_000, "price": {"id": "price_x", "lookup_key": lookup}}]}})
}

async fn start(billing: Option<BillingConfig>) -> (String, Config, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    // QUBIT_TEST_POSTGRES_URL (an empty database per run) runs these against PostgreSQL instead.
    let url = std::env::var("QUBIT_TEST_POSTGRES_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("sqlite://{}/qubit.db", dir.path().display()));
    let mut cfg = Config::for_database(url);
    cfg.billing = billing;
    let app = App::new(cfg.clone()).await.unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(app.serve(l, None, std::future::pending()));
    (url, cfg, dir)
}

fn billing_cfg(api_url: &str) -> BillingConfig {
    BillingConfig {
        secret_key: "sk_test_stub".into(),
        webhook_secret: WHSEC.into(),
        price_lookup_key: LOOKUP.into(),
        portal_configuration: None,
        api_url: api_url.into(),
        free_member_limit: 1,
        web_url: "https://usequbit.test".into(),
    }
}

async fn user(url: &str, name: &str, email: &str) -> (QubitVault, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let v = QubitVault::open(dir.path().to_path_buf()).unwrap();
    v.set_kdf_params(KdfParams { algorithm: "argon2id".into(), memory_kib: 19 * 1024, iterations: 2, parallelism: 1 })
        .unwrap();
    v.sign_up(url, name, email, &format!("{name} master pw")).await.unwrap();
    (v, dir)
}

fn code(e: &anyhow::Error) -> (u16, String) {
    let s = server_error(e).unwrap_or_else(|| panic!("expected a server error, got {e:#}"));
    (s.status, s.code.clone())
}

async fn api(url: &str, v: &QubitVault, method: &str, path: &str) -> (u16, Value) {
    let http = reqwest::Client::new();
    let token = v.debug_session_token().unwrap();
    let req = match method {
        "GET" => http.get(format!("{url}/api/v1{path}")),
        _ => http.post(format!("{url}/api/v1{path}")).json(&json!({})),
    };
    let res = req.bearer_auth(token).send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

async fn webhook(url: &str, event: &Value, secret: &str) -> u16 {
    let body = serde_json::to_vec(event).unwrap();
    let t = chrono::Utc::now().timestamp();
    let mut signed = format!("{t}.").into_bytes();
    signed.extend_from_slice(&body);
    let sig: String = crypto::hmac_sha256(secret.as_bytes(), &signed).iter().map(|b| format!("{b:02x}")).collect();
    reqwest::Client::new()
        .post(format!("{url}/webhooks/stripe"))
        .header("stripe-signature", format!("t={t},v1={sig}"))
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

fn event(kind: &str, sub_id: &str) -> Value {
    json!({"id": "evt_1", "type": kind, "data": {"object": {"object": "subscription", "id": sub_id}}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn free_limit_checkout_webhook_cancel_and_override() {
    let (stripe_url, stripe) = stub_stripe().await;
    let (url, cfg, _dir) = start(Some(billing_cfg(&stripe_url))).await;
    let (alice, _a) = user(&url, "Alice", "alice@example.com").await;
    let (bob, _b) = user(&url, "Bob", "bob@example.com").await;
    let (carol, _c) = user(&url, "Carol", "carol@example.com").await;
    let org = alice.create_org("Rule Your Own Game").await.unwrap();
    let path = format!("/orgs/{}/billing", org.id);

    let (s, info) = api(&url, &alice, "GET", "/server").await;
    assert_eq!((s, info["billing"].as_bool()), (200, Some(true)));

    // Free: one member, so no invites.
    let (_, v) = api(&url, &alice, "GET", &path).await;
    assert_eq!(v["plan"], "free");
    assert_eq!(v["member_limit"], 1);
    assert_eq!(v["members"], 1);
    assert_eq!(v["price_cents"], 6000);
    assert_eq!(v["can_manage"], true);
    let e = alice.invite(org.id, "bob@example.com", Role::Member).await.unwrap_err();
    assert_eq!(code(&e), (402, "plan_required".into()));
    assert_eq!(api(&url, &alice, "POST", &format!("{path}/portal")).await.0, 409, "no customer yet");

    // Checkout creates the customer and a subscription Checkout returning to the dashboard.
    let (s, v) = api(&url, &alice, "POST", &format!("{path}/checkout")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["url"], "https://checkout.stripe.test/c/1");
    {
        let st = stripe.lock().unwrap();
        assert_eq!(st.customers.len(), 1);
        let f = &st.checkouts[0];
        let get = |k: &str| f.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
        assert_eq!(get("mode").as_deref(), Some("subscription"));
        assert_eq!(get("customer").as_deref(), Some("cus_1"));
        assert_eq!(get("line_items[0][price]").as_deref(), Some("price_biz"));
        let back = format!("https://usequbit.test/orgs/{}/billing?checkout=success", org.id);
        assert_eq!(get("success_url"), Some(back));
        assert_eq!(get("subscription_data[metadata][qubit_org_id]"), Some(org.id.to_string()));
    }
    // A second Checkout within the lease is refused.
    assert_eq!(api(&url, &alice, "POST", &format!("{path}/checkout")).await.0, 409);

    // Stripe confirms. Unsigned or wrongly signed webhooks are refused.
    stripe.lock().unwrap().subs.push(sub("sub_1", "cus_1", "active", LOOKUP));
    let ev = event("customer.subscription.created", "sub_1");
    assert_eq!(webhook(&url, &ev, "whsec_wrong").await, 400);
    assert_eq!(api(&url, &alice, "GET", &path).await.1["plan"], "free");
    assert_eq!(webhook(&url, &ev, WHSEC).await, 200);
    let (_, v) = api(&url, &alice, "GET", &path).await;
    assert_eq!((v["plan"].as_str(), v["source"].as_str()), (Some("business"), Some("subscription")));
    assert_eq!(v["member_limit"], Value::Null);
    assert!(v["period_end"].as_str().unwrap().starts_with("2030-03-17"));
    assert_eq!(api(&url, &alice, "POST", &format!("{path}/portal")).await.1["url"], "https://billing.stripe.test/p/1");
    assert_eq!(api(&url, &alice, "POST", &format!("{path}/checkout")).await.0, 409, "already subscribed");

    // Business: members can join. Members see the plan but can't manage it.
    let inv = alice.invite(org.id, "bob@example.com", Role::Member).await.unwrap();
    bob.accept_invite(&inv.token).await.unwrap();
    let (_, v) = api(&url, &bob, "GET", &path).await;
    assert_eq!((v["members"].as_i64(), v["can_manage"].as_bool()), (Some(2), Some(false)));
    assert_eq!(api(&url, &bob, "POST", &format!("{path}/checkout")).await.0, 403);

    // Events for another product's customer, or another price, change nothing.
    stripe.lock().unwrap().subs.push(sub("sub_other", "cus_loopy", "canceled", LOOKUP));
    assert_eq!(webhook(&url, &event("customer.subscription.deleted", "sub_other"), WHSEC).await, 200);
    stripe.lock().unwrap().subs.push(sub("sub_wrong_price", "cus_1", "canceled", "loopy_team_monthly"));
    assert_eq!(webhook(&url, &event("customer.subscription.deleted", "sub_wrong_price"), WHSEC).await, 200);
    assert_eq!(webhook(&url, &event("charge.refunded", "sub_1"), WHSEC).await, 200);
    assert_eq!(api(&url, &alice, "GET", &path).await.1["plan"], "business");

    // An invite sent on Business can't add a member once the plan lapses.
    let inv_c = alice.invite(org.id, "carol@example.com", Role::Member).await.unwrap();
    stripe.lock().unwrap().subs[0]["status"] = json!("canceled");
    assert_eq!(webhook(&url, &event("customer.subscription.deleted", "sub_1"), WHSEC).await, 200);
    let (_, v) = api(&url, &alice, "GET", &path).await;
    assert_eq!((v["plan"].as_str(), v["status"].as_str()), (Some("free"), Some("canceled")));
    let e = carol.accept_invite(&inv_c.token).await.unwrap_err();
    assert_eq!(code(&e), (402, "plan_required".into()));
    let e = alice.invite(org.id, "carol@example.com", Role::Member).await.unwrap_err();
    assert_eq!(code(&e), (402, "plan_required".into()));

    // A plan given by hand wins over Stripe and blocks Checkout.
    qubit_server::set_billing_plan(&cfg, org.id, Some("business")).await.unwrap();
    let (_, v) = api(&url, &alice, "GET", &path).await;
    assert_eq!((v["plan"].as_str(), v["source"].as_str()), (Some("business"), Some("override")));
    carol.accept_invite(&inv_c.token).await.unwrap();
    assert_eq!(api(&url, &alice, "POST", &format!("{path}/checkout")).await.0, 409);
    qubit_server::set_billing_plan(&cfg, org.id, None).await.unwrap();
    assert_eq!(api(&url, &alice, "GET", &path).await.1["plan"], "free");
    assert!(qubit_server::set_billing_plan(&cfg, org.id, Some("platinum")).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn self_hosted_has_no_billing_or_limits() {
    let (url, _cfg, _dir) = start(None).await;
    let (alice, _a) = user(&url, "Alice", "alice@example.com").await;
    let (bob, _b) = user(&url, "Bob", "bob@example.com").await;
    let org = alice.create_org("Homelab").await.unwrap();
    assert_eq!(api(&url, &alice, "GET", "/server").await.1["billing"], false);
    let (s, v) = api(&url, &alice, "GET", &format!("/orgs/{}/billing", org.id)).await;
    assert_eq!((s, v["enabled"].as_bool(), v["member_limit"].clone()), (200, Some(false), Value::Null));
    assert_eq!(api(&url, &alice, "POST", &format!("/orgs/{}/billing/checkout", org.id)).await.0, 404);
    let inv = alice.invite(org.id, "bob@example.com", Role::Member).await.unwrap();
    bob.accept_invite(&inv.token).await.unwrap();
    let status = reqwest::Client::new()
        .post(format!("{url}/webhooks/stripe"))
        .body("{}")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, 404);
}
