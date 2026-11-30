# better-discord

Discord Rich Presence for the [Zed](https://zed.dev) editor: a Zed extension plus a small native
language server (`better-discord-server`).

## Why

Zed starts one language-server process per window. A naive presence plugin therefore either fights
over the single Discord connection or reports "Idle" because the focused window is not the one it
is watching. `better-discord` elects one *leader* process that owns the Discord connection; every
other window forwards its activity to the leader over a local socket. The presence shows the file
you touched most recently in any window and only goes idle when *all* windows have been quiet.
If the leader window closes, another window takes over within a few seconds.

### What counts as activity

Zed only talks to an extension through the language server protocol, so activity is whatever Zed
sends to the server: opening, editing, saving and closing files, mouse hover/clicks (`hover`), and
moving the cursor to another line with the keyboard (Zed requests `codeAction` for the new line).
Switching between Zed windows sends nothing by itself; the next interaction in that window counts.
After Discord restarts, the presence reappears on the next activity in Zed.

## Install

1. In Zed run **zed: install dev extension** and select this repository's root directory (clone
   or unzip it first; the extension crate lives at the repo root, the server is the `server/`
   workspace member). On first start the extension downloads the matching `better-discord-server`
   build from this repository's GitHub Releases, so normal users need no manual server install.
2. Developers: a server you install yourself takes precedence over the download.

   ```sh
   cargo install --path server
   ```

   Resolution order: `lsp.better-discord.binary.path`, then `better-discord-server` on `PATH`,
   then the downloaded release (an earlier download is reused if GitHub is unreachable).
3. Create a Discord application at <https://discord.com/developers/applications>, then copy its
   **Application ID**. The name of the application is what Discord shows as "Playing ...".
4. Add the settings below to your Zed `settings.json`.

## Releasing

Bump the versions (`Cargo.toml`, `server/Cargo.toml`, `extension.toml`), then
`git tag vX.Y.Z && git push --tags`. The release workflow builds the server for every supported
platform and attaches the archives to the GitHub release.

## Configuration

```jsonc
"lsp": {
  "better-discord": {
    "binary": { "path": "optional/absolute/path" },
    "initialization_options": {
      "application_id": "REQUIRED",
      "idle_timeout_secs": 300,
      "idle_action": "show_idle",       // or "clear"
      "show_file_name": true,
      "show_workspace": true,
      "base_icons_url": "https://raw.githubusercontent.com/wioenena/better-discord-zed/main/assets/icons/"
    }
  }
}
```

Only `application_id` is required. The leader's configuration wins when windows disagree.
Language icons are loaded from `base_icons_url`, so no Discord art assets need to be uploaded.

## Troubleshooting

- Open Zed's LSP log (**dev: open language server logs**, pick `better-discord`) and look for
  errors. A missing Application ID is reported there as
  `better-discord: set lsp.better-discord.initialization_options.application_id`.
- Set `BETTER_DISCORD_LOG=debug` in the environment Zed is started from to log every LSP event
  the server receives.
- Presence needs the Discord desktop client to be running; the server reconnects automatically
  if Discord is started later.
- `BETTER_DISCORD_SOCKET` overrides the local socket name used for leader election.

## Credits

Language icons and `languages.json` come from [vscord](https://github.com/leonardssh/vscord)
(MIT), via xhyrom/zed-discord-presence. See `assets/LICENSE` and `assets/NOTICE.md`.
