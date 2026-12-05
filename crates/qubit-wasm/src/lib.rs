//! The web dashboard's account creation (the self-hosted setup wizard), compiled to WebAssembly.
//!
//! It is `qubit_vault::registration::build`, the same code the app runs in `QubitVault::sign_up`,
//! so the browser never reimplements the cryptography. The dashboard runs it in a Web Worker
//! (Argon2id with the client's default 64 MiB / 3 passes takes a few seconds).

use qubit_vault::proto::{KdfParams, RegisterRequest};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// What the browser gets back: the `POST /setup/account` body, plus what to show the person.
#[derive(Serialize)]
pub struct CreatedAccount {
    pub register: RegisterRequest,
    /// `QBT1-XXXX-…`, exactly as the app shows and saves it.
    pub recovery_key: String,
    /// `QBT-XXXX-…`, the fingerprint of the account's public keys.
    pub fingerprint: String,
}

/// Create a new account's keys with the client's default KDF parameters.
pub fn create(name: &str, email: &str, password: &str) -> anyhow::Result<CreatedAccount> {
    let reg = qubit_vault::registration::build(name, email, password, &KdfParams::default_v1())?;
    Ok(CreatedAccount {
        recovery_key: reg.recovery_key(),
        fingerprint: reg.fingerprint.clone(),
        register: reg.request.clone(),
    })
}

/// `create_account(name, email, password) -> { register, recovery_key, fingerprint }`.
/// Throws an `Error` with the vault's message (e.g. a password that is too short).
#[wasm_bindgen]
pub fn create_account(name: &str, email: &str, password: &str) -> Result<JsValue, JsError> {
    let created = create(name, email, password).map_err(|e| JsError::new(&format!("{e:#}")))?;
    let json = serde_json::to_string(&created).map_err(|e| JsError::new(&e.to_string()))?;
    js_sys::JSON::parse(&json).map_err(|_| JsError::new("could not hand the account to JavaScript"))
}

/// The shortest master password the vault accepts.
#[wasm_bindgen]
pub fn min_password_len() -> usize {
    qubit_vault::registration::MIN_PASSWORD_LEN
}
