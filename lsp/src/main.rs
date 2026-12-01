mod backend;

use backend::Backend;
use tower_lsp::LspService;
use tower_lsp::Server;

pub const COMMANDS: [(&str, &str); 3] = [
    (
        "settings-sync.openConfig",
        "Settings Sync: Open Configuration",
    ),
    ("settings-sync.syncNow", "Settings Sync: Sync Now"),
    ("settings-sync.showStatus", "Settings Sync: Show Status"),
];

#[tokio::main]
async fn main() {
    let (config_dir, state_dir, _) = match gui::default_directories() {
        Ok(directories) => directories,
        Err(error) => {
            eprintln!("zed-settings-sync-lsp: cannot resolve directories: {error}");
            std::process::exit(1);
        }
    };

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = LspService::new(|client| Backend::new(client, config_dir, state_dir));
    Server::new(stdin, stdout, socket).serve(service).await;
}
