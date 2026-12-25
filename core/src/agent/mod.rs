//! The user's system AI agent: goose (`goose serve`) of the LFS system, over
//! ACP, reached the same way as by the user's other programs.
//!
//! `setup` (configuration), `question` (what is sent), `chat` (the
//! conversation), `acp` (the protocol) and `link` (the socket and its thread).

pub mod acp;
pub mod chat;
pub mod link;
pub mod question;
pub mod redact;
pub mod setup;
