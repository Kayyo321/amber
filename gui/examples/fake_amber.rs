//! A stand-in for `amber client` that serves scripted demonstration data.
//! Run the interface against it: `amber-gui --amber target/debug/examples/fake_amber`.
//! `FAKE_AMBER_PROTECTION=degraded` makes the first workspace degraded.

#[path = "../tests/support/fake.rs"]
mod fake;

use std::io::{BufRead, Write};

fn main() {
    if std::env::args().nth(1).as_deref() != Some("client") {
        eprintln!("usage: fake_amber client");
        std::process::exit(2);
    }
    let mut f = fake::Fake::demo();
    if let Ok(p) = std::env::var("FAKE_AMBER_PROTECTION") {
        let w = &mut f.workspaces[0];
        w.protection = p.as_str().into();
        w.notes = vec![
            "3 tracked files changed outside the mount since it was mounted".into(),
            "run a check, or review the changes found outside the mount".into(),
        ];
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let reply = f.handle(&line);
        if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}
