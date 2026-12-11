//! The background-items database behind System Settings › General › Login Items &
//! Extensions, as `sfltool dumpbtm` prints it: which of the items apps registered are on.

use crate::item::Kind;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    /// Whose list it is in: a user, 0 for root, -2 for every user.
    pub uid: i64,
    pub name: String,
    pub developer: String,
    pub team: String,
    /// "login item", "agent", "daemon", "legacy agent", "app", "developer" and others.
    pub kind: String,
    pub enabled: bool,
    /// Not blocked by an administrator or a profile.
    pub allowed: bool,
    /// The launchd label or bundle identifier, without the type number in front.
    pub identifier: String,
    pub bundle_id: String,
    /// The plist or bundle, with a path inside an app joined to that app's path.
    pub path: Option<String>,
}

impl Record {
    pub fn on(&self) -> bool {
        self.enabled && self.allowed
    }
}

#[derive(Default)]
struct Raw {
    record: Record,
    identifier: String,
    url: String,
    parent: String,
}

/// Records are blocks of `Key: value` lines under ` #N:`, in a section per user.
pub fn parse(out: &str) -> Vec<Record> {
    let mut raws: Vec<Raw> = Vec::new();
    let mut uid = 0i64;
    let mut open = false;
    for line in out.lines() {
        let text = line.trim();
        if let Some(rest) = text.strip_prefix("Records for UID ") {
            uid = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            open = false;
            continue;
        }
        // " #3:" opens a record; "    #1: 16.example" lists what a developer entry holds.
        if let Some(n) = text.strip_prefix('#').and_then(|t| t.strip_suffix(':'))
            && n.chars().all(|c| c.is_ascii_digit())
        {
            raws.push(Raw {
                record: Record {
                    uid,
                    ..Record::default()
                },
                ..Raw::default()
            });
            open = true;
            continue;
        }
        let Some(raw) = raws.last_mut().filter(|_| open) else {
            continue;
        };
        let Some((key, value)) = text.split_once(':') else {
            continue;
        };
        let value = match value.trim() {
            "(null)" => "",
            other => other,
        };
        match key.trim() {
            "Name" => raw.record.name = value.to_string(),
            "Developer Name" => raw.record.developer = value.to_string(),
            "Team Identifier" => raw.record.team = value.to_string(),
            // "login item (0x4)"
            "Type" => {
                raw.record.kind = value
                    .rsplit_once(" (0x")
                    .map_or(value, |(kind, _)| kind)
                    .to_string();
            }
            // "[enabled, allowed, notified] (0xb)"
            "Disposition" => {
                let flags: Vec<&str> = value
                    .trim_start_matches('[')
                    .split(']')
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .map(str::trim)
                    .collect();
                raw.record.enabled = flags.contains(&"enabled");
                raw.record.allowed = !flags.contains(&"disallowed");
            }
            "Identifier" => {
                raw.identifier = value.to_string();
                raw.record.identifier = strip_type(value).to_string();
            }
            "URL" => raw.url = plain_path(value),
            "Bundle Identifier" => raw.record.bundle_id = value.to_string(),
            "Parent Identifier" => raw.parent = value.to_string(),
            _ => {}
        }
    }
    let paths: Vec<Option<String>> = raws
        .iter()
        .map(|raw| {
            if raw.url.starts_with('/') {
                return Some(raw.url.clone());
            }
            if raw.url.is_empty() {
                return None;
            }
            // "Contents/Library/LoginItems/Helper.app" is inside the app that registered it.
            raws.iter()
                .find(|p| {
                    p.record.uid == raw.record.uid
                        && p.identifier == raw.parent
                        && p.url.starts_with('/')
                })
                .map(|p| format!("{}/{}", p.url, raw.url))
        })
        .collect();
    raws.into_iter()
        .zip(paths)
        .map(|(raw, path)| Record { path, ..raw.record })
        .collect()
}

/// "16.com.example.daemon" is type 16 and the label com.example.daemon.
fn strip_type(identifier: &str) -> &str {
    match identifier.split_once('.') {
        Some((n, rest)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => identifier,
    }
}

/// Some versions print file URLs.
fn plain_path(url: &str) -> String {
    let path = url.strip_prefix("file://").unwrap_or(url);
    let path = path.replace("%20", " ");
    if path.len() > 1 {
        path.trim_end_matches('/').to_string()
    } else {
        path
    }
}

/// Whether Login Items has this item switched on; None when the database does not list it.
/// The current user's own list is asked first.
pub fn lookup(records: &[Record], uid: u32, kind: Kind, label: &str, path: &str) -> Option<bool> {
    let wanted = |r: &&Record| {
        let kind_fits = match kind {
            Kind::LaunchAgent => r.kind.ends_with("agent"),
            Kind::LaunchDaemon => r.kind.ends_with("daemon"),
            Kind::LoginItem => r.kind == "login item",
            _ => false,
        };
        kind_fits
            && ((!label.is_empty() && (r.identifier == label || r.bundle_id == label))
                || r.path.as_deref() == Some(path))
    };
    records
        .iter()
        .filter(wanted)
        .find(|r| r.uid == i64::from(uid))
        .or_else(|| records.iter().find(wanted))
        .map(Record::on)
}

/// The database, when Ignition runs as root. Not tried otherwise: for another user `sfltool`
/// refuses or, depending on the version of macOS, asks for an administrator's password, and
/// Ignition never asks for one.
pub fn read() -> Option<Vec<Record>> {
    if crate::launchd::my_uid() != 0 {
        return None;
    }
    let out = Command::new("/usr/bin/sfltool")
        .arg("dumpbtm")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let records = parse(&String::from_utf8_lossy(&out.stdout));
    (out.status.success() && !records.is_empty()).then_some(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The layout of `sfltool dumpbtm` on macOS 27, with invented names.
    const DUMP: &str = "========================
 Records for UID -2 : FFFFEEEE-DDDD-CCCC-BBBB-AAAAFFFFFFFE
========================

 ServiceManagement migrated: true
 LaunchServices registered: false

 Items:

 #1:
                 UUID: 00000000-0000-0000-0000-000000000001
                 Name: (null)
       Developer Name: (null)
                 Type: developer (0x20)
                Flags: [  ] (0)
          Disposition: [disabled, allowed, not notified] (0x2)
           Identifier: Unknown Developer
                  URL: (null)
           Generation: 0
  Embedded Item Identifiers:
    #1: 16.org.example.vpnd

 #2:
                 UUID: 00000000-0000-0000-0000-000000000002
                 Name: vpnd
       Developer Name: (null)
                 Type: legacy daemon (0x10010)
                Flags: [ legacy ] (0x1)
          Disposition: [enabled, allowed, notified] (0xb)
           Identifier: 16.org.example.vpnd
                  URL: /Library/LaunchDaemons/org.example.vpnd.plist
      Executable Path: /opt/example/bin/vpnd
           Generation: 50
             Last Use: 2026-12-11 19:18:41+01:00
    Parent Identifier: Unknown Developer

========================
 Records for UID 501 : 00000000-1111-2222-3333-444444444444
========================

 ServiceManagement migrated: true
 LaunchServices registered: true

 Items:

 #1:
                 UUID: 00000000-0000-0000-0000-000000000003
                 Name: Example
       Developer Name: Example Inc.
      Team Identifier: ABCDE12345
                 Type: app (0x2)
                Flags: [  ] (0)
          Disposition: [disabled, allowed, not notified] (0x2)
           Identifier: 2.com.example.app
                  URL: file:///Applications/Example%20App.app/
           Generation: 54
    Bundle Identifier: com.example.app
             Last Use: 2026-12-11 16:06:58+01:00

 #2:
                 UUID: 00000000-0000-0000-0000-000000000004
                 Name: Example Helper
       Developer Name: Example Inc.
      Team Identifier: ABCDE12345
                 Type: login item (0x4)
                Flags: [ sandboxed ] (0x40)
          Disposition: [enabled, allowed, notified] (0xb)
           Identifier: 4.ABCDE12345.com.example.helper
                  URL: Contents/Library/LoginItems/Example Helper.app
           Generation: 3
    Bundle Identifier: ABCDE12345.com.example.helper
    Parent Identifier: 2.com.example.app

 #3:
                 UUID: 00000000-0000-0000-0000-000000000005
                 Name: Updater
       Developer Name: (null)
      Team Identifier: ABCDE12345
                 Type: agent (0x8)
                Flags: [  ] (0)
          Disposition: [disabled, allowed, notified] (0xa)
           Identifier: 8.com.example.updater
                  URL: Contents/Library/LaunchAgents/com.example.updater.plist
      Executable Path: Contents/MacOS/updater
           Generation: 17
    Parent Identifier: 2.com.example.app

 #4:
                 UUID: 00000000-0000-0000-0000-000000000006
                 Name: blocked
       Developer Name: (null)
                 Type: legacy agent (0x10008)
                Flags: [ legacy ] (0x1)
          Disposition: [enabled, disallowed, notified] (0x9)
           Identifier: 8.local.blocked
                  URL: /Users/me/Library/LaunchAgents/local.blocked.plist
      Executable Path: /opt/x/blocked
           Generation: 2
    Parent Identifier: Unknown Developer

";

    #[test]
    fn records() {
        let records = parse(DUMP);
        assert_eq!(records.len(), 6);
        let daemon = &records[1];
        assert_eq!(daemon.uid, -2);
        assert_eq!(daemon.kind, "legacy daemon");
        assert_eq!(daemon.identifier, "org.example.vpnd");
        assert_eq!(
            daemon.path.as_deref(),
            Some("/Library/LaunchDaemons/org.example.vpnd.plist")
        );
        assert!(daemon.on());
        // The developer entry has no name, no path, and its identifier is not a label.
        assert_eq!(records[0].identifier, "Unknown Developer");
        assert_eq!((records[0].name.as_str(), &records[0].path), ("", &None));

        let app = &records[2];
        assert_eq!((app.uid, app.kind.as_str()), (501, "app"));
        assert_eq!(app.path.as_deref(), Some("/Applications/Example App.app"));
        let helper = &records[3];
        assert_eq!(helper.developer, "Example Inc.");
        assert_eq!(helper.team, "ABCDE12345");
        assert_eq!(helper.bundle_id, "ABCDE12345.com.example.helper");
        assert_eq!(
            helper.path.as_deref(),
            Some("/Applications/Example App.app/Contents/Library/LoginItems/Example Helper.app")
        );
        assert!(helper.enabled && helper.allowed);
        assert!(!records[4].enabled);
        assert!(records[5].enabled && !records[5].allowed && !records[5].on());
    }

    #[test]
    fn what_login_items_says_about_an_item() {
        let records = parse(DUMP);
        let ask = |kind, label, path| lookup(&records, 501, kind, label, path);
        assert_eq!(ask(Kind::LaunchDaemon, "org.example.vpnd", ""), Some(true));
        assert_eq!(
            ask(Kind::LaunchAgent, "com.example.updater", ""),
            Some(false)
        );
        assert_eq!(ask(Kind::LaunchAgent, "local.blocked", ""), Some(false));
        // A login item is found by its bundle identifier or by where it is.
        assert_eq!(
            ask(Kind::LoginItem, "ABCDE12345.com.example.helper", ""),
            Some(true)
        );
        assert_eq!(
            ask(
                Kind::LoginItem,
                "",
                "/Applications/Example App.app/Contents/Library/LoginItems/Example Helper.app"
            ),
            Some(true)
        );
        assert_eq!(ask(Kind::LaunchAgent, "com.example.unknown", ""), None);
        // The same label as another kind is another item.
        assert_eq!(ask(Kind::LaunchAgent, "org.example.vpnd", ""), None);
        assert_eq!(ask(Kind::CronJob, "org.example.vpnd", ""), None);
    }

    #[test]
    fn nothing_to_parse() {
        assert!(parse("").is_empty());
        assert!(parse("sfltool: this command requires root privileges\n").is_empty());
    }
}
