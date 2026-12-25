# Auto-Ask Nudge (`AskUserQuestion`) Specification

Rusterm can automatically nudge a Claude Code session when it finishes a turn (`Working -> Done`, non-`BlockKind::Question`) with a plain-text choice or decision question that should have been presented through Claude Code's structured `AskUserQuestion` tool.

## 1. Four-Tier Feature Flags (App → Profile → Workspace → Tab)

Rusterm organizes toggleable behaviors under an extensible **Feature Flags** architecture (`GlobalFeatureFlags` at App level, `FeatureOverrides` at Profile, Workspace and Tab levels) so future features plug into the same UI list, persistence, and inheritance chain while keeping out-of-the-box defaults clean. `auto_nudge` is the first flag in this list:

| Level | UI Surface | Type | Allowed Values | Default | Semantics |
|---|---|---|---|---|---|
| **App (Global)** | App Settings (`⌘,` / sidebar `Settings`) → `Feature flags` list | `GlobalFeatureFlags` (`bool` per flag) | `Off` (`false`) / `On` (`true`) | `Off` (`false`) | Out-of-the-box app default (no `Inherit` state at Global). |
| **Profile** | Profile settings → Feature flags | `FeatureOverrides` | `Inherit` / `On` / `Off` | `Inherit` | Falls back to App Settings. |
| **Workspace** | Workspace Settings → `Feature flags` list | `FeatureOverrides` (`FeatureFlag` per flag) | `Inherit` / `On` / `Off` | `Inherit` | `Inherit` delegates to the Profile; `On`/`Off` overrides for this workspace. |
| **Tab** | Tab Settings (Session title header → `Feature flags` list) | `FeatureOverrides` (`FeatureFlag` per flag) | `Inherit` / `On` / `Off` | `Inherit` | `Inherit` delegates to Workspace; `On`/`Off` overrides for this tab. |

### Effective Resolution

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeatureFlag {
    #[default]
    Inherit,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalFeatureFlags {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_nudge: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureOverrides {
    #[serde(default, skip_serializing_if = "FeatureFlag::is_inherit")]
    pub auto_nudge: FeatureFlag,
}
```

All 54 combinations of App (2) × Profile (3) × Workspace (3) × Tab (3) follow the same rule. Resolve the first explicit value in this order.

1. Tab overrides its workspace.
2. Workspace overrides its profile.
3. Profile overrides App Settings.
4. App Settings provides the final boolean, initially off.

## 2. Persistence (`workspaces.json`, `VERSION = 2`)

Legacy v1 workspaces migrate to Default with profile overrides set to Inherit. Rusterm keeps a v1 backup.

- `Saved.features: GlobalFeatureFlags`
- `SavedDesk.profile.features: FeatureOverrides`
- `SavedWorkspace.features: FeatureOverrides` (`#[serde(default, skip_serializing_if = "FeatureOverrides::is_default")]`)
- `SavedTab.features: FeatureOverrides` (`#[serde(default, skip_serializing_if = "FeatureOverrides::is_default")]`)

### Tab Lifecycle Guarantees

- **New workspace / new tab**: always initialized to `FeatureOverrides::default()` (all `Inherit`).
- **Soft-close (`⌘W`) & Reopen (`⌘⇧T`)**: `ClosedTab` preserves `features: FeatureOverrides` across both live grace-pool revival (within 60s) and cold reopen, then re-syncs the effective values to `rustermd`.

## 3. GUI ↔ `rustermd` Daemon Synchronization

`AutoNudgeEngine` runs inside the background `rustermd` PTY daemon (`rusterm-auto-nudge` worker thread, `Condvar`-driven, completely off the UI thread).

- **Source of truth**: The 4-tier flags live in GUI state (`Rusterm` + `store.rs`). `rustermd` maintains `global_enabled: bool` and `session_enabled: HashMap<u64, bool>`.
- **Sync triggers**: Whenever Global, Profile, Workspace, or Tab `auto_nudge` changes, when a new tab attaches, when a tab is reopened, or when GUI re-attaches to an existing `rustermd`, GUI sends `SetAutoNudge { global: Option<bool>, sessions: Vec<(u64, bool)> }`.
- **Immediate cancellation on disable**: If a session's effective value transitions `true -> false` while a 1.5s debounce is pending, `AutoNudgeEngine` clears `pending = None` immediately so no stale nudge can fire.
- **Detached background execution**: When the user quits GUI via the Quit Choice Dialog with **Detach (Keep running in background)**, `rustermd` retains each session's last synced effective flag.
- **One tab cannot stop the others** (#347): one thread looks at the tabs, one after the other. When a look fails (a panic in the code that reads the tab), only this look ends. The nudge that was due is dropped, so nothing is tried again without a pause, and the next turn of the tab is looked at as any other. The locks go on too, and the engine keeps what it knew. The failure is one line on the error output of `rustermd`, with the number of the tab and the place in the code. The message that Rust writes by itself is kept back during a look, because it can quote the text of the tab. A `rustermd` that the window started has no error output, so the line is seen only when it was started by hand.
- **Notice feedback loop**: When `rustermd` actually sends a nudge, it emits `DaemonEvent::AutoNudgeFired { id, reason, debounce_ms }` so the GUI displays the 40px inline notice strip on that tab.

## 4. Transcript Discovery & Performance (`src/claude_session.rs`)

1. **Exact `session_id` lookup first**: Uses Rusterm's zero-subprocess `libproc` detection (`~/.claude/sessions/<pid>.json`) to resolve the tab's exact Claude Code `session_id`, then reads `~/.claude/projects/<encoded-cwd>/<session_id>.jsonl` directly. This avoids cross-tab misreads when multiple Claude Code tabs share the same repository folder.
2. **Fallback**: If `session_id` is unavailable or the file does not exist yet, falls back to the newest `.jsonl` in `<encoded-cwd>/`, and finally to the trailing 40 terminal lines (`from_tail_lines`).
3. **Tail-seek JSONL reading**: `extract_latest_assistant_turn_from_file` seeks to the last `256 KiB` of the `.jsonl` file (expanding only if no assistant record is found) rather than loading multi-megabyte transcripts into memory on every turn.

## 5. Classification, Debounce & Anti-Loop Rules (`src/auto_nudge.rs`)

- **Trigger**: Only on `Program::Claude` transition `State::Working -> State::Done` with `block_kind.is_none()`.
- **Debounce**: `1500 ms` (`DEFAULT_DEBOUNCE`). Cancelled immediately on any human input (`user_input_seq` increment), state change away from `Done`, `BlockKind::Question`, or flag disable.
- **Anti-loop**:
  - Never nudges the same `turn_key` (JSONL `uuid` / `message.id` or tail hash) twice.
  - At most **1 nudge between human inputs** (`nudged_since_human_input`), reset only when the user types or Claude enters `BlockKind::Question`.
  - Never nudges if `turn.used_ask_user_question == true`.
- **The user's draft**: types only when the input box of Claude Code is empty. With a draft in it, or when it cannot be read, this nudge is skipped ([message-and-draft.md](message-and-draft.md)).
- **Fail-closed exclusions (checked first)**:
  - Manual terminal command checklists (`! <cmd>`, `run manually`, `手動執行`, `請在終端機執行`).
  - Explicit plain-text fallback explanations mentioning `AskUserQuestion`.
  - Polite sign-offs（「還有什麼需要幫忙的嗎」「let me know if you need anything else」等）。
- **Positive triggers (tightened to reduce false positives)**:
  - Explicit choice prompts（「請回「」「請選擇」「要選哪個」「which option」「please choose」等）。
  - `Option A`/`Option B` or `Option 1`/`Option 2` pairs **only when paired with a question mark (`?`/`？`) or explicit choice prompt** (prevents false positives on technical prose discussing options).
  - Option list (`>= 2` numbered/lettered/bulleted items) adjacent to a trailing decision question (excluding generic summary + "這樣可以嗎？" / "looks good?" sign-offs).
  - Direct binary proceed/confirmation questions（「要繼續嗎」「要我直接…嗎」「Should I proceed」等）。

## 6. UI & Design References

Design canvas: **Rusterm Design** (Claude Design): https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy
The screens were ported from the Stitch project `projects/1243902359836146073`. That project is a reference only and is not updated any more.

- **App Settings Dialog (`⌘,` / sidebar `Settings`)**: `Feature flags` section + scalable flag list; each flag has a 2-segment (`Off | On`) control with sensible out-of-the-box defaults.
- **Profile settings** shows the inherited App value and provides Inherit, On and Off.
- **Workspace Settings Dialog**: Workspace metadata (`Folder`, `Name`) + `Feature flags` section + scalable flag list; each flag has a 3-segment (`Inherit | On | Off`) control showing the inherited Profile value.
- **Tab Settings Dialog (Context Row tune/settings button or status pill)**: Session title header (`rusterm · main · Claude`) + `Feature flags` section + scalable flag list; each flag has a 3-segment (`Inherit | On | Off`) control showing the inherited Workspace/Profile/App value.
- **Inline Notice Strip (40px, above terminal pane)**: Shown when `AutoNudgeFired` is received (`Auto-nudged → AskUserQuestion (1.5s)` + `anti-loop 1/1` chip + dismiss `×`).
- **Quit Choice Dialog**: Lets the user choose **Detach (keep `rustermd` sessions alive)** vs **Quit all** vs **Cancel**.
- **Floating `! <cmd>` Run/Copy Overlay Pill**: Height scaled to `cell_height.clamp(22.0, 28.0)` and vertically centered on `start_row..=end_row` so its midline aligns with the command row.

### Artboards & Exported Previews

- **Main Window — Auto-Ask Context Row, Inline Notice Strip & Aligned `! <cmd>` Pill**:
  - Artboard: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Auto-ask-main (ported from Stitch screen `8aa7466daae548b5a076f6df17113f1a`)
  - Exported previews: `design/auto-ask-main-window.html`, `design/auto-ask-main-window.png`
- **App Settings Dialog — Global `Feature flags` List (`Off | On`, `⌘,`)**:
  - Artboard: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Dialogs-App-settings-claude-skills (the first one, `Dialogs-App-settings`, ported from Stitch screen `050e7fceadef428a8b91bb43dd44de2a`, is on Archive since #203)
  - Exported previews: `design/app-settings-dialog.html`, `design/app-settings-dialog.png`
- **Workspace Settings Dialog — Workspace `Feature flags` List (`Inherit | On | Off`)**:
  - Artboard: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Workspace-worktree-location (the first one, `Dialogs-Workspace-settings`, ported from Stitch screen `95f8731edfc7459c9c02e9f2eb6e8ddb`, is on Archive since 2026-12-22)
  - Exported previews: `design/workspace-settings-auto-nudge.html`, `design/workspace-settings-auto-nudge.png`
- **Tab Settings Dialog — Session Title + Tab `Feature flags` List (`Inherit | On | Off`)**:
  - Artboard: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Dialogs-Tab-settings (ported from Stitch screen `46a99edcc08c43b6a79539a6b09f7a21`)
  - Exported previews: `design/tab-settings-dialog.html`, `design/tab-settings-dialog.png`
- **Quit Choice Dialog (`rustermd` Detach vs Quit all)**:
  - Artboard: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Dialogs-Quit-hangar (ported from Stitch screen `073bfff5bcbd4f44ab3ab98813656974`). It is archived: it was never built in this form. The dialog on `main` is https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Restart-quit-dialog
  - Exported previews: `design/quit-choice-dialog.html`, `design/quit-choice-dialog.png`
