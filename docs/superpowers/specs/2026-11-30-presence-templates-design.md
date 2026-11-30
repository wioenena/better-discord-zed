# Presence text templates (Design)

Date: 2026-11-30 · Status: approved by user in conversation

## Why
Users want to choose the Discord presence text themselves and use extension-provided placeholders,
e.g. `"Working on {file_name}:{line_number}@{column}"`.

## What
Settings (`lsp.better-discord.initialization_options`), all optional:

| Key | Default |
|---|---|
| `details` | `Editing {file_name}` |
| `state` | `Workspace: {workspace}` |
| `large_text` | `{language}` |
| `small_text` | `Zed` |
| `idle.details` | `Idle` |
| `idle.state` | `Workspace: {workspace}` |

Placeholders: `{file_name}`, `{file_path}` (workspace-relative, `/`-separated), `{language}`,
`{workspace}`, `{line_number}` and `{column}` (both 1-based).

Rules
- A placeholder whose value is unavailable (no file yet, no cursor position yet, `show_file_name:false`
  hides `{file_name}`/`{file_path}`, `show_workspace:false` hides `{workspace}`) makes that field fall
  back to its default template; if the default is also unrenderable, the field uses the no-file
  fallback: details `In Zed`, large_text `Zed`, all other fields hidden.
- Unknown `{...}` placeholders are left as-is. An empty template hides the field. Non-string values
  fall back to the default. Existing 2..=128 char clamp still applies.
- Idle uses `idle.*` templates for details/state (placeholders allowed, from the last file); idle
  images/small text unchanged (`zed.png` / `idle.png` / `Idle`).

Cursor position sources: `didChange` (start of the last change), `codeAction` (range start — sent on
keyboard line moves), `hover` and `documentHighlight` (position). Positions are cached per document;
`didOpen`/`didSave` reuse the cached position for that document.

## Approaches
Single option considered sensible: render templates in the leader's aggregator (leader config wins,
as for every other setting). Alternative of rendering in each window was rejected: it would let
windows send pre-rendered strings and duplicate the fallback logic per process.

## Known limit
Discord's 5-updates-per-20 s limit means the line number can lag a few seconds during fast movement.
Out of scope: git branch, line count.
