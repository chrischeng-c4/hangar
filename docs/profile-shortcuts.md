# Profile shortcuts

Issue: #218. Planned for 0.8.1, after 0.8.0 (#214). The keys and the version were decided by the owner on 2026-12-22. Not built yet.

Design: [Profile switcher with shortcuts](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Next-profile-shortcuts), approved by the owner on 2026-12-22.

## Keys

| Key | Action |
|---|---|
| `⌃⌘1`–`⌃⌘9` | Profile 1 to 9, in the order of the switcher; Default is 1 |
| `⌃⌘↑` `⌃⌘↓` | Previous, next profile, around the ends |

They are the workspace keys (`⌘1`–`⌘9`, `⌘↑` `⌘↓`) with `⌃` added. Not included: a key that opens the switcher, keys that the user can change, and profiles after the ninth by number.

## Why `⌃⌘`

- No shortcut in `src/lib.rs` uses Control with Command.
- `input::encode` sends no chord with Command to the program, so no terminal program loses a key.
- With Zhuyin the digit keys can report a symbol. Surface (`key_stroke.rs`) looks up the ASCII key again for a chord with Command, but not when Option is held too. So `⌃⌘1` can match and `⌘⌥1` probably cannot. The existing `⌘⌥T` may have that problem; it is not part of this issue.

These points come from reading the code. Not checked yet: the default shortcuts of macOS, shortcuts of other apps, and the keys in a real window.

## Behaviour

- A number without a profile, the number of the current profile, and every key with only one profile: nothing changes, and the focus stays.
- A switch does the same as a click in the switcher. The profile shows the workspace and tab that were last selected in it, and the terminal gets the focus. A tab that was not started yet starts. The tabs of the other profile keep running.
- A dialog blocks the keys. An open menu closes and the profile changes. The current private sign-in terminal keeps only its own keys.
- With the cursor in the workspace filter the keys work. Each profile keeps its own filter.
- During the composition of a character no shortcut works, as today.
- To confirm with a test first: `select_profile` closes the search bar and the telemetry panel in the state only. From the code, the search marks on the tab that is left and the sampling for the panel stay on, for a click too. A switch must end both.

## What the user sees

- Switcher menu: `⌃⌘1` to `⌃⌘9` at the right of the first nine profiles. No marks with one profile. A long name is cut before the mark.
- Shortcut bar: `⌃⌘1-9 Profile` after `⌘1-9 Workspace`, with two or more profiles and a window of at least 1000 px.
- No message after a switch: the switcher, the sidebar and the tabs change at once.
- The two profile buttons (two short names) have no room for marks and stay as they are; the menu behind `⋮` shows them.

## Tests

In `tests/profiles.rs`, written before the code and after the approval of the artboard: each point of "Behaviour" and "What the user sees", the order and the wrap with one, two, three and ten profiles, a Zhuyin symbol for a digit through `key_stroke`, and the bar at 999, 1000 and 1280 px. The acceptance criteria are in #218.

By hand in a real macOS window: every key, with an English layout and with Zhuyin.
