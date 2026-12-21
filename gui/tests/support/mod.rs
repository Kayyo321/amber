//! Helpers shared by the interface tests.

#![allow(dead_code)]

pub mod fake;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use amber_gui::App;
use amber_gui::client::Client;
use amber_gui::launch::Launcher;
use egui_kittest::Harness;

pub use fake::Fake;

/// An interface connected to `fake`, with a launcher that only records.
pub fn harness(fake: Fake) -> (Harness<'static, App>, Arc<Mutex<Fake>>) {
    let (shared, _) = fake.into_shared();
    let s = shared.clone();
    let connect = Box::new(move || {
        let s2 = s.clone();
        s2.lock().unwrap().reset();
        Ok(Client::in_process(Box::new(move |l: &str| s2.lock().unwrap().handle(l))))
    });
    let app = App::new(PathBuf::from("/usr/bin/amber"), connect, Launcher::recording());
    let mut h = Harness::builder()
        .with_context_setup(amber_gui::ui::setup_style)
        .with_size([1280.0, 1400.0])
        .with_max_steps(40)
        .build_ui_state(|ui, app: &mut App| amber_gui::ui::frame(ui, app), app);
    h.run();
    (h, shared)
}

/// Focuses the text field labelled `label` and types `text` into it.
pub fn type_into(h: &mut Harness<'static, App>, label: &str, text: &str) {
    use egui_kittest::kittest::Queryable;
    h.get_by_label(label).focus();
    h.run();
    h.get_by_label(label).type_text(text);
    h.run();
}
