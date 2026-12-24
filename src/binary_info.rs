//! Identifies this binary so the TUI can tell when the daemon is outdated.

use std::path::PathBuf;

use color_eyre::eyre::{Context, Result};

/// Changes on every build (see build.rs).
pub const BUILD_ID: &str = env!("ARIATUI_BUILD_ID");

pub fn current_executable() -> Result<PathBuf> {
    std::env::current_exe().wrap_err("failed to resolve the current executable")
}
