//! Firefox as an MCP server, over WebDriver BiDi.

mod bidi;
pub mod broker;
mod error;
mod keys;
pub mod launch;
mod value;

pub use bidi::{Bidi, Broker, Event, Info};
pub use error::Error;
