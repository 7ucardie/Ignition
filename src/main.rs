#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arg = std::env::args().nth(1);
    // Patina starts Ignition this way to draw it inside its own window.
    if arg.as_deref() == Some(ignition::module::ARG) {
        return Ok(ignition::serve_module()?);
    }
    // `ignition tailscale` starts with that search.
    ignition::run(arg)
}

/// The window is macOS only; on Linux there is ignition-cli.
#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("ignition: the window is macOS only; on this system use ignition-cli");
    std::process::exit(1);
}
