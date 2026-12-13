//! Ignition: everything that starts by itself on a Mac. A library so that the Patina suite
//! can show it as one of its sections; `ignition` the program is `run`. On Linux only the core
//! and `ignition-cli` build: systemd units, cron and autostart entries instead of launchd.

// The window's half of the core (signatures, bundles, launchd) has no user on Linux.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod btm;
/// `ignition-cli`: the scan on the command line.
pub mod cli;
mod cron;
#[cfg(target_os = "macos")]
mod definition;
#[cfg(target_os = "macos")]
mod extensions;
#[cfg(target_os = "macos")]
mod gui;
mod identity;
mod item;
#[cfg(target_os = "macos")]
mod launchd;
// The Linux parsers build and are tested on macOS too; only Linux calls them.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod linux;
#[cfg(target_os = "macos")]
pub mod menu;
/// The Patina suite's module protocol, the same file in Patina and in every module.
#[cfg(target_os = "macos")]
pub mod module;
#[cfg(target_os = "macos")]
mod scan;
/// The rest of the Patina suite, as the window on its own shows it; the same file in every app.
#[cfg(target_os = "macos")]
pub mod suite;

#[cfg(target_os = "macos")]
pub use gui::{App, Link, run, serve_module};
#[cfg(target_os = "macos")]
pub use menu::{Menu, MenuItem};
