#![allow(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]
//! Command-line interface module
//!
//! Provides the CLI structure and argument parsing for rustkmer commands.

pub mod args;
pub mod commands;
pub mod common_args;
pub mod shared;
