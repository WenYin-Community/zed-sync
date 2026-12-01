use std::fs;

use zed_extension_api::{self as zed, LanguageServerInstallationStatus};

const LANGUAGE_SERVER_ID: &str = "zed-settings-sync-lsp";
const REPOSITORY: &str = "WenYin-Community/zed-sync";

struct SettingsSyncExtension {
    cached_binary_path: Option<String>,
}

impl SettingsSyncExtension {
    fn fallback_path(&mut self) -> Result<String, String> {
        if let Some(path) = &self.cached_binary_path
            && fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
        {
            return Ok(path.clone());
        }
        if fs::metadata(LANGUAGE_SERVER_ID).is_ok_and(|metadata| metadata.is_file()) {
            let path = LANGUAGE_SERVER_ID.to_owned();
            self.cached_binary_path = Some(path.clone());
            return Ok(path);
        }
        Err(
            "settings-sync language server binary was not found in PATH or the extension directory"
                .to_owned(),
        )
    }

    fn language_server_binary_path(
        &mut self,
        language_server_id: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<String, String> {
        if let Some(path) = worktree.which(LANGUAGE_SERVER_ID) {
            return Ok(path);
        }
        if let Some(path) = &self.cached_binary_path
            && fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
        {
            return Ok(path.clone());
        }

        zed::set_language_server_installation_status(
            language_server_id,
            &LanguageServerInstallationStatus::CheckingForUpdate,
        );
        let release = zed::latest_github_release(
            REPOSITORY,
            zed::GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        )?;

        let (platform, arch) = zed::current_platform();
        let architecture = match arch {
            zed::Architecture::Aarch64 => "aarch64",
            zed::Architecture::X8664 => "x86_64",
            zed::Architecture::X86 => "i686",
        };
        let (operating_system, archive_extension) = match platform {
            zed::Os::Mac => ("apple-darwin", "tar.gz"),
            zed::Os::Linux => ("unknown-linux-gnu", "tar.gz"),
            zed::Os::Windows => ("pc-windows-msvc", "zip"),
        };
        let asset_name =
            format!("{LANGUAGE_SERVER_ID}-{architecture}-{operating_system}.{archive_extension}");
        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == asset_name)
            .ok_or_else(|| format!("no release asset found matching {asset_name}"))?;

        let version_dir = format!("{LANGUAGE_SERVER_ID}-{}", release.version);
        let binary_name = if platform == zed::Os::Windows {
            format!("{LANGUAGE_SERVER_ID}.exe")
        } else {
            LANGUAGE_SERVER_ID.to_owned()
        };
        let binary_path = format!("{version_dir}/{binary_name}");

        if !fs::metadata(&binary_path).is_ok_and(|metadata| metadata.is_file()) {
            zed::set_language_server_installation_status(
                language_server_id,
                &LanguageServerInstallationStatus::Downloading,
            );
            zed::download_file(
                &asset.download_url,
                &version_dir,
                match platform {
                    zed::Os::Mac | zed::Os::Linux => zed::DownloadedFileType::GzipTar,
                    zed::Os::Windows => zed::DownloadedFileType::Zip,
                },
            )
            .map_err(|error| format!("failed to download settings-sync LSP: {error}"))?;
            let asset_binary = format!("{version_dir}/{binary_name}");
            zed::make_file_executable(&asset_binary)
                .map_err(|error| format!("failed to make LSP executable: {error}"))?;
        }

        self.cached_binary_path = Some(binary_path.clone());
        Ok(binary_path)
    }
}

impl zed::Extension for SettingsSyncExtension {
    fn new() -> Self {
        Self {
            cached_binary_path: None,
        }
    }

    fn language_server_command(
        &mut self,
        language_server_id: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<zed::Command> {
        let path = match self.language_server_binary_path(language_server_id, worktree) {
            Ok(path) => path,
            Err(release_error) => self.fallback_path().map_err(|fallback_error| {
                format!(
                    "failed to locate settings-sync LSP: {release_error}; local fallback: {fallback_error}"
                )
            })?,
        };
        Ok(zed::Command {
            command: path,
            args: Vec::new(),
            env: Vec::new(),
        })
    }
}

zed::register_extension!(SettingsSyncExtension);
