//! Ferrite for Android: ad and tracker blocking with Brave's `adblock` engine,
//! and sync with the user's other devices ([`sync`]).
//!
//! [`Blocker`] mirrors the desktop `ferrite-core` blocker (`should_block`,
//! `cosmetic`) and `app/src/browser/inject.rs` (`blocking_script`); the
//! [`jni`] module exposes it to Kotlin.

pub mod blocker;
mod jni_api;
pub mod sync;
mod sync_api;

pub use blocker::Blocker;
