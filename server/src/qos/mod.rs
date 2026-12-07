//! QoS server: the game measures its connection (latency, and whether a
//! firewall or NAT is in the way) before playing online. HTTP on
//! `QOS_PORT` (17552 unless `client.cfg` says otherwise) plus UDP probes.

pub mod http;
pub mod service;
pub mod net;
