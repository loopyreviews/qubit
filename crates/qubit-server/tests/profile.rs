//! The profile API: name, picture (types, size, who may see it), email change by link, and
//! signing out everywhere.

mod common;

use base64::Engine as _;
use common::{call, err, next_mail, registration, setup_token, start, stub_smtp};
use serde_json::{Value, json};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRpicture";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The token after `marker` in a message, up to the first character a token can't hold.
fn token_after(mail: &str, marker: &str) -> String {
    mail.split(marker)
        .nth(1)
        .expect("link in the email")
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

#[tokio::test]
async fn profile_name_picture_email_and_sessions() {
    let s = start(true).await;
    let api = |p: &str| format!("{}/api/v1{p}", s.url);
    let http = reqwest::Client::new();

    // Ada sets the server up (a master-password session); Bo and Cy sign up.
    let token = setup_token(&s).await;
    let res = http
        .post(api("/setup/account"))
        .header("x-qubit-setup", &token)
        .json(&registration("Ada", "ada@example.com"))
        .send()
        .await
        .unwrap();
    let ada: Value = res.json().await.unwrap();
    let ada_id = ada["account"]["user_id"].as_str().unwrap().to_string();
    let ada = ada["token"].as_str().unwrap().to_string();
    let (_, bo) = call("POST", &api("/auth/register"), None, Some(json!(registration("Bo", "bo@example.com")))).await;
    let bo_id = bo["account"]["user_id"].as_str().unwrap().to_string();
    let bo = bo["token"].as_str().unwrap().to_string();
    let (_, cy) = call("POST", &api("/auth/register"), None, Some(json!(registration("Cy", "cy@example.com")))).await;
    let cy = cy["token"].as_str().unwrap().to_string();

    // Name.
    let (st, body) = call("PUT", &api("/account/name"), Some(&ada), Some(json!({ "name": "  Ada Lovelace " }))).await;
    assert_eq!((st, body["name"].as_str()), (200, Some("Ada Lovelace")), "{body}");
    assert_eq!(body["email"], "ada@example.com", "answers with the whole account");
    let (st, body) = call("PUT", &api("/account/name"), Some(&ada), Some(json!({ "name": "   " }))).await;
    assert_eq!((st, err(&body)), (400, "bad_request"));

    // Picture: the type must match the bytes, and it has a size limit.
    let (_, acct) = call("GET", &api("/account"), Some(&ada), None).await;
    assert!(acct.get("avatar_url").is_none(), "no picture yet: {acct}");
    let (st, body) = call(
        "PUT",
        &api("/account/avatar"),
        Some(&ada),
        Some(json!({ "content_type": "image/jpeg", "data": b64(PNG) })),
    )
    .await;
    assert_eq!((st, err(&body)), (400, "bad_request"), "a PNG labelled JPEG");
    let (st, _) = call(
        "PUT",
        &api("/account/avatar"),
        Some(&ada),
        Some(json!({ "content_type": "image/gif", "data": b64(b"GIF89a") })),
    )
    .await;
    assert_eq!(st, 400, "GIF isn't accepted");
    let mut big = PNG.to_vec();
    big.resize(512 * 1024 + 1, 0);
    let (st, _) = call(
        "PUT",
        &api("/account/avatar"),
        Some(&ada),
        Some(json!({ "content_type": "image/png", "data": b64(&big) })),
    )
    .await;
    assert_eq!(st, 413, "over 512 KiB");
    let (st, body) = call(
        "PUT",
        &api("/account/avatar"),
        Some(&ada),
        Some(json!({ "content_type": "image/png", "data": b64(PNG) })),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let url = body["avatar_url"].as_str().unwrap().to_string();
    assert!(url.starts_with(&format!("/api/v1/users/{ada_id}/avatar?v=")), "{url}");
    let (_, acct) = call("GET", &api("/account"), Some(&ada), None).await;
    assert_eq!(acct["avatar_url"].as_str(), Some(url.as_str()));

    let fetch = |token: String| {
        let http = http.clone();
        let url = format!("{}{url}", s.url);
        async move { http.get(url).bearer_auth(token).send().await.unwrap() }
    };
    let res = fetch(ada.clone()).await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    assert!(res.headers()["cache-control"].to_str().unwrap().contains("immutable"));
    assert_eq!(res.bytes().await.unwrap().as_ref(), PNG);

    // Only people who share an organization see it; to anyone else it doesn't exist.
    assert_eq!(fetch(bo.clone()).await.status().as_u16(), 404);
    let org = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO orgs (id, name, ca_private_key, ca_public_key, created_by, created_at) VALUES ($1, 'Acme', '', '', $2, 0)")
        .bind(&org)
        .bind(&ada_id)
        .execute(&s.app_state.db.pool)
        .await
        .unwrap();
    for (user, role) in [(&ada_id, "owner"), (&bo_id, "member")] {
        sqlx::query("INSERT INTO org_members (org_id, user_id, role, status, joined_at) VALUES ($1, $2, $3, 'accepted', 0)")
            .bind(&org)
            .bind(user)
            .bind(role)
            .execute(&s.app_state.db.pool)
            .await
            .unwrap();
    }
    assert_eq!(fetch(bo.clone()).await.status().as_u16(), 200, "Bo shares Acme with Ada");
    assert_eq!(fetch(cy.clone()).await.status().as_u16(), 404, "Cy doesn't");
    let (st, members) = call("GET", &api(&format!("/orgs/{org}/members")), Some(&bo), None).await;
    assert_eq!(st, 200, "{members}");
    let pics: Vec<_> = members.as_array().unwrap().iter().map(|m| m["member"]["avatar_url"].as_str()).collect();
    assert!(pics.contains(&Some(url.as_str())) && pics.contains(&None), "{members}");

    let (st, _) = call("DELETE", &api("/account/avatar"), Some(&ada), None).await;
    assert_eq!(st, 200);
    assert_eq!(fetch(ada.clone()).await.status().as_u16(), 404);
    let (_, acct) = call("GET", &api("/account"), Some(&ada), None).await;
    assert!(acct.get("avatar_url").is_none());

    // Email change needs the server to send email.
    let (st, body) = call("POST", &api("/account/email"), Some(&ada), Some(json!({ "email": "ada@new.example" }))).await;
    assert_eq!((st, err(&body)), (409, "email_not_configured"));
    let (port, smtp) = stub_smtp().await;
    let provider = json!({ "provider": "smtp", "host": "127.0.0.1", "port": port, "security": "none",
        "from": "Qubit <noreply@example.com>" });
    let (st, body) = call("PUT", &api("/admin/email"), Some(&ada), Some(provider)).await;
    assert_eq!(st, 200, "{body}");

    // An email-link session can't change the address.
    let before = smtp.messages.lock().unwrap().len();
    call("POST", &api("/auth/magic/start"), None, Some(json!({ "email": "ada@example.com" }))).await;
    let link = token_after(&next_mail(&smtp, before).await, "#token=");
    let (_, web) = call("POST", &api("/auth/magic/finish"), None, Some(json!({ "token": link }))).await;
    let web = web["token"].as_str().unwrap().to_string();
    let (st, body) = call("POST", &api("/account/email"), Some(&web), Some(json!({ "email": "ada@new.example" }))).await;
    assert_eq!((st, err(&body)), (403, "password_required"));

    let (st, body) = call("POST", &api("/account/email"), Some(&ada), Some(json!({ "email": "Bo@Example.com" }))).await;
    assert_eq!((st, err(&body)), (409, "email_taken"));
    let (st, _) = call("POST", &api("/account/email"), Some(&ada), Some(json!({ "email": "ada@example.com" }))).await;
    assert_eq!(st, 400, "already hers");
    let (st, _) = call("POST", &api("/account/email"), Some(&ada), Some(json!({ "email": "not an address" }))).await;
    assert_eq!(st, 400);

    let before = smtp.messages.lock().unwrap().len();
    let (st, body) = call("POST", &api("/account/email"), Some(&ada), Some(json!({ "email": "Ada@New.Example" }))).await;
    assert_eq!(st, 200, "{body}");
    let mail = next_mail(&smtp, before).await;
    assert!(mail.contains("ada@new.example") && mail.contains("Confirm your new email"), "{mail}");
    assert!(mail.contains(&format!("{}/account?confirm_email=qbe_", s.url)));
    let link = token_after(&mail, "confirm_email=");

    // Nothing changes until the link is opened.
    let (_, acct) = call("GET", &api("/account"), Some(&ada), None).await;
    assert_eq!(acct["email"], "ada@example.com");
    let (st, body) = call("POST", &api("/account/email/confirm"), None, Some(json!({ "token": "qbe_nope" }))).await;
    assert_eq!((st, err(&body)), (400, "email_link_invalid"));

    let before = smtp.messages.lock().unwrap().len();
    let (st, body) = call("POST", &api("/account/email/confirm"), None, Some(json!({ "token": link }))).await;
    assert_eq!((st, body["email"].as_str()), (200, Some("ada@new.example")), "{body}");
    let (_, acct) = call("GET", &api("/account"), Some(&ada), None).await;
    assert_eq!(acct["email"], "ada@new.example");
    let notice = next_mail(&smtp, before).await;
    assert!(notice.contains("To: ada@example.com") && notice.contains("Your email changed"), "{notice}");
    let (st, body) = call("POST", &api("/account/email/confirm"), None, Some(json!({ "token": link }))).await;
    assert_eq!((st, err(&body)), (400, "email_link_invalid"), "single use");

    // Sign out everywhere: every session of hers stops working, nobody else's does.
    let (st, _) = call("POST", &api("/account/sessions/revoke-all"), Some(&ada), None).await;
    assert_eq!(st, 200);
    let (st, _) = call("GET", &api("/account"), Some(&ada), None).await;
    assert_eq!(st, 401);
    let (st, _) = call("GET", &api("/account"), Some(&web), None).await;
    assert_eq!(st, 401);
    let (st, _) = call("GET", &api("/account"), Some(&bo), None).await;
    assert_eq!(st, 200);
}
