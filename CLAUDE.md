# Ignition

Everything that starts by itself on your Mac: Rust (edition 2024), egui/eframe, the same stack and
packaging as [Redline](https://github.com/7ucardie/Redline) and [RustDU](https://github.com/7ucardie/RustDU).
The window is macOS only; the core and `ignition-cli` also build on Linux (src/linux.rs: systemd
services and timers, cron, XDG autostart). The window's crates are macOS-only dependencies and its
modules are behind `#[cfg(target_os = "macos")]` in src/lib.rs. On Linux only a unit's program is kept,
never its arguments or environment; `parse_unit_files`, `parse_show`, `exec_path`, `timer_words`,
`unit_item`, `autostart_item` and `is_system` have fixture tests, and CI runs the checks on Linux too.

## Checks

Run all three before saying a change works, and quote their result:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests read this machine's real state (launchd's jobs, /System/Library/LaunchDaemons, `codesign` on
launchd), so they only run on macOS. Keep parsing in plain functions with a fixture test:
`parse_launchd`, `parse_info`, `render`, `parse_list`, `parse_disabled`, `parse_print_services`,
`toggle_command`, `parse_crontab`, `btm::parse`, `parse_systemextensions`, `parse_codesign`,
`starts_text`, `calendar_words`, `plist_item`, `state_of`, `is_apple`, `build_rows`, `matches`, `toggle`,
`search_for`, `link_to_wire`, and for `ignition-cli` `cli::parse`, `select`, `text`, `json`. tests/module.rs runs the binary as a module: hello, a first frame, Quit,
and quitting when stdin closes.

## Rules

- Code by [ponytail](https://github.com/DietrichGebert/ponytail): the smallest change that fully solves the task.
  In this order: leave it out, reuse what is here, std or macOS itself, a crate already in Cargo.toml, and only
  then new code. No new dependency for a few lines, no option or abstraction nobody asked for; deleting beats
  adding. Never cut checks on input from outside, errors that would lose data, security, accessibility or tests.
- Ignition only reads. The one call that changes anything is `launchd::set_enabled`
  (`launchctl disable` or `enable gui/<uid>/<label>`), behind the Disable and Enable dialog, which names
  the label and the program. It is offered only where `toggle` says so: a launch agent of the user's own
  session with a plist in a LaunchAgents folder, never one under /System. No `bootout`, and no file is
  ever modified or deleted. Tests and checks never call it.
- `ignition-cli` (src/cli.rs) is the scan on the command line, and `cli::output` the same for Patina's AI
  mode. It only reads: it never calls `launchd::set_enabled`. Program arguments only with `--args`.
- Never ask for a password and never run anything with sudo. `sfltool dumpbtm` is only run when Ignition
  itself is root.
- The window never waits on the disk or a subprocess: the scan and the launchd refresh run on the scan
  thread, `codesign` on its own threads, `launchctl disable` on a thread of its own.
- The environment variables in a definition are never read into the model or shown: they often hold
  secrets. `parse_launchd` removes the keys before anything else looks at the plist, and crontab
  variable lines are skipped.
- Ignition is a library with a thin binary. `App::embedded`, `logic`, `ui`, `show_search` and
  `take_links`, `menus` and `menu_action` are what the Patina suite builds against: change them together
  with [Patina](https://github.com/7ucardie/Patina). src/menu.rs is the suite's menu contract, the same
  file in every app. Embedded, a link goes to the host as a `Link`; standalone it launches the other app.
- src/module.rs is the Patina suite's module protocol, copied verbatim from Patina: never edit it here
  alone; change it in Patina and copy it into every module. `ignition --patina-module` serves `App`
  through it (`serve_module` in src/gui.rs); served, Ignition takes its look from Patina and never sets
  visuals. Standalone, `ignition` and `ignition <search>` stay as they are.
- The right-click menu of a row and the Item menu in the menu bar are built from the same list,
  `item_entries`; the inspector's buttons are drawn from it too. An item action is added there, never
  to one of them alone.
- src/suite.rs is the Patina suite as an app on its own shows it, the same file in every app: change
  it in all of them at once. Its window and entry are only in the standalone window, never embedded.
- Comment only the why. Update README.md when a source, column, action or script changes.
