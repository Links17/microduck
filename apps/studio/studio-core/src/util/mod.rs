//! Cross-cutting helpers shared by every studio layer.
//!
//! This module exists so that adapters do not grow private copies of the same
//! path, time or JSON handling. It must stay free of domain decisions and of
//! I/O beyond reading the process environment for home-directory expansion.

pub mod json;
pub mod path;
pub mod time;
