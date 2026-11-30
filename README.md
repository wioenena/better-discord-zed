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

Only `application_id` is required. See "Global vs per-window settings" below for which keys the leader decides.
Language icons are loaded from `base_icons_url`, so no Discord art assets need to be uploaded.

### Presence text templates

Optional keys inside `initialization_options`:

| Key | Default |
|---|---|
| `details` | `Editing {file_name}` |
| `state` | `Workspace: {workspace}` |
| `large_text` | `{language}` |
| `small_text` | `Zed` |
| `idle.details` | `Idle` |
| `idle.state` | `Workspace: {workspace}` |

```jsonc
"details": "Working on {file_name}:{line_number}@{column}",
"idle": { "details": "AFK in {workspace}" }
```

| Placeholder | Value |
|---|---|
| `{file_name}` | Current file name |
| `{file_path}` | Workspace-relative path, `/`-separated |
| `{language}` | Language display name |
| `{workspace}` | Workspace name |
| `{line_number}` | Cursor line (1-based) |
| `{column}` | Cursor column (1-based) |
| `{git_branch}` | Current git branch (nearest repository in the workspace folder or a parent folder) |
| `{line_count}` | Number of lines in the current document |

Rules:

- If a placeholder has no value (no file yet, no cursor position yet, or hidden by
  `show_file_name: false` / `show_workspace: false`), the field falls back to its default
  template. If that is unrenderable too, `details` shows `In Zed`, `large_text` shows `Zed`,
  and the other fields are hidden.
- Unknown `{...}` placeholders are left as-is. An empty string hides the field; non-string
  values use the default. Fields are limited to 2..=128 characters.
- Idle uses `idle.details` / `idle.state` with the last file's values; idle images and small
  text are unchanged.
- The cursor position is learned from editor requests (edits, code actions, hover, highlights).
  Discord allows only 5 presence updates per 20 seconds, so the line number can lag a few
  seconds during fast movement.

### Display, privacy, buttons and timer

More optional keys inside `initialization_options`:

| Key | Default | Meaning |
|---|---|---|
| `show_repository_button` | `false` | Adds a `View Repository` button linking to the git remote URL |
| `buttons` | `[]` | Custom buttons: `[{ "label": "Site", "url": "https://..." }]`. Entries need a non-empty `label` (truncated to 32 chars) and an `http://` or `https://` `url`; invalid entries are skipped |
| `timer` | `"workspace"` | `"workspace"` = time since the window opened, `"file"` = time since you switched to the current file, `"none"` = no timer |
| `private` | `false` | Hide all details for this window |
| `private_workspaces` | `[]` | Absolute paths (or starting with `~`, expanded to your home directory); any workspace inside one of them is private (case- and separator-insensitive, matched per path component). Relative entries are ignored and logged |

- The repository button comes first, custom buttons fill the rest; Discord allows at most 2.
- Buttons are only visible to other users, not in your own Discord client.
- A private window shows only `In Zed` (`Idle` when idle) with the Zed icon: no file, workspace,
  branch or buttons. The timer still follows `timer`.
- Privacy is enforced by the window itself before anything is sent, so it also holds when an
  older version of the extension is running in another window and acts as the leader.
- Button and repository URLs must be `http(s)` with a host, without spaces, and at most 512
  characters; others are skipped.

### Global vs per-window settings

`application_id`, `idle_timeout_secs`, `idle_action` and `base_icons_url` are global: the
leader window's values apply. Everything else (templates, `show_file_name`, `show_workspace`,
`show_repository_button`, `buttons`, `timer`, `private`, `private_workspaces`) is per window,
so you can override it per project in the project's `.zed/settings.json`. Zed merges that file
with your user settings; to be safe, repeat `application_id` in the project file too:

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "private": true,
        "timer": "file",
        "buttons": [{ "label": "Docs", "url": "https://example.com/docs" }]
      }
    }
  }
}
```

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
