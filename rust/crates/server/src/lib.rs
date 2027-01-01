//! What connects sessions of `fundb-mysql` with the protocol of `fundb-wire`. The program `fundb`
//! is made of it; benchmarks use it within their own process.

pub mod cluster;
pub mod handler;
pub mod http;
pub mod login;
pub mod memory;
pub mod metrics;
pub mod probe;
pub mod serving;
pub mod tenants;
pub mod usage;
