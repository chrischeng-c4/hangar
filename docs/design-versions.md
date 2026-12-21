# Design versions

Issue: #189. Decided by the owner on 2026-12-21.

The design lives in one Claude Design canvas, **Rusterm Design**: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy. Its link never changes. Versions are kept in two ways: the canvas shows each artboard's state, and git keeps a snapshot of the canvas at each release that changes a screen.

## Why not one canvas per version

- Releases come several a day (0.4.0 to 0.6.2 on 2026-12-19). Most would copy 84 unchanged artboards.
- Two versions are designed at the same time (0.6.x fixes and the 0.7.1 rename). With a copy per version, a fix is made twice or lost in one copy.
- Documents and issues link to artboards. A new canvas per version breaks those links or leaves them on an old copy.

A copy of the whole canvas works (tried on 2026-12-21), but only as an archive: a copy runs on the newest release of the editor, so an old copy can look a little different later.

## Three states

Each artboard is on a page whose name gives its state. The state follows `main`, not the releases: what a release showed is in its snapshot in git.

| State | Pages | What is on them |
|---|---|---|
| **Current** | `Current: …`, one per area (Main window, Dialogs, Shell states, Telemetry and agents, Profiles, App lifecycle) | What `main` shows |
| **Next** | `Next <version>: <epic>`, for example `Next 0.7.1: Rename to Rusterm`. Without a planned version: `Next: <subject> (<issues>)`, for example `Next: Terminal links (#116, #117)` | Screens that are not built on `main` yet: approved, or waiting for approval |
| **Archive** | `Archive` | Screens that were replaced, removed or never built. The title gives the reason, for example `(archived: removed in #62, last in 0.4.0)` or `(archived: never built, replaced by a button in App settings, #127)` |

`Explorations` holds comparisons that were never meant as a screen.

Rules:

- A new screen starts on a Next page, with `(waiting for approval)` at the end of its title. When the user approves it (step 3 of `AGENTS.md`), that mark is removed.
- The pull request that builds a screen moves its artboard from Next to the Current page of its area, and the artboard it replaces to Archive. The pull request says so, with the canvas version id after the move.
- An artboard that is built only in part stays on Next until all of it is on `main`. Today this is `Terminal-links`: only its bar for a failed opening is built.
- When a built screen differs from its artboard in details, the artboard stays on Current and an issue lists the difference. The known ones are in #191. They are drawn again before the next snapshot.
- An approved screen that is dropped before it is built goes to Archive as `never built`, with the reason.
- An artboard is never deleted. A moved one keeps its link.
- No two artboards on one page overlap.
- Approvals are recorded in the document of the feature in `docs/`, with the artboard links, as today.

## At a release that changes a screen

A release that changes nothing on the screen skips these steps and says so in its notes. Because the pull requests already moved their artboards, Current shows the release when its tag is set on `main`.

1. Check that Current matches the tag: no built screen is left on a Next page, no Current artboard shows something that the release does not have, and no issue about such a difference (now #191) is open.
2. Write the canvas version id in the release notes: `Design: Rusterm Design, version <id>`. `get_artifact` gives it.
3. Read the source of every Current artboard and `project/canvas.json` from the canvas, and commit them under `design/<tag>/`, for example `design/v0.7.1/`, with their paths unchanged. This is the snapshot: the `.dc.html` files are the exact screens, and a diff between two tags shows what changed. They need the Claude Design runtime to render, so they are not previews.
4. Optional: export the Current pages as PNG with Share › Export in the canvas, by hand, and add them to the same folder.

A snapshot is history. It is never rewritten later, and the test for old names of the rename (`docs/rename.md` 2.7) does not search `design/v*/`. The same holds for the Stitch exports in `design/*.html` and `design/*.png`.

Tried on 2026-12-21: the 84 artboards and `canvas.json` read as 85 files, 1.41 MB, with the same sha256 as the canvas. The artboards use no uploaded pictures or fonts, only Google Fonts, so the source is complete.

## The name in the artboards

Many Current artboards show the name Hangar. The Current and Next artboards where it names this app were renamed to Rusterm on 2026-12-22 (#162), after the release of 0.7.1. The snapshot `design/v0.7.1/` is taken from the renamed artboards. Where an artboard names the old installation, for example "Hangar tabs found", it stays. Archive artboards are not rewritten.

## History

- Until 2026-12-18 the design was in the Stitch project "Hangar Design". The files in `design/*.html` and `design/*.png` are exports from that time. They are history and are not updated.
- 2026-12-18: ported to Claude Design.
- 2026-12-21: the canvas became "Rusterm Design" and got the Current, Next and Archive pages. `docs/rename.md` planned the new title for Rename 10 (#162). It was set early, because the link does not change. The other documents get the new name in Rename 10.
- There is no snapshot of 0.6.2 or earlier: the canvas keeps no history that can be read. The first snapshot is `design/v0.7.1/`.
