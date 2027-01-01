//! What connects sessions of `fundb-mysql` with the protocol of `fundb-wire`. The program `fundb`
//! is made of it; benchmarks use it within their own process.

pub mod handler;
