pub mod backend;
pub mod compositor;
pub mod config;
pub mod display;
pub mod error;
pub mod protocol;
pub mod session;
pub mod terminal;
pub mod trace;

pub use error::{Result, TermwayError};

pub mod engine {
    pub use crate::compositor::EngineConfig;
}
