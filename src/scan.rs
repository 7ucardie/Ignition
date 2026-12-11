//! Finds everything that starts by itself: reads the folders, asks the system tools, and
//! turns what they say into items. Runs on its own thread; the window only gets the result.

use crate::btm;
use crate::cron;
use crate::definition::{self, BundleInfo};
use crate::extensions::{self, SystemExtension};
use crate::item::{Item, Kind, Scope, State, Triggers};
use crate::launchd::{self, Job, Launchd};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};

pub struct Scan {
    pub items: Vec<Item>,
    /// The background-items database was read: login items know whether they are on.
    pub login_items_known: bool,
}

pub enum Ctl {
    /// Read everything again.
    Rescan,
    /// Only ask launchd what is running now.
    Refresh,
}

pub enum Msg {
    Scan(Scan),
    State(Launchd),
}

/// Scans once at the start and again when asked. `wake` is called after each result.
pub fn spawn(wake: impl Fn() + Send + 'static) -> (Sender<Ctl>, Receiver<Msg>) {
    let (ctl_tx, ctl_rx) = mpsc::channel::<Ctl>();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut next = Some(Ctl::Rescan);
        while let Some(ctl) = next {
            // Several requests that piled up are one request; a rescan covers a refresh.
            let rescan = std::iter::once(ctl)
                .chain(ctl_rx.try_iter())
                .any(|c| matches!(c, Ctl::Rescan));
            let msg = if rescan {
                Msg::Scan(scan())
            } else {
                Msg::State(launchd::read())
            };
            if tx.send(msg).is_err() {
                break;
            }
            wake();
            next = ctl_rx.recv().ok();
        }
    });
    (ctl_tx, rx)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn scan() -> Scan {
    let home = home();
    let mut items = Vec::new();
    let mut dirs = vec![
        (
            "/Library/LaunchAgents".into(),
            Kind::LaunchAgent,
            Scope::AllUsers,
        ),
        (
            "/System/Library/LaunchAgents".into(),
            Kind::LaunchAgent,
            Scope::System,
        ),
        (
            "/Library/LaunchDaemons".into(),
            Kind::LaunchDaemon,
            Scope::AllUsers,
        ),
        (
            "/System/Library/LaunchDaemons".into(),
            Kind::LaunchDaemon,
            Scope::System,
        ),
    ];
    if let Some(home) = &home {
        dirs.insert(
            0,
            (
                home.join("Library/LaunchAgents"),
                Kind::LaunchAgent,
                Scope::You,
            ),
        );
    }
    for (dir, kind, scope) in dirs {
        items.extend(launchd_dir(&dir, kind, scope, None));
    }
    for app in apps(home.as_deref()) {
        items.extend(embedded(&app));
    }
    items.extend(cron_items());
    items.extend(hooks());
    items.extend(extensions::read().iter().enumerate().map(system_extension));
    items.extend(kernel_extensions(Path::new("/Library/Extensions")));
    for item in &mut items {
        item.missing = item.program.as_deref().is_some_and(is_missing);
    }
    let records = btm::read();
    if let Some(records) = &records {
        let uid = launchd::my_uid();
        for item in &mut items {
            let path = item.definition.as_ref().map(|d| d.to_string_lossy());
            item.login_items_on = btm::lookup(
                records,
                uid,
                item.kind,
                &item.label,
                path.as_deref().unwrap_or(""),
            );
        }
    }
    apply_state(&mut items, &launchd::read());
    Scan {
        items,
        login_items_known: records.is_some(),
    }
}

/// Named by a full path and not there. A path that cannot be looked at (another user's
/// folder) is not called missing.
fn is_missing(program: &str) -> bool {
    program.starts_with('/') && matches!(Path::new(program).try_exists(), Ok(false))
}

fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e == ext)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

type Owner = (String, PathBuf);

fn launchd_dir(dir: &Path, kind: Kind, scope: Scope, owner: Option<&Owner>) -> Vec<Item> {
    sorted(dir)
        .iter()
        .filter(|p| has_ext(p, "plist"))
        .map(|p| {
            plist_item(
                p,
                std::fs::read(p).map_err(|e| e.to_string()),
                kind,
                scope,
                owner,
            )
        })
        .collect()
}

/// A launchd job from its plist. One that cannot be read or parsed is still an item: a
/// broken definition in a startup folder is worth seeing.
pub fn plist_item(
    path: &Path,
    bytes: Result<Vec<u8>, String>,
    kind: Kind,
    scope: Scope,
    owner: Option<&Owner>,
) -> Item {
    let id = format!("{}:{}", kind.label(), path.display());
    let def = match bytes.and_then(|b| definition::parse_launchd(&b)) {
        Ok(def) => def,
        Err(error) => {
            let mut item = Item::new(kind, scope, id, stem(path));
            item.definition = Some(path.to_path_buf());
            item.owner = owner.cloned();
            item.state = State::Broken;
            item.error = Some(error);
            return item;
        }
    };
    let label = if def.label.is_empty() {
        stem(path)
    } else {
        def.label
    };
    let mut item = Item::new(kind, scope, id, label.clone()).with_triggers(def.triggers);
    item.label = label;
    item.definition = Some(path.to_path_buf());
    item.owner = owner.cloned();
    // An app's own plist names its program relative to the app.
    item.program = def.program.or_else(|| {
        let (_, app) = owner?;
        Some(app.join(def.bundle_program?).to_string_lossy().into_owned())
    });
    item.sign_path = item.program.clone();
    item.args = def.args;
    item.plist_disabled = def.disabled;
    if let Some(user) = def.user_name {
        item.detail.push(("Runs as".to_string(), user));
    }
    if !def.bundle_ids.is_empty() {
        item.detail
            .push(("Belongs to".to_string(), def.bundle_ids.join(", ")));
    }
    item.raw = def.raw;
    item.env_hidden = def.env_hidden;
    item
}

/// Every app in /Applications, /Applications/Utilities and ~/Applications, and in the
/// folders directly inside them.
fn apps(home: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Utilities"),
    ];
    roots.extend(home.map(|h| h.join("Applications")));
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for root in roots {
        for entry in sorted(&root) {
            let inside = if has_ext(&entry, "app") {
                vec![entry]
            } else if entry.is_dir() {
                sorted(&entry)
                    .into_iter()
                    .filter(|p| has_ext(p, "app"))
                    .collect()
            } else {
                Vec::new()
            };
            for app in inside {
                if seen.insert(app.clone()) {
                    found.push(app);
                }
            }
        }
    }
    found
}

/// What an app carries to register with SMAppService: helper apps to open at login, and
/// plists for agents and daemons.
fn embedded(app: &Path) -> Vec<Item> {
    let owner: Owner = (stem(app), app.to_path_buf());
    let library = app.join("Contents/Library");
    let mut items: Vec<Item> = sorted(&library.join("LoginItems"))
        .iter()
        .filter(|p| has_ext(p, "app"))
        .map(|helper| {
            let info = std::fs::read(helper.join("Contents/Info.plist"))
                .ok()
                .and_then(|b| definition::parse_info(&b).ok());
            login_item(helper, info, &owner)
        })
        .collect();
    // Registered by a user for that user; a daemon, once approved, is everyone's.
    items.extend(launchd_dir(
        &library.join("LaunchAgents"),
        Kind::LaunchAgent,
        Scope::You,
        Some(&owner),
    ));
    items.extend(launchd_dir(
        &library.join("LaunchDaemons"),
        Kind::LaunchDaemon,
        Scope::AllUsers,
        Some(&owner),
    ));
    items
}

pub fn login_item(helper: &Path, info: Option<BundleInfo>, owner: &Owner) -> Item {
    let id = format!("{}:{}", Kind::LoginItem.label(), helper.display());
    let mut item = Item::new(Kind::LoginItem, Scope::You, id, stem(helper))
        .with_triggers(Triggers::fixed("at login"));
    item.definition = Some(helper.to_path_buf());
    item.owner = Some(owner.clone());
    item.sign_path = Some(helper.to_string_lossy().into_owned());
    item.state = State::Unknown;
    if let Some(info) = info {
        item.label = info.id.clone();
        if !info.executable.is_empty() {
            item.program = Some(
                helper
                    .join("Contents/MacOS")
                    .join(&info.executable)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        bundle_detail(&mut item, &info);
    }
    item
}

fn bundle_detail(item: &mut Item, info: &BundleInfo) {
    if !info.id.is_empty() {
        item.detail
            .push(("Bundle identifier".to_string(), info.id.clone()));
    }
    if !info.version.is_empty() {
        item.detail
            .push(("Version".to_string(), info.version.clone()));
    }
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn cron_items() -> Vec<Item> {
    let mut items = Vec::new();
    // Without a crontab, `crontab -l` fails or prints nothing.
    if let Some(text) = output("/usr/bin/crontab", &["-l"]) {
        items.extend(crontab_items(&text, None));
    }
    let system = Path::new("/etc/crontab");
    if let Ok(text) = std::fs::read_to_string(system) {
        items.extend(crontab_items(&text, Some(system)));
    }
    for when in ["daily", "weekly", "monthly"] {
        for script in sorted(&Path::new("/etc/periodic").join(when)) {
            if script.is_file() {
                items.push(periodic_item(&script, when));
            }
        }
    }
    items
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
    cron::parse_crontab(text, file.is_some())
        .into_iter()
        .enumerate()
        .map(|(n, parsed)| {
            let id = format!("{}:{place}:{n}", Kind::CronJob.label());
            let mut item = match parsed {
                Ok(job) => {
                    let mut item = Item::new(Kind::CronJob, scope, id, job.command.clone())
                        .with_triggers(Triggers::fixed(&job.schedule));
                    item.program = cron::program(&job.command);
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

fn periodic_item(script: &Path, when: &str) -> Item {
    let name = script
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let id = format!("{}:{}", Kind::CronJob.label(), script.display());
    let mut item = Item::new(Kind::CronJob, Scope::AllUsers, id, name)
        .with_triggers(Triggers::fixed(&format!("{when}, by periodic")));
    item.definition = Some(script.to_path_buf());
    item.program = Some(script.to_string_lossy().into_owned());
    item.sign_path = item.program.clone();
    item.state = State::Scheduled;
    item
}

/// What `defaults read com.apple.loginwindow LoginHook` printed: the path of the script.
pub fn parse_hook(out: &str) -> Option<String> {
    let value = out.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn hooks() -> Vec<Item> {
    [("LoginHook", "at login"), ("LogoutHook", "at logout")]
        .into_iter()
        .filter_map(|(key, when)| {
            // `defaults` fails when the key is not set, which is the usual case.
            let out = output("/usr/bin/defaults", &["read", "com.apple.loginwindow", key])?;
            Some(hook_item(key, when, &parse_hook(&out)?))
        })
        .collect()
}

pub fn hook_item(key: &str, when: &str, value: &str) -> Item {
    let id = format!("{}:{key}", Kind::LoginHook.label());
    let mut item = Item::new(Kind::LoginHook, Scope::AllUsers, id, key.to_string())
        .with_triggers(Triggers::fixed(when));
    // The value is a command line: the script and what it is given.
    item.program = cron::program(value);
    item.sign_path = item.program.clone();
    item.state = State::Scheduled;
    item.detail.push(("Command".to_string(), value.to_string()));
    item.detail.push((
        "Defined in".to_string(),
        format!("the preferences of com.apple.loginwindow, key {key}"),
    ));
    item.raw = format!("{key} = {value}");
    item
}

/// `n`: the same extension can be listed more than once, an old version next to the new.
fn system_extension((n, ext): (usize, &SystemExtension)) -> Item {
    let id = format!(
        "{}:{}:{}:{n}",
        Kind::SystemExtension.label(),
        ext.bundle_id,
        ext.version
    );
    let when = if ext.enabled {
        "with the system"
    } else {
        "not started"
    };
    let mut item = Item::new(Kind::SystemExtension, Scope::AllUsers, id, ext.name.clone())
        .with_triggers(Triggers::fixed(when));
    item.label = ext.bundle_id.clone();
    item.state = State::Other(ext.state.clone());
    item.detail = vec![
        ("Bundle identifier".to_string(), ext.bundle_id.clone()),
        ("Version".to_string(), ext.version.clone()),
        ("Team".to_string(), ext.team.clone()),
        ("Category".to_string(), ext.category.replace('_', " ")),
    ];
    // The system keeps each version in a folder of its own.
    let short = ext.version.split('/').next().unwrap_or("");
    let bundle = sorted(Path::new("/Library/SystemExtensions"))
        .into_iter()
        .map(|dir| dir.join(format!("{}.systemextension", ext.bundle_id)))
        .find_map(|bundle| {
            let info = std::fs::read(bundle.join("Contents/Info.plist")).ok()?;
            let info = definition::parse_info(&info).ok()?;
            (info.version == short).then_some((bundle, info))
        });
    if let Some((bundle, info)) = bundle {
        if !info.executable.is_empty() {
            item.program = Some(
                bundle
                    .join("Contents/MacOS")
                    .join(&info.executable)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        item.sign_path = Some(bundle.to_string_lossy().into_owned());
        item.definition = Some(bundle);
    }
    item
}

/// Third-party kernel extensions; Apple's own are under /System.
fn kernel_extensions(dir: &Path) -> Vec<Item> {
    sorted(dir)
        .iter()
        .filter(|p| has_ext(p, "kext"))
        .map(|kext| {
            let info = std::fs::read(kext.join("Contents/Info.plist"))
                .or_else(|_| std::fs::read(kext.join("Info.plist")))
                .ok()
                .and_then(|b| definition::parse_info(&b).ok());
            kernel_extension(kext, info)
        })
        .collect()
}

pub fn kernel_extension(kext: &Path, info: Option<BundleInfo>) -> Item {
    let id = format!("{}:{}", Kind::KernelExtension.label(), kext.display());
    let mut item = Item::new(Kind::KernelExtension, Scope::AllUsers, id, stem(kext))
        .with_triggers(Triggers::fixed("when the kernel loads it"));
    item.definition = Some(kext.to_path_buf());
    item.sign_path = Some(kext.to_string_lossy().into_owned());
    item.state = State::Installed;
    if let Some(info) = info {
        item.label = info.id.clone();
        if !info.executable.is_empty() {
            item.program = Some(
                kext.join("Contents/MacOS")
                    .join(&info.executable)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        bundle_detail(&mut item, &info);
    }
    item
}

/// What launchd says now, put on the items it knows: agents, daemons and login items.
pub fn apply_state(items: &mut [Item], launchd: &Launchd) {
    for item in items {
        let (jobs, disabled) = match item.kind {
            Kind::LaunchDaemon => (&launchd.system, &launchd.system_disabled),
            Kind::LaunchAgent | Kind::LoginItem => (&launchd.user, &launchd.user_disabled),
            _ => continue,
        };
        if item.error.is_some() {
            continue;
        }
        let job = jobs.get(&item.label).copied();
        item.disabled = disabled
            .get(&item.label)
            .copied()
            .unwrap_or(item.plist_disabled);
        item.last_exit = job.and_then(|j| j.last_exit);
        item.state = state_of(
            job,
            item.disabled,
            item.owner.is_some(),
            item.login_items_on,
        );
    }
}

/// `embedded`: registered by an app, so Login Items decides whether it is on.
pub fn state_of(
    job: Option<Job>,
    disabled: bool,
    embedded: bool,
    login_items_on: Option<bool>,
) -> State {
    match (job, login_items_on) {
        (Some(Job { pid: Some(pid), .. }), _) => State::Running(pid),
        (Some(_), _) => State::Loaded,
        (None, _) if disabled => State::Disabled,
        (None, Some(false)) => State::Off,
        (None, Some(true)) if embedded => State::On,
        (None, None) if embedded => State::Unknown,
        (None, _) => State::NotLoaded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::fixtures::{RUN_AT_LOAD, plist};
    use crate::item::KeepAlive;

    fn agent(body: &str, owner: Option<&Owner>) -> Item {
        plist_item(
            Path::new("/Library/LaunchAgents/com.example.agent.plist"),
            Ok(plist(body)),
            Kind::LaunchAgent,
            Scope::AllUsers,
            owner,
        )
    }

    #[test]
    fn a_plist_becomes_an_item() {
        let item = agent(RUN_AT_LOAD, None);
        assert_eq!(item.name, "com.example.agent");
        assert_eq!(item.label, "com.example.agent");
        assert_eq!(item.kind, Kind::LaunchAgent);
        assert_eq!(item.scope, Scope::AllUsers);
        assert_eq!(item.program.as_deref(), Some("/opt/example/bin/agent"));
        assert_eq!(item.sign_path, item.program);
        assert_eq!(item.args, ["--serve", "8080"]);
        assert_eq!(item.starts, "at login");
        assert_eq!(item.error, None);
        assert!(!item.in_system());
        assert!(item.raw.contains("RunAtLoad = true"));
    }

    #[test]
    fn a_plist_without_a_label_goes_by_its_file_name() {
        let item = agent("<key>KeepAlive</key><true/>", None);
        assert_eq!(item.label, "com.example.agent");
        assert_eq!(item.triggers.keep_alive, KeepAlive::Always);
        assert_eq!(item.starts, "kept alive");
    }

    #[test]
    fn an_unreadable_plist_is_listed_with_the_error() {
        for bytes in [
            Ok(b"<plist><dict><key>".to_vec()),
            Err("Permission denied".to_string()),
        ] {
            let item = plist_item(
                Path::new("/Library/LaunchDaemons/broken.plist"),
                bytes,
                Kind::LaunchDaemon,
                Scope::AllUsers,
                None,
            );
            assert_eq!(item.name, "broken");
            assert_eq!(item.state, State::Broken);
            assert!(item.error.is_some());
            assert_eq!(item.program, None);
        }
        let mut items = vec![plist_item(
            Path::new("/x/broken.plist"),
            Err("no".into()),
            Kind::LaunchAgent,
            Scope::You,
            None,
        )];
        apply_state(&mut items, &Launchd::default());
        assert_eq!(items[0].state, State::Broken);
    }

    #[test]
    fn an_embedded_plist_names_its_program_inside_the_app() {
        let owner: Owner = ("Example".into(), "/Applications/Example.app".into());
        let item = agent(
            "<key>Label</key><string>com.example.updater</string>
             <key>BundleProgram</key><string>Contents/MacOS/updater</string>
             <key>EnvironmentVariables</key><dict><key>TOKEN</key><string>s3cret</string></dict>",
            Some(&owner),
        );
        assert_eq!(
            item.program.as_deref(),
            Some("/Applications/Example.app/Contents/MacOS/updater")
        );
        assert_eq!(item.owner, Some(owner));
        assert!(item.env_hidden);
        assert!(!format!("{item:?}").contains("s3cret"));
    }

    #[test]
    fn states() {
        let running = Some(Job {
            pid: Some(42),
            last_exit: Some(0),
        });
        let idle = Some(Job::default());
        assert_eq!(state_of(running, false, false, None), State::Running(42));
        // Disabled takes effect at the next login: until then it is still what it was.
        assert_eq!(state_of(running, true, false, None), State::Running(42));
        assert_eq!(state_of(idle, false, false, None), State::Loaded);
        assert_eq!(state_of(None, true, false, None), State::Disabled);
        assert_eq!(state_of(None, false, false, None), State::NotLoaded);
        assert_eq!(state_of(None, false, true, None), State::Unknown);
        assert_eq!(state_of(None, false, true, Some(true)), State::On);
        assert_eq!(state_of(None, false, true, Some(false)), State::Off);
        assert_eq!(state_of(None, false, false, Some(false)), State::Off);
        assert_eq!(state_of(None, false, false, Some(true)), State::NotLoaded);
    }

    #[test]
    fn launchd_state_lands_on_the_right_items() {
        let mut items = vec![
            agent(RUN_AT_LOAD, None),
            agent(
                "<key>Label</key><string>com.example.off</string><key>Disabled</key><true/>",
                None,
            ),
            agent(
                "<key>Label</key><string>com.example.back-on</string><key>Disabled</key><true/>",
                None,
            ),
            plist_item(
                Path::new("/Library/LaunchDaemons/com.example.agent.plist"),
                Ok(plist(RUN_AT_LOAD)),
                Kind::LaunchDaemon,
                Scope::AllUsers,
                None,
            ),
        ];
        let mut launchd = Launchd::default();
        launchd.user.insert(
            "com.example.agent".into(),
            Job {
                pid: Some(7),
                last_exit: Some(0),
            },
        );
        launchd
            .user_disabled
            .insert("com.example.agent".into(), true);
        // launchd's list wins over the plist's own Disabled key.
        launchd
            .user_disabled
            .insert("com.example.back-on".into(), false);
        apply_state(&mut items, &launchd);
        assert_eq!(items[0].state, State::Running(7));
        assert!(items[0].disabled);
        assert_eq!(items[0].last_exit, Some(0));
        assert_eq!(items[1].state, State::Disabled);
        assert_eq!(items[2].state, State::NotLoaded);
        assert!(!items[2].disabled);
        // The daemon of the same label is looked up in the system domain, where it is not.
        assert_eq!(items[3].state, State::NotLoaded);
    }

    #[test]
    fn crontabs() {
        let mine = crontab_items(
            "MAILTO=x\n15 3 * * * /usr/local/bin/backup --all\nnonsense\n",
            None,
        );
        assert_eq!(mine.len(), 2);
        assert_eq!(mine[0].kind, Kind::CronJob);
        assert_eq!(mine[0].scope, Scope::You);
        assert_eq!(mine[0].name, "/usr/local/bin/backup --all");
        assert_eq!(mine[0].starts, "daily at 03:15");
        assert_eq!(mine[0].program.as_deref(), Some("/usr/local/bin/backup"));
        assert_eq!(mine[0].raw, "15 3 * * * /usr/local/bin/backup --all");
        assert_eq!(mine[0].state, State::Scheduled);
        assert_eq!(mine[1].state, State::Broken);
        assert!(mine[1].error.is_some());
        assert_ne!(mine[0].id, mine[1].id);

        let system = crontab_items("@reboot root echo up\n", Some(Path::new("/etc/crontab")));
        assert_eq!(system[0].scope, Scope::AllUsers);
        assert_eq!(system[0].starts, "at boot");
        assert_eq!(system[0].program, None);
        assert!(
            system[0]
                .detail
                .contains(&("Runs as".into(), "root".into()))
        );
        assert_eq!(
            system[0].definition.as_deref(),
            Some(Path::new("/etc/crontab"))
        );
    }

    #[test]
    fn hooks_login_items_and_kexts() {
        assert_eq!(
            parse_hook("/usr/local/bin/hook.sh\n").as_deref(),
            Some("/usr/local/bin/hook.sh")
        );
        assert_eq!(parse_hook("\n"), None);
        let hook = hook_item("LogoutHook", "at logout", "/usr/local/bin/hook.sh now");
        assert_eq!(hook.kind, Kind::LoginHook);
        assert_eq!(hook.starts, "at logout");
        assert_eq!(hook.program.as_deref(), Some("/usr/local/bin/hook.sh"));

        let owner: Owner = ("Example".into(), "/Applications/Example.app".into());
        let info = BundleInfo {
            id: "com.example.helper".into(),
            name: "Helper".into(),
            version: "1.2".into(),
            executable: "helper".into(),
        };
        let helper = Path::new("/Applications/Example.app/Contents/Library/LoginItems/Helper.app");
        let item = login_item(helper, Some(info), &owner);
        assert_eq!(item.name, "Helper");
        assert_eq!(item.label, "com.example.helper");
        assert_eq!(item.starts, "at login");
        assert_eq!(item.state, State::Unknown);
        assert_eq!(
            item.program.as_deref(),
            Some(
                "/Applications/Example.app/Contents/Library/LoginItems/Helper.app/Contents/MacOS/helper"
            )
        );
        // The bundle is what is signed.
        assert_eq!(item.sign_path.as_deref(), helper.to_str());
        let bare = login_item(helper, None, &owner);
        assert_eq!((bare.label.as_str(), &bare.program), ("", &None));

        let kext = kernel_extension(Path::new("/Library/Extensions/Example.kext"), None);
        assert_eq!(kext.name, "Example");
        assert_eq!(kext.state, State::Installed);
    }

    #[test]
    fn a_missing_program() {
        assert!(is_missing("/no/such/program/anywhere"));
        assert!(!is_missing("/bin/sh"));
        // Not a full path: launchd would look it up, so nothing can be said.
        assert!(!is_missing("relative/program"));
    }

    #[test]
    fn this_machine_scans() {
        let scan = scan();
        let system: Vec<&Item> = scan
            .items
            .iter()
            .filter(|i| {
                i.definition
                    .as_ref()
                    .is_some_and(|d| d.starts_with("/System/Library/LaunchDaemons"))
            })
            .collect();
        // Every Mac has system daemons, each with a label, and some of them are running.
        assert!(system.len() > 50);
        assert!(
            system
                .iter()
                .all(|i| i.error.is_some() || !i.label.is_empty())
        );
        assert!(system.iter().all(|i| i.scope == Scope::System));
        assert!(
            system
                .iter()
                .all(|i| i.kind == Kind::LaunchDaemon && i.in_system())
        );
        assert!(system.iter().any(|i| matches!(i.state, State::Running(_))));
        assert!(scan.items.iter().any(|i| i.kind == Kind::LaunchAgent));
        // Ids are what the selection holds on to.
        let ids: HashSet<&String> = scan.items.iter().map(|i| &i.id).collect();
        assert_eq!(ids.len(), scan.items.len());
        assert!(scan.items.iter().all(|i| !i.name.is_empty()));
        assert!(
            scan.items
                .iter()
                .all(|i| !i.raw.contains("EnvironmentVariables"))
        );
    }
}
