//! Linux: what starts by itself there. systemd services and timers that are enabled (the system's
//! and this user's), cron (the user's crontab, /etc/crontab and /etc/cron.d) and XDG autostart
//! entries. Read with `systemctl list-unit-files` and `systemctl show`, which only read. Of a unit's
//! command only the program is kept: its arguments can hold tokens, and `systemctl show` would also
//! print the unit's environment, which is never asked for.

use crate::item::{Item, Kind, Scope, State, Triggers};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `systemctl list-unit-files --no-legend --plain`: name and state, for the enabled ones.
pub fn parse_unit_files(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (name, state) = (f.next()?, f.next()?);
            matches!(state, "enabled" | "enabled-runtime").then(|| name.to_string())
        })
        .collect()
}

/// `systemctl show <units> -p …`: blocks of `Key=value` lines, one block per unit.
pub fn parse_show(text: &str) -> Vec<HashMap<String, String>> {
    let mut out = Vec::new();
    let mut cur = HashMap::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            cur.insert(k.to_string(), v.to_string());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The program of `ExecStart={ path=/usr/bin/foo ; argv[]=/usr/bin/foo --token … ; … }`, and
/// nothing else of it.
pub fn exec_path(exec_start: &str) -> Option<String> {
    let at = exec_start.find("path=")? + "path=".len();
    let rest = &exec_start[at..];
    let end = rest.find([' ', ';']).unwrap_or(rest.len());
    let p = &rest[..end];
    (!p.is_empty()).then(|| p.to_string())
}

/// `TimersCalendar={ OnCalendar=daily ; next_elapse=… }` and `TimersMonotonic={ OnBootUSec=… }` in
/// a few words.
pub fn timer_words(calendar: &str, monotonic: &str) -> String {
    let mut words = Vec::new();
    for part in calendar.split('{').skip(1) {
        if let Some(v) = part
            .split(';')
            .next()
            .and_then(|p| p.trim().strip_prefix("OnCalendar="))
        {
            words.push(v.trim().to_string());
        }
    }
    for part in monotonic.split('{').skip(1) {
        if let Some((k, v)) = part
            .split(';')
            .next()
            .and_then(|p| p.trim().split_once('='))
        {
            let when = match k {
                "OnBootUSec" => "after boot",
                "OnStartupUSec" => "after start",
                "OnUnitActiveUSec" => "after each run",
                "OnUnitInactiveUSec" => "after it stopped",
                "OnActiveUSec" => "after activation",
                _ => continue,
            };
            words.push(format!("{} {when}", v.trim()));
        }
    }
    words.join(", ")
}

/// Where a unit file lives tells whose it is: the distribution's, the admin's, or this user's.
pub fn unit_scope(fragment: &str) -> Scope {
    if fragment.starts_with("/usr/lib/") || fragment.starts_with("/lib/") {
        Scope::System
    } else if fragment.contains("/.config/systemd/user/")
        || fragment.contains("/.local/share/systemd/user/")
    {
        Scope::You
    } else {
        Scope::AllUsers
    }
}

/// One unit as an item. `user` for units of this user's own systemd.
pub fn unit_item(show: &HashMap<String, String>, user: bool) -> Option<Item> {
    let id = show.get("Id")?.clone();
    let get = |k: &str| show.get(k).map(String::as_str).unwrap_or("");
    let fragment = get("FragmentPath");
    let timer = id.ends_with(".timer");
    let kind = if timer { Kind::Timer } else { Kind::Service };
    let scope = if user {
        Scope::You
    } else {
        unit_scope(fragment)
    };
    let mut item = Item::new(kind, scope, format!("{}:{id}", kind.label()), id.clone());
    item.label = id.clone();
    if !fragment.is_empty() {
        item.definition = Some(PathBuf::from(fragment));
    }
    if timer {
        let words = timer_words(get("TimersCalendar"), get("TimersMonotonic"));
        item = item.with_triggers(Triggers::fixed(if words.is_empty() {
            "on its timer"
        } else {
            &words
        }));
        let unit = get("Unit");
        if !unit.is_empty() {
            item.detail.push(("Starts".to_string(), unit.to_string()));
        }
        item.state = match get("ActiveState") {
            "active" => State::Loaded,
            _ => State::NotLoaded,
        };
    } else {
        item = item.with_triggers(Triggers::fixed(if user { "at login" } else { "at boot" }));
        item.program = exec_path(get("ExecStart"));
        item.sign_path = item.program.clone();
        let pid: i32 = get("MainPID").parse().unwrap_or(0);
        item.state = match (get("ActiveState"), pid) {
            ("active", p) if p > 0 => State::Running(p),
            ("active", _) => State::Loaded,
            ("failed", _) => State::Other("Failed".into()),
            _ => State::NotLoaded,
        };
        if let Some(p) = &item.program {
            item.missing = p.starts_with('/') && !Path::new(p).exists();
        }
    }
    let description = get("Description");
    if !description.is_empty() {
        item.detail
            .push(("Description".to_string(), description.to_string()));
    }
    Some(item)
}

/// An XDG autostart entry (`*.desktop`): what a desktop session opens at login.
pub fn autostart_item(file: &Path, text: &str, scope: Scope) -> Option<Item> {
    let mut name = None;
    let mut exec = None;
    let mut hidden = false;
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        match line.split_once('=') {
            Some(("Name", v)) if name.is_none() => name = Some(v.to_string()),
            Some(("Exec", v)) => exec = Some(v.to_string()),
            Some(("Hidden", v)) => hidden = v.trim() == "true",
            _ => {}
        }
    }
    let stem = file.file_stem()?.to_string_lossy().into_owned();
    let mut item = Item::new(
        Kind::Autostart,
        scope,
        format!("{}:{}", Kind::Autostart.label(), file.display()),
        name.unwrap_or(stem),
    )
    .with_triggers(Triggers::fixed("at login, in the desktop session"));
    item.definition = Some(file.to_path_buf());
    // Only the program: the rest of Exec= are its arguments.
    item.program = exec.and_then(|e| e.split_whitespace().next().map(String::from));
    item.sign_path = item.program.clone();
    item.state = if hidden { State::Disabled } else { State::On };
    item.disabled = hidden;
    Some(item)
}

/// Part of the distribution: its unit or program lives where only packages put things.
pub fn is_system(item: &Item) -> bool {
    let def = item
        .definition
        .as_deref()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let packaged = |p: &str| p.starts_with("/usr/") && !p.starts_with("/usr/local/");
    item.scope == Scope::System
        || def.starts_with("/etc/xdg/autostart/")
        || (item.kind == Kind::CronJob
            && def.starts_with("/etc/cron")
            && item.program.as_deref().is_some_and(packaged))
}

#[cfg(target_os = "linux")]
fn systemctl(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("systemctl")
        .args(args)
        .args(["--no-pager", "--no-legend", "--plain"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "linux")]
fn units(user: bool) -> Vec<Item> {
    let scope: &[&str] = if user { &["--user"] } else { &[] };
    let mut args = scope.to_vec();
    args.extend(["list-unit-files", "--type=service,timer"]);
    let Some(list) = systemctl(&args) else {
        return Vec::new();
    };
    let names = parse_unit_files(&list);
    if names.is_empty() {
        return Vec::new();
    }
    let mut args = scope.to_vec();
    args.push("show");
    args.extend(names.iter().map(String::as_str));
    for p in [
        "Id",
        "Description",
        "FragmentPath",
        "ExecStart",
        "MainPID",
        "ActiveState",
        "Unit",
        "TimersCalendar",
        "TimersMonotonic",
    ] {
        args.extend(["-p", p]);
    }
    systemctl(&args)
        .map(|t| {
            parse_show(&t)
                .iter()
                .filter_map(|s| unit_item(s, user))
                .collect()
        })
        .unwrap_or_default()
}

/// Everything that starts by itself on this Linux machine.
#[cfg(target_os = "linux")]
pub fn scan() -> Vec<Item> {
    let mut items = units(false);
    items.extend(units(true));
    let crontab = std::process::Command::new("crontab")
        .arg("-l")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    if let Some(text) = crontab {
        items.extend(crate::cron::crontab_items(&text, None));
    }
    let mut system_tabs = vec![PathBuf::from("/etc/crontab")];
    if let Ok(dir) = std::fs::read_dir("/etc/cron.d") {
        let mut more: Vec<PathBuf> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        more.sort();
        system_tabs.extend(more);
    }
    for tab in system_tabs {
        if let Ok(text) = std::fs::read_to_string(&tab) {
            items.extend(crate::cron::crontab_items(&text, Some(&tab)));
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    for (dir, scope) in [
        (home.join(".config/autostart"), Scope::You),
        (PathBuf::from("/etc/xdg/autostart"), Scope::AllUsers),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
            .collect();
        files.sort();
        for f in files {
            if let Ok(text) = std::fs::read_to_string(&f)
                && let Some(item) = autostart_item(&f, &text, scope)
            {
                items.push(item);
            }
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_unit_files_are_kept() {
        let text = "ssh.service enabled enabled\ncron.service enabled-runtime enabled\nfoo.service disabled enabled\nbar.timer enabled enabled\n";
        assert_eq!(
            parse_unit_files(text),
            vec!["ssh.service", "cron.service", "bar.timer"]
        );
    }

    #[test]
    fn a_service_keeps_its_program_and_never_its_arguments() {
        let show = "Id=agent.service\nDescription=Update agent\nFragmentPath=/etc/systemd/system/agent.service\nExecStart={ path=/opt/agent/bin/agent ; argv[]=/opt/agent/bin/agent --token SECRET ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }\nMainPID=812\nActiveState=active\n\nId=backup.timer\nFragmentPath=/usr/lib/systemd/system/backup.timer\nUnit=backup.service\nActiveState=active\nTimersCalendar={ OnCalendar=*-*-* 03:00:00 ; next_elapse=Sun 2026-12-13 03:00:00 UTC }\nTimersMonotonic={ OnBootUSec=15min ; next_elapse=0 }\n";
        let blocks = parse_show(show);
        assert_eq!(blocks.len(), 2);
        let svc = unit_item(&blocks[0], false).unwrap();
        assert_eq!(svc.kind, Kind::Service);
        assert_eq!(svc.scope, Scope::AllUsers);
        assert_eq!(svc.program.as_deref(), Some("/opt/agent/bin/agent"));
        assert!(svc.args.is_empty());
        assert!(!format!("{svc:?}").contains("SECRET"));
        assert_eq!(svc.state, State::Running(812));
        assert_eq!(svc.starts, "at boot");
        let timer = unit_item(&blocks[1], false).unwrap();
        assert_eq!((timer.kind, timer.scope), (Kind::Timer, Scope::System));
        assert_eq!(timer.starts, "*-*-* 03:00:00, 15min after boot");
        assert!(is_system(&timer) && !is_system(&svc));
        let user = unit_item(&blocks[0], true).unwrap();
        assert_eq!((user.scope, user.starts.as_str()), (Scope::You, "at login"));
        assert_eq!(exec_path("{ argv[]=x }"), None);
    }

    #[test]
    fn an_autostart_entry_keeps_its_program() {
        let text = "[Desktop Entry]\nType=Application\nName=Sync Helper\nExec=/home/me/.local/bin/sync --daemon --key abc\n[Desktop Action New]\nName=Other\n";
        let item = autostart_item(
            Path::new("/home/me/.config/autostart/sync.desktop"),
            text,
            Scope::You,
        )
        .unwrap();
        assert_eq!(item.name, "Sync Helper");
        assert_eq!(item.program.as_deref(), Some("/home/me/.local/bin/sync"));
        assert_eq!(item.state, State::On);
        let hidden = autostart_item(
            Path::new("/etc/xdg/autostart/x.desktop"),
            "[Desktop Entry]\nExec=x\nHidden=true\n",
            Scope::AllUsers,
        )
        .unwrap();
        assert_eq!(
            (hidden.name.as_str(), hidden.state.clone()),
            ("x", State::Disabled)
        );
        assert!(is_system(&hidden));
    }
}
