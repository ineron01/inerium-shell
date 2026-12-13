//! inerium-tools — Shared system core for Inerium desktop daemons and CLI utilities.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

extern crate self as inerium_tools;

pub mod sys;
pub mod ipc;
pub mod format;
pub mod desktop;
pub mod tools;

pub use inerium_hw as hw;
pub use sys::*;
pub use ipc::*;
pub use format::*;
pub use desktop::{bar, control_center, night_light, notifications, open_folder, wallpaper};
