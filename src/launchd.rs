//! What launchd says about its jobs right now, and the one call that changes anything.

use std::collections::HashMap;
use std::process::{Command, Stdio};

const LAUNCHCTL: &str = "/bin/launchctl";

/// A job launchd has loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Job {
    /// None while it is not running.
    pub pid: Option<i32>,
    pub last_exit: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launchd {
    /// The jobs of this user's session, by label.
    pub user: HashMap<String, Job>,
    /// The jobs of the system domain: the daemons.
    pub system: HashMap<String, Job>,
    /// true is disabled. A label that is not listed follows its plist.
    pub user_disabled: HashMap<String, bool>,
    pub system_disabled: HashMap<String, bool>,
}

/// `launchctl list`: a header, then pid or "-", last exit status, label, separated by tabs.
pub fn parse_list(out: &str) -> HashMap<String, Job> {
    out.lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let (pid, status, label) = (cols.next()?, cols.next()?, cols.next()?.trim());
            if label.is_empty() || label == "Label" {
                return None;
            }
            let job = Job {
                pid: pid.trim().parse().ok().filter(|&p| p > 0),
                last_exit: status.trim().parse().ok(),
            };
            Some((label.to_string(), job))
        })
        .collect()
}

/// `launchctl print-disabled <domain>`: `"label" => disabled` or `=> enabled`; before
/// macOS 13 `=> true` (disabled) or `=> false`.
pub fn parse_disabled(out: &str) -> HashMap<String, bool> {
    out.lines()
        .filter_map(|line| {
            let (label, state) = line.trim().split_once("=>")?;
            let label = label.trim().trim_matches('"');
            let disabled = match state.trim() {
                "disabled" | "true" => true,
                "enabled" | "false" => false,
                _ => return None,
            };
            (!label.is_empty()).then(|| (label.to_string(), disabled))
        })
        .collect()
}

/// The `services = { … }` block of `launchctl print <domain>`: pid (0 while it is not
/// running), a status column, label.
pub fn parse_print_services(out: &str) -> HashMap<String, Job> {
    let mut jobs = HashMap::new();
    let mut inside = false;
    for line in out.lines() {
        let line = line.trim();
        if !inside {
            // "attractive services" and "disabled services" are other blocks.
            inside = line == "services = {";
            continue;
        }
        if line == "}" {
            break;
        }
        let mut cols = line.split_whitespace();
        let (Some(pid), Some(_status), Some(label)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let Ok(pid) = pid.parse::<i32>() else {
            continue;
        };
        jobs.insert(
            label.to_string(),
            Job {
                pid: (pid > 0).then_some(pid),
                last_exit: None,
            },
        );
    }
    jobs
}

fn run(args: &[&str]) -> Option<String> {
    let out = Command::new(LAUNCHCTL)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn my_uid() -> u32 {
    // SAFETY: getuid takes nothing and cannot fail.
    unsafe { libc::getuid() }
}

/// Runs launchctl four times; a few milliseconds each, but not for the UI thread. What
/// launchd refuses to tell (the system domain, on some versions, without root) stays empty.
pub fn read() -> Launchd {
    let text = |args: &[&str]| run(args).unwrap_or_default();
    Launchd {
        user: parse_list(&text(&["list"])),
        system: parse_print_services(&text(&["print", "system"])),
        user_disabled: parse_disabled(&text(&["print-disabled", &format!("gui/{}", my_uid())])),
        system_disabled: parse_disabled(&text(&["print-disabled", "system"])),
    }
}

/// The arguments for launchctl to switch a job of this user's session on or off.
pub fn toggle_command(uid: u32, label: &str, enabled: bool) -> Result<[String; 2], String> {
    // The label becomes part of a service target, where a slash separates the parts.
    if label.is_empty() || label.contains('/') || label.chars().any(char::is_whitespace) {
        return Err(format!("\"{label}\" is not a label launchctl can be given"));
    }
    let verb = if enabled { "enable" } else { "disable" };
    Ok([verb.to_string(), format!("gui/{uid}/{label}")])
}

/// The one call in Ignition that changes anything: `launchctl disable` or `enable` for a
/// job in this user's own session. launchd records the choice and follows it from the next
/// login on; the job is not stopped, and no file is modified or deleted.
pub fn set_enabled(label: &str, enabled: bool) -> Result<(), String> {
    let args = toggle_command(my_uid(), label, enabled)?;
    let out = Command::new(LAUNCHCTL)
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if said.is_empty() {
            format!("launchctl {} failed", args[0])
        } else {
            said
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list() {
        let jobs = parse_list(
            "PID\tStatus\tLabel\n-\t0\tcom.example.idle\n2116\t0\tcom.example.running\n-\t78\tcom.example.failed\n-\t-9\tcom.example.killed\n\nnot a row\n",
        );
        assert_eq!(jobs.len(), 4);
        assert_eq!(
            jobs["com.example.idle"],
            Job {
                pid: None,
                last_exit: Some(0)
            }
        );
        assert_eq!(jobs["com.example.running"].pid, Some(2116));
        assert_eq!(jobs["com.example.failed"].last_exit, Some(78));
        assert_eq!(jobs["com.example.killed"].last_exit, Some(-9));
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn disabled() {
        let now = parse_disabled(
            "\n\tdisabled services = {\n\t\t\"com.example.helper\" => enabled\n\t\t\"com.example.off\" => disabled\n\t}\n",
        );
        assert_eq!(now.len(), 2);
        assert!(!now["com.example.helper"] && now["com.example.off"]);
        let before = parse_disabled(
            "\tdisabled services = {\n\t\t\"com.example.off\" => true\n\t\t\"com.example.on\" => false\n\t}\n\tlogin item associations = {\n\t\t\"x\" => 12AB\n\t}\n",
        );
        assert_eq!(before.len(), 2);
        assert!(before["com.example.off"] && !before["com.example.on"]);
        assert!(parse_disabled("Could not find domain for system\n").is_empty());
    }

    #[test]
    fn print_services() {
        let jobs = parse_print_services(
            "system\n\ttype = system\n\tservices = {\n\t\t       0      - \tcom.example.idle\n\t\t   34438      - \tcom.example.running\n\t\t       0   (pe) \tcom.example.pended\n\t}\n\n\tattractive services = {\n\t\t       0      - \tcom.example.not-this-block\n\t}\n\tdisabled services = {\n\t\t\"com.example.off\" => disabled\n\t}\n",
        );
        assert_eq!(jobs.len(), 3);
        assert_eq!(jobs["com.example.idle"].pid, None);
        assert_eq!(jobs["com.example.running"].pid, Some(34438));
        assert!(jobs.contains_key("com.example.pended"));
        assert!(parse_print_services("Could not find domain\n").is_empty());
    }

    #[test]
    fn the_command_that_switches_a_job() {
        assert_eq!(
            toggle_command(501, "com.example.agent", false).unwrap(),
            ["disable", "gui/501/com.example.agent"]
        );
        assert_eq!(
            toggle_command(501, "com.example.agent", true).unwrap()[0],
            "enable"
        );
        assert!(toggle_command(501, "", false).is_err());
        assert!(toggle_command(501, "system/com.example", false).is_err());
        assert!(toggle_command(501, "a b", false).is_err());
    }

    #[test]
    fn this_machine_answers() {
        let launchd = read();
        // Every login session runs jobs.
        assert!(!launchd.user.is_empty());
        assert!(launchd.user.keys().all(|label| !label.is_empty()));
    }
}
