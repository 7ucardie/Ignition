//! System extensions as `systemextensionsctl list` prints them.

use std::process::{Command, Stdio};

#[derive(Debug, PartialEq)]
pub struct SystemExtension {
    /// "network_extension", "driver_extension", "endpoint_security".
    pub category: String,
    pub enabled: bool,
    pub active: bool,
    pub team: String,
    pub bundle_id: String,
    pub version: String,
    pub name: String,
    /// "activated enabled", "terminated waiting to uninstall on reboot".
    pub state: String,
}

/// A `--- category (hint)` line, a line of column names, then one line per extension with
/// tabs between the columns: enabled, active, teamID, bundleID (version), name, [state].
pub fn parse_systemextensions(out: &str) -> Vec<SystemExtension> {
    let mut category = String::new();
    let mut found = Vec::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("--- ") {
            let id = rest.split_whitespace().next().unwrap_or("");
            category = id
                .strip_prefix("com.apple.system_extension.")
                .unwrap_or(id)
                .to_string();
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 || cols[0] == "enabled" {
            continue;
        }
        let (bundle_id, version) = match cols[3].rsplit_once(" (") {
            Some((id, version)) => (id, version.trim_end_matches(')')),
            None => (cols[3], ""),
        };
        found.push(SystemExtension {
            category: category.clone(),
            enabled: cols[0].trim() == "*",
            active: cols[1].trim() == "*",
            team: cols[2].trim().to_string(),
            bundle_id: bundle_id.trim().to_string(),
            version: version.to_string(),
            name: cols[4].trim().to_string(),
            state: cols[5]
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string(),
        });
    }
    found
}

pub fn read() -> Vec<SystemExtension> {
    let out = Command::new("/usr/bin/systemextensionsctl")
        .arg("list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) => parse_systemextensions(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list() {
        let found = parse_systemextensions(
            "3 extension(s)\n--- com.apple.system_extension.network_extension (Go to 'System Settings > General > Login Items & Extensions > Network Extensions' to modify these system extension(s))\nenabled\tactive\tteamID\tbundleID (version)\tname\t[state]\n\t\tABCDE12345\tcom.example.vpn.network-extension (1.4.7/101.4.7)\tExample Network Extension\t[terminated waiting to uninstall on reboot]\n*\t*\tABCDE12345\tcom.example.vpn.network-extension (1.6.4/101.6.4)\tExample Network Extension\t[activated enabled]\n--- com.apple.system_extension.endpoint_security\nenabled\tactive\tteamID\tbundleID (version)\tname\t[state]\n*\t\tZYXWV98765\tcom.example.guard (2.0/7)\tGuard\t[activated waiting for user]\n",
        );
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[1],
            SystemExtension {
                category: "network_extension".into(),
                enabled: true,
                active: true,
                team: "ABCDE12345".into(),
                bundle_id: "com.example.vpn.network-extension".into(),
                version: "1.6.4/101.6.4".into(),
                name: "Example Network Extension".into(),
                state: "activated enabled".into(),
            }
        );
        assert!(!found[0].enabled && !found[0].active);
        assert_eq!(found[0].state, "terminated waiting to uninstall on reboot");
        assert_eq!(found[2].category, "endpoint_security");
        assert!(found[2].enabled && !found[2].active);
    }

    #[test]
    fn none() {
        assert!(parse_systemextensions("0 extension(s)\n").is_empty());
        assert!(parse_systemextensions("").is_empty());
    }
}
