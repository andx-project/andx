//! andx — an orchestration layer for the official Android toolchain.
//!
//! See `TARGET.md` for the product contract and `docs/` for the design.

// Errors carry four human-readable fields (summary/why/fix/hint). Keeping them
// unboxed makes call sites readable and propagation cheap; errors are cold paths
// in a short-lived CLI process, so the larger `Err` variant is a deliberate trade.
#![allow(clippy::result_large_err)]

pub mod android_sdk;
pub mod archive;
pub mod cache;
pub mod cli;
pub mod config;
pub mod error;
pub mod gradle;
pub mod i18n;
pub mod jdk;
pub mod json;
pub mod net;
pub mod process;
pub mod project;
pub mod toolchain;
pub mod ui;
