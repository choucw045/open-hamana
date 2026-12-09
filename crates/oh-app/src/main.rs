//! The window. Everything it does lives in the library next door, so the same code
//! can be driven headlessly by the tests and by `--selftest`.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use oh_core::config;
use oh_core::session::Session;

fn main() -> anyhow::Result<()> {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--list-actions") {
        for (name, _) in oh_core::keymap::Action::all() {
            println!("{name}");
        }
        return Ok(());
    }
    if arg.as_deref() == Some("--selftest") {
        let root = std::env::args()
            .nth(2)
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("usage: oh-app --selftest <folder> [pace-ms]"))?;
        let pace = std::env::args()
            .nth(3)
            .and_then(|p| p.parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or_default();
        return oh_app::selftest(root, pace);
    }

    let root = match arg {
        Some(a) => PathBuf::from(a),
        None => {
            let last = Session::load(&config::config_dir()).last_root;
            match last.filter(|p| p.is_dir()) {
                Some(p) => p,
                None => match rfd::FileDialog::new()
                    .set_title("Open a comic folder")
                    .pick_folder()
                {
                    Some(p) => p,
                    None => return Ok(()),
                },
            }
        }
    };

    let session = Session::load(&config::config_dir());
    let size = session.window.unwrap_or([1100.0, 1200.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("open-hamana")
            .with_inner_size(size)
            .with_min_inner_size([480.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "open-hamana",
        options,
        Box::new(move |_cc| Ok(Box::new(oh_app::App::new(root, config::config_dir())?))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
