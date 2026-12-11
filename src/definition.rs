//! Property lists: what a launchd job definition says, what an Info.plist says about its
//! bundle, and a definition as indented text.

use crate::item::{Calendar, KeepAlive, Triggers};
use plist::{Dictionary, Value};

/// What a launchd plist says, as far as Ignition shows it.
#[derive(Debug, Default, PartialEq)]
pub struct Def {
    pub label: String,
    /// Program, or else the first of ProgramArguments.
    pub program: Option<String>,
    /// BundleProgram: relative to the app the plist is embedded in.
    pub bundle_program: Option<String>,
    /// ProgramArguments without the program.
    pub args: Vec<String>,
    pub triggers: Triggers,
    pub disabled: bool,
    pub user_name: Option<String>,
    pub bundle_ids: Vec<String>,
    pub raw: String,
    pub env_hidden: bool,
}

/// A launchd job definition, XML or binary.
pub fn parse_launchd(bytes: &[u8]) -> Result<Def, String> {
    let mut dict = root(bytes)?;
    // Never read into the model, never rendered: the environment often holds secrets.
    let env_hidden = strip_env(&mut dict);
    let text = |key: &str| dict.get(key).and_then(Value::as_string).map(str::to_string);
    let flag = |key: &str| dict.get(key).and_then(Value::as_boolean).unwrap_or(false);
    let mut argv = strings(dict.get("ProgramArguments"));
    let program = text("Program").or_else(|| argv.first().cloned());
    if !argv.is_empty() {
        argv.remove(0);
    }
    let keep_alive = match dict.get("KeepAlive") {
        Some(Value::Boolean(true)) => KeepAlive::Always,
        Some(Value::Dictionary(conditions)) => KeepAlive::When(
            conditions
                .iter()
                .map(|(k, v)| format!("{k} = {}", inline(v)))
                .collect(),
        ),
        _ => KeepAlive::No,
    };
    let calendar = match dict.get("StartCalendarInterval") {
        Some(Value::Dictionary(one)) => vec![calendar(one)],
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_dictionary)
            .map(calendar)
            .collect(),
        _ => Vec::new(),
    };
    Ok(Def {
        label: text("Label").unwrap_or_default(),
        program,
        bundle_program: text("BundleProgram"),
        args: argv,
        triggers: Triggers {
            run_at_load: flag("RunAtLoad"),
            keep_alive,
            interval: dict
                .get("StartInterval")
                .and_then(Value::as_unsigned_integer),
            calendar,
            watch_paths: strings(dict.get("WatchPaths")),
            queue_dirs: strings(dict.get("QueueDirectories")),
            start_on_mount: flag("StartOnMount"),
            sockets: keys(dict.get("Sockets")),
            mach_services: keys(dict.get("MachServices")),
            fixed: Vec::new(),
        },
        disabled: flag("Disabled"),
        user_name: text("UserName"),
        // One identifier or a list of them.
        bundle_ids: match dict.get("AssociatedBundleIdentifiers") {
            Some(Value::String(one)) => vec![one.clone()],
            other => strings(other),
        },
        raw: render(&Value::Dictionary(dict)),
        env_hidden,
    })
}

/// Removes EnvironmentVariables, and the keys named after it that Apple's own plists use
/// (NoEnvironmentVariables), wherever they are. True when something was removed.
fn strip_env(dict: &mut Dictionary) -> bool {
    let before = dict.len();
    dict.retain(|key, _| !key.contains("EnvironmentVariables"));
    let mut removed = dict.len() != before;
    for (_, value) in dict.iter_mut() {
        removed |= strip_env_in(value);
    }
    removed
}

fn strip_env_in(value: &mut Value) -> bool {
    match value {
        Value::Dictionary(dict) => strip_env(dict),
        Value::Array(list) => list.iter_mut().fold(false, |any, v| strip_env_in(v) | any),
        _ => false,
    }
}

fn root(bytes: &[u8]) -> Result<Dictionary, String> {
    match Value::from_reader(std::io::Cursor::new(bytes)) {
        Ok(Value::Dictionary(dict)) => Ok(dict),
        Ok(_) => Err("the property list is not a dictionary".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_string)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn keys(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_dictionary)
        .map(|d| d.keys().cloned().collect())
        .unwrap_or_default()
}

fn calendar(dict: &Dictionary) -> Calendar {
    let n = |key: &str| {
        dict.get(key)
            .and_then(Value::as_unsigned_integer)
            .and_then(|n| u32::try_from(n).ok())
    };
    Calendar {
        minute: n("Minute"),
        hour: n("Hour"),
        day: n("Day"),
        weekday: n("Weekday"),
        month: n("Month"),
    }
}

/// What an Info.plist says about its bundle.
#[derive(Debug, Default, PartialEq)]
pub struct BundleInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub executable: String,
}

pub fn parse_info(bytes: &[u8]) -> Result<BundleInfo, String> {
    let dict = root(bytes)?;
    let text = |key: &str| {
        dict.get(key)
            .and_then(Value::as_string)
            .unwrap_or("")
            .to_string()
    };
    let short = text("CFBundleShortVersionString");
    Ok(BundleInfo {
        id: text("CFBundleIdentifier"),
        name: text("CFBundleName"),
        version: if short.is_empty() {
            text("CFBundleVersion")
        } else {
            short
        },
        executable: text("CFBundleExecutable"),
    })
}

/// A property list as indented text: `key = value`, one per line.
pub fn render(value: &Value) -> String {
    let mut out = String::new();
    match value {
        Value::Dictionary(dict) => entries(dict, 0, &mut out),
        other => {
            write(other, 0, &mut out);
            out.push('\n');
        }
    }
    out
}

fn entries(dict: &Dictionary, depth: usize, out: &mut String) {
    for (key, value) in dict {
        out.push_str(&"  ".repeat(depth));
        out.push_str(key);
        out.push_str(" = ");
        write(value, depth, out);
        out.push('\n');
    }
}

fn write(value: &Value, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    match value {
        Value::Dictionary(dict) if !dict.is_empty() => {
            out.push_str("{\n");
            entries(dict, depth + 1, out);
            out.push_str(&pad);
            out.push('}');
        }
        Value::Array(list) if !list.is_empty() => {
            out.push_str("[\n");
            for v in list {
                out.push_str(&pad);
                out.push_str("  ");
                write(v, depth + 1, out);
                out.push('\n');
            }
            out.push_str(&pad);
            out.push(']');
        }
        other => out.push_str(&inline(other)),
    }
}

fn inline(value: &Value) -> String {
    match value {
        Value::String(s) => format!("{s:?}"),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::Real(n) => n.to_string(),
        Value::Data(d) => format!("<{} bytes>", d.len()),
        Value::Date(d) => d.to_xml_format(),
        Value::Dictionary(_) => "{}".to_string(),
        Value::Array(_) => "[]".to_string(),
        _ => "?".to_string(),
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    pub fn plist(body: &str) -> Vec<u8> {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n{body}\n</dict>\n</plist>\n"
        )
        .into_bytes()
    }

    pub const RUN_AT_LOAD: &str = "<key>Label</key><string>com.example.agent</string>
        <key>ProgramArguments</key>
        <array><string>/opt/example/bin/agent</string><string>--serve</string><string>8080</string></array>
        <key>RunAtLoad</key><true/>";
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn def(body: &str) -> Def {
        parse_launchd(&plist(body)).expect("fixture parses")
    }

    #[test]
    fn an_agent_that_runs_at_load() {
        let d = def(RUN_AT_LOAD);
        assert_eq!(d.label, "com.example.agent");
        assert_eq!(d.program.as_deref(), Some("/opt/example/bin/agent"));
        assert_eq!(d.args, ["--serve", "8080"]);
        assert!(d.triggers.run_at_load);
        assert_eq!(d.triggers.keep_alive, KeepAlive::No);
        assert!(!d.disabled && !d.env_hidden);
    }

    #[test]
    fn program_wins_over_the_first_argument() {
        let d = def(
            "<key>Label</key><string>x</string>
             <key>Program</key><string>/usr/local/bin/real</string>
             <key>ProgramArguments</key><array><string>shown-as-argv0</string><string>-v</string></array>",
        );
        assert_eq!(d.program.as_deref(), Some("/usr/local/bin/real"));
        assert_eq!(d.args, ["-v"]);
        let only =
            def("<key>Label</key><string>x</string><key>Program</key><string>/bin/x</string>");
        assert_eq!(only.program.as_deref(), Some("/bin/x"));
        assert!(only.args.is_empty());
        let none = def("<key>Label</key><string>x</string>");
        assert_eq!(none.program, None);
    }

    #[test]
    fn keep_alive_as_a_flag_and_as_conditions() {
        let flag = def("<key>Label</key><string>x</string><key>KeepAlive</key><true/>");
        assert_eq!(flag.triggers.keep_alive, KeepAlive::Always);
        let off = def("<key>Label</key><string>x</string><key>KeepAlive</key><false/>");
        assert_eq!(off.triggers.keep_alive, KeepAlive::No);
        let dict = def("<key>Label</key><string>x</string>
             <key>KeepAlive</key>
             <dict><key>SuccessfulExit</key><false/><key>Crashed</key><true/></dict>");
        assert_eq!(
            dict.triggers.keep_alive,
            KeepAlive::When(vec![
                "SuccessfulExit = false".into(),
                "Crashed = true".into()
            ])
        );
    }

    #[test]
    fn a_calendar_interval_as_one_entry_and_as_a_list() {
        let one = def(
            "<key>Label</key><string>x</string>
             <key>StartCalendarInterval</key>
             <dict><key>Hour</key><integer>3</integer><key>Minute</key><integer>15</integer></dict>",
        );
        assert_eq!(
            one.triggers.calendar,
            [Calendar {
                minute: Some(15),
                hour: Some(3),
                ..Calendar::default()
            }]
        );
        let many = def(
            "<key>Label</key><string>x</string>
             <key>StartCalendarInterval</key>
             <array>
               <dict><key>Hour</key><integer>9</integer><key>Minute</key><integer>0</integer><key>Weekday</key><integer>1</integer></dict>
               <dict><key>Minute</key><integer>30</integer></dict>
             </array>",
        );
        assert_eq!(many.triggers.calendar.len(), 2);
        assert_eq!(many.triggers.calendar[0].weekday, Some(1));
        assert_eq!(many.triggers.calendar[1].hour, None);
    }

    #[test]
    fn the_other_triggers_and_keys() {
        let d = def(
            "<key>Label</key><string>x</string>
             <key>StartInterval</key><integer>300</integer>
             <key>WatchPaths</key><array><string>/etc/hosts</string></array>
             <key>QueueDirectories</key><array><string>/var/spool/x</string></array>
             <key>StartOnMount</key><true/>
             <key>Sockets</key><dict><key>Listeners</key><dict><key>SockServiceName</key><string>ssh</string></dict></dict>
             <key>MachServices</key><dict><key>com.example.xpc</key><true/></dict>
             <key>Disabled</key><true/>
             <key>UserName</key><string>_example</string>
             <key>BundleProgram</key><string>Contents/MacOS/helper</string>
             <key>AssociatedBundleIdentifiers</key><array><string>com.example.app</string></array>",
        );
        assert_eq!(d.triggers.interval, Some(300));
        assert_eq!(d.triggers.watch_paths, ["/etc/hosts"]);
        assert_eq!(d.triggers.queue_dirs, ["/var/spool/x"]);
        assert!(d.triggers.start_on_mount);
        assert_eq!(d.triggers.sockets, ["Listeners"]);
        assert_eq!(d.triggers.mach_services, ["com.example.xpc"]);
        assert!(d.disabled);
        assert_eq!(d.user_name.as_deref(), Some("_example"));
        assert_eq!(d.bundle_program.as_deref(), Some("Contents/MacOS/helper"));
        assert_eq!(d.bundle_ids, ["com.example.app"]);
        let one = def(
            "<key>Label</key><string>x</string><key>AssociatedBundleIdentifiers</key><string>com.example.one</string>",
        );
        assert_eq!(one.bundle_ids, ["com.example.one"]);
    }

    #[test]
    fn environment_variables_are_dropped() {
        let d = def("<key>Label</key><string>x</string>
             <key>EnvironmentVariables</key>
             <dict><key>API_TOKEN</key><string>hunter2-secret</string></dict>
             <key>RunAtLoad</key><true/>");
        assert!(d.env_hidden);
        assert!(!d.raw.contains("hunter2") && !d.raw.contains("API_TOKEN"));
        assert!(!d.raw.contains("EnvironmentVariables"));
        assert!(!format!("{d:?}").contains("hunter2"));
        assert!(d.raw.contains("RunAtLoad = true"));
    }

    #[test]
    fn the_raw_text_is_indented() {
        let d = def("<key>Label</key><string>x</string>
             <key>ProgramArguments</key><array><string>/bin/x</string><string>-v</string></array>
             <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
             <key>Empty</key><array/>
             <key>Blob</key><data>AAEC</data>");
        assert_eq!(
            d.raw,
            "Label = \"x\"\nProgramArguments = [\n  \"/bin/x\"\n  \"-v\"\n]\nKeepAlive = {\n  SuccessfulExit = false\n}\nEmpty = []\nBlob = <3 bytes>\n"
        );
    }

    #[test]
    fn what_is_not_a_job_definition_is_an_error() {
        assert!(parse_launchd(b"not a plist at all").is_err());
        assert!(parse_launchd(b"").is_err());
        let array = b"<?xml version=\"1.0\"?><plist version=\"1.0\"><array/></plist>";
        assert_eq!(
            parse_launchd(array).unwrap_err(),
            "the property list is not a dictionary"
        );
    }

    #[test]
    fn a_binary_plist_reads_the_same() {
        let mut dict = Dictionary::new();
        dict.insert("Label".into(), Value::String("com.example.bin".into()));
        dict.insert("RunAtLoad".into(), Value::Boolean(true));
        let mut bytes = Vec::new();
        Value::Dictionary(dict)
            .to_writer_binary(&mut bytes)
            .expect("writes");
        assert!(bytes.starts_with(b"bplist00"));
        let d = parse_launchd(&bytes).expect("parses");
        assert_eq!(d.label, "com.example.bin");
        assert!(d.triggers.run_at_load);
    }

    #[test]
    fn bundle_info() {
        let info = parse_info(&plist(
            "<key>CFBundleIdentifier</key><string>com.example.helper</string>
             <key>CFBundleName</key><string>Helper</string>
             <key>CFBundleExecutable</key><string>helper</string>
             <key>CFBundleVersion</key><string>42</string>
             <key>CFBundleShortVersionString</key><string>1.2</string>",
        ))
        .expect("parses");
        assert_eq!(
            info,
            BundleInfo {
                id: "com.example.helper".into(),
                name: "Helper".into(),
                version: "1.2".into(),
                executable: "helper".into(),
            }
        );
    }
}
