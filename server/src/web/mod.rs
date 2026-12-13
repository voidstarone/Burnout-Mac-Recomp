//! The website at the server's own name (https://burnout.example.com):
//! sign up, log in, the account page, friends and notification settings.
//!
//! It runs in the same process as the game's lobby and shares its accounts,
//! login throttle, sign-up limit and friends (the same in-memory stores, each
//! behind its lock), so one account works in both places and a change on
//! either side is seen by the other at once.
//!
//! Server-rendered HTML; the only script is `/app.js`, for the browser's
//! Push API. Security measures are listed in docs/ONLINE-SERVER.md
//! ("Website") and in each module: [`http`] (parsing limits), [`site`]
//! (host, origin, CSRF and session checks), [`csrf`], [`account`]
//! (passwords, throttling, no account probing), [`recovery`]
//! (forgotten passwords), [`server`] (timeouts,
//! security headers).

pub mod account;
mod action_limit;
pub mod assets;
pub mod csrf;
pub mod form;
pub mod friends;
pub mod html;
pub mod http;
pub mod notifications;
pub mod recovery;
pub mod server;
pub mod site;

#[cfg(test)]
mod tests;
