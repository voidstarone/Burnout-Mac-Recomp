//! EA Lobby protocol: the game's text-based lobby connection.
//!
//! Layers, each usable on its own:
//! - [`packet`]: framing of the byte stream into packets;
//! - [`fields`]: the `KEY=value` body most packets carry;
//! - [`messages`]: typed requests and replies;
//! - [`game_messages`]: the game-session requests (quick match and its kin);
//! - [`friend_messages`], [`friend_service`], [`friend_activity`]: the friends
//!   list, presence and game invites;
//! - [`password`]: the game's `PASS=~...` encoding;
//! - [`mailboxes`]: pushes from one player's session to another's connection;
//! - [`connection`]: one TCP connection driven by a [`connection::Responder`];
//! - [`redirector`]: the responder for the redirector the game contacts first;
//! - [`session`]: the responder for the lobby server proper;
//! - [`service`]: a responder type served over any stream (plain or tunnel).

pub mod connection;
pub mod fields;
pub mod friend_activity;
pub mod friend_messages;
pub mod friend_service;
pub mod game_messages;
pub mod mailboxes;
pub mod messages;
pub mod packet;
pub mod password;
pub mod redirector;
pub mod service;
pub mod session;
