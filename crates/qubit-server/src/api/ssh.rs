//! Org SSH certificate authority endpoints.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use chrono::TimeZone as _;
use qubit_model::IssuedCertificate;
use qubit_vault::crypto;
use qubit_vault::proto::{CaPublicKey, CertificateRequest, codes};
use sqlx::Row as _;
use uuid::Uuid;

use super::orgs::{policies_of, valid_principal};
use super::{audit, require_confirmed};
use crate::auth::AuthUser;
use crate::ca::{self, CertParams, glob_match};
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Metrics};

async fn ca_row(st: &AppState, org: Uuid) -> ApiResult<(String, String)> {
    let row = sqlx::query("SELECT ca_private_key, ca_public_key FROM orgs WHERE id = $1")
        .bind(org.to_string())
        .fetch_optional(&st.db.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("organization not found"))?;
    Ok((row.try_get("ca_private_key")?, row.try_get("ca_public_key")?))
}

pub async fn ca_public_key(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
) -> ApiResult<Json<CaPublicKey>> {
    require_confirmed(&st, org, user.id).await?;
    Ok(Json(CaPublicKey {
        public_key: ca_row(&st, org).await?.1,
    }))
}

/// Unauthenticated `TrustedUserCAKeys` line, for provisioning hosts with
/// `curl https://qubit.example.com/api/v1/orgs/<id>/ca.pub >> /etc/ssh/qubit_ca.pub`.
pub async fn ca_public_key_text(
    State(st): State<AppState>,
    Path(org): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let line = ca_row(&st, org).await?.1;
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], format!("{line}\n")))
}

pub async fn issue_certificate(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
    Json(req): Json<CertificateRequest>,
) -> ApiResult<Json<IssuedCertificate>> {
    user.require_full()?;
    let role = require_confirmed(&st, org, user.id).await?;
    let principal = req.principal.trim();
    let host = req.host.trim().to_ascii_lowercase();
    if !valid_principal(principal) {
        return Err(ApiError::bad_request("invalid principal (Unix login name)"));
    }
    if host.is_empty() || host.len() > 253 {
        return Err(ApiError::bad_request("invalid host"));
    }
    let public_key = ssh_key::PublicKey::from_openssh(req.public_key.trim())
        .map_err(|_| ApiError::bad_request("public_key must be one authorized_keys line"))?;

    // The best matching policy: role, principal and host all allowed; longest TTL wins.
    let policies = policies_of(&st, org).await?;
    let allowed = policies
        .iter()
        .filter(|p| p.roles.contains(&role))
        .filter(|p| p.principals.iter().any(|x| x == principal))
        .filter(|p| p.host_patterns.is_empty() || p.host_patterns.iter().any(|h| glob_match(h, &host)))
        .max_by_key(|p| p.max_ttl_secs);
    let Some(policy) = allowed else {
        Metrics::inc(&st.metrics.certs_denied);
        let t = format!("{principal}@{host}: no policy allows this for role {}", role.label());
        audit(&st.db.pool, Some(org), Some(user.id), &user.email, "ssh_cert.denied", &t, user.ip.as_deref()).await?;
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            codes::POLICY_DENIED,
            format!("no access policy lets a {} log in as {principal} on {host}", role.label()),
        ));
    };
    let ttl = req
        .ttl_secs
        .unwrap_or(policy.max_ttl_secs)
        .clamp(60, policy.max_ttl_secs) as u64;
    let now = chrono::Utc::now().timestamp() as u64;
    // Back-date one minute for clock skew between the server and target hosts.
    let valid_after = now.saturating_sub(60);
    let valid_before = now + ttl;
    let serial = crypto::random_u64();

    let (sealed, _) = ca_row(&st, org).await?;
    let ca_key = ca::load(&st.keys, org, &sealed)?;
    let cert = ca::sign(
        &ca_key,
        &CertParams {
            public_key: &public_key,
            key_id: &user.email,
            principal,
            serial,
            valid_after,
            valid_before,
        },
    )?;
    let t = format!("{principal}@{host} serial={serial} ttl={ttl}s policy={}", policy.name);
    audit(&st.db.pool, Some(org), Some(user.id), &user.email, "ssh_cert.issued", &t, user.ip.as_deref()).await?;
    Metrics::inc(&st.metrics.certs_issued);
    let ts = |s: u64| chrono::Utc.timestamp_opt(s as i64, 0).single().unwrap_or_default();
    Ok(Json(IssuedCertificate {
        certificate: cert.to_openssh().map_err(anyhow::Error::from)?,
        principals: vec![principal.to_string()],
        valid_after: ts(valid_after),
        valid_before: ts(valid_before),
        serial,
    }))
}
