#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Mutex;

use gui::GuiServer;
use tauri::{Manager as _, WebviewUrl, WebviewWindowBuilder};

struct EmbeddedServer(Mutex<Option<GuiServer>>);

impl Drop for EmbeddedServer {
    fn drop(&mut self) {
        if let Ok(mut server) = self.0.lock()
            && let Some(server) = server.take()
        {
            server.abort();
        }
    }
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let (config_dir, state_dir, zed_data_dir) = gui::default_directories()?;
            let server =
                tauri::async_runtime::block_on(gui::spawn(config_dir, state_dir, zed_data_dir))?;
            let url = server.url.parse::<tauri::Url>()?;
            let window = WebviewWindowBuilder::new(app, "settings", WebviewUrl::External(url))
                .title("Zed Settings Sync")
                .inner_size(880.0, 680.0)
                .min_inner_size(700.0, 520.0)
                .resizable(true)
                .visible(true)
                .focused(true)
                .center()
                .build()?;
            let size = window.inner_size()?;
            let scale = window.scale_factor()?;
            eprintln!(
                "settings window ready: {:.0}x{:.0} logical, {}x{} physical, scale={scale}",
                f64::from(size.width) / scale,
                f64::from(size.height) / scale,
                size.width,
                size.height
            );
            app.manage(EmbeddedServer(Mutex::new(Some(server))));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("failed to run Zed Settings Sync settings window");
}
