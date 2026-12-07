//! Online server for the Burnout Paradise port.
//!
//! Security rules for everything in this crate: docs/ONLINE-SECURITY.md.

#![forbid(unsafe_code)]

pub mod accounts;
pub mod capture;
pub mod clock;
pub mod games;
pub mod hexdump;
pub mod limits;
pub mod lobby;
pub mod login_tokens;
pub mod qos;
pub mod random;
pub mod relay;
pub mod settings;
pub mod throttle;
