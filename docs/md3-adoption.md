# Material Design 3 (M3 Expressive) Adoption in Hangar

Hangar adopts `weave_surface::desktop` (`weave-surface` with `default-features = false, features = ["desktop"]`) for standard desktop Material Design 3 chrome—settings controls, floating context/sort menus, and inline notice/error banners—while keeping domain-specific terminal and coding-agent views custom-built on `surface` and `surface-app`.

## 1. Dependency & Theme Configuration

Hangar depends on `weave-surface` with only the `desktop` feature enabled (pulling in zero `surface-material-html`, `weave-view`, or `axum` dependencies), pinned via `[patch]` / workspace coordinates to the exact same `surface` and `weave` revisions used by `weave-desktop` and `surface-material`:

```toml
weave-surface = { git = "https://github.com/faberline/weave", rev = "...", default-features = false, features = ["desktop"] }
```

### Desktop MD3 Defaults (`src/dialog.rs`, `DesktopTheme`)

Hangar's shared Material theme (`dialog::theme()` / `DesktopTheme`) configures Surface's dark palette with Hangar's color tokens from `src/look.rs` (`PRIMARY`, `DIALOG`, `ON_SURFACE`, `ON_SURFACE_VARIANT`, `OUTLINE`, `SECONDARY_CONTAINER`, `ON_SECONDARY_CONTAINER`, `ERROR`) and enables three desktop MD3 defaults:

| Setting | Value | Desktop Behavior in Hangar |
|---|---|---|
| **Density** | `Density::Compact` (`-2`) | Applies `-8dp` vertical compactness across MD3 controls (e.g., `32dp` segmented buttons and menu items, compact inline banners) while respecting each family's minimum safe visual height so labels and icons never clip. Individual controls can still override density when needed. |
| **Hit Targets** | `TargetMode::Auto` | On macOS fine pointers (mouse/trackpad), hit boxes hug the compact visual bounds (`28–36px`) so dense settings rows and menu items never cause neighbor mis-clicks; on coarse touch pointers, transparent hit expansion preserves `48×48dp` touch targets. |
| **Motion** | `MotionScheme::Expressive` | Uses M3 Expressive Spatial springs (`Fast 800/0.6`, `Default 380/0.8`, `Slow 200/0.8`) for press corner shape morphing and menu/banner transitions, and Effects springs (`Fast 3800/1.0`, `Default 1600/1.0`, `Slow 800/1.0`) for state layers. Automatically degrades to zero-overshoot fade/instant transitions when macOS Reduce Motion is enabled. |

### Shared Interaction Rules

- **State layers:** Hover `8%`, Focus `10%`, Pressed `10%` (paired with Expressive corner shape morphing), Disabled `38%` ink / `12%` container.
- **Strict `:focus-visible` ring:** `3px` secondary focus ring with `2px` offset renders **only** during keyboard navigation (`Tab` / arrow keys). Clicking a control with the mouse triggers press feedback and corner morphing without leaving a sticky focus outline on release.

---

## 2. Migrated UI Controls

Hangar replaces three classes of hand-rolled UI controls with `weave_surface::desktop` MD3 components and UX controllers:

### (a) App / Profile / Workspace / Tab Settings Feature Flag Toggles → MD3 Compact `SegmentedButton`

Replaces the hand-rolled `segment_pill`, `feature_flag_row_2`, and `feature_flag_row_3` views in `src/dialog.rs` with `weave_surface::desktop::SegmentedControl` backed by MD3 Compact `SegmentedButton` (`Density::Compact`).

| Settings Dialog | Feature Flag Control | States | Preserved / Synced Node IDs |
|---|---|---|---|
| **App Settings** (`app_settings_dialog`, `⌘,` / sidebar `Settings`) | Global `Feature flags` list (`GlobalFeatureFlags`, e.g. `auto_nudge`) | 2-state: `Off \| On` | `{id_prefix}-segments`, `{id_prefix}-off`, `{id_prefix}-on` |
| **Profile settings** (`profile-dialog`) | Profile overrides of App defaults | Inherit, On, Off | `profile-auto-nudge-{inherit,on,off}` |
| **Workspace Settings** (`workspace_dialog`) | Workspace `Feature flags` list (`FeatureOverrides`, showing inherited Profile value) | 3-state: `Inherit \| On \| Off` | `{id_prefix}-segments`, `{id_prefix}-inherit`, `{id_prefix}-on`, `{id_prefix}-off` |
| **Tab Settings** (`tab_settings_dialog`, Session header / `Auto-Ask` pill) | Tab `Feature flags` list (`FeatureOverrides`, showing inherited Workspace/Profile/App value) | 3-state: `Inherit \| On \| Off` | `{id_prefix}-segments`, `{id_prefix}-inherit`, `{id_prefix}-on`, `{id_prefix}-off` |

See [auto-nudge.md](auto-nudge.md) for the underlying 4-tier `GlobalFeatureFlags` / `FeatureOverrides` resolution and `hangard` synchronization contract.

**UX upgrades gained from MD3 `SegmentedButton`:**
- **Roving keyboard navigation:** single `Tab` stop per segmented group; `ArrowLeft` / `ArrowRight` / `Home` / `End` move across segments and skip disabled items.
- **`:focus-visible` isolation:** `3px` keyboard focus ring without sticky pointer outlines.
- **M3 Expressive press morphing:** tactile corner-radius shape morph on press and selection transitions.

### (b) 4 Floating Menus → MD3 Anchored & Context `Menu`

Replaces the manual `(left, top)` window clamping and ad-hoc menu lists in `src/view.rs` with `weave_surface::desktop`'s `MenuState` / `ContextMenuState` (powered by `surface-material`'s `CommandMenuMeasurement` and `place_menu`):

| Menu | Source Function & Container ID | Trigger | Items / Structure |
|---|---|---|---|
| **Tab right-click context menu** | `tab_context_menu` (`#tab-context-menu`) | Secondary click on a tab in the tab strip | `Pin tab` / `Unpin tab` (`#tab-menu-pin`), `Move left` (`#tab-menu-move-left`), `Move right` (`#tab-menu-move-right`), `Close tab` (`#tab-menu-close`, unpinned only) |
| **Workspace right-click context menu** | `workspace_context_menu` (`#workspace-menu`) | Secondary click on a workspace row in the sidebar | `Pin workspace` / `Unpin workspace` (`#workspace-menu-pin`), `Workspace settings` (`#workspace-menu-settings`), `Move up` (`#workspace-menu-move-up`), `Move down` (`#workspace-menu-move-down`), `Close workspace` (`#workspace-menu-close`, unpinned only) |
| **Workspace sort menu** | `workspace_sort_menu` (`#workspace-sort-menu`) | Sort button in the workspace sidebar header | `SortOrder::ALL` entries (`#workspace-sort-*`) with active checkmark indicator |
| **Tab list actions & sort menu** | `tab_list` (`#tab-list`) | Tab count button in the tab bar | Compact sort header (`#tab-sort-bar`), scrollable tab rows (`#tab-list-rows`), and conditional reopen-closed-tab footer when `closed_tabs` is non-empty |

**UX upgrades gained from MD3 Anchored / Context `Menu`:**
- **Automatic viewport edge flip:** `place_menu` flips `Below ↔ Above` and `Trailing ↔ Leading` and clamps within safe window insets whenever a menu opens near the bottom or right window edge (eliminating manual `clamp` math and off-screen clipping).
- **Keyboard roving navigation:** `ArrowUp` / `ArrowDown` / `Home` / `End` cycle through enabled items and automatically skip disabled boundary actions (`Move up` / `Move down` / `Move left` / `Move right`).
- **500ms Typeahead prefix jump:** typing characters while a menu is open jumps focus to the first enabled item matching the buffered prefix.
- **`Escape` & dismissal focus restoration:** closing a menu via `Escape`, outside click, or item activation restores focus to the invoking trigger (or returns focus cleanly to the active terminal) and isolates `Escape` so inner menus do not dismiss parent dialogs.

### (c) Auto-Ask Notice Strip & Inline Error / Shell Banners → MD3 Compact `Banner`

Replaces the hand-rolled `auto_nudge_strip` and `notice` bars in `src/view.rs` with `weave_surface::desktop::BannerView` backed by MD3 Compact `Banner` (`Density::Compact`):

| Banner | Source Function & ID | Severity / Role | Content & Actions |
|---|---|---|---|
| **Auto-Ask notice strip** | `auto_nudge_strip` (`#auto-nudge-strip`) | Info / Accent (`Bolt` icon) | `Auto-nudged → AskUserQuestion ({secs:.1}s)` + `anti-loop 1/1` chip (`#auto-nudge-antiloop`) + dismiss `×` (`#auto-nudge-dismiss`) |
| **Shell fallback warning** | `notice` (`#shell-fallback`) | Warning (`Warning` icon) | Missing `rush` fallback shell notice + dismiss (`#shell-fallback-dismiss`) |
| **Shell exit banner** | `notice` (`#shell-exit`) | Info (exit `0`) / Error (non-zero or signal) | Exit code / signal message + `Start again` action (`#start-again`) + dismiss (`#shell-exit-dismiss`) |
| **Agent OSC 7501 error banner** | `notice` (`#agent-error`) | Error (`Error` icon) | `Agent reported error via OSC 7501 · Included in ⌘J attention cycle` |

**UX upgrades gained from MD3 Compact `Banner`:**
- Consistent MD3 severity color roles, leading icon alignment, multi-line text wrap, 1–2 action slots, and Expressive Spatial expand/collapse transitions.
- Dismiss actions return focus cleanly to the terminal input without trapping keyboard focus on a removed node.

---

## 3. Explicit Architectural Boundary (Domain Views Kept Custom)

`surface` is a pure Material Design 3 library and `weave-surface` is a general MD3 bridge. Hangar intentionally keeps terminal- and coding-agent-specific widgets as custom `surface` / `surface-app` views rather than pushing terminal domain concepts into `surface-material`:

| Custom Hangar Widget | Location & Spec | Why It Stays Custom |
|---|---|---|
| **Terminal `CellGrid` & `terminal-screen` / `terminal-input` overlay** | `src/live.rs`, `src/cells.rs`, [terminal-input-and-rendering.md](terminal-input-and-rendering.md) | Requires zero-slop raw pointer capture, `ClickOrSelect` heuristics for Claude Code / `?1000h`, `⌘+Click` logical-line link detection, Kitty CSI-u / IME cursor positioning, and `zerowidth()` grapheme/emoji shaping. |
| **Floating `! <cmd>` Run (`▷`) / Copy (`❐`) overlay** | `Live::bang_overlay_view` (`src/live.rs`) | Anchored directly to live PTY viewport row coordinates above `terminal-screen` with cursor-line exclusion and bash-mode dispatch timing. |
| **Worktree Diff & Review panes** | `worktree_diff_pane`, `worktree_review_pane` (`src/view.rs`, `src/worktree_diff.rs`, `src/review.rs`) | Git hunk rendering, review finding cards, and code-review state tied directly to Hangar's worktree domain model. |
| **Rush Telemetry panel** | `src/telemetry_view.rs`, [system-metrics.md](system-metrics.md) | Real-time CPU, memory, process tree, and PTY metrics charts driven by `sys_metrics` snapshots. |
| **Agent-status Tab Strip & Workspace Sidebar rows** | `tab_strip`, `pinned_tab_strip`, `workspace_row` (`src/view.rs`, `src/strip.rs`) | Dense pin-zone dividers, live agent status glyphs (`Running` / `Waiting` / `Done` / `Failed`), unread badges, and drag/reorder semantics specific to multi-agent terminal sessions. |
| **Shortcut keycap bar** | `src/view.rs` | Monospace macOS modifier keycap hints (`⌘,`, `⌘J`, `⌘K`, etc.) integrated with Hangar's keyboard-first terminal workflow. |

---

## 4. Verification & Design References

- **Automated checks:** Hangar's unit and UI integration test suite (`cargo test`), strict `clippy --all-targets -- -D warnings`, and release `Hangar.app` bundle (`./scripts/bundle-app.sh`) verify settings segment toggles, menu open/flip/typeahead/dismissal, and banner rendering & dismissal.
- [Profile switcher, Claude setup and workspace overflow](../design/profiles.md) documents the local changes to these screens.
- **Stitch design project:** **Hangar Design** (`projects/1243902359836146073`) — Settings Dialogs (MD3 Expressive Compact Segmented Buttons), Context & Sort Menus (MD3 Anchored Menu with Typeahead/Checkmarks), and Auto-Ask MD3 Compact Banner (`hangar/design/`):
  - **Hangar — MD3 Expressive Compact (Density -2) Adoption via `weave_surface::desktop`**:
    - Screen ID: `0614cfee88954463b3c10eca5e6eabaf` (`projects/1243902359836146073/screens/0614cfee88954463b3c10eca5e6eabaf`)
    - HTML resource: `projects/1243902359836146073/files/b221a94cce4f4ab498dd90257f070bd2` ([md3-expressive-adoption.html](../design/md3-expressive-adoption.html))
    - PNG resource: `projects/1243902359836146073/files/6fc7a971f00b480cb6175fd007b4ea99` ([md3-expressive-adoption.png](../design/md3-expressive-adoption.png))
