//! `/orgs/{org}/billing` (plan, Checkout, portal) and the Stripe webhook. See [`crate::billing`].

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::Row as _;
use uuid::Uuid;

use super::{require_admin, require_member};
use crate::auth::AuthUser;
use crate::billing;
use crate::db::ms_to_dt;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct BillingView {
    /// False on servers without Stripe (self-hosted): no plans, no limits.
    pub enabled: bool,
    /// `free` or `business`.
    pub plan: &'static str,
    /// `free`, `subscription` or `override` (given by hand).
    pub source: &'static str,
    pub status: Option<String>,
    pub period_end: Option<DateTime<Utc>>,
    pub cancel_at_period_end: bool,
    /// The paid plan's monthly price, from Stripe.
    pub price_cents: Option<i64>,
    pub currency: Option<String>,
    pub members: i64,
    /// Members allowed without the paid plan; `None` when unlimited.
    pub member_limit: Option<u32>,
    pub has_customer: bool,
    pub can_manage: bool,
}

#[derive(Debug, Serialize)]
pub struct UrlBody {
    pub url: String,
}

fn stripe(st: &AppState) -> ApiResult<&billing::Stripe> {
    st.billing.as_ref().ok_or_else(|| ApiError::not_found("billing is not enabled on this server"))
}

pub async fn view(State(st): State<AppState>, user: AuthUser, Path(org): Path<Uuid>) -> ApiResult<Json<BillingView>> {
    let (role, _) = require_member(&st, org, user.id).await?;
    let members: i64 = sqlx::query("SELECT COUNT(*) AS n FROM org_members WHERE org_id = $1")
        .bind(org.to_string())
        .fetch_one(&st.db.pool)
        .await?
        .try_get("n")?;
    let Some(stripe) = st.billing.as_ref() else {
        return Ok(Json(BillingView {
            enabled: false,
            plan: "free",
            source: "free",
            status: None,
            period_end: None,
            cancel_at_period_end: false,
            price_cents: None,
            currency: None,
            members,
            member_limit: None,
            has_customer: false,
            can_manage: false,
        }));
    };
    let plan = billing::plan_of(&st.db.pool, org).await?;
    // The price is display-only; a Stripe hiccup must not break the page.
    let price = stripe.price().await.ok();
    Ok(Json(BillingView {
        enabled: true,
        plan: if plan.paid { billing::PAID_PLAN } else { "free" },
        source: plan.source.as_str(),
        status: plan.status,
        period_end: plan.period_end.map(ms_to_dt),
        cancel_at_period_end: plan.cancel_at_period_end,
        price_cents: price.and_then(|p| p.unit_amount),
        currency: price.map(|p| p.currency.clone()),
        members,
        member_limit: (!plan.paid).then_some(stripe.cfg.free_member_limit),
        has_customer: plan.has_customer,
        can_manage: role.can_manage_members(),
    }))
}

pub async fn checkout(State(st): State<AppState>, user: AuthUser, Path(org): Path<Uuid>) -> ApiResult<Json<UrlBody>> {
    let stripe = stripe(&st)?;
    require_admin(&st, org, user.id).await?;
    let name: String = sqlx::query("SELECT name FROM orgs WHERE id = $1")
        .bind(org.to_string())
        .fetch_one(&st.db.pool)
        .await?
        .try_get("name")?;
    let url = billing::checkout(stripe, &st.db, org, &name, &user.email).await?;
    super::audit(&st.db.pool, Some(org), Some(user.id), &user.email, "billing.checkout", &name, user.ip.as_deref()).await?;
    Ok(Json(UrlBody { url }))
}

pub async fn portal(State(st): State<AppState>, user: AuthUser, Path(org): Path<Uuid>) -> ApiResult<Json<UrlBody>> {
    let stripe = stripe(&st)?;
    require_admin(&st, org, user.id).await?;
    Ok(Json(UrlBody { url: billing::portal(stripe, &st.db, org).await? }))
}

/// `POST /webhooks/stripe`: verified against `QUBIT_STRIPE_WEBHOOK_SECRET`; any failure is a
/// non-2xx so Stripe retries.
pub async fn webhook(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> ApiResult<StatusCode> {
    let stripe = stripe(&st)?;
    let sig = headers.get("stripe-signature").and_then(|v| v.to_str().ok());
    let outcome = billing::receive(stripe, &st.db, &body, sig).await?;
    tracing::debug!(?outcome, "stripe webhook");
    Ok(StatusCode::OK)
}
