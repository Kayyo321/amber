//! `amber-gui [--amber PATH]`: Amber's graphical client.

use std::path::PathBuf;

use amber_gui::App;
use eframe::egui;

struct Gui {
    app: App,
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        amber_gui::ui::frame(ui, &mut self.app);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.app.stop();
    }
}

fn usage() -> ! {
    eprintln!("usage: amber-gui [--amber PATH]");
    eprintln!("  --amber PATH  the amber binary (default: $AMBER_BIN, then amber beside this program, then PATH)");
    std::process::exit(2);
}

fn main() -> eframe::Result {
    let mut amber: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--amber") => amber = Some(args.next().map(PathBuf::from).unwrap_or_else(|| usage())),
            Some("-h") | Some("--help") => usage(),
            _ => usage(),
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Amber")
            .with_icon(amber_gui::ui::icon())
            .with_app_id("amber-gui")
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([760.0, 480.0]),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "Amber",
        options,
        Box::new(move |cc| {
            amber_gui::ui::setup_style(&cc.egui_ctx);
            let app = App::with_binary(amber, Some(cc.egui_ctx.clone()));
            Ok(Box::new(Gui { app }))
        }),
    )
}
