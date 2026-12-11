fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `ignition tailscale` starts with that search.
    ignition::run(std::env::args().nth(1))
}
