//! EA Lobby protocol: the game's text-based lobby connection.
//!
//! Layers, each usable on its own:
//! - [`packet`]: framing of the byte stream into packets;
//! - [`fields`]: the `KEY=value` body most packets carry;
//! - [`messages`]: typed requests and replies;
//! - [`password`]: the game's `PASS=~...` encoding;
//! - [`connection`]: one TCP connection driven by a [`connection::Responder`];
//! - [`redirector`]: the responder for the redirector the game contacts first;
//! - [`session`]: the responder for the lobby server proper.

pub mod connection;
pub mod fields;
pub mod messages;
pub mod packet;
pub mod password;
pub mod redirector;
pub mod session;
