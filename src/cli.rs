//! `ignition-cli`: everything that starts by itself, on the command line, for a terminal or a script.
//! A table, or JSON with `--json`. It only reads: it never enables or disables anything.

#[cfg(target_os = "macos")]
use crate::gui::{is_apple, signer_label};
use crate::identity::Signature;
#[cfg(target_os = "macos")]
use crate::identity::Signer;
use crate::item::{Item, Kind};
use std::io::Write;
use std::process::ExitCode;

const HELP: &str = "\
ignition-cli: everything that starts by itself on this Mac

Usage: ignition-cli [options] [search]

Without an option it lists launch agents and daemons, login items, cron jobs, login hooks and
extensions that are not Apple's own, with their state, what starts them and who signed them.
A search keeps the items whose name, label, program or app contains it.

  --all            Apple's own items too
  --kind KIND      only agent, daemon, login, cron, hook, sysext or kext
  --unsigned       only items not signed by Apple, the App Store or an identified developer
  --args           show program arguments; off by default, they can hold tokens
  -n, --top N      how many rows (default 0: all)
  --json           JSON instead of a table
  -h, --help       this help
  -V, --version    the version

It only reads, and never shows a definition's environment variables.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opts {
    pub search: Option<String>,
    pub all: bool,
    pub kind: Option<Kind>,
    pub unsigned: bool,
    pub args: bool,
    /// 0 is every row.
    pub top: usize,
    pub json: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Opts),
    Help,
    Version,
}

pub fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut o = Opts {
        search: None,
        all: false,
        kind: None,
        unsigned: false,
        args: false,
        top: 0,
        json: false,
    };
    let mut it = args.iter();
    let mut only_search = false;
    while let Some(a) = it.next() {
        if only_search || !a.starts_with('-') || a == "-" {
            if o.search.replace(a.clone()).is_some() {
                return Err("give one search".into());
            }
            continue;
        }
        match a.as_str() {
            "--" => only_search = true,
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            "--all" => o.all = true,
            "--unsigned" => o.unsigned = true,
            "--args" => o.args = true,
            "--json" => o.json = true,
            "--kind" => o.kind = Some(kind(it.next().ok_or("--kind needs a kind")?)?),
            "-n" | "--top" => {
                let v = it.next().ok_or(format!("{a} needs a number"))?;
                o.top = v
                    .parse()
                    .map_err(|_| format!("{a} needs a number, not {v:?}"))?;
            }
            _ => match a.strip_prefix("--kind=") {
                Some(v) => o.kind = Some(kind(v)?),
                None => return Err(format!("unknown option {a}")),
            },
        }
    }
    Ok(Parsed::Run(o))
}

fn kind(v: &str) -> Result<Kind, String> {
    Ok(match v {
        "agent" => Kind::LaunchAgent,
        "daemon" => Kind::LaunchDaemon,
        "login" => Kind::LoginItem,
        "cron" => Kind::CronJob,
        "hook" => Kind::LoginHook,
        "sysext" => Kind::SystemExtension,
        "kext" => Kind::KernelExtension,
        "service" => Kind::Service,
        "timer" => Kind::Timer,
        "autostart" => Kind::Autostart,
        _ => {
            return Err(format!(
                "--kind is agent, daemon, login, cron, hook, sysext or kext (on Linux service, timer, autostart or cron), not {v:?}"
            ));
        }
    })
}

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse(&args) {
        Ok(Parsed::Run(o)) => o,
        Ok(Parsed::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Version) => {
            println!("ignition-cli {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("ignition-cli: {e}\nTry ignition-cli --help.");
            return ExitCode::from(2);
        }
    };
    let out = run(&opts);
    // A closed pipe (`| head`) is not an error worth a message.
    let _ = std::io::stdout().lock().write_all(out.as_bytes());
    ExitCode::SUCCESS
}

/// What the command line prints for these arguments, for a host that serves it from its own
/// process: the Patina suite's MCP server. Help and version are for a terminal and are refused.
pub fn output(args: &[String]) -> Result<String, String> {
    match parse(args)? {
        Parsed::Run(opts) => Ok(run(&opts)),
        Parsed::Help | Parsed::Version => Err("help and version are for the terminal".into()),
    }
}

fn run(opts: &Opts) -> String {
    #[cfg(target_os = "macos")]
    let items = crate::scan::scan().items;
    #[cfg(target_os = "linux")]
    let items = crate::linux::scan();
    let sigs = signatures(&items);
    let rows = select(&items, &sigs, opts);
    if opts.json {
        json(&rows, opts.args)
    } else {
        text(&rows, opts)
    }
}

/// `codesign` for every item that is not part of the sealed system, a few at a time: it takes tens
/// of milliseconds each.
#[cfg(target_os = "linux")]
fn signatures(items: &[Item]) -> Vec<Option<Signature>> {
    vec![None; items.len()]
}

#[cfg(target_os = "macos")]
fn signatures(items: &[Item]) -> Vec<Option<Signature>> {
    let mut out: Vec<Option<Signature>> = vec![None; items.len()];
    std::thread::scope(|s| {
        for chunk in out.chunks_mut(8).zip(items.chunks(8)) {
            s.spawn(move || {
                for (slot, item) in chunk.0.iter_mut().zip(chunk.1) {
                    if !item.in_system()
                        && let Some(path) = &item.sign_path
                    {
                        *slot = Some(crate::identity::signature(path));
                    }
                }
            });
        }
    });
    out
}

pub struct Row<'a> {
    pub item: &'a Item,
    pub sig: Option<&'a Signature>,
    pub apple: bool,
}

/// Filtered as asked, then yours first, then for all users, then the system's; by kind and name.
pub fn select<'a>(items: &'a [Item], sigs: &'a [Option<Signature>], o: &Opts) -> Vec<Row<'a>> {
    let needle = o.search.as_deref().map(str::to_lowercase);
    let mut rows: Vec<Row> = items
        .iter()
        .zip(sigs)
        .map(|(item, sig)| Row {
            item,
            sig: sig.as_ref(),
            apple: system_item(item, sig.as_ref()),
        })
        .filter(|r| o.all || !r.apple)
        .filter(|r| o.kind.is_none_or(|k| r.item.kind == k))
        .filter(|r| !o.unsigned || untrusted(r))
        .filter(|r| needle.as_deref().is_none_or(|n| matches(r.item, n)))
        .collect();
    rows.sort_by(|a, b| {
        (a.item.scope, a.item.kind, a.item.name.to_lowercase()).cmp(&(
            b.item.scope,
            b.item.kind,
            b.item.name.to_lowercase(),
        ))
    });
    if o.top > 0 {
        rows.truncate(o.top);
    }
    rows
}

/// Part of the operating system: Apple's on a Mac, the distribution's on Linux.
#[cfg(target_os = "macos")]
fn system_item(item: &Item, sig: Option<&Signature>) -> bool {
    is_apple(item, sig.map(|s| &s.signer))
}

#[cfg(target_os = "linux")]
fn system_item(item: &Item, _sig: Option<&Signature>) -> bool {
    crate::linux::is_system(item)
}

/// Not vouched for by Apple, the App Store or a developer Apple identified; a system item is.
/// Linux has no signatures to go by: what is not the distribution's own counts.
#[cfg(target_os = "linux")]
fn untrusted(r: &Row) -> bool {
    !r.apple
}

#[cfg(target_os = "macos")]
fn untrusted(r: &Row) -> bool {
    match r.sig.map(|s| &s.signer) {
        Some(Signer::Apple | Signer::AppStore | Signer::Developer(_)) => false,
        Some(_) => true,
        None => !r.item.in_system(),
    }
}

fn matches(item: &Item, needle: &str) -> bool {
    let mut hay = vec![item.name.as_str(), item.label.as_str()];
    if let Some(p) = &item.program {
        hay.push(p);
    }
    if let Some((name, _)) = &item.owner {
        hay.push(name);
    }
    hay.iter().any(|h| h.to_lowercase().contains(needle))
}

/// Linux programs carry no signature Ignition can check; saying so keeps "unsigned" for a Mac.
#[cfg(target_os = "linux")]
fn signed_by(_r: &Row) -> String {
    "not checked on Linux".into()
}

#[cfg(target_os = "macos")]
fn signed_by(r: &Row) -> String {
    match r.sig {
        Some(s) => signer_label(&s.signer),
        None if r.item.in_system() => "Apple".into(),
        None => String::new(),
    }
}

fn name_of(item: &Item) -> String {
    match &item.owner {
        Some((app, _)) => format!("{} (in {app})", item.name),
        None => item.name.clone(),
    }
}

pub fn text(rows: &[Row], o: &Opts) -> String {
    if rows.is_empty() {
        return "Nothing.\n".into();
    }
    let mut head = vec!["NAME", "KIND", "SCOPE", "STATE", "STARTS", "SIGNED BY"];
    if o.args {
        head.push("COMMAND");
    }
    let body: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let i = r.item;
            let mut state = i.state.short().to_string();
            if i.missing {
                state.push_str(", program missing");
            }
            let mut v = vec![
                name_of(i),
                i.kind.label().into(),
                i.scope.label().into(),
                state,
                i.starts.clone(),
                signed_by(r),
            ];
            if o.args {
                let mut cmd: Vec<&str> = i.program.iter().map(String::as_str).collect();
                cmd.extend(i.args.iter().map(String::as_str));
                v.push(cmd.join(" "));
            }
            v
        })
        .collect();
    let mut out = table(&head, &body);
    if !o.all {
        out.push_str("Apple's own items are left out; --all shows them.\n");
    }
    out
}

pub fn json(rows: &[Row], args: bool) -> String {
    let items: Vec<String> = rows
        .iter()
        .map(|r| {
            let i = r.item;
            let opt = |v: Option<&str>| v.map_or("null".to_string(), json_str);
            let mut s = format!(
                "{{\"id\":{},\"name\":{},\"label\":{},\"kind\":{},\"scope\":{},\"state\":{},\"state_detail\":{},\"disabled\":{},\"starts\":{},\"program\":{},\"definition\":{},\"app\":{},\"missing\":{},\"last_exit\":{},\"error\":{},\"signed_by\":{},\"team\":{},\"hardened\":{},\"apple\":{}",
                json_str(&i.id),
                json_str(&i.name),
                json_str(&i.label),
                json_str(i.kind.label()),
                json_str(i.scope.label()),
                json_str(i.state.short()),
                json_str(&i.state.long()),
                i.disabled,
                json_str(&i.starts),
                opt(i.program.as_deref()),
                opt(i.definition.as_ref().map(|d| d.to_string_lossy()).as_deref()),
                opt(i.owner.as_ref().map(|(name, _)| name.as_str())),
                i.missing,
                i.last_exit.map_or("null".into(), |e| e.to_string()),
                opt(i.error.as_deref()),
                json_str(&signed_by(r)),
                opt(r.sig.map(|s| s.team.as_str()).filter(|t| !t.is_empty())),
                r.sig.is_some_and(|s| s.hardened),
                r.apple
            );
            if args {
                let a: Vec<String> = i.args.iter().map(|a| json_str(a)).collect();
                s.push_str(&format!(",\"args\":[{}]", a.join(",")));
            }
            s.push('}');
            s
        })
        .collect();
    format!("{{\"items\":[{}]}}\n", items.join(","))
}

/// Columns padded to the widest cell, left-aligned.
fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let mut width: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (w, cell) in width.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (c, cell) in cells.iter().enumerate() {
            if c > 0 {
                s.push_str("  ");
            }
            s.push_str(cell);
            s.push_str(&" ".repeat(width[c] - cell.chars().count()));
        }
        s.truncate(s.trim_end().len());
        s.push('\n');
        s
    };
    let mut out = line(head.to_vec());
    for row in rows {
        out.push_str(&line(row.iter().map(String::as_str).collect()));
    }
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use crate::identity::Signer;
    #[cfg(target_os = "macos")]
    use crate::item::{Scope, State};
    #[cfg(target_os = "macos")]
    use std::path::PathBuf;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn opts(s: &str) -> Opts {
        match parse(&args(s)).unwrap() {
            Parsed::Run(o) => o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parses_options() {
        let o = opts("");
        assert!(!o.all && !o.unsigned && !o.args && !o.json && o.top == 0 && o.kind.is_none());
        let o = opts("--all --kind daemon --unsigned --args --json -n 3 vpn");
        assert!(o.all && o.unsigned && o.args && o.json);
        assert_eq!((o.kind, o.top), (Some(Kind::LaunchDaemon), 3));
        assert_eq!(o.search.as_deref(), Some("vpn"));
        assert_eq!(opts("--kind=kext").kind, Some(Kind::KernelExtension));
        assert_eq!(opts("-- --all").search.as_deref(), Some("--all"));
        assert_eq!(parse(&args("--help")).unwrap(), Parsed::Help);
        for bad in ["a b", "--kind", "--kind boot", "-n", "-n x", "--disable"] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        assert!(output(&args("--version")).is_err());
    }

    #[cfg(target_os = "macos")]
    fn item(kind: Kind, scope: Scope, name: &str, def: &str, program: &str) -> Item {
        let mut i = Item::new(kind, scope, def.into(), name.into());
        i.label = name.into();
        i.definition = Some(PathBuf::from(def));
        i.program = Some(program.into());
        i.sign_path = Some(program.into());
        i.args = vec!["--token=secret".into()];
        i.starts = "at login".into();
        i
    }

    #[cfg(target_os = "macos")]
    fn sig(signer: Signer) -> Option<Signature> {
        Some(Signature {
            signer,
            identifier: String::new(),
            team: "TEAM123".into(),
            hardened: true,
        })
    }

    #[cfg(target_os = "macos")]
    fn fixture() -> (Vec<Item>, Vec<Option<Signature>>) {
        let mut running = item(
            Kind::LaunchAgent,
            Scope::You,
            "com.acme.sync",
            "/Users/me/Library/LaunchAgents/com.acme.sync.plist",
            "/Applications/Acme.app/Contents/MacOS/sync",
        );
        running.state = State::Running(412);
        let mut odd = item(
            Kind::LaunchAgent,
            Scope::You,
            "com.update.agent",
            "/Users/me/Library/LaunchAgents/com.update.agent.plist",
            "/Users/me/.local/bin/updater",
        );
        odd.missing = true;
        let daemon = item(
            Kind::LaunchDaemon,
            Scope::AllUsers,
            "com.example.vpn.helper",
            "/Library/LaunchDaemons/com.example.vpn.helper.plist",
            "/Library/PrivilegedHelperTools/vpn",
        );
        let mut sys = item(
            Kind::LaunchDaemon,
            Scope::System,
            "com.apple.example",
            "/System/Library/LaunchDaemons/com.apple.example.plist",
            "/usr/libexec/example",
        );
        sys.sign_path = None;
        (
            vec![sys, daemon, odd, running],
            vec![
                None,
                sig(Signer::Developer("Example Ltd (TEAM123)".into())),
                sig(Signer::Unsigned),
                sig(Signer::Developer("Acme Inc. (ACME)".into())),
            ],
        )
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selects_like_the_window() {
        let (items, sigs) = fixture();
        let names = |o: &Opts| -> Vec<String> {
            select(&items, &sigs, o)
                .iter()
                .map(|r| r.item.name.clone())
                .collect()
        };
        assert_eq!(
            names(&opts("")),
            [
                "com.acme.sync",
                "com.update.agent",
                "com.example.vpn.helper"
            ]
        );
        assert_eq!(names(&opts("--all")).len(), 4);
        assert_eq!(names(&opts("--unsigned")), ["com.update.agent"]);
        assert_eq!(names(&opts("--kind daemon")), ["com.example.vpn.helper"]);
        assert_eq!(names(&opts("ACME")), ["com.acme.sync"]);
        assert_eq!(names(&opts("-n 1")), ["com.acme.sync"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn text_and_json_without_arguments_by_default() {
        let (items, sigs) = fixture();
        let o = opts("");
        let rows = select(&items, &sigs, &o);
        let t = text(&rows, &o);
        assert!(t.starts_with("NAME"), "{t}");
        assert!(
            t.contains("com.update.agent") && t.contains("program missing"),
            "{t}"
        );
        assert!(t.contains("Running") && t.contains("unsigned"), "{t}");
        assert!(t.ends_with("--all shows them.\n"));
        assert!(!t.contains("secret"));
        let o = opts("--args");
        assert!(text(&select(&items, &sigs, &o), &o).contains("--token=secret"));
        let j = json(&rows, false);
        assert!(j.starts_with("{\"items\":[{\"id\":"), "{j}");
        assert!(j.contains("\"signed_by\":\"unsigned\""));
        assert!(j.contains("\"team\":\"TEAM123\""));
        assert!(j.contains("\"missing\":true"));
        assert!(!j.contains("secret"));
        assert!(json(&rows, true).contains("\"args\":[\"--token=secret\"]"));
        assert_eq!(text(&[], &o), "Nothing.\n");
    }

    /// Reads this Mac's real launchd folders.
    #[cfg(target_os = "macos")]
    #[test]
    fn lists_this_mac() {
        let j = output(&args("--json --all --kind daemon")).unwrap();
        assert!(j.starts_with("{\"items\":["), "{j}");
        assert!(
            j.contains("\"scope\":\"System\""),
            "no system daemon in {j}"
        );
    }

    /// Reads this machine's systemd, cron and autostart folders; a container may have none.
    #[cfg(target_os = "linux")]
    #[test]
    fn lists_this_linux_machine() {
        let j = output(&args("--json --all")).unwrap();
        assert!(j.starts_with("{\"items\":["), "{j}");
        assert!(!j.contains("\"signed_by\":\"\""), "{j}");
    }
}
