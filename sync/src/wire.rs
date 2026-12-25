//! Framing, the Noise handshakes and the messages.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, StatelessTransportState};

use crate::record::Record;

pub(crate) const PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const PAIR_PATTERN: &str = "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"ferrite-sync/1";
pub(crate) const PROTO: u32 = 1;

/// Largest message, before encryption.
pub(crate) const MAX_MESSAGE: usize = 4 * 1024 * 1024;
const NOISE_MAX: usize = 65535;
const TAG: usize = 16;
const CHUNK: usize = NOISE_MAX - TAG;
const MAX_WIRE: usize = MAX_MESSAGE + (MAX_MESSAGE / CHUNK + 1) * TAG;
/// Before the handshake is done nothing bigger is read.
const MAX_HANDSHAKE: usize = 1024;

#[derive(Serialize, Deserialize, Debug, Default)]
pub(crate) struct Have {
    pub epoch: String,
    pub seq: u64,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Msg {
    Hello {
        proto: u32,
        name: String,
        kind: String,
        epoch: String,
        have: Have,
    },
    Changes {
        records: Vec<Record>,
        seq: u64,
        more: bool,
    },
    Ok {
        seq: u64,
    },
    Ping,
    Bye,
    /// From a newer version; ignored.
    #[serde(other)]
    Unknown,
}

/// Read exactly `len` bytes, giving up at `deadline` however slowly they
/// come. Memory grows with what has arrived, not with what was announced.
fn read_bytes(stream: &mut TcpStream, len: usize, deadline: Option<Instant>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    while out.len() < len {
        if let Some(deadline) = deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "too slow");
            stream.set_read_timeout(Some(left))?;
        }
        let want = (len - out.len()).min(buf.len());
        match stream.read(buf.get_mut(..want).unwrap_or_default()) {
            Ok(0) => bail!("connection closed"),
            Ok(n) => out.extend_from_slice(buf.get(..n).unwrap_or_default()),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e).context("reading"),
        }
    }
    Ok(out)
}

fn read_frame(stream: &mut TcpStream, max: usize, deadline: Option<Instant>) -> Result<Vec<u8>> {
    let head = read_bytes(stream, 4, deadline)?;
    let len = u32::from_be_bytes(head.try_into().unwrap_or_default()) as usize;
    ensure!(len > 0 && len <= max, "bad frame length {len}");
    read_bytes(stream, len, deadline)
}

fn write_frame(stream: &mut TcpStream, body: &[u8]) -> Result<()> {
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&u32::try_from(body.len())?.to_be_bytes());
    out.extend_from_slice(body);
    stream.write_all(&out).context("writing")
}

pub(crate) struct Sender {
    stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    nonce: u64,
}

pub(crate) struct Receiver {
    stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    nonce: u64,
}

impl Sender {
    pub fn send(&mut self, msg: &Msg) -> Result<()> {
        let plain = serde_json::to_vec(msg)?;
        ensure!(plain.len() <= MAX_MESSAGE, "message too large");
        let mut out = Vec::with_capacity(plain.len() + 64);
        let mut frame = vec![0; NOISE_MAX];
        for chunk in plain.chunks(CHUNK) {
            let n = self.noise.write_message(self.nonce, chunk, &mut frame)?;
            self.nonce += 1;
            out.extend_from_slice(frame.get(..n).unwrap_or_default());
        }
        write_frame(&mut self.stream, &out)
    }
}

impl Receiver {
    /// The next message. With no deadline the socket's read timeout applies.
    pub fn recv(&mut self, deadline: Option<Instant>) -> Result<Msg> {
        let wire = read_frame(&mut self.stream, MAX_WIRE, deadline)?;
        let mut plain = Vec::with_capacity(wire.len());
        let mut frame = vec![0; NOISE_MAX];
        for chunk in wire.chunks(NOISE_MAX) {
            let n = self.noise.read_message(self.nonce, chunk, &mut frame)?;
            self.nonce += 1;
            plain.extend_from_slice(frame.get(..n).unwrap_or_default());
        }
        ensure!(plain.len() <= MAX_MESSAGE, "message too large");
        serde_json::from_slice(&plain).context("bad message")
    }

    /// How long to wait for the peer between messages from now on.
    pub fn set_idle_timeout(&self, t: Duration) -> Result<()> {
        Ok(self.stream.set_read_timeout(Some(t))?)
    }
}

pub(crate) struct Channel {
    pub tx: Sender,
    pub rx: Receiver,
    /// The peer's public key.
    pub remote: [u8; 32],
    /// The transcript hash. After a pairing it is known to the two only.
    pub hash: Vec<u8>,
}

fn finish(stream: &TcpStream, hs: HandshakeState) -> Result<Channel> {
    let remote = hs
        .get_remote_static()
        .and_then(|k| <[u8; 32]>::try_from(k).ok())
        .context("no remote key")?;
    let hash = hs.get_handshake_hash().to_vec();
    let noise = Arc::new(hs.into_stateless_transport_mode()?);
    Ok(Channel {
        tx: Sender {
            stream: stream.try_clone()?,
            noise: noise.clone(),
            nonce: 0,
        },
        rx: Receiver {
            stream: stream.try_clone()?,
            noise,
            nonce: 0,
        },
        remote,
        hash,
    })
}

fn handshake_state(
    private: &[u8; 32],
    remote: Option<&[u8; 32]>,
    psk: Option<&[u8; 32]>,
) -> Result<HandshakeState> {
    let pattern = if psk.is_some() { PAIR_PATTERN } else { PATTERN };
    let mut builder = Builder::new(pattern.parse()?)
        .local_private_key(private)?
        .prologue(PROLOGUE)?;
    if let Some(psk) = psk {
        builder = builder.psk(2, psk)?;
    }
    Ok(match remote {
        Some(remote) => builder.remote_public_key(remote)?.build_initiator()?,
        None => builder.build_responder()?,
    })
}

/// The first message of a reconnect: when it was made, and the sender's
/// one-time key, by which a repeat is known.
pub(crate) struct First {
    pub sent: u64,
    pub ephemeral: [u8; 32],
}

/// Connect side. `secret` is the one from a pairing code; without one the
/// first message carries `now`, encrypted.
pub(crate) fn initiate(
    stream: &mut TcpStream,
    private: &[u8; 32],
    remote: &[u8; 32],
    secret: Option<&[u8; 32]>,
    now: u64,
    deadline: Instant,
) -> Result<Channel> {
    let mut hs = handshake_state(private, Some(remote), secret)?;
    let mut buf = [0; MAX_HANDSHAKE];
    let time = now.to_be_bytes();
    let payload: &[u8] = if secret.is_some() { &[] } else { &time };
    let n = hs.write_message(payload, &mut buf)?;
    write_frame(stream, buf.get(..n).unwrap_or_default())?;
    let reply = read_frame(stream, MAX_HANDSHAKE, Some(deadline))?;
    hs.read_message(&reply, &mut buf)?;
    finish(stream, hs)
}

/// Listen side, first half: whom the first message claims to be, and for a
/// reconnect when it was made (`None`: a pairing attempt). Nothing is sent. The
/// claim is only proven by the first transport message.
pub(crate) fn accept(
    stream: &mut TcpStream,
    private: &[u8; 32],
    secret: Option<&[u8; 32]>,
    deadline: Instant,
) -> Result<(HandshakeState, Option<First>)> {
    let first = read_frame(stream, MAX_HANDSHAKE, Some(deadline))?;
    let mut buf = [0; MAX_HANDSHAKE];
    let mut hs = handshake_state(private, None, None)?;
    if let Ok(n) = hs.read_message(&first, &mut buf) {
        let time = buf.get(..n).unwrap_or_default();
        let sent = u64::from_be_bytes(time.try_into().context("no time")?);
        let ephemeral = first.get(..32).and_then(|e| e.try_into().ok());
        let ephemeral = ephemeral.context("short handshake")?;
        return Ok((hs, Some(First { sent, ephemeral })));
    }
    let secret = secret.context("not a handshake")?;
    let mut hs = handshake_state(private, None, Some(secret))?;
    hs.read_message(&first, &mut buf)?;
    Ok((hs, None))
}

/// Listen side, second half, after the caller has accepted the key.
pub(crate) fn respond(stream: &mut TcpStream, mut hs: HandshakeState) -> Result<Channel> {
    let mut buf = [0; MAX_HANDSHAKE];
    let n = hs.write_message(&[], &mut buf)?;
    write_frame(stream, buf.get(..n).unwrap_or_default())?;
    finish(stream, hs)
}
