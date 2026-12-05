//! Qubit vault client: the one API the app uses for accounts, organizations, vault items, sync,
//! and the org SSH certificate authority.
//!
//! CONTRACT: the public signatures of `QubitVault` are frozen; the app is written against them.
//!
//! * [`crypto`]: Argon2id, HKDF, XChaCha20-Poly1305, hybrid X25519+ML-KEM-768 KEM and hybrid
//!   Ed25519+ML-DSA-65 signatures. End-to-end: the server only ever stores ciphertext.
//! * `store`: the account's encrypted local file (`vault.json` under the data dir). Reading and
//!   editing work offline; edits are queued and pushed by [`QubitVault::sync`].
//! * [`registration`]: a new account's keys and its `RegisterRequest` (shared with the web
//!   dashboard's WebAssembly build, `crates/qubit-wasm`).
//! * [`proto`]: JSON wire types shared with `qubit-server` (the only module built without the
//!   default `client` feature).
//!
//! Errors from the server are `anyhow` errors wrapping [`ServerError`]; use [`server_error`] to
//! branch on its `code` (e.g. `totp_required`) and [`is_offline`] to tell network failures apart.
//!
//! Threading: `QubitVault` is `Clone + Send + Sync`. Synchronous getters read cached decrypted
//! state and never block on the network. `async` methods must run on a tokio runtime (the app
//! uses `workspace::tokio_rt()`). Every state change bumps the `changes()` counter so the UI can
//! re-render.

pub mod proto;
#[cfg(feature = "crypto")]
pub mod crypto;
#[cfg(feature = "crypto")]
pub mod registration;

#[cfg(feature = "client")]
mod api;
#[cfg(feature = "client")]
mod store;
#[cfg(feature = "client")]
mod vault;
#[cfg(feature = "client")]
pub use api::{ServerError, is_offline, normalize_server_url, server_error};
#[cfg(feature = "client")]
pub use vault::*;
