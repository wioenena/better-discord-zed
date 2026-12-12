use std::fs;
use zed_extension_api::{
    self as zed, settings::LspSettings, DownloadedFileType, GithubReleaseOptions, LanguageServerId,
    LanguageServerInstallationStatus as Status, Result,
};

const SERVER_ID: &str = "better-discord";
const SERVER_BINARY: &str = "better-discord-server";
const DIR_PREFIX: &str = "better-discord-server-";
const REPO: &str = "wioenena/better-discord-zed";
/// Windows build used as the Discord pipe relay inside WSL.
const RELAY_DIR_PREFIX: &str = "better-discord-relay-";
const RELAY_BINARY: &str = "better-discord-server.exe";
const RELAY_ENV: &str = "BETTER_DISCORD_WSL_RELAY";

#[derive(Default)]
struct BetterDiscord {
    cached_binary: Option<String>,
    cached_relay: Option<String>,
}

impl BetterDiscord {
    fn binary_name() -> &'static str {
        match zed::current_platform().0 {
            zed::Os::Windows => "better-discord-server.exe",
            _ => SERVER_BINARY,
        }
    }

    fn arch() -> Result<&'static str> {
        match zed::current_platform().1 {
            zed::Architecture::Aarch64 => Ok("aarch64"),
            zed::Architecture::X8664 => Ok("x86_64"),
            zed::Architecture::X86 => Err("32-bit x86 is not supported".into()),
        }
    }

    /// Downloads `<SERVER_BINARY>-<arch>-<os>.<ext>` from the latest release into
    /// `<dir_prefix><version>/` (removing older versions) and returns the path of `binary`.
    fn download_asset(
        id: &LanguageServerId,
        os: zed::Os,
        dir_prefix: &str,
        binary: &str,
    ) -> Result<String> {
        zed::set_language_server_installation_status(id, &Status::CheckingForUpdate);
        let release = zed::latest_github_release(
            REPO,
            GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        )?;

        let arch = Self::arch()?;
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

        let dir = format!("{dir_prefix}{}", release.version);
        let path = format!("{dir}/{binary}");
        if fs::metadata(&path).is_err() {
            zed::set_language_server_installation_status(id, &Status::Downloading);
            zed::download_file(&asset.download_url, &dir, file_type)?;
            zed::make_file_executable(&path)?;
            for entry in fs::read_dir(".").map_err(|e| e.to_string())?.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(dir_prefix) && name != dir {
                    fs::remove_dir_all(entry.path()).ok();
                }
            }
        }
        zed::set_language_server_installation_status(id, &Status::None);
        Ok(path)
    }

    fn download(id: &LanguageServerId) -> Result<String> {
        Self::download_asset(
            id,
            zed::current_platform().0,
            DIR_PREFIX,
            Self::binary_name(),
        )
    }

    /// Any previously downloaded `<prefix>*/<binary>` in the work dir.
    fn any_downloaded(prefix: &str, binary: &str) -> Option<String> {
        fs::read_dir(".")
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(prefix))
            .map(|name| format!("{name}/{binary}"))
            .find(|path| fs::metadata(path).is_ok())
    }

    /// Absolute path of the Windows build, downloaded on demand. Inside WSL, the Linux server
    /// starts it to reach Discord's Windows named pipe.
    fn resolve_relay(&mut self, id: &LanguageServerId) -> Option<String> {
        if let Some(path) = self
            .cached_relay
            .as_ref()
            .filter(|p| fs::metadata(p).is_ok())
        {
            return Some(path.clone());
        }
        let path = match Self::download_asset(id, zed::Os::Windows, RELAY_DIR_PREFIX, RELAY_BINARY)
        {
            Ok(path) => path,
            Err(_) => {
                zed::set_language_server_installation_status(id, &Status::None);
                Self::any_downloaded(RELAY_DIR_PREFIX, RELAY_BINARY)?
            }
        };
        let abs = std::env::current_dir()
            .ok()?
            .join(path)
            .to_string_lossy()
            .into_owned();
        self.cached_relay = Some(abs.clone());
        Some(abs)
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
                Self::any_downloaded(DIR_PREFIX, Self::binary_name()).ok_or_else(|| {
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
        let in_wsl = matches!(zed::current_platform().0, zed::Os::Linux)
            && env
                .iter()
                .any(|(k, v)| k == "WSL_DISTRO_NAME" && !v.is_empty());
        if in_wsl && !env.iter().any(|(k, _)| k == RELAY_ENV) {
            if let Some(relay) = self.resolve_relay(language_server_id) {
                env.push((RELAY_ENV.to_string(), relay));
            }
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
