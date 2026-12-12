//! One thing that starts by itself, whatever it was found in, and when it starts in words.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    LaunchAgent,
    LaunchDaemon,
    LoginItem,
    CronJob,
    LoginHook,
    SystemExtension,
    KernelExtension,
    /// Linux: a systemd service that is enabled.
    Service,
    /// Linux: a systemd timer that is enabled.
    Timer,
    /// Linux: an XDG autostart entry, opened by the desktop session at login.
    Autostart,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::LaunchAgent => "Launch agent",
            Kind::LaunchDaemon => "Launch daemon",
            Kind::LoginItem => "Login item",
            Kind::CronJob => "Cron job",
            Kind::LoginHook => "Login hook",
            Kind::SystemExtension => "System extension",
            Kind::KernelExtension => "Kernel extension",
            Kind::Service => "Service",
            Kind::Timer => "Timer",
            Kind::Autostart => "Autostart",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// Only in this user's session.
    You,
    /// Installed for every user of this Mac, outside /System.
    AllUsers,
    /// Part of macOS, under /System.
    System,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::You => "You",
            Scope::AllUsers => "All users",
            Scope::System => "System",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running(i32),
    /// launchd knows it and starts it when its trigger fires.
    Loaded,
    Disabled,
    NotLoaded,
    /// Registered by its app and switched on in Login Items.
    On,
    /// Registered by its app and switched off in Login Items.
    Off,
    /// Registered by its app; only the background-items database knows whether it is on.
    Unknown,
    /// Cron lines and hooks: in place, nothing to load.
    Scheduled,
    /// Kernel extensions: the bundle is there.
    Installed,
    /// What `systemextensionsctl` says, such as "activated enabled".
    Other(String),
    /// The definition could not be read.
    Broken,
}

impl State {
    /// For the table.
    pub fn short(&self) -> &str {
        match self {
            State::Running(_) => "Running",
            State::Loaded => "Loaded",
            State::Disabled => "Disabled",
            State::NotLoaded => "Not loaded",
            State::On => "On",
            State::Off => "Off",
            State::Unknown => "Unknown",
            State::Scheduled => "Scheduled",
            State::Installed => "Installed",
            State::Other(text) => text,
            State::Broken => "Unreadable",
        }
    }

    /// For the inspector.
    pub fn long(&self) -> String {
        match self {
            State::Running(pid) => format!("Running, pid {pid}"),
            State::Loaded => "Loaded: launchd starts it when its trigger fires".to_string(),
            State::Disabled => "Disabled: launchd does not load it".to_string(),
            State::NotLoaded => "Not loaded".to_string(),
            State::On => "On in Login Items".to_string(),
            State::Off => "Off in Login Items".to_string(),
            State::Unknown => "Registered by the app, state unknown".to_string(),
            State::Scheduled => "In place".to_string(),
            State::Installed => "Installed".to_string(),
            State::Other(text) => text.clone(),
            State::Broken => "The definition could not be read".to_string(),
        }
    }

    /// Sort order: what is doing something first.
    pub fn rank(&self) -> u8 {
        match self {
            State::Running(_) => 0,
            State::Loaded => 1,
            State::On => 2,
            State::Other(_) => 3,
            State::Scheduled => 4,
            State::Installed => 5,
            State::Unknown => 6,
            State::NotLoaded => 7,
            State::Off => 8,
            State::Disabled => 9,
            State::Broken => 10,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum KeepAlive {
    #[default]
    No,
    Always,
    /// "SuccessfulExit = false" and the like.
    When(Vec<String>),
}

/// One entry of StartCalendarInterval, or a cron line that names single values. None is
/// "every".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Calendar {
    pub minute: Option<u32>,
    pub hour: Option<u32>,
    pub day: Option<u32>,
    /// 0 and 7 are Sunday.
    pub weekday: Option<u32>,
    pub month: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Triggers {
    pub run_at_load: bool,
    pub keep_alive: KeepAlive,
    /// StartInterval, seconds.
    pub interval: Option<u64>,
    pub calendar: Vec<Calendar>,
    pub watch_paths: Vec<String>,
    pub queue_dirs: Vec<String>,
    pub start_on_mount: bool,
    pub sockets: Vec<String>,
    pub mach_services: Vec<String>,
    /// Already in words: a cron schedule, or "at login" for a login item.
    pub fixed: Vec<String>,
}

impl Triggers {
    pub fn fixed(text: &str) -> Triggers {
        Triggers {
            fixed: vec![text.to_string()],
            ..Triggers::default()
        }
    }

    /// Every trigger in a few words each. Empty when it only starts on demand.
    pub fn words(&self, kind: Kind) -> Vec<String> {
        let mut out = self.fixed.clone();
        if self.run_at_load {
            // A daemon is loaded when the Mac starts, an agent when its user logs in.
            out.push(
                if kind == Kind::LaunchDaemon {
                    "at boot"
                } else {
                    "at login"
                }
                .to_string(),
            );
        }
        match &self.keep_alive {
            KeepAlive::No => {}
            KeepAlive::Always => out.push("kept alive".to_string()),
            KeepAlive::When(_) => out.push("kept alive on conditions".to_string()),
        }
        if let Some(secs) = self.interval {
            out.push(every(secs));
        }
        out.extend(self.calendar.iter().map(calendar_words));
        out.extend(self.watch_paths.iter().map(|p| format!("when {p} changes")));
        out.extend(
            self.queue_dirs
                .iter()
                .map(|p| format!("when {p} has files")),
        );
        if self.start_on_mount {
            out.push("when a disk is mounted".to_string());
        }
        if !self.sockets.is_empty() {
            out.push("on a connection".to_string());
        }
        out
    }
}

/// The Starts column: every trigger, or "on demand" when there is none.
pub fn starts_text(triggers: &Triggers, kind: Kind) -> String {
    let words = triggers.words(kind);
    if words.is_empty() {
        "on demand".to_string()
    } else {
        words.join(", ")
    }
}

/// "every 5 min" in the largest unit that divides the interval.
pub fn every(secs: u64) -> String {
    match secs {
        0 => "every 0 s".to_string(),
        s if s % 86_400 == 0 => format!("every {} d", s / 86_400),
        s if s % 3600 == 0 => format!("every {} h", s / 3600),
        s if s % 60 == 0 => format!("every {} min", s / 60),
        s => format!("every {s} s"),
    }
}

const WEEKDAYS: [&str; 7] = [
    "Sundays",
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "daily at 03:15", "Mondays at 09:00", "hourly at :30", "monthly on day 1 at 00:00".
pub fn calendar_words(c: &Calendar) -> String {
    let month = |m: u32| {
        MONTHS
            .get((m as usize).wrapping_sub(1))
            .map_or(format!("month {m}"), |name| name.to_string())
    };
    let weekday = |w: u32| WEEKDAYS[(w % 7) as usize].to_string();
    let days = match (c.month, c.day, c.weekday) {
        (None, None, None) if c.hour.is_some() && c.minute.is_some() => "daily".to_string(),
        (None, None, None) => String::new(),
        (None, None, Some(w)) => weekday(w),
        (None, Some(d), None) => format!("monthly on day {d}"),
        // launchd and cron both start it when either the day or the weekday matches.
        (None, Some(d), Some(w)) => format!("on day {d} and {}", weekday(w)),
        (Some(m), Some(d), None) => format!("yearly on {} {d}", month(m)),
        (Some(m), Some(d), Some(w)) => {
            format!("on {} {d} and {} in {}", month(m), weekday(w), month(m))
        }
        (Some(m), None, None) => format!("in {}", month(m)),
        (Some(m), None, Some(w)) => format!("{} in {}", weekday(w), month(m)),
    };
    let time = match (c.hour, c.minute) {
        (Some(h), Some(m)) => format!("at {h:02}:{m:02}"),
        // A missing key is "every": Hour 3 alone is all sixty minutes of it.
        (Some(h), None) => format!("every minute from {h:02}:00 to {h:02}:59"),
        (None, Some(m)) if days.is_empty() => format!("hourly at :{m:02}"),
        (None, Some(m)) => format!("every hour at :{m:02}"),
        (None, None) => "every minute".to_string(),
    };
    if days.is_empty() {
        time
    } else {
        format!("{days} {time}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stays the same from one scan to the next: what the selection holds on to.
    pub id: String,
    pub kind: Kind,
    pub scope: Scope,
    /// The launchd label, or the name of the app, script or extension.
    pub name: String,
    /// What launchd calls it; for a login item its bundle identifier. Empty for the rest.
    pub label: String,
    /// The app this item is embedded in: its name and its bundle.
    pub owner: Option<(String, PathBuf)>,
    /// The plist, crontab, script or bundle that defines it.
    pub definition: Option<PathBuf>,
    pub program: Option<String>,
    /// What to hand `codesign`: the program, or the bundle of a login item or extension.
    pub sign_path: Option<String>,
    /// Without the program itself.
    pub args: Vec<String>,
    pub triggers: Triggers,
    /// `starts_text` of the triggers.
    pub starts: String,
    pub state: State,
    /// Switched off in launchd's own list or in the plist.
    pub disabled: bool,
    /// The Disabled key of the plist, which launchd's list overrides.
    pub plist_disabled: bool,
    /// What the background-items database says, when it could be read.
    pub login_items_on: Option<bool>,
    pub last_exit: Option<i32>,
    /// The program is named by an absolute path and is not there.
    pub missing: bool,
    /// Why the definition could not be read.
    pub error: Option<String>,
    /// More to show: "Runs as", "Version", "Command".
    pub detail: Vec<(String, String)>,
    /// The definition as text, without its environment variables.
    pub raw: String,
    pub env_hidden: bool,
}

impl Item {
    pub fn new(kind: Kind, scope: Scope, id: String, name: String) -> Item {
        Item {
            id,
            kind,
            scope,
            name,
            label: String::new(),
            owner: None,
            definition: None,
            program: None,
            sign_path: None,
            args: Vec::new(),
            triggers: Triggers::default(),
            starts: String::new(),
            state: State::NotLoaded,
            disabled: false,
            plist_disabled: false,
            login_items_on: None,
            last_exit: None,
            missing: false,
            error: None,
            detail: Vec::new(),
            raw: String::new(),
            env_hidden: false,
        }
    }

    pub fn with_triggers(mut self, triggers: Triggers) -> Item {
        self.starts = starts_text(&triggers, self.kind);
        self.triggers = triggers;
        self
    }

    /// Under /System: part of the sealed macOS installation.
    pub fn in_system(&self) -> bool {
        self.definition
            .as_ref()
            .is_some_and(|d| d.starts_with("/System"))
    }
}

/// On the sealed, read-only system volume: nothing but macOS itself can be there.
pub fn on_system_volume(path: &str) -> bool {
    path.starts_with("/System/")
        || path.starts_with("/bin/")
        || path.starts_with("/sbin/")
        || (path.starts_with("/usr/") && !path.starts_with("/usr/local/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cal(minute: Option<u32>, hour: Option<u32>) -> Calendar {
        Calendar {
            minute,
            hour,
            ..Calendar::default()
        }
    }

    #[test]
    fn starts_in_words() {
        let agent = Kind::LaunchAgent;
        assert_eq!(starts_text(&Triggers::default(), agent), "on demand");
        let mut t = Triggers {
            run_at_load: true,
            ..Triggers::default()
        };
        assert_eq!(starts_text(&t, agent), "at login");
        assert_eq!(starts_text(&t, Kind::LaunchDaemon), "at boot");
        t.keep_alive = KeepAlive::Always;
        t.interval = Some(300);
        assert_eq!(starts_text(&t, agent), "at login, kept alive, every 5 min");
        let t = Triggers {
            keep_alive: KeepAlive::When(vec!["SuccessfulExit = false".into()]),
            calendar: vec![cal(Some(15), Some(3))],
            watch_paths: vec!["/etc/hosts".into()],
            queue_dirs: vec!["/var/spool/x".into()],
            start_on_mount: true,
            sockets: vec!["Listeners".into()],
            // Mach services are how "on demand" works: not a trigger of their own.
            mach_services: vec!["com.example.xpc".into()],
            ..Triggers::default()
        };
        assert_eq!(
            starts_text(&t, agent),
            "kept alive on conditions, daily at 03:15, when /etc/hosts changes, when /var/spool/x has files, when a disk is mounted, on a connection"
        );
        assert_eq!(
            starts_text(&Triggers::fixed("at login"), Kind::LoginItem),
            "at login"
        );
    }

    #[test]
    fn intervals() {
        assert_eq!(every(30), "every 30 s");
        assert_eq!(every(90), "every 90 s");
        assert_eq!(every(300), "every 5 min");
        assert_eq!(every(7200), "every 2 h");
        assert_eq!(every(86_400), "every 1 d");
    }

    #[test]
    fn calendars() {
        assert_eq!(calendar_words(&cal(Some(15), Some(3))), "daily at 03:15");
        assert_eq!(calendar_words(&cal(Some(30), None)), "hourly at :30");
        assert_eq!(
            calendar_words(&cal(None, Some(3))),
            "every minute from 03:00 to 03:59"
        );
        assert_eq!(calendar_words(&cal(None, None)), "every minute");
        let monday = Calendar {
            weekday: Some(1),
            ..cal(Some(0), Some(9))
        };
        assert_eq!(calendar_words(&monday), "Mondays at 09:00");
        let sunday = Calendar {
            weekday: Some(7),
            ..cal(Some(0), Some(9))
        };
        assert_eq!(calendar_words(&sunday), "Sundays at 09:00");
        let first = Calendar {
            day: Some(1),
            ..cal(Some(0), Some(0))
        };
        assert_eq!(calendar_words(&first), "monthly on day 1 at 00:00");
        let new_year = Calendar {
            day: Some(1),
            month: Some(1),
            ..cal(Some(0), Some(0))
        };
        assert_eq!(calendar_words(&new_year), "yearly on Jan 1 at 00:00");
        let odd = Calendar {
            month: Some(13),
            ..cal(Some(5), None)
        };
        assert_eq!(calendar_words(&odd), "in month 13 every hour at :05");
    }

    #[test]
    fn the_system_volume() {
        assert!(on_system_volume("/usr/libexec/x"));
        assert!(on_system_volume("/bin/sh"));
        assert!(on_system_volume("/System/Library/CoreServices/x"));
        assert!(!on_system_volume("/usr/local/bin/x"));
        assert!(!on_system_volume("/Library/Apple/x"));
        assert!(!on_system_volume("/opt/homebrew/bin/x"));
    }
}
