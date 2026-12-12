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

### WSL

When Zed opens a WSL folder, the server runs inside WSL as a Linux process and cannot open
Discord's Windows named pipe. The extension then also downloads the Windows build and passes its
path in `BETTER_DISCORD_WSL_RELAY`; if no Linux Discord socket is found, the server starts that
`.exe` (through WSL interop) as a relay to Discord. Set `BETTER_DISCORD_WSL_RELAY` yourself in
`lsp.better-discord.binary.env` to use your own Windows build. WSL windows and native Windows
windows elect separate leaders, so with both open the presence can switch between them.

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

## Examples

Ready-to-paste snippets for your Zed `settings.json` (Zed accepts comments there). Replace
`YOUR_APPLICATION_ID` with your Discord Application ID. Every snippet can also be merged into a
project's `.zed/settings.json`; see example 9 for which keys are per window.

### 1. Minimal setup

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID"
      }
    }
  }
}
```

Discord shows `Editing main.rs` with `Workspace: my-project` below it, the language icon and name,
and a timer counting from when the window opened.

### 2. Custom text templates (every placeholder)

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "details": "{file_name} ({language}) - line {line_number}, col {column}",
        "state": "{workspace} on {git_branch}: {file_path} ({line_count} lines)",
        "large_text": "{language} in {workspace}",
        "small_text": "Editing {file_name}"
      }
    }
  }
}
```

Discord shows e.g. `main.rs (Rust) - line 42, col 7` and
`my-project on main: src/main.rs (120 lines)`. A field whose placeholder has no value yet falls
back to its default template (see the rules above); fields are limited to 2..=128 characters.

### 3. Idle behaviour

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "idle_timeout_secs": 120,        // default 300
        "idle_action": "show_idle",      // "show_idle" (default) or "clear"
        "idle": {
          "details": "Away from {file_name}",
          "state": "Back soon ({workspace})"
        }
      }
    }
  }
}
```

After 120 seconds without activity in any window, Discord shows the idle texts with the idle icon.
With `"idle_action": "clear"` the presence is removed instead (the `idle` templates are then unused).

### 4. Hiding parts of the presence

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "show_file_name": false,   // {file_name} and {file_path} become unavailable
        "show_workspace": false,   // {workspace} becomes unavailable
        "state": "",               // an empty template hides the field
        "small_text": ""
      }
    }
  }
}
```

With the default `details` template (`Editing {file_name}`) the hidden file name makes it fall
back to `In Zed`; the empty `state` and `small_text` are not shown at all.

### 5. Git branch and repository button

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "state": "Branch: {git_branch}",
        "show_repository_button": true
      }
    }
  }
}
```

Discord shows `Branch: main` and a `View Repository` button that opens the repository's git
remote URL (only when a remote with an http(s) URL is found). Without a git repository, `state`
falls back to its default template.

### 6. Custom buttons

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "show_repository_button": false,
        "buttons": [
          { "label": "Portfolio", "url": "https://example.com" },
          { "label": "Blog", "url": "https://example.com/blog" }
        ]
      }
    }
  }
}
```

Discord allows at most 2 buttons in total, including the repository button (which takes the first
slot when enabled). Labels are at most 32 characters (longer ones are truncated) and URLs must be
`http://` or `https://` with a host and at most 512 characters; invalid entries are skipped.
Buttons are only visible to other users, not in your own Discord client.

### 7. Timer modes

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "timer": "file"   // "workspace" (default) | "file" | "none"
      }
    }
  }
}
```

`"workspace"` counts the time since the window opened, `"file"` restarts whenever you switch to a
different file, and `"none"` shows no timer.

### 8. Private projects

Global, in your user `settings.json`: every workspace inside these folders is private.

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "private_workspaces": [
          "~/work",                     // "~" expands to your home directory
          "C:/Users/me/clients",        // absolute paths only; relative entries are ignored
          "/home/me/secret-project"
        ]
      }
    }
  }
}
```

Or per project, in that project's `.zed/settings.json`:

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "private": true
      }
    }
  }
}
```

A private window shows only `In Zed` (`Idle` when idle) with the Zed icon: no file, workspace,
branch or buttons. Path matching ignores case and `/` vs `\`, and works per path component
(`~/work` covers `~/work/app` but not `~/workshop`).

### 9. Per-project display overrides

`.zed/settings.json` in one project:

```jsonc
{
  "lsp": {
    "better-discord": {
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",   // repeat it, see above
        "details": "Hacking on {workspace}",
        "state": "{file_name}:{line_number}",
        "timer": "none",
        "buttons": [{ "label": "Docs", "url": "https://example.com/docs" }]
      }
    }
  }
}
```

Windows of this project show these texts; other projects keep your user settings. Per window
(overridable per project): `details`, `state`, `large_text`, `small_text`, `idle.*`,
`show_file_name`, `show_workspace`, `show_repository_button`, `buttons`, `timer`, `private`,
`private_workspaces`. Global (the leader window's value wins, so set them in your user settings):
`application_id`, `idle_timeout_secs`, `idle_action`, `base_icons_url`.

### 10. Icons, server binary and debug logging

```jsonc
{
  "lsp": {
    "better-discord": {
      "binary": {
        "path": "C:/tools/better-discord-server.exe",   // absolute path to the server
        "env": { "BETTER_DISCORD_LOG": "debug" }        // log every LSP event
      },
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",
        "base_icons_url": "https://example.com/icons/"  // serves <key>.png, zed.png, idle.png
      }
    }
  }
}
```

`base_icons_url` replaces where language, `zed` and `idle` icons (`<name>.png`) are loaded from.
`binary.path` skips the `PATH` lookup and the download. Debug output appears in Zed's LSP log
(**dev: open language server logs**).

### 11. Everything, with defaults

```jsonc
{
  "lsp": {
    "better-discord": {
      "binary": {
        // "path": "C:\\path\\to\\better-discord-server.exe",  // optional; omit to use PATH / auto-download
        "env": { "BETTER_DISCORD_LOG": "info" }       // "debug" logs every LSP event
      },
      "initialization_options": {
        "application_id": "YOUR_APPLICATION_ID",      // required, no default
        "idle_timeout_secs": 300,
        "idle_action": "show_idle",                   // or "clear"
        "base_icons_url": "https://raw.githubusercontent.com/wioenena/better-discord-zed/main/assets/icons/",

        "details": "Editing {file_name}",
        "state": "Workspace: {workspace}",
        "large_text": "{language}",
        "small_text": "Zed",
        "idle": {
          "details": "Idle",
          "state": "Workspace: {workspace}"
        },

        "show_file_name": true,
        "show_workspace": true,
        "show_repository_button": false,
        "buttons": [],                                // max 2 incl. repository button
        "timer": "workspace",                         // "workspace" | "file" | "none"
        "private": false,
        "private_workspaces": []                      // absolute or ~ paths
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
