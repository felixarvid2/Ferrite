//! The sync engine (`ferrite-sync`, docs/SYNC.md) behind a JSON interface: the
//! application's database is reached through [`Callbacks`] and everything it
//! asks for goes through [`Sync::call`]. [`crate::sync_api`] puts JNI around it.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{bail, Context, Result};
use ferrite_sync::{
    Changes, Collections, Engine, Host, Local, Options, PeerInfo, SentPage, Service, Status,
};
use serde_json::{json, Value};

/// The application, with JSON for the types of `ferrite_sync`. Called from the
/// engine's threads; see [`Host`] for what must not be done in `local` and
/// `apply`.
pub trait Callbacks: Send + std::marker::Sync {
    fn instance(&self) -> Result<String>;
    /// `want` is a `Collections`, the answer a `Local`.
    fn local(&self, want: &str) -> Result<String>;
    /// `changes` is a `Changes`; all of it or an error.
    fn apply(&self, changes: &str) -> Result<()>;
    /// An array of `SentPage`. Keep them before returning.
    fn received(&self, pages: &str);
    /// `{type, peer?, message?}`.
    fn status(&self, status: &str);
}

struct JsonHost(Box<dyn Callbacks>);

impl Host for JsonHost {
    fn instance(&self) -> Result<String> {
        self.0.instance()
    }

    fn local(&self, want: Collections) -> Result<Local> {
        let answer = self.0.local(&serde_json::to_string(&want)?)?;
        serde_json::from_str(&answer).context("reading the application's data")
    }

    fn apply(&self, changes: &Changes) -> Result<()> {
        self.0.apply(&serde_json::to_string(changes)?)
    }

    fn received(&self, pages: Vec<SentPage>) {
        match serde_json::to_string(&pages) {
            Ok(json) => self.0.received(&json),
            Err(e) => self.status(Status::Error(format!("received pages: {e}"))),
        }
    }

    fn status(&self, status: Status) {
        let value = match status {
            Status::Paired(p) => json!({"type": "paired", "peer": p.id}),
            Status::Connected(peer) => json!({"type": "connected", "peer": peer}),
            Status::Synced(peer) => json!({"type": "synced", "peer": peer}),
            Status::Disconnected(peer) => json!({"type": "disconnected", "peer": peer}),
            Status::ClockSkew(peer) => json!({"type": "clock_skew", "peer": peer}),
            Status::Error(message) => json!({"type": "error", "message": message}),
        };
        self.0.status(&value.to_string());
    }
}

/// One engine and, while the application wants it, one service.
pub struct Sync {
    engine: Arc<Engine>,
    host: Arc<JsonHost>,
    service: Mutex<Option<Arc<Service>>>,
    options: Options,
}

/// A phone connects and does not listen.
pub fn phone_options() -> Options {
    Options {
        listen: false,
        ..Options::default()
    }
}

fn peer_json(p: PeerInfo) -> Value {
    json!({"id": p.id, "name": p.name, "kind": p.kind,
           "connected": p.connected, "last_sync": p.last_sync})
}

impl Sync {
    /// Load the engine kept in `dir`. `options` is [`phone_options`] except in tests.
    pub fn open(
        dir: &Path,
        name: &str,
        callbacks: Box<dyn Callbacks>,
        options: Options,
    ) -> Result<Sync> {
        Ok(Sync {
            engine: Arc::new(Engine::open(dir, name, "phone")?),
            host: Arc::new(JsonHost(callbacks)),
            service: Mutex::new(None),
            options,
        })
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<Service>>> {
        self.service.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn running(&self) -> Option<Arc<Service>> {
        self.slot().clone()
    }

    /// The service, started if it is not running.
    fn service(&self) -> Result<Arc<Service>> {
        let mut slot = self.slot();
        if let Some(s) = &*slot {
            return Ok(s.clone());
        }
        let service = Arc::new(Service::start(
            self.engine.clone(),
            self.host.clone(),
            self.options.clone(),
        )?);
        *slot = Some(service.clone());
        Ok(service)
    }

    /// Close all connections and end the threads. Must not be called from a callback.
    fn stop(&self) {
        // Taken first: the lock is not held while the threads end.
        let service = self.slot().take();
        if let Some(s) = service {
            s.stop();
        }
    }

    /// Run `method` with the JSON `args`; the answer is `{"ok": ..}` or `{"error": ..}`.
    pub fn call(&self, method: &str, args: &str) -> String {
        match self.run(method, args) {
            Ok(v) => json!({ "ok": v }),
            Err(e) => json!({"error": format!("{e:#}")}),
        }
        .to_string()
    }

    fn run(&self, method: &str, args: &str) -> Result<Value> {
        let args: Value = if args.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(args).context("bad arguments")?
        };
        let arg = |name: &str| {
            args.get(name)
                .and_then(Value::as_str)
                .with_context(|| format!("missing argument {name}"))
        };
        Ok(match method {
            "start" => {
                self.service()?;
                Value::Null
            }
            "stop" => {
                self.stop();
                Value::Null
            }
            "running" => self.running().is_some().into(),
            "pair" => peer_json(self.service()?.pair(arg("code")?)?),
            "sync_now" => {
                if let Some(s) = self.running() {
                    s.sync_now();
                }
                Value::Null
            }
            "local_changed" => {
                if let Some(s) = self.running() {
                    s.local_changed();
                }
                Value::Null
            }
            "send_page" => {
                let title = arg("title").unwrap_or("");
                self.service()?.send_page(arg("to")?, arg("url")?, title)?;
                Value::Null
            }
            "peers" => {
                let peers = match self.running() {
                    Some(s) => s.peers(),
                    None => self.engine.peers(),
                };
                peers.into_iter().map(peer_json).collect()
            }
            "devices_tabs" => serde_json::to_value(self.engine.devices_tabs())?,
            "forget" => {
                self.service()?.forget(arg("id")?)?;
                Value::Null
            }
            "collections" => serde_json::to_value(self.engine.collections())?,
            "set_collections" => {
                let collections = serde_json::from_value(args.clone())?;
                match self.running() {
                    Some(s) => s.set_collections(collections)?,
                    None => drop(self.engine.set_collections(collections)?),
                }
                Value::Null
            }
            _ => bail!("unknown method {method}"),
        })
    }
}

#[cfg(test)]
mod tests;
