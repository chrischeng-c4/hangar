# Fold quiet tabs

**Status: variant A approved by the user on 2026-12-24. The code is in [#283](https://github.com/chrischeng-c4/rusterm/pull/283), not merged yet.** Planned for the version after 0.9.0. Issue: [#279](https://github.com/chrischeng-c4/rusterm/issues/279), the first step of [#277](https://github.com/chrischeng-c4/rusterm/issues/277) ([many-conversations.md](many-conversations.md)). The epic is open.

## 1. The problem

With 50 tabs in a workspace, the tab strip shows about six and scrolls, and the list behind the number has 50 equal rows. The few tabs in use are lost between those that only wait.

How it is today (read at `7b7f213`):

- The **strip** is what the user sees all the time. The **list** is a menu of one workspace that opens with the number at the end of the strip.
- Tabs move with `⌘⇧←` `⌘⇧→` or with the tab menu. They cannot be dragged.
- `⌘←` `⌘→` go to the next tab, and each tab that has not started starts on the way (#217). `⌘1`–`⌘9` choose a workspace, not a tab. `⌃Tab` is no key of Rusterm; the terminal gets it.
- Pinned tabs are first, in the order of the user. The others are sorted by `Manual`, `Status`, `Name` or `Recent`, for each workspace.

So a list that folds does not help while the strip still has 50 tabs. That is the choice between the two variants.

## 2. Variants

| | **A. Strip and list** (chosen, 2026-12-24) | **B. Only the list** (not chosen) |
|---|---|---|
| Strip | The tabs in use, then `44 quiet`, which opens the list | All 50, as today |
| List | Groups, with the quiet tabs folded | The same |
| `⌘←` `⌘→` | Through the tabs of the strip | Through all 50, as today |
| For | The strip is short, and no quiet tab is started by passing over it | Nothing in the strip or the keys changes |
| Against | A tab can be out of the strip when the user looks for it | The user has to open the list to see the few in use |

## 3. When a tab is quiet

All of these:

- it is not shown and not pinned;
- it is `Done`, `Idle` or not started. `Waiting`, `Failed` and `Running` are never quiet, and neither is a tab whose shell could not start or ended with an error. What has a red icon is not hidden;
- it is no private terminal (`rusterm tty`);
- **the user** has not shown it or typed in it for 30 minutes.

**What a program sends is no use by the user.** A tab that a program gives work to comes out while it works or needs the user, and goes back afterwards. Else every tab that is answered automatically would stay in the strip.

The time of the last use is saved (section 10), so a restart changes nothing. A tab from the file of an older version has no time and counts as not used. A new tab counts as used when it is opened. A plain shell reports no state and counts as `Idle`, also while a server runs in it. Folding stops nothing, and a pin keeps such a tab in the strip.

**Fewer than 5 quiet tabs are not folded.** A small workspace stays as it is today. The number is looked at only when the user changes the tab or the workspace. When a tab comes out in between, the others stay folded, also when they are fewer than 5 then. Else a message to one of 5 quiet tabs would put all 5 into the strip.

**Not the same as finished** (#241). Quiet says only that nobody uses the tab. It ends nothing and offers nothing.

## 4. Nothing moves under the pointer

This is about the folding. The sorting by `Status` or `Recent` moves tabs as before, also under the pointer.

- **Out of the fold:** at once when the tab works or needs the user, at its own place in the strip. While the pointer is over the strip or a tab menu is open, it waits until the pointer has left.
- **Into the fold:** only when the user changes the tab or the workspace. Time alone moves nothing that the user looks at. After a click in the strip it waits too, until the pointer has left. Another workspace is another strip and is folded at once.
- **A step folds nothing.** After a break every tab can be quiet. If the first `⌘→` folded them, the second one would go back to the first tab. So a step with `⌘←` or `⌘→` leaves the strip as it is, also after a click that waits, and the next other change of the tab or the workspace folds. `⌘J` and `⌘⇧J` are no such steps: they go to the next tab that needs the user wherever it is, so the folding does not change where the next press goes.
- **Under a still pointer** the strip also does not scroll by itself when `1 needs you` makes it narrower. The buttons stand at the right end, so the longer text moves none of them. If the shown tab is cut off by a change of the width meanwhile, it comes into view when the pointer has left, unless the user has scrolled the strip. Without folded tabs it is kept in view at once, as before.
- **The open list:** groups are made when it opens and stay until it closes. States change in place. When a tab in the closed fold needs the user meanwhile, the line of the fold says so.
- **The shown tab** is never in the fold. In the list it stands in the group of its state, or under `Just used`.

## 5. The groups of the list

`Pinned` · `Needs you` (`Failed`, a failed shell, `Waiting`) · `Working` · `Just used` · `Quiet`. Only `Quiet` can be closed. `⌘J` goes only to `Failed` and `Waiting`, as before, so not to a tab whose shell could not start or ended with an error. `Just used` holds the other tabs that are not quiet; it is not called `Recent`, because a sorting has that name. Empty groups are left out, and without a fold there are no group lines at all.

- Folding changes no order. Inside a group the order is the chosen sorting. In the strip a tab stays where the user has put it.
- A tab that has not started is quiet and keeps its moon icon. It needs no group of its own.
- **New results:** a tab that finished since the user last showed it has a dot, also in the fold: `44 quiet · 6 new`. The dot does not keep it out of the fold. It is not kept over a restart.
- `Fold quiet tabs` is in the list when tabs are folded, or when it is off. Once shown it stays until the list closes. With it off the list has no groups.
- The list with the switch stays below its button also when the fold opens. It gets at most the room there, and its rows scroll.
- Whether the fold is open in the list, and `Fold quiet tabs` on or off, are saved for each workspace. It is on at first. `44 quiet` in the strip opens the list with the fold open, for this time only.
- The sidebar does not change: it counts tabs in the fold too.

## 6. Keys and screen readers

| Key | With folded tabs |
|---|---|
| `⌘←` `⌘→` | The next tab in the strip, around the ends (A) |
| `⌘⇧←` `⌘⇧→` | Past the next visible tab, else the press would seem to do nothing (A) |
| `⌘W` | Then the nearest visible tab is shown, not a folded one that would start (A) |
| `⌘J` `⌘⇧J` `⌘P` | As before. They reach every tab, and a tab that is shown leaves the fold |
| `⌘1`–`⌘9`, `⌃⌘1`–`⌃⌘9` (#220) | No change |
| In the list | `↑` `↓` also stop at the fold, `→` opens and `←` closes it, Enter does either |

A screen reader hears `Quiet, 44 tabs, 6 with new results`, and closed or open as the state of the line. A group is read with its name and number. Opening the fold is said, and the focus stays on its line.

## 7. Screens

On the canvas, page `Next: Fold quiet tabs (#279)`, approved 2026-12-24:

- [Variant A: strip and list, 50 tabs](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Next-quiet-tabs-a)
- [Variant A: a tab comes out, the fold open, 5 tabs](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Next-quiet-tabs-a-states)

Not chosen, on the page `Archive`:

- [Variant B: only the list, 50 tabs](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Next-quiet-tabs-b)

## 8. Acceptance criteria

**Rule**
- [ ] A tab is quiet only when all hold: not pinned, not shown, `Done`, `Idle` or not started, and the user has not shown it or typed in it for 30 minutes. A text or a message from a program does not count as use.
- [ ] `Waiting`, `Failed`, `Running` and a tab whose shell could not start or ended with an error are never quiet. The shown tab of each workspace is never folded, whatever its state.
- [ ] Nothing is newly folded while a workspace has fewer than 5 quiet tabs. When a folded tab comes out, only that one does; the others stay until the user changes the tab or the workspace. With 5 tabs in all, the strip and the list look and work as before.

**Strip and list**
- [ ] With 50 tabs of which 44 are quiet, the strip has 6 tabs and `44 quiet`, and the list shows every tab that needs the user without scrolling at a window height of 700 px.
- [ ] The order of the tabs is not changed by folding. After `Fold quiet tabs` is turned off the strip is in the order of before.
- [ ] A quiet tab that starts to work or needs the user comes out at its own place. While the pointer is over the strip nothing moves; the change comes when the pointer has left.
- [ ] A tab goes into the fold only when the user changes the tab or the workspace, never by time alone. A step with `⌘←` or `⌘→` folds nothing; the next other change does.
- [ ] While the list is open no row moves. States change in place, and the line of a closed fold says when a tab in it needs the user.
- [ ] A tab in the fold that finished since the user last showed it has a mark, and the fold says how many there are. Showing the tab removes it.
- [ ] `Fold quiet tabs`, whether the fold is open in the list, and the time of the last use of each tab are kept over a restart. A version without them reads the file, and a file without them loads.

**Keys**
- [ ] `⌘←` and `⌘→` go through the tabs of the strip and pass over folded ones, so they start no tab that has not started.
- [ ] `⌘⇧←` and `⌘⇧→` move the shown tab past the next tab that is visible.
- [ ] Closing the shown tab shows the nearest visible tab. A folded one is shown only when no other is left.
- [ ] `⌘J`, `⌘⇧J` and `⌘P` reach every tab as before. `⌘1`–`⌘9` and `⌃⌘1`–`⌃⌘9` do not change.
- [ ] In the list `↑` `↓` stop at the line of the fold, `→` opens it, `←` closes it, Enter does either, and Esc closes the list.
- [ ] A screen reader hears the name, the number of tabs, the number of new results and whether the fold is open.

**Costs**
- [ ] Working out the fold of 50 tabs in 20 workspaces asks neither `rustermd` nor the disk.

## 9. Decisions of the user

| # | Decision | Result |
|---|---|---|
| 1 | A or B | **A.** 2026-12-24 |
| 2 | When a tab is quiet | **30 minutes without use by the user.** 2026-12-24 |
| 3 | From how many quiet tabs on | 5. Recommended, not objected |
| 4 | On from the start | Yes, with the switch in the list. Recommended, not objected |
| 5 | Version | **The one after 0.9.0.** Work in a branch may start before. 2026-12-24 |

## 10. The time of the last use

One value for #279 and #241: **`last_used` of the tab**, in `Session` and in `SavedTab` (`src/store.rs`), as whole seconds since 1970.

- **When it is written:** when a tab is opened, when it becomes the shown tab, and when it stops being it. The user can type only in the shown tab, so typing needs no writing of its own. The shown tab always counts as used now.
- **Never by a program:** not by a text, a message or a change of state. `last_active_seq` stays as it is, for the sorting `Recent`. It is only an order, it also counts changes of state, and it starts again with each window.
- **The first start after the update:** the tabs of the file have no time, so each workspace with five or more of them that are quiet folds them at once, not after 30 minutes.
- **A copy of a workspace to another profile** keeps `Fold quiet tabs`, and its tabs have no time.
- **In the file:** `#[serde(default, skip_serializing_if = "Option::is_none")]`, like the other fields that came later. The version of the format stays 2, because an older app leaves a file with a higher number alone. An older app reads the file and ignores the field. When it writes the file, the times are gone, and the tabs count as not used after the next upgrade.
- **The same way in `SavedWorkspace`:** `keep_quiet_tabs` (true when folding is off) and `quiet_open`, both left out when false.
- **Where it has to be copied:** `saved_tab_session` and the attaching of live tabs, else a restart that keeps the terminals loses it. The layout in `rustermd` is the same document and needs no change.
- **For #241:** "used in the last 10 minutes" reads the same value. Its warning about the 30 days must **not**: Claude Code counts from the last use of the conversation, also by a program.
- A clock that was set back gives a time in the future. Less than 30 minutes ahead it counts as used. Further ahead it is from a wrong clock and counts as not known, else the tab would never be folded.

## 11. The line of the fold in Surface

Read in Surface 0.20.0 (`5b83259`), not run. **It is possible without a change of Surface.**

| Need | In Surface 0.20.0 |
|---|---|
| A line in the menu that is not a tab | The list is made of our own rows (`context_menu_custom`). A row with `Role::MenuItem` is reached with `↑` `↓` like the others |
| Open and closed for screen readers | `Node::submenu_expanded(bool)` on a menu item. The macOS bridge gives it on as `isAccessibilityExpanded` |
| `→` and `←` | `.on_key` of the row. It is asked before Surface moves the focus, and a vertical menu does not use these keys |
| The switch `Fold quiet tabs` | A menu item with a check state, which macOS gets as a check mark |
| The change is said | **Not by itself:** the bridge sends no notification when the state changes. A status line (`assertive_live_status`) can say "Quiet tabs open" |

`submenu_expanded` also says that the row opens a menu, which is not true here. The macOS bridge does not pass that on. A clean way for a row that opens a part of the same menu is a wish for Surface and holds nothing up.

## 12. Open points

- Try with VoiceOver, before the pull request is ready: whether it says open and closed for a menu item, and the status line once.
- The epic.
