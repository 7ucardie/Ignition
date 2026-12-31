<p align="center"><img src="assets/ignition.png" width="160" alt="Ignition logo"></p>

<h1 align="center">Ignition</h1>

<p align="center">
  <a href="https://github.com/7ucardie/Ignition/actions/workflows/ci.yml">
    <img alt="CI" src="https://img.shields.io/github/actions/workflow/status/7ucardie/Ignition/ci.yml?branch=main&label=CI&style=for-the-badge">
  </a>
  <a href="LICENSE">
    <img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-009688.svg?style=for-the-badge">
  </a>
  <a href="https://github.com/7ucardie/Ignition/issues">
    <img alt="GitHub Issues" src="https://img.shields.io/github/issues/7ucardie/Ignition?color=F44336&style=for-the-badge">
  </a>
  <a href="https://github.com/7ucardie/Ignition/stargazers">
    <img alt="GitHub Stars" src="https://img.shields.io/github/stars/7ucardie/Ignition?color=FFEB3B&style=for-the-badge">
  </a>
  <a href="https://github.com/7ucardie/Ignition/network">
    <img alt="GitHub Forks" src="https://img.shields.io/github/forks/7ucardie/Ignition?color=2196F3&style=for-the-badge">
  </a>
</p>
<p align="center">
  <img alt="Rust edition 2024" src="https://img.shields.io/badge/Rust-edition%202024-DEA584.svg?logo=rust&logoColor=white&style=for-the-badge">
  <img alt="egui 0.38" src="https://img.shields.io/badge/egui-0.38-FF5722.svg?style=for-the-badge">
  <img alt="macOS arm64 and x64" src="https://img.shields.io/badge/macOS-arm64%20%7C%20x64-000000.svg?logo=apple&logoColor=white&style=for-the-badge">
</p>

See everything that starts by itself on your Mac: launch agents and daemons, the login items apps
register, cron jobs, login hooks, system and kernel extensions. One table that says what each item is,
what makes it start, whether it is running, whether its program still exists and who signed it. The idea
of Sysinternals Autoruns, for macOS. Rust and egui.

## Install

On a Mac, the app needs macOS 26 or newer.

Download `ignition-<version>-darwin-arm64.tar.gz` (Apple silicon) or `-darwin-amd64.tar.gz` (Intel) from
the [latest release](https://github.com/7ucardie/Ignition/releases/latest), unpack it and move `Ignition.app`
to Applications. `SHA256SUMS` in the release lists the checksum of each file. The app is signed with a Developer ID and notarized by Apple, so macOS opens it
without asking.

Or [build it yourself](#build-and-run). A tag `vX.Y.Z` that matches the version in Cargo.toml makes a
release: the Release workflow builds both archives and publishes them.

## What it shows

**Where it looks.** A scan is quick, and runs again with Rescan (⌘R).

| Source | What is read |
| --- | --- |
| Launch agents and daemons | Every plist, XML or binary, in `~/Library/LaunchAgents`, `/Library/LaunchAgents`, `/System/Library/LaunchAgents`, `/Library/LaunchDaemons` and `/System/Library/LaunchDaemons`. A plist that cannot be read is listed with the error |
| Items inside apps | For every app in `/Applications`, `/Applications/Utilities` and `~/Applications`, and in the folders directly inside them: `Contents/Library/LoginItems/*.app`, `Contents/Library/LaunchAgents/*.plist` and `Contents/Library/LaunchDaemons/*.plist`, which is what apps register as login items and background items |
| launchd | `launchctl list` and `launchctl print system` for what is loaded and running, `launchctl print-disabled` for what is switched off. Asked again every five seconds while the window is in front |
| cron | Your crontab (`crontab -l`), `/etc/crontab`, and the scripts in `/etc/periodic/daily`, `weekly` and `monthly` |
| Login and logout hooks | `LoginHook` and `LogoutHook` of `com.apple.loginwindow` |
| Extensions | `systemextensionsctl list`, and the third-party kernel extensions in `/Library/Extensions` |
| Login Items database | As root only: `sfltool dumpbtm`, which says whether the items apps registered are on or off |

**The table**, sortable by every column. Unsorted, what is not Apple's comes first, then by kind and name.

| Column | Meaning |
| --- | --- |
| Name | The launchd label, or the name of the helper app, command or extension; then the app it is inside, when there is one |
| Kind | Launch agent, Launch daemon, Login item, Cron job, Login hook, System extension or Kernel extension |
| Scope | You: only your session. All users: installed for this Mac. System: part of macOS, under `/System` |
| State | Running, Loaded, Disabled or Not loaded, as launchd says; `Running, off at next login` for one you disabled that is still loaded. On, Off or Unknown for an item an app registered that launchd has not loaded. Scheduled for cron lines and hooks, Installed for kernel extensions, and for a system extension what the system says about it |
| Starts | What makes it start, in words: `at login`, `at boot`, `kept alive`, `every 5 min`, `daily at 03:15`, `when /path changes`, `on a connection`, or `on demand` |
| Program | The executable. In red when the file is not there: a missing program is the classic leftover of an uninstalled app |
| Signed by | Apple, App Store, the name of a developer Apple identified, ad hoc, unsigned, or script |

**Hide Apple** (on at the start) leaves out everything under `/System` and everything whose program Apple
signed, so the list is what you or software you installed added. A definition outside `/System` that
starts a program that ships with macOS, such as `/bin/sh` with a command, stays in the list.

**All, You, All users** choose the scope. **Search** (⌘F): label, name, owning app, program path, signer
or kind; every word must match. The status bar counts the items found, the rows shown and, among the
rows shown, the missing programs and the unsigned ones.

**Inspector** (right) for the selected item: what it is in a sentence, the definition file and the
program, each with Reveal in Finder and Copy Path, the arguments, every trigger in words, the state with
pid and last exit status, who signed it with identifier and team, and the raw definition folded away:
the plist as indented text, or the cron line.

**Actions**, in the Item menu and on right-click: Reveal Definition, Reveal Program, Copy Path, Copy
Label, and Disable… or Enable…; the inspector has Copy Label, the Inspect links and Disable… or Enable…
as buttons, and Reveal in Finder and Copy Path under each path. With [Redline](https://github.com/7ucardie/Redline)
installed, Inspect in Redline opens the running process of an item there; with
[RustDU](https://github.com/7ucardie/RustDU) installed, Inspect in RustDU opens the app the program
lives in, or else its folder.

**Disable… and Enable…** is the one thing Ignition changes. It is offered for launch agents of your own
session that are defined by a plist in `~/Library/LaunchAgents` or `/Library/LaunchAgents`, asks first
with the label and the program, and then runs `launchctl disable gui/<uid>/<label>` or `enable`. It takes
effect at your next login: the agent is not stopped, and no file is changed or deleted. Daemons,
extensions and what apps register themselves show the button greyed out with the reason: those are
switched in System Settings › General › Login Items & Extensions. Nothing under `/System` offers it.

**Menus** are in the macOS menu bar: File (Rescan), View (Hide Apple, the scope, Find) and Item (the
actions above, for the selected item). Right-clicking a row selects it and opens the same Item menu
for it: the same entries in the same order and groups, greyed out where the menu bar greys them out.

Click selects, ↑ and ↓ move the selection, Esc clears the search and then the selection.
`ignition tailscale` starts with that search.

**In the Patina suite**: Ignition is also a library, written to be a section of
[Patina](https://github.com/7ucardie/Patina). There, Inspect in Redline and Inspect in RustDU are handed
to the host, and Ignition stops asking launchd while its section is off screen.

**As a Patina module**: `ignition --patina-module` runs Ignition without a window of its own, for Patina
to show inside its window. Patina sends it the mouse, the keyboard and its theme over stdin; Ignition
answers with what it drew, its menus (File, View, Item) and its links over stdout (the protocol is
src/module.rs, the same file in Patina and every module). The scan, the launchd refresh and `codesign`
run in the module's process, and the Disable… and Enable… dialog is the same one, inside Ignition's
section. A jump from another app opens as a search: its text, or a folder as its path. Inspect in
Redline and Inspect in RustDU go to Patina, which opens them in those modules. It quits when Patina
tells it to or goes away. Patina runs a build of your own when its settings name it:
`module = /path/to/Ignition.app`.

**Login items without root.** Without the Login Items database, an item an app registered that is not
loaded shows as Unknown: registered by the app, state unknown. `sudo ignition` reads the database and
shows On or Off. Ignition never asks for a password itself.

**Environment variables are never shown.** The `EnvironmentVariables` of a plist often hold secrets: they
are removed before anything else looks at the definition, and the raw view says "environment variables
hidden". Variable lines in a crontab are skipped.

Programs on the sealed system volume (`/System`, `/bin`, `/sbin`, and `/usr` except `/usr/local`) are
taken to be Apple's without running `codesign`: nothing but macOS can be there. A script is shown as
"script": it is text for an interpreter, not signed as programs are.

**Flows:** [docs/FLOWS.md](docs/FLOWS.md) walks through the common questions step by step, alone and together with the other apps in Patina.

## Command line

`ignition-cli` is the same scan without the window: for a terminal, a script, or Patina's AI mode. It prints
a table, or JSON with `--json`, and only reads.

```sh
ignition-cli                      # everything that is not Apple's own
ignition-cli --unsigned           # only what no identified developer signed
ignition-cli --kind daemon --json | jq '.items[].name'
ignition-cli vpn                  # name, label, program or app contains "vpn"
```

| Option | Does |
| --- | --- |
| `--all` | Apple's own items too (left out by default, as with Hide Apple) |
| `--kind KIND` | Only `agent`, `daemon`, `login`, `cron`, `hook`, `sysext` or `kext` |
| `--unsigned` | Only items not signed by Apple, the App Store or a developer Apple identified |
| `--args` | Show program arguments; off by default, because they can hold tokens |
| `-n`, `--top N` | How many rows (default all) |
| `--json` | JSON instead of a table |

Environment variables are never shown, as in the window.

### On Linux

`ignition-cli` also builds and runs on Linux, for a server you look at with
[Lookout](https://github.com/7ucardie/Lookout) or over ssh; the window stays macOS only. It lists:

- **Services** and **timers** of systemd that are enabled, the system's and your own (`systemctl
  list-unit-files` and `systemctl show`, which only read). Of a service's command only the program:
  never its arguments, and never the unit's environment.
- **Cron jobs**: your crontab, `/etc/crontab` and `/etc/cron.d`.
- **Autostart** entries of the desktop session (`~/.config/autostart`, `/etc/xdg/autostart`).

`--kind` takes `service`, `timer`, `autostart` or `cron`. Linux programs have no signature Ignition
can check, so "Signed by" says "not checked on Linux"; `--all` adds what the distribution itself
installed (units under `/usr/lib` or `/lib`), and `--unsigned` keeps what it did not.

```sh
cargo install --git https://github.com/7ucardie/Ignition --bin ignition-cli
```

Each release also has `ignition-cli` for Linux, x86-64 and arm64: `ignition-cli-<version>-linux-amd64.tar.gz` and `-arm64.tar.gz`, listed in `SHA256SUMS`.

## Build and run

```sh
cargo run --release                # everything that starts by itself
cargo run --release -- tailscale   # start with a search
```

Checks, as CI runs them on macOS:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The tests read the machine's real launchd and startup folders, so they only run on macOS. Successful CI
runs also store an ad-hoc signed Apple Silicon app under the workflow run's Artifacts. That build is not
notarized.

## Package and sign

`packaging/macos-app.sh` wraps the binary in `Ignition.app` with the icon and signs it ad hoc, or with
`SIGN_IDENTITY` set, with your Developer ID and the hardened runtime:

```sh
cargo build --release
sh packaging/macos-app.sh target/release/ignition 0.2.0 out
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" sh packaging/macos-app.sh target/release/ignition 0.2.0 out
```

## Part of the Patina suite

Ignition works on its own, and is one of the apps of the [Patina suite](https://7ucardie.github.io/Patina/):
Redline (processes), RustDU (disk), Hangar (AI coding projects), Ignition (startup items), Spare
(backups), Relay (network), Scout (what stands out), Lookout (other computers and clusters) and
Contain (acting, after asking). [Patina](https://github.com/7ucardie/Patina) runs them in one window,
with one menu bar and links from one app to another. In Ignition on its own, the Ignition menu › The Patina Suite… lists the
others, opens the ones you have installed and links to the download of the rest; inside Patina it is
not shown. The list is src/suite.rs, the same file in every app.

## Bills of materials

Every CI run stores what the build is made of under its Artifacts (`bom`): an SBOM and a CBOM (the
cryptography the crates and the system programs bring), CycloneDX 1.7, and the SBOM again in 1.6 for
tools that read no newer. They come from Patina's action, `.github/actions/bom`, pinned to a commit;
see [Patina's README](https://github.com/7ucardie/Patina#bills-of-materials). Releases attach them as `ignition-<version>.sbom.cdx.json` and so on, listed in `SHA256SUMS`.

## Layout

```
src/main.rs        the program: `ignition::run` with an optional search, or a Patina module
src/lib.rs         the library: `App`, `Link`, `run` and `serve_module`, for the Patina suite
src/cli.rs         `ignition-cli` (src/bin/ignition-cli.rs): options, the table and JSON
src/menu.rs        the menus as data, and the macOS menu bar built from them
src/module.rs      the Patina module protocol, copied verbatim from Patina
src/item.rs        one item, whatever it was found in, and when it starts in words
src/definition.rs  property lists: launchd job definitions, Info.plist, the raw view
src/launchd.rs     what launchctl says is loaded, running and disabled; disable and enable
src/btm.rs         the Login Items database as sfltool prints it
src/cron.rs        crontab lines and their schedule in words
src/extensions.rs  system extensions from systemextensionsctl
src/identity.rs    the app a program belongs to and its code signature
src/scan.rs        background thread: reads every source and builds the items
src/linux.rs       Linux: systemd units, cron and autostart entries as items
src/gui.rs         window: toolbar, table, inspector, the confirmation dialog; the module's `open`
tests/module.rs    the binary run as a Patina module
assets/            icon
packaging/         macOS .app script
```

A release can also be started from GitHub's Actions tab, on a phone too: Release › Run workflow, with the tag (it must match the version in Cargo.toml). Publishing `patina-ignition` to crates.io comes after, by hand, once the release has been tried: Publish › Run workflow publishes the commit of the release whose version is in Cargo.toml, and refuses when that release is not published yet. It needs the repository secret `CARGO_REGISTRY_TOKEN`.

**Where a download comes from.** Every file of a release, `SHA256SUMS` included, has a build attestation from GitHub: proof that this repository's Release workflow made it from the tagged commit. Check one with `gh attestation verify <file> -R 7ucardie/Ignition`. It does not replace Apple's signature: the release signs the app with a Developer ID and has Apple notarize it, with the six signing secrets named at the top of .github/workflows/release.yml; a release made without them would be signed ad hoc, and macOS would ask once before opening it.

## From crates.io

Published as `patina-ignition` when a release is made:

```sh
cargo install patina-ignition
```

It installs `ignition` and `ignition-cli`; the library is still called `ignition` in Rust code.
