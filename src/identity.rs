//! The app a program belongs to, and who signed it.

use std::io::Read;
use std::process::{Command, Stdio};

#[derive(Debug, PartialEq)]
pub struct Bundle {
    /// "Safari" for /Applications/Safari.app.
    pub name: String,
    pub path: String,
    /// The program is the app's own executable, not a helper inside it.
    pub main: bool,
}

/// The outermost .app a path lies in.
pub fn bundle(path: &str) -> Option<Bundle> {
    let end = path.find(".app/")? + 4;
    let bundle = &path[..end];
    let name = bundle.rsplit('/').next()?.strip_suffix(".app")?;
    let inside = &path[end + 1..];
    Some(Bundle {
        name: name.to_string(),
        path: bundle.to_string(),
        main: inside
            .strip_prefix("Contents/MacOS/")
            .is_some_and(|exe| !exe.contains('/')),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Signer {
    /// Ships with macOS or is otherwise Apple's own.
    Apple,
    AppStore,
    /// A developer Apple has identified, by name.
    Developer(String),
    /// Signed without an identity: built locally or by a tool like Homebrew or cargo.
    AdHoc,
    Unsigned,
    /// A script: text that an interpreter runs, which is not signed as programs are.
    Script,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub signer: Signer,
    pub identifier: String,
    pub team: String,
    /// Hardened runtime: the system refuses to load unsigned code into it.
    pub hardened: bool,
}

/// Slow (tens of milliseconds, more for big apps): call off the UI thread.
pub fn signature(path: &str) -> Signature {
    if is_script(path) {
        return Signature {
            signer: Signer::Script,
            identifier: String::new(),
            team: String::new(),
            hardened: false,
        };
    }
    let out = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(path)
        .stdin(Stdio::null())
        .output();
    match out {
        // codesign describes on stderr.
        Ok(o) => parse_codesign(&String::from_utf8_lossy(&o.stderr)),
        Err(_) => parse_codesign(""),
    }
}

/// Starts with `#!`.
fn is_script(path: &str) -> bool {
    let mut start = [0u8; 2];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok()
        && start == *b"#!"
}

fn parse_codesign(out: &str) -> Signature {
    let field = |key: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(key))
            .unwrap_or("")
            .to_string()
    };
    let authority = field("Authority=");
    let signer = if out.contains("not signed at all") {
        Signer::Unsigned
    } else if authority.ends_with("Software Signing") {
        Signer::Apple
    } else if authority == "Apple Mac OS Application Signing" {
        Signer::AppStore
    } else if let Some(who) = authority
        .strip_prefix("Developer ID Application: ")
        .or_else(|| authority.strip_prefix("Apple Development: "))
    {
        // "Google LLC (EQHXZ8M8AV)": the team is shown separately.
        Signer::Developer(who.rsplit_once(" (").map_or(who, |(n, _)| n).to_string())
    } else if field("Signature=") == "adhoc" {
        Signer::AdHoc
    } else {
        Signer::Unknown
    };
    let team = field("TeamIdentifier=");
    Signature {
        signer,
        identifier: field("Identifier="),
        team: if team == "not set" {
            String::new()
        } else {
            team
        },
        hardened: out
            .lines()
            .any(|l| l.starts_with("CodeDirectory") && l.contains("runtime")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundles() {
        assert_eq!(
            bundle("/Applications/Safari.app/Contents/MacOS/Safari"),
            Some(Bundle {
                name: "Safari".into(),
                path: "/Applications/Safari.app".into(),
                main: true,
            })
        );
        let helper = bundle(
            "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper",
        )
        .unwrap();
        assert_eq!(helper.name, "Google Chrome");
        assert!(!helper.main);
        assert_eq!(bundle("/usr/bin/ssh"), None);
    }

    #[test]
    fn signatures() {
        let apple = parse_codesign(
            "Executable=/sbin/launchd\nIdentifier=com.apple.xpc.launchd\nCodeDirectory v=20400 size=1646 flags=0x0(none) hashes=39+9 location=embedded\nSignature size=4202\nAuthority=macOS Software Signing\nAuthority=Apple Code Signing Certification Authority\nAuthority=Apple Root CA\nTeamIdentifier=not set\n",
        );
        assert_eq!(apple.signer, Signer::Apple);
        assert_eq!(apple.identifier, "com.apple.xpc.launchd");
        assert_eq!(apple.team, "");
        assert!(!apple.hardened);

        let dev = parse_codesign(
            "Identifier=com.google.Chrome\nCodeDirectory v=20500 size=1821 flags=0x12a00(kill,restrict,library-validation,runtime) hashes=46+7 location=embedded\nAuthority=Developer ID Application: Google LLC (EQHXZ8M8AV)\nAuthority=Developer ID Certification Authority\nTeamIdentifier=EQHXZ8M8AV\n",
        );
        assert_eq!(dev.signer, Signer::Developer("Google LLC".into()));
        assert_eq!(dev.team, "EQHXZ8M8AV");
        assert!(dev.hardened);

        let adhoc = parse_codesign(
            "Identifier=cargo-5555\nCodeDirectory v=20400 size=193287 flags=0x2(adhoc) hashes=6034+2 location=embedded\nSignature=adhoc\nTeamIdentifier=not set\n",
        );
        assert_eq!(adhoc.signer, Signer::AdHoc);
        assert_eq!(
            parse_codesign("/tmp/x: code object is not signed at all\n").signer,
            Signer::Unsigned
        );
        assert_eq!(parse_codesign("").signer, Signer::Unknown);
    }

    /// Runs codesign on launchd: macOS only.
    #[cfg(target_os = "macos")]
    #[test]
    fn this_machine_signs_as_expected() {
        // launchd is Apple's on every Mac; a shell script is not signed at all.
        assert_eq!(signature("/sbin/launchd").signer, Signer::Apple);
        let script = std::env::temp_dir().join(format!("ignition-test-{}.sh", std::process::id()));
        std::fs::write(&script, "#!/bin/sh\necho hi\n").expect("writes");
        let signer = signature(&script.to_string_lossy()).signer;
        let _ = std::fs::remove_file(&script);
        assert_eq!(signer, Signer::Script);
    }
}
