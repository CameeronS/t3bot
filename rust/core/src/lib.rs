//! T3Bot's logic: talking to T3 Code, the bots, their messages and the sign-in. No sound and no windows.
//!
//! It answers exactly as the Swift code in `Sources/T3BotCore` does. `rust/parity` holds it to that.

pub mod brain;
pub mod brain_model;
pub mod chat_image;
pub mod client;
pub mod connection;
pub mod deletion;
#[cfg(feature = "direct")]
pub mod direct;
pub mod error;
pub mod label;
pub mod lean_workspace;
pub mod manners;
pub mod orders;
pub mod overview;
pub mod pending;
pub mod place;
pub mod provider;
pub mod roster;
pub mod rules;
pub mod shelf;
pub mod sign_in;
pub mod speech_text;
pub mod speed;
pub mod sync;
pub mod tag;
pub mod voices;
pub mod watcher;

pub use error::{Error, Result};
