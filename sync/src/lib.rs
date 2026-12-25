//! Sync between Ferrite devices on the home network. The design is in
//! `docs/SYNC.md`.
//!
//! The application implements [`Host`] for its database, opens an [`Engine`]
//! in a directory of its own and runs a [`Service`]:
//!
//! - `Service::start_pairing` on a computer gives the code to show;
//!   `Service::pair` on the other device takes it.
//! - `Service::local_changed` after any change to synced data.
//! - `Service::send_page`, `peers`, `devices_tabs`, `forget`.
//!
//! The engine compares what `Host::local` returns with what it knows, and asks
//! `Host::apply` for exactly the changes to make. It does not watch the
//! database and it never talks to anything but paired devices.

mod bookmarks;
mod data;
mod engine;
mod files;
mod net;
mod order;
mod record;
mod replica;
mod scan;
mod service;
mod wire;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod testutil;

pub use data::*;
pub use engine::{Engine, PeerInfo};
pub use service::{Options, PairingCode, Service, DEFAULT_PORT};

/// What the application provides. Calls come from the service's threads.
pub trait Host: Send + Sync {
    /// A random id stored in the local database when it is created. A database
    /// that was lost, recreated or restored must answer with another one.
    fn instance(&self) -> anyhow::Result<String>;

    /// The data of the collections in `want` as it is now. Must be complete:
    /// what is missing here, and was here before, counts as deleted. Return an
    /// error rather than a partial answer. Called with the engine locked: in
    /// here and in `apply`, do not call the engine or the service, and do not
    /// wait for a thread that might be doing so.
    fn local(&self, want: Collections) -> anyhow::Result<Local>;

    /// Make all the changes in one transaction, or none and return an error.
    fn apply(&self, changes: &Changes) -> anyhow::Result<()>;

    /// Pages sent to this device. Called again after a crash before they were
    /// marked as shown.
    fn received(&self, pages: Vec<SentPage>);

    fn status(&self, status: Status);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Paired(PeerInfo),
    Connected(String),
    /// Everything the device had to send has arrived and is applied.
    Synced(String),
    Disconnected(String),
    /// A paired device tried to connect and was ignored: its clock and ours
    /// are more than an hour apart (or someone repeated an old connection).
    ClockSkew(String),
    Error(String),
}
