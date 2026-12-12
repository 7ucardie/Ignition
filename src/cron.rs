//! Crontab lines and their schedule in words.

use crate::item::{Calendar, Item, Kind, Scope, State, Triggers, calendar_words};
use std::path::Path;

#[derive(Debug, PartialEq)]
pub struct Job {
    /// The line as written.
    pub line: String,
    /// "daily at 03:15".
    pub schedule: String,
    /// The user column of a system crontab.
    pub user: Option<String>,
    pub command: String,
}

/// A line that is neither a comment, a variable nor a job cron would accept.
#[derive(Debug, PartialEq)]
pub struct BadLine {
    pub line: String,
    pub error: String,
}

/// One entry per job line. Comments, blank lines and variable assignments are skipped: a
/// variable is environment, which is never read. `system` is /etc/crontab, whose lines name
/// the user to run as.
pub fn parse_crontab(text: &str, system: bool) -> Vec<Result<Job, BadLine>> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !is_assignment(line))
        .map(|line| {
            parse_line(line, system).map_err(|error| BadLine {
                line: line.to_string(),
                error: error.to_string(),
            })
        })
        .collect()
}

/// `MAILTO=""`, `PATH = /usr/bin`.
fn is_assignment(line: &str) -> bool {
    line.split_once('=').is_some_and(|(name, _)| {
        let name = name.trim();
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn parse_line(line: &str, system: bool) -> Result<Job, &'static str> {
    let (schedule, rest) = if let Some(nick) = line.strip_prefix('@') {
        let (nick, rest) = nick.split_once(char::is_whitespace).unwrap_or((nick, ""));
        let words = match nick {
            "reboot" => "at boot",
            "hourly" => "hourly at :00",
            "daily" | "midnight" => "daily at 00:00",
            "weekly" => "Sundays at 00:00",
            "monthly" => "monthly on day 1 at 00:00",
            "yearly" | "annually" => "yearly on Jan 1 at 00:00",
            _ => return Err("unknown @ schedule"),
        };
        (words.to_string(), rest)
    } else {
        let mut fields = [""; 5];
        let mut rest = line;
        for field in &mut fields {
            let (head, tail) = rest
                .split_once(char::is_whitespace)
                .ok_or("fewer than five time fields and a command")?;
            (*field, rest) = (head, tail.trim_start());
        }
        if !fields.iter().all(|f| is_time_field(f)) {
            return Err("a time field is not a number, range, list, step or name");
        }
        (schedule_words(fields), rest)
    };
    let rest = rest.trim();
    let (user, command) = if system {
        let (user, command) = rest
            .split_once(char::is_whitespace)
            .ok_or("no user and command after the schedule")?;
        (Some(user.to_string()), command.trim())
    } else {
        (None, rest)
    };
    if command.is_empty() {
        return Err("no command after the schedule");
    }
    Ok(Job {
        line: line.to_string(),
        schedule,
        user,
        command: command.to_string(),
    })
}

fn is_time_field(field: &str) -> bool {
    const NAMES: [&str; 19] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec", "sun",
        "mon", "tue", "wed", "thu", "fri", "sat",
    ];
    field.split([',', '/', '-']).all(|part| {
        part == "*"
            || (!part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
            || NAMES.contains(&part.to_ascii_lowercase().as_str())
    })
}

/// Minute, hour, day of month, month, day of week.
fn schedule_words(f: [&str; 5]) -> String {
    let step = |field: &str| field.strip_prefix("*/")?.parse::<u32>().ok();
    if f[1..] == ["*"; 4] {
        match step(f[0]) {
            Some(1) => return "every minute".to_string(),
            Some(n) => return format!("every {n} min"),
            None => {}
        }
    }
    if f[2..] == ["*"; 3]
        && let (Some(n), Ok(m)) = (step(f[1]), f[0].parse::<u32>())
    {
        return format!("every {n} h at :{m:02}");
    }
    // Single values or "every" in each field read as a calendar entry does.
    let one = |field: &str, names: &[&str]| -> Result<Option<u32>, ()> {
        if field == "*" {
            return Ok(None);
        }
        if let Ok(n) = field.parse() {
            return Ok(Some(n));
        }
        let lower = field.to_ascii_lowercase();
        names
            .iter()
            .position(|name| *name == lower)
            .map(|i| Some(i as u32))
            .ok_or(())
    };
    const MONTHS: [&str; 13] = [
        "", "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    if let (Ok(minute), Ok(hour), Ok(day), Ok(month), Ok(weekday)) = (
        one(f[0], &[]),
        one(f[1], &[]),
        one(f[2], &[]),
        one(f[3], &MONTHS),
        one(f[4], &DAYS),
    ) {
        return calendar_words(&Calendar {
            minute,
            hour,
            day,
            weekday,
            month,
        });
    }
    // Ranges, lists and steps elsewhere: the fields say it best.
    format!("on schedule {}", f.join(" "))
}

/// The program a command starts, when it names one by its full path.
pub fn program(command: &str) -> Option<String> {
    let first = command.split_whitespace().next()?;
    first.starts_with('/').then(|| first.to_string())
}

/// The jobs of a crontab: this user's own, or with `file` the system's, whose lines name
/// the user to run as.
pub fn crontab_items(text: &str, file: Option<&Path>) -> Vec<Item> {
    let scope = if file.is_some() {
        Scope::AllUsers
    } else {
        Scope::You
    };
    let place = file.map_or("yours".to_string(), |f| f.display().to_string());
    parse_crontab(text, file.is_some())
        .into_iter()
        .enumerate()
        .map(|(n, parsed)| {
            let id = format!("{}:{place}:{n}", Kind::CronJob.label());
            let mut item = match parsed {
                Ok(job) => {
                    let mut item = Item::new(Kind::CronJob, scope, id, job.command.clone())
                        .with_triggers(Triggers::fixed(&job.schedule));
                    item.program = program(&job.command);
                    item.sign_path = item.program.clone();
                    item.state = State::Scheduled;
                    item.detail.push(("Command".to_string(), job.command));
                    if let Some(user) = job.user {
                        item.detail.push(("Runs as".to_string(), user));
                    }
                    item.raw = job.line;
                    item
                }
                Err(bad) => {
                    let mut item = Item::new(Kind::CronJob, scope, id, bad.line.clone());
                    item.state = State::Broken;
                    item.error = Some(bad.error);
                    item.raw = bad.line;
                    item
                }
            };
            match file {
                Some(file) => item.definition = Some(file.to_path_buf()),
                // It is kept where only root can read it; `crontab -e` edits it.
                None => item.detail.push((
                    "Defined in".to_string(),
                    "your crontab (crontab -l)".to_string(),
                )),
            }
            item
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(line: &str) -> String {
        match &parse_crontab(line, false)[..] {
            [Ok(job)] => job.schedule.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_user_crontab() {
        let jobs = parse_crontab(
            "# backups\nMAILTO=\"\"\nPATH = /usr/bin:/bin\n\n15 3 * * * /usr/local/bin/backup --all\n  */5 * * * *   echo hi > /tmp/x\n@reboot /opt/x/start\n",
            false,
        );
        assert_eq!(jobs.len(), 3);
        let first = jobs[0].as_ref().unwrap();
        assert_eq!(first.schedule, "daily at 03:15");
        assert_eq!(first.command, "/usr/local/bin/backup --all");
        assert_eq!(first.line, "15 3 * * * /usr/local/bin/backup --all");
        assert_eq!(first.user, None);
        let second = jobs[1].as_ref().unwrap();
        assert_eq!(second.schedule, "every 5 min");
        assert_eq!(second.command, "echo hi > /tmp/x");
        let third = jobs[2].as_ref().unwrap();
        assert_eq!(third.schedule, "at boot");
        assert_eq!(third.command, "/opt/x/start");
        assert!(parse_crontab("", false).is_empty());
        assert!(parse_crontab("# only a comment\nSHELL=/bin/sh\n", false).is_empty());
    }

    #[test]
    fn a_system_crontab_names_the_user() {
        let jobs = parse_crontab("0 4 * * 1\troot\tperiodic weekly\n", true);
        let job = jobs[0].as_ref().unwrap();
        assert_eq!(job.user.as_deref(), Some("root"));
        assert_eq!(job.command, "periodic weekly");
        assert_eq!(job.schedule, "Mondays at 04:00");
        assert!(parse_crontab("0 4 * * 1 root\n", true)[0].is_err());
    }

    #[test]
    fn schedules_in_words() {
        assert_eq!(schedule("* * * * * x"), "every minute");
        assert_eq!(schedule("*/1 * * * * x"), "every minute");
        assert_eq!(schedule("30 * * * * x"), "hourly at :30");
        assert_eq!(schedule("0 */2 * * * x"), "every 2 h at :00");
        assert_eq!(schedule("0 9 * * mon x"), "Mondays at 09:00");
        assert_eq!(schedule("0 9 * * 7 x"), "Sundays at 09:00");
        assert_eq!(schedule("0 0 1 * * x"), "monthly on day 1 at 00:00");
        assert_eq!(schedule("0 0 1 JAN * x"), "yearly on Jan 1 at 00:00");
        assert_eq!(schedule("0 9-17 * * 1-5 x"), "on schedule 0 9-17 * * 1-5");
        assert_eq!(schedule("0,30 8 * * * x"), "on schedule 0,30 8 * * *");
        assert_eq!(schedule("@daily x"), "daily at 00:00");
        assert_eq!(schedule("@weekly x"), "Sundays at 00:00");
        assert_eq!(schedule("@annually x"), "yearly on Jan 1 at 00:00");
    }

    #[test]
    fn bad_lines_are_kept_with_the_reason() {
        let jobs = parse_crontab(
            "15 3 * *\nfoo bar baz qux quux cmd\n@sometimes x\n15 3 * * *\n@reboot\n",
            false,
        );
        assert_eq!(jobs.len(), 5);
        assert!(jobs.iter().all(Result::is_err));
        let bad = jobs[0].as_ref().unwrap_err();
        assert_eq!(bad.line, "15 3 * *");
        assert_eq!(bad.error, "fewer than five time fields and a command");
        assert_eq!(jobs[2].as_ref().unwrap_err().error, "unknown @ schedule");
        assert_eq!(
            jobs[4].as_ref().unwrap_err().error,
            "no command after the schedule"
        );
    }

    #[test]
    fn the_program_of_a_command() {
        assert_eq!(
            program("/usr/local/bin/backup --all").as_deref(),
            Some("/usr/local/bin/backup")
        );
        assert_eq!(program("echo hi"), None);
        assert_eq!(program(""), None);
    }
}
