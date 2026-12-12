//! `ignition --patina-module` as Patina starts it: it says hello, draws a first frame when asked,
//! and quits when told to or when Patina goes away.

// The module draws the window, which is macOS only.
#![cfg(target_os = "macos")]

use ignition::module::{self, FromModule, ToModule};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn start() -> Child {
    Command::new(env!("CARGO_BIN_EXE_ignition"))
        .arg(module::ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("ignition starts")
}

fn send(child: &mut Child, message: &ToModule) {
    module::write_frame(child.stdin.as_mut().unwrap(), &module::encode(message)).unwrap();
}

fn next(child: &mut Child) -> (Vec<u8>, FromModule) {
    let bytes = module::read_frame(child.stdout.as_mut().unwrap())
        .unwrap()
        .expect("a message");
    let message = module::decode(&bytes).unwrap();
    (bytes, message)
}

fn ends_within(child: &mut Child, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

fn frame(time: f64) -> ToModule {
    ToModule::Frame(Box::new(module::Frame {
        input: eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(1400.0, 860.0),
            )),
            time: Some(time),
            ..Default::default()
        },
        pixels_per_point: 2.0,
        visuals: Some(eframe::egui::Visuals::dark()),
        active: true,
    }))
}

#[test]
fn answers_hello_and_draws_a_first_frame() {
    let mut child = start();
    send(
        &mut child,
        &ToModule::Hello {
            protocol: module::PROTOCOL,
            patina: "0.0.0-test".to_string(),
        },
    );
    let (bytes, hello) = next(&mut child);
    assert_eq!(module::hello_protocol(&bytes), Some(module::PROTOCOL));
    let FromModule::Hello { name, .. } = hello else {
        panic!("the first message is a hello")
    };
    assert_eq!(name, "Ignition");

    let sent = Instant::now();
    send(&mut child, &frame(0.0));
    let (bytes, mut output) = loop {
        match next(&mut child) {
            (bytes, FromModule::Output(output)) => break (bytes, output),
            // Background work asking for frames may come first.
            (_, FromModule::Repaint { .. }) => {}
            (_, FromModule::Hello { .. }) => panic!("a second hello"),
            (_, FromModule::Dialog(_)) => panic!("asks for no file panel"),
        }
    };
    eprintln!(
        "first frame: {} bytes, {} meshes, round trip {:?}",
        bytes.len(),
        output.meshes.len(),
        sent.elapsed()
    );
    assert!(output.drawn);
    assert!(!output.meshes.is_empty());
    // The font atlas comes with the first frame.
    assert!(!output.textures.set.is_empty());
    let menus = output.menus.take().expect("menus with the first frame");
    let titles: Vec<&str> = menus.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(titles, ["File", "View", "Item"]);

    // A second frame with nothing new: no fonts again, no menus again.
    send(&mut child, &frame(0.1));
    let output = loop {
        if let (_, FromModule::Output(output)) = next(&mut child) {
            break output;
        }
    };
    assert!(output.menus.is_none());

    send(&mut child, &ToModule::Quit);
    assert!(ends_within(&mut child, Duration::from_secs(5)));
}

#[test]
fn quits_when_patina_goes_away() {
    let mut child = start();
    send(
        &mut child,
        &ToModule::Hello {
            protocol: module::PROTOCOL,
            patina: "0.0.0-test".to_string(),
        },
    );
    let _ = next(&mut child);
    drop(child.stdin.take());
    assert!(ends_within(&mut child, Duration::from_secs(5)));
}

#[test]
fn leaves_a_patina_of_another_protocol() {
    let mut child = start();
    send(
        &mut child,
        &ToModule::Hello {
            protocol: module::PROTOCOL + 1,
            patina: "99.0.0".to_string(),
        },
    );
    // It still says who it is, so that Patina can say which side needs an update.
    let (bytes, _) = next(&mut child);
    assert_eq!(module::hello_protocol(&bytes), Some(module::PROTOCOL));
    assert!(ends_within(&mut child, Duration::from_secs(5)));
}
