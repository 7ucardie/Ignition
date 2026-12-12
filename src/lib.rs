//! Ignition: everything that starts by itself on a Mac. A library so that the Patina suite
//! can show it as one of its sections; `ignition` the program is `run`.

#[cfg(not(target_os = "macos"))]
compile_error!(
    "Ignition reads launchd, Login Items and macOS extensions, so it only builds on macOS."
);

mod btm;
/// `ignition-cli`: the scan on the command line.
pub mod cli;
mod cron;
mod definition;
mod extensions;
mod gui;
mod identity;
mod item;
mod launchd;
pub mod menu;
/// The Patina suite's module protocol, the same file in Patina and in every module.
pub mod module;
mod scan;

pub use gui::{App, Link, run, serve_module};
pub use menu::{Menu, MenuItem};
