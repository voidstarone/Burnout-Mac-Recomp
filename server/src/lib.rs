//! Online server for the Burnout Paradise port.
//!
//! Security rules for everything in this crate: docs/ONLINE-SECURITY.md.

#![forbid(unsafe_code)]

pub mod accounts;
pub mod bot;
pub mod capture;
pub mod clock;
pub mod friends;
pub mod games;
pub mod hexdump;
pub mod limits;
pub mod lobby;
pub mod login_guard;
pub mod login_tokens;
pub mod news;
pub mod private_file;
pub mod push;
pub mod qos;
pub mod random;
pub mod recovery_codes;
pub mod relay;
pub mod relay_recording;
pub mod serving;
pub mod settings;
pub mod signups;
pub mod throttle;
pub mod tunnel;
pub mod web;
