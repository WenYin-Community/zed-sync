#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, Command};

struct LspProcess {
    child: Child,
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
}

impl LspProcess {
    fn spawn(
        config_dir: &Path,
        state_dir: &Path,
        data_dir: &Path,
        window_bin: Option<&Path>,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zed-settings-sync-lsp"));
        command
            .env("ZED_CONFIG_DIR", config_dir)
            .env("ZED_SETTINGS_SYNC_STATE_DIR", state_dir)
            .env("ZED_DATA_DIR", data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(window_bin) = window_bin {
            command.env("ZED_SETTINGS_SYNC_WINDOW_BIN", window_bin);
        }
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    async fn send(&mut self, message: &Value) {
        let body = serde_json::to_vec(message).unwrap();
        self.stdin
            .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
            .await
            .unwrap();
        self.stdin.write_all(&body).await.unwrap();
        self.stdin.flush().await.unwrap();
    }

    async fn read(&mut self) -> Value {
        let mut header = Vec::new();
        loop {
            let mut byte = [0_u8; 1];
            self.stdout.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
            if header.ends_with(b"\r\n\r\n") {
                break;
            }
            assert!(header.len() < 16 * 1024, "LSP header is too large");
        }
        let header = String::from_utf8(header).unwrap();
        let length = header
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .trim()
            .parse::<usize>()
            .unwrap();
        let mut body = vec![0_u8; length];
        self.stdout.read_exact(&mut body).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    async fn read_response(&mut self, id: i64) -> Value {
        loop {
            let message = self.read().await;
            if message.get("id").and_then(Value::as_i64) == Some(id) {
                return message;
            }
        }
    }

    async fn shutdown(mut self) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "shutdown",
            "params": null
        }))
        .await;
        let _ = self.read_response(99).await;
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "exit",
            "params": null
        }))
        .await;
        drop(self.stdin);
        let status = tokio::time::timeout(Duration::from_secs(5), self.child.wait())
            .await
            .expect("LSP did not exit")
            .unwrap();
        assert!(status.success());
    }
}

#[tokio::test]
async fn lsp_initializes_and_exposes_settings_commands() {
    let temp = tempfile::tempdir().unwrap();
    let config_dir = temp.path().join("zed");
    let state_dir = temp.path().join("state");
    let data_dir = temp.path().join("data");
    std::fs::create_dir_all(&config_dir).unwrap();
    let settings_path = config_dir.join("settings.json");
    std::fs::write(
        &settings_path,
        r#"{
  "lsp": {
    "settings-sync": {
      "initialization_options": {
        "backend": {"kind": "gist", "gist_id": "test-gist"}
      }
    }
  }
}
"#,
    )
    .unwrap();

    #[cfg(unix)]
    let (window_bin, window_marker) = {
        use std::os::unix::fs::PermissionsExt as _;
        let marker = temp.path().join("window-launched");
        let script = temp.path().join("stub-settings-window.sh");
        std::fs::write(&script, format!("#!/bin/sh\n: > '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        (Some(script), Some(marker))
    };
    #[cfg(not(unix))]
    let (window_bin, window_marker) = (None, None::<std::path::PathBuf>);

    let mut process = LspProcess::spawn(&config_dir, &state_dir, &data_dir, window_bin.as_deref());
    process
        .send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"capabilities": {}}
        }))
        .await;
    let initialize = process.read_response(1).await;
    assert_eq!(
        initialize["result"]["capabilities"]["codeActionProvider"]["resolveProvider"],
        false
    );
    assert!(
        initialize["result"]["capabilities"]["executeCommandProvider"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command == "settings-sync.syncNow")
    );

    process
        .send(&json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        }))
        .await;

    let settings_uri = format!("file://{}", settings_path.display());
    process
        .send(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": {"uri": settings_uri},
                "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 0, "character": 0}
                },
                "context": {"diagnostics": []}
            }
        }))
        .await;
    let response = process.read_response(2).await;
    let actions = response["result"].as_array().unwrap();
    let titles: Vec<&str> = actions
        .iter()
        .filter_map(|action| action["title"].as_str())
        .collect();
    assert!(
        titles
            .iter()
            .any(|title| title.contains("Open Configuration"))
    );
    assert!(titles.iter().any(|title| title.contains("Sync Now")));
    assert!(titles.iter().any(|title| title.contains("Show Status")));

    #[cfg(unix)]
    {
        process
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "workspace/executeCommand",
                "params": {
                    "command": "settings-sync.openConfig",
                    "arguments": []
                }
            }))
            .await;
        let response = process.read_response(3).await;
        assert_eq!(response["result"], Value::Null);
        let marker = window_marker.unwrap();
        for _ in 0..50 {
            if marker.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            marker.exists(),
            "LSP did not launch the native window binary"
        );
    }

    let code_action_schema =
        initialize["result"]["capabilities"]["codeActionProvider"]["codeActionKinds"]
            .as_array()
            .unwrap();
    assert!(code_action_schema.iter().any(|kind| kind == "source"));
    process.shutdown().await;
}
