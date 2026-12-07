//! Portable application state, local persistence, calendar calculations and bounded sync jobs.
//! Shell paths are references only: this crate never moves or deletes the user's files.

mod calendar;
mod config;
mod store;
mod sync;

pub use calendar::*;
pub use config::*;
pub use store::*;
pub use sync::*;
