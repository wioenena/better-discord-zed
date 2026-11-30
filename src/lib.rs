use std::fs;
use zed_extension_api::{
    self as zed, settings::LspSettings, DownloadedFileType, GithubReleaseOptions, LanguageServerId,
    LanguageServerInstallationStatus as Status, Result,
};

const SERVER_ID: &str = "better-discord";
const SERVER_BINARY: &str = "better-discord-server";
const DIR_PREFIX: &str = "better-discord-server-";
const REPO: &str = "wioenena/better-discord-zed";

#[derive(Default)]
struct BetterDiscord {
    cached_binary: Option<String>,
}

impl BetterDiscord {
    fn binary_name() -> &'static str {
        match zed::current_platform().0 {
            zed::Os::Windows => "better-discord-server.exe",
            _ => SERVER_BINARY,
        }
    }

    /// Any previously downloaded `better-discord-server-*/<binary>` in the work dir.
    fn downloaded_fallback() -> Option<String> {
        fs::read_dir(".")
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(DIR_PREFIX))
            .map(|name| format!("{name}/{}", Self::binary_name()))
            .find(|path| fs::metadata(path).is_ok())
    }

    fn download(id: &LanguageServerId) -> Result<String> {
        zed::set_language_server_installation_status(id, &Status::CheckingForUpdate);
        let release = zed::latest_github_release(
            REPO,
            GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        )?;

        let (os, arch) = zed::current_platform();
        let arch = match arch {
            zed::Architecture::Aarch64 => "aarch64",
            zed::Architecture::X8664 => "x86_64",
            zed::Architecture::X86 => return Err("32-bit x86 is not supported".into()),
        };
        let (os, ext, file_type) = match os {
            zed::Os::Windows => ("pc-windows-msvc", "zip", DownloadedFileType::Zip),
            zed::Os::Mac => ("apple-darwin", "tar.gz", DownloadedFileType::GzipTar),
            zed::Os::Linux => ("unknown-linux-gnu", "tar.gz", DownloadedFileType::GzipTar),
        };
        let asset_name = format!("{SERVER_BINARY}-{arch}-{os}.{ext}");
        let asset = release
            .assets
            .iter()
            .find(|a| a.name == asset_name)
            .ok_or_else(|| format!("release {} has no asset {asset_name}", release.version))?;

        let dir = format!("{DIR_PREFIX}{}", release.version);
        let path = format!("{dir}/{}", Self::binary_name());
        if fs::metadata(&path).is_err() {
            zed::set_language_server_installation_status(id, &Status::Downloading);
            zed::download_file(&asset.download_url, &dir, file_type)?;
            zed::make_file_executable(&path)?;
            for entry in fs::read_dir(".").map_err(|e| e.to_string())?.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(DIR_PREFIX) && name != dir {
                    fs::remove_dir_all(entry.path()).ok();
                }
            }
        }
        zed::set_language_server_installation_status(id, &Status::None);
        Ok(path)
    }

    fn resolve(&mut self, id: &LanguageServerId, worktree: &zed::Worktree) -> Result<String> {
        if let Some(path) = worktree.which(SERVER_BINARY) {
            return Ok(path);
        }
        if let Some(path) = self
            .cached_binary
            .as_ref()
            .filter(|p| fs::metadata(p).is_ok())
        {
            return Ok(path.clone());
        }
        let path = match Self::download(id) {
            Ok(path) => path,
            Err(err) => {
                zed::set_language_server_installation_status(id, &Status::None);
                Self::downloaded_fallback().ok_or_else(|| {
                    format!(
                        "{SERVER_BINARY} not found and could not be downloaded: {err}. Install it \
                         with `cargo install --path server` or set lsp.{SERVER_ID}.binary.path"
                    )
                })?
            }
        };
        self.cached_binary = Some(path.clone());
        Ok(path)
    }
}

impl zed::Extension for BetterDiscord {
    fn new() -> Self {
        Self::default()
    }

    fn language_server_command(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let binary = LspSettings::for_worktree(SERVER_ID, worktree)?.binary;

        let command = match binary.as_ref().and_then(|b| b.path.clone()) {
            Some(path) => path,
            None => self.resolve(language_server_id, worktree)?,
        };

        let args = binary
            .as_ref()
            .and_then(|b| b.arguments.clone())
            .unwrap_or_default();

        let mut env = worktree.shell_env();
        if let Some(extra) = binary.and_then(|b| b.env) {
            env.extend(extra);
        }

        Ok(zed::Command { command, args, env })
    }

    fn language_server_initialization_options(
        &mut self,
        _language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<Option<zed::serde_json::Value>> {
        Ok(LspSettings::for_worktree(SERVER_ID, worktree)?.initialization_options)
    }
}

zed::register_extension!(BetterDiscord);
