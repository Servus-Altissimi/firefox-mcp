//! Firefox as an MCP server, over WebDriver BiDi.

mod act;
mod bidi;
pub mod broker;
mod browse;
mod driver;
mod error;
mod inspect;
mod keys;
pub mod launch;
mod server;
mod value;

pub use bidi::{Bidi, Broker, Event, Info};
pub use error::Error;
pub use server::Server;
