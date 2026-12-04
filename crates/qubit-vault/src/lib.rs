//! Qubit vault client: the one API the app uses for accounts, organizations, vault items, sync,
//! and the org SSH certificate authority.
//!
//! CONTRACT: the public signatures of `QubitVault` are frozen; the app is written against them.
//! The implementation below is an IN-MEMORY STAND-IN (no crypto, no persistence, no server) so
//! the UI can be built in parallel. The backend workstream replaces the internals with the real
//! post-quantum hybrid end-to-end encryption, the encrypted local store, and the HTTP sync client.
//!
//! Threading: `QubitVault` is `Clone + Send + Sync`. Synchronous getters read cached decrypted
//! state and never block on the network. `async` methods must run on a tokio runtime (the app
//! uses `workspace::tokio_rt()`). Every state change bumps the `changes()` counter so the UI can
//! re-render.

pub mod proto;
#[cfg(feature = "crypto")]
pub mod crypto;

#[cfg(feature = "client")]
mod vault;
#[cfg(feature = "client")]
pub use vault::*;
