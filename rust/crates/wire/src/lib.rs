//! The server's side of the MySQL protocol. It knows nothing about SQL or accounts: a [`Handler`]
//! gets the commands of one connection and answers them through a [`Reply`].
//!
//! [`serve`] is the life of a connection, for one task. While a client is idle, its connection has
//! no buffers; they exist while commands run.

mod auth;
mod channel;
mod codec;
mod columns;
mod compress;
mod conn;
mod error;
mod input;
mod link;
mod listen;
mod login;
mod params;
mod pipe;
pub mod protocol;
mod reply;
mod states;
mod tls;

pub use auth::{Digest, LoginKey, Plugin, hash_password, matches_password};
pub use channel::Timeouts;
pub use columns::{Column, Columns, UNIT_RESULTS};
pub use conn::{Config, Dump, Handler, Prepared, Query, refuse, serve};
pub use error::{Error, SqlError};
pub use link::Link;
pub use listen::SocketFile;
pub use login::{Account, Attributes, Login};
pub use params::{Given, ParamType, Params, Set, Sets};
pub use pipe::Stream;
pub use reply::{Change, Done, Events, LocalFile, Reply, Rows};
pub use tls::TlsConfig;
