//! Stripe billing, the way Loopy does it: one Stripe customer per organization, Checkout to
//! subscribe, the customer portal to manage, and a signed webhook after which the subscription is
//! re-read from Stripe (never trusted from the event) and mirrored into `org_billing`.
//!
//! Billing is optional. Without `QUBIT_STRIPE_SECRET_KEY` (every self-hosted server) there is no
//! [`Stripe`] client, every organization is unlimited and none of this runs.
//!
//! The Stripe account may be shared with other products, so anything that isn't a customer this
//! server created, or a subscription to its price, is ignored.

use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::Row as _;
use tokio::sync::OnceCell;
use uuid::Uuid;

use crate::config::BillingConfig;
use crate::db::{Db, now_ms};
use crate::error::{ApiError, ApiResult};

/// Subscription statuses that keep the paid plan on. `past_due` keeps it while Stripe retries.
const LIVE: &[&str] = &["active", "trialing", "past_due"];
/// Webhook timestamps older (or newer) than this are rejected as replays.
const SIGNATURE_TOLERANCE_SECS: i64 = 300;
/// How long one Checkout holds the lease before another may open.
const CHECKOUT_LEASE_MS: i64 = 60_000;
/// The only plan that can be given by hand.
pub const PAID_PLAN: &str = "business";
/// Error code for an action the free plan doesn't cover (HTTP 402).
pub const PLAN_REQUIRED: &str = qubit_vault::proto::codes::PLAN_REQUIRED;

/// Events that can change a subscription; each one triggers a re-read from Stripe.
const EVENTS: &[&str] = &[
    "checkout.session.completed",
    "customer.subscription.created",
    "customer.subscription.updated",
    "customer.subscription.deleted",
    "customer.subscription.paused",
    "customer.subscription.resumed",
    "invoice.payment_failed",
    "invoice.payment_succeeded",
];

pub fn is_live(status: &str) -> bool {
    LIVE.contains(&status)
}

// ---------------------------------------------------------------------------------------------
// Stripe API client
// ---------------------------------------------------------------------------------------------

/// The paid plan's price, resolved once from its lookup key.
#[derive(Clone, Debug)]
pub struct Price {
    pub id: String,
    pub unit_amount: Option<i64>,
    pub currency: String,
}

pub struct Stripe {
    pub cfg: BillingConfig,
    http: reqwest::Client,
    price: OnceCell<Price>,
}

impl Stripe {
    pub fn new(cfg: BillingConfig) -> Result<Self> {
        // reqwest is built without a bundled crypto provider; use the ring one sqlx already has.
        // (Deprecated only for lacking post-quantum key exchange, which api.stripe.com doesn't need.)
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("qubit-server/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("building the Stripe HTTP client")?;
        Ok(Self { cfg, http, price: OnceCell::new() })
    }

    async fn send(&self, req: reqwest::RequestBuilder, what: &str) -> Result<Value> {
        let res = req
            .bearer_auth(&self.cfg.secret_key)
            .send()
            .await
            .with_context(|| format!("Stripe {what}: request failed"))?;
        let status = res.status();
        let body: Value = res.json().await.with_context(|| format!("Stripe {what}: unreadable reply"))?;
        if !status.is_success() {
            let msg = body["error"]["message"].as_str().unwrap_or("no message");
            bail!("Stripe {what}: HTTP {status}: {msg}");
        }
        Ok(body)
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let url = format!("{}{path}", self.cfg.api_url);
        self.send(self.http.get(url).query(query), path).await
    }

    async fn post(&self, path: &str, form: &[(&str, String)], idempotency_key: Option<&str>) -> Result<Value> {
        let url = format!("{}{path}", self.cfg.api_url);
        let mut req = self.http.post(url).form(form);
        if let Some(k) = idempotency_key {
            req = req.header("Idempotency-Key", k);
        }
        self.send(req, path).await
    }

    /// The newest active price carrying the configured lookup key.
    pub async fn price(&self) -> Result<&Price> {
        self.price
            .get_or_try_init(|| async {
                let v = self
                    .get("/v1/prices", &[("lookup_keys[]", &self.cfg.price_lookup_key), ("active", "true")])
                    .await?;
                let p = v["data"]
                    .as_array()
                    .and_then(|a| a.first())
                    .ok_or_else(|| anyhow!("no active Stripe price with lookup key {}", self.cfg.price_lookup_key))?;
                Ok(Price {
                    id: p["id"].as_str().unwrap_or_default().to_string(),
                    unit_amount: p["unit_amount"].as_i64(),
                    currency: p["currency"].as_str().unwrap_or("usd").to_string(),
                })
            })
            .await
    }

    async fn create_customer(&self, org: Uuid, org_name: &str, email: &str) -> Result<String> {
        let v = self
            .post(
                "/v1/customers",
                &[
                    ("name", org_name.to_string()),
                    ("email", email.to_string()),
                    ("metadata[qubit_org_id]", org.to_string()),
                ],
                Some(&format!("qubit-customer:{org}")),
            )
            .await?;
        v["id"].as_str().map(str::to_string).ok_or_else(|| anyhow!("Stripe customer without an id"))
    }

    async fn subscription(&self, id: &str) -> Result<Value> {
        self.get(&format!("/v1/subscriptions/{id}"), &[]).await
    }

    async fn subscriptions_of(&self, customer: &str) -> Result<Vec<Value>> {
        let v = self
            .get("/v1/subscriptions", &[("customer", customer), ("status", "all"), ("limit", "20")])
            .await?;
        Ok(v["data"].as_array().cloned().unwrap_or_default())
    }

    async fn checkout_session(&self, org: Uuid, customer: &str, price: &str) -> Result<String> {
        let back = format!("{}/orgs/{org}/billing", self.cfg.web_url);
        let v = self
            .post(
                "/v1/checkout/sessions",
                &[
                    ("mode", "subscription".into()),
                    ("customer", customer.into()),
                    ("line_items[0][price]", price.into()),
                    ("line_items[0][quantity]", "1".into()),
                    ("success_url", format!("{back}?checkout=success")),
                    ("cancel_url", format!("{back}?checkout=canceled")),
                    ("allow_promotion_codes", "true".into()),
                    ("client_reference_id", org.to_string()),
                    ("metadata[qubit_org_id]", org.to_string()),
                    ("subscription_data[metadata][qubit_org_id]", org.to_string()),
                ],
                None,
            )
            .await?;
        v["url"].as_str().map(str::to_string).ok_or_else(|| anyhow!("Checkout session without a URL"))
    }

    async fn portal_session(&self, org: Uuid, customer: &str) -> Result<String> {
        let mut form = vec![
            ("customer", customer.to_string()),
            ("return_url", format!("{}/orgs/{org}/billing", self.cfg.web_url)),
        ];
        if let Some(c) = &self.cfg.portal_configuration {
            form.push(("configuration", c.clone()));
        }
        let v = self.post("/v1/billing_portal/sessions", &form, None).await?;
        v["url"].as_str().map(str::to_string).ok_or_else(|| anyhow!("portal session without a URL"))
    }

    /// Whether a subscription is to this server's paid price (by lookup key or resolved id).
    async fn is_ours(&self, sub: &Value) -> bool {
        let price_id = self.price().await.ok().map(|p| p.id.clone());
        sub["items"]["data"].as_array().is_some_and(|items| {
            items.iter().any(|it| {
                let p = &it["price"];
                p["lookup_key"].as_str() == Some(self.cfg.price_lookup_key.as_str())
                    || (price_id.is_some() && p["id"].as_str() == price_id.as_deref())
            })
        })
    }
}

/// Stripe's billing period end: on the first item since API 2025-03-31, on the subscription before.
fn period_end(sub: &Value) -> Option<i64> {
    sub["items"]["data"][0]["current_period_end"]
        .as_i64()
        .or_else(|| sub["current_period_end"].as_i64())
        .map(|s| s * 1000)
}

// ---------------------------------------------------------------------------------------------
// Webhook signature
// ---------------------------------------------------------------------------------------------

/// Checks a `Stripe-Signature` header (`t=<unix>,v1=<hex hmac>[,v1=…]`) over the raw payload.
pub fn verify_signature(payload: &[u8], header: &str, secret: &str, now_secs: i64) -> Result<()> {
    let mut t = None;
    let mut sigs = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => t = v.parse::<i64>().ok(),
            Some(("v1", v)) => sigs.push(v.to_string()),
            _ => {}
        }
    }
    let t = t.ok_or_else(|| anyhow!("signature has no timestamp"))?;
    if (now_secs - t).abs() > SIGNATURE_TOLERANCE_SECS {
        bail!("signature timestamp outside the tolerance");
    }
    let mut signed = format!("{t}.").into_bytes();
    signed.extend_from_slice(payload);
    let expected = crate::auth::hex(&qubit_vault::crypto::hmac_sha256(secret.as_bytes(), &signed));
    if sigs.iter().any(|s| qubit_vault::crypto::ct_eq(s.as_bytes(), expected.as_bytes())) {
        Ok(())
    } else {
        bail!("no matching v1 signature")
    }
}

// ---------------------------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Free,
    Subscription,
    Override,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Free => "free",
            Source::Subscription => "subscription",
            Source::Override => "override",
        }
    }
}

/// An organization's effective plan: a plan given by hand, else a live subscription, else free.
#[derive(Clone, Debug)]
pub struct Plan {
    pub paid: bool,
    pub source: Source,
    pub status: Option<String>,
    pub period_end: Option<i64>,
    pub cancel_at_period_end: bool,
    pub has_customer: bool,
}

pub async fn plan_of<'c, E>(e: E, org: Uuid) -> ApiResult<Plan>
where
    E: sqlx::Executor<'c, Database = sqlx::Any>,
{
    let row = sqlx::query(
        "SELECT stripe_customer_id, subscription_status, period_end, cancel_at_period_end, plan_override \
         FROM org_billing WHERE org_id = $1",
    )
    .bind(org.to_string())
    .fetch_optional(e)
    .await?;
    let Some(r) = row else {
        return Ok(Plan {
            paid: false,
            source: Source::Free,
            status: None,
            period_end: None,
            cancel_at_period_end: false,
            has_customer: false,
        });
    };
    let status: Option<String> = r.try_get("subscription_status")?;
    let over: Option<String> = r.try_get("plan_override")?;
    let live = status.as_deref().is_some_and(is_live);
    let source = if over.as_deref() == Some(PAID_PLAN) {
        Source::Override
    } else if live {
        Source::Subscription
    } else {
        Source::Free
    };
    Ok(Plan {
        paid: source != Source::Free,
        source,
        status,
        period_end: r.try_get("period_end")?,
        cancel_at_period_end: r.try_get::<i64, _>("cancel_at_period_end")? != 0,
        has_customer: r.try_get::<Option<String>, _>("stripe_customer_id")?.is_some(),
    })
}

fn plan_required(limit: u32) -> ApiError {
    let who = if limit == 1 { "1 member".to_string() } else { format!("{limit} members") };
    ApiError::new(
        StatusCode::PAYMENT_REQUIRED,
        PLAN_REQUIRED,
        format!("The Free plan is for {who}. Upgrade this organization to Business to add more."),
    )
}

/// Refuses to grow an organization past the free plan's member limit. `pending` counts open
/// invites too (when inviting), so the limit can't be dodged by inviting several people at once.
/// Always passes when billing is off.
pub async fn require_room(stripe: Option<&Stripe>, db: &Db, org: Uuid, pending: bool) -> ApiResult<()> {
    let Some(stripe) = stripe else { return Ok(()) };
    if plan_of(&db.pool, org).await?.paid {
        return Ok(());
    }
    let mut n: i64 = sqlx::query("SELECT COUNT(*) AS n FROM org_members WHERE org_id = $1")
        .bind(org.to_string())
        .fetch_one(&db.pool)
        .await?
        .try_get("n")?;
    if pending {
        n += sqlx::query(
            "SELECT COUNT(*) AS n FROM invites WHERE org_id = $1 AND revoked = 0 AND accepted_by IS NULL AND expires_at > $2",
        )
        .bind(org.to_string())
        .bind(now_ms())
        .fetch_one(&db.pool)
        .await?
        .try_get::<i64, _>("n")?;
    }
    let limit = stripe.cfg.free_member_limit;
    if n >= limit as i64 { Err(plan_required(limit)) } else { Ok(()) }
}

// ---------------------------------------------------------------------------------------------
// Checkout, portal and the subscription mirror
// ---------------------------------------------------------------------------------------------

fn stripe_down(e: anyhow::Error) -> ApiError {
    tracing::warn!(error = %format!("{e:#}"), "Stripe call failed");
    ApiError::new(StatusCode::BAD_GATEWAY, "stripe_unavailable", "Stripe could not be reached. Try again.")
}

async fn ensure_row(db: &Db, org: Uuid) -> ApiResult<()> {
    sqlx::query("INSERT INTO org_billing (org_id, updated_at) VALUES ($1, $2) ON CONFLICT (org_id) DO NOTHING")
        .bind(org.to_string())
        .bind(now_ms())
        .execute(&db.pool)
        .await?;
    Ok(())
}

async fn customer_of(db: &Db, org: Uuid) -> ApiResult<Option<String>> {
    Ok(sqlx::query("SELECT stripe_customer_id FROM org_billing WHERE org_id = $1")
        .bind(org.to_string())
        .fetch_optional(&db.pool)
        .await?
        .map(|r| r.try_get::<Option<String>, _>("stripe_customer_id"))
        .transpose()?
        .flatten())
}

/// Opens a Checkout for the paid plan and returns its URL.
pub async fn checkout(stripe: &Stripe, db: &Db, org: Uuid, org_name: &str, email: &str) -> ApiResult<String> {
    let plan = plan_of(&db.pool, org).await?;
    if plan.source == Source::Override {
        return Err(ApiError::conflict("Qubit set this organization's plan; contact us to change it"));
    }
    if plan.paid {
        return Err(ApiError::conflict("this organization already has Business; manage it instead"));
    }
    ensure_row(db, org).await?;
    let now = now_ms();
    let leased = sqlx::query(
        "UPDATE org_billing SET checkout_started_at = $2 \
         WHERE org_id = $1 AND (checkout_started_at IS NULL OR checkout_started_at < $3)",
    )
    .bind(org.to_string())
    .bind(now)
    .bind(now - CHECKOUT_LEASE_MS)
    .execute(&db.pool)
    .await?
    .rows_affected();
    if leased == 0 {
        return Err(ApiError::conflict("a checkout is already opening for this organization"));
    }

    let customer = match customer_of(db, org).await? {
        Some(c) => c,
        None => {
            let c = stripe.create_customer(org, org_name, email).await.map_err(stripe_down)?;
            sqlx::query("UPDATE org_billing SET stripe_customer_id = $2 WHERE org_id = $1 AND stripe_customer_id IS NULL")
                .bind(org.to_string())
                .bind(&c)
                .execute(&db.pool)
                .await?;
            customer_of(db, org).await?.unwrap_or(c)
        }
    };
    // The webhook may lag: if Stripe already has a live subscription, mirror it and stop.
    for sub in stripe.subscriptions_of(&customer).await.map_err(stripe_down)? {
        if sub["status"].as_str().is_some_and(is_live) && stripe.is_ours(&sub).await {
            mirror(db, org, &sub).await?;
            return Err(ApiError::conflict("this organization already has Business; manage it instead"));
        }
    }
    let price = stripe.price().await.map_err(stripe_down)?.id.clone();
    stripe.checkout_session(org, &customer, &price).await.map_err(stripe_down)
}

/// A customer-portal session for an organization that has paid before.
pub async fn portal(stripe: &Stripe, db: &Db, org: Uuid) -> ApiResult<String> {
    let customer = customer_of(db, org)
        .await?
        .ok_or_else(|| ApiError::conflict("this organization has no billing account yet"))?;
    stripe.portal_session(org, &customer).await.map_err(stripe_down)
}

/// Writes a subscription's state for an organization. A subscription that has ended never
/// replaces a different one already on record (an old subscription's late events can't undo a
/// newer one).
async fn mirror(db: &Db, org: Uuid, sub: &Value) -> ApiResult<()> {
    let id = sub["id"].as_str().unwrap_or_default();
    let status = sub["status"].as_str().unwrap_or("incomplete");
    let cancel = sub["cancel_at_period_end"].as_bool().unwrap_or(false) || !sub["cancel_at"].is_null();
    let mut tx = db.begin_write().await?;
    let current: Option<String> = sqlx::query("SELECT subscription_id FROM org_billing WHERE org_id = $1")
        .bind(org.to_string())
        .fetch_optional(&mut *tx)
        .await?
        .map(|r| r.try_get::<Option<String>, _>("subscription_id"))
        .transpose()?
        .flatten();
    if !is_live(status) && current.as_deref().is_some_and(|c| c != id) {
        tracing::info!(%org, subscription = id, status, "ignoring an older subscription's event");
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO org_billing (org_id, subscription_id, subscription_status, period_end, cancel_at_period_end, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (org_id) DO UPDATE SET subscription_id = $2, subscription_status = $3, period_end = $4, \
         cancel_at_period_end = $5, updated_at = $6",
    )
    .bind(org.to_string())
    .bind(id)
    .bind(status)
    .bind(period_end(sub))
    .bind(cancel as i64)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(%org, subscription = id, status, "billing: subscription mirrored");
    Ok(())
}

/// What a webhook did, for logs and tests.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Ignored,
    NotOurs,
    Mirrored,
}

/// Handles one verified webhook payload. Errors make Stripe retry.
pub async fn receive(stripe: &Stripe, db: &Db, payload: &[u8], signature: Option<&str>) -> ApiResult<Outcome> {
    let sig = signature.ok_or_else(|| ApiError::bad_request("missing Stripe-Signature"))?;
    verify_signature(payload, sig, &stripe.cfg.webhook_secret, now_ms() / 1000)
        .map_err(|e| ApiError::bad_request(format!("bad Stripe signature: {e}")))?;
    let event: Value = serde_json::from_slice(payload).map_err(|_| ApiError::bad_request("unreadable event"))?;
    let kind = event["type"].as_str().unwrap_or_default();
    if !EVENTS.contains(&kind) {
        return Ok(Outcome::Ignored);
    }
    let obj = &event["data"]["object"];
    let sub_id = match obj["object"].as_str() {
        Some("subscription") => obj["id"].as_str(),
        Some("checkout.session") => obj["subscription"].as_str(),
        Some("invoice") => obj["parent"]["subscription_details"]["subscription"]
            .as_str()
            .or_else(|| obj["subscription"].as_str()),
        _ => None,
    };
    let Some(sub_id) = sub_id else { return Ok(Outcome::Ignored) };
    let sub = stripe.subscription(sub_id).await.map_err(|e| {
        tracing::warn!(error = %format!("{e:#}"), "webhook: re-reading the subscription failed");
        ApiError::internal()
    })?;
    let customer = sub["customer"].as_str().unwrap_or_default();

    let by_customer = sqlx::query("SELECT org_id FROM org_billing WHERE stripe_customer_id = $1")
        .bind(customer)
        .fetch_optional(&db.pool)
        .await?
        .map(|r| crate::db::get_uuid(&r, "org_id"))
        .transpose()?;
    let Some(org) = by_customer else {
        // A customer this server never created (another product on the same Stripe account).
        return Ok(Outcome::NotOurs);
    };
    if !stripe.is_ours(&sub).await {
        return Ok(Outcome::NotOurs);
    }
    mirror(db, org, &sub).await?;
    Ok(Outcome::Mirrored)
}

/// Gives or takes back the paid plan by hand (`qubit-server billing-plan`).
pub async fn set_override(db: &Db, org: Uuid, plan: Option<&str>) -> Result<()> {
    if let Some(p) = plan
        && p != PAID_PLAN
    {
        bail!("unknown plan {p:?}; use {PAID_PLAN} or none");
    }
    let exists = sqlx::query("SELECT 1 AS x FROM orgs WHERE id = $1")
        .bind(org.to_string())
        .fetch_optional(&db.pool)
        .await?;
    if exists.is_none() {
        bail!("no organization {org}");
    }
    sqlx::query(
        "INSERT INTO org_billing (org_id, plan_override, updated_at) VALUES ($1, $2, $3) \
         ON CONFLICT (org_id) DO UPDATE SET plan_override = $2, updated_at = $3",
    )
    .bind(org.to_string())
    .bind(plan)
    .bind(now_ms())
    .execute(&db.pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(payload: &[u8], secret: &str, t: i64) -> String {
        let mut signed = format!("{t}.").into_bytes();
        signed.extend_from_slice(payload);
        format!("t={t},v1={}", crate::auth::hex(&qubit_vault::crypto::hmac_sha256(secret.as_bytes(), &signed)))
    }

    #[test]
    fn signatures() {
        let body = br#"{"type":"customer.subscription.updated"}"#;
        let h = sign(body, "whsec_test", 1_700_000_000);
        assert!(verify_signature(body, &h, "whsec_test", 1_700_000_010).is_ok());
        assert!(verify_signature(body, &h, "whsec_other", 1_700_000_010).is_err());
        assert!(verify_signature(b"tampered", &h, "whsec_test", 1_700_000_010).is_err());
        assert!(verify_signature(body, &h, "whsec_test", 1_700_000_000 + 301).is_err());
        assert!(verify_signature(body, "v1=abc", "whsec_test", 1_700_000_000).is_err());
        let rotated = format!("{},v1=deadbeef", h);
        assert!(verify_signature(body, &rotated, "whsec_test", 1_700_000_000).is_ok());
    }

    #[test]
    fn period_end_moves_to_items() {
        let new: Value = serde_json::json!({"items":{"data":[{"current_period_end": 1_800_000_000}]}});
        let old: Value = serde_json::json!({"current_period_end": 1_700_000_000, "items":{"data":[{}]}});
        assert_eq!(period_end(&new), Some(1_800_000_000_000));
        assert_eq!(period_end(&old), Some(1_700_000_000_000));
    }
}
