//! Board-independent wheel application.
//!
//! Ties together settings (`protocol`), the safety supervisor (`safety`),
//! calibration sequencing and the FFB engine (`ffb-core`), and produces
//! commands for the motor controller (`foc-core`). The board only moves data
//! between this crate, the current-loop ISR and USB.
#![no_std]
#![deny(missing_docs)]

pub mod app;
pub mod config;
pub mod scope;

pub use app::{Actions, App, Feedback, Request};
pub use scope::ScopeSampler;
