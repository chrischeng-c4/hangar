# Design versions

Issue: #189. Decided by the owner on 2026-12-21.

The design lives in one Claude Design canvas, **Rusterm Design**: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy. Its link never changes. Versions are kept in two ways: the canvas shows each artboard's state, and git keeps a snapshot of the canvas at each release that changes a screen.

## Why not one canvas per version

- Releases come several a day (0.4.0 to 0.6.2 on 2026-12-19). Most would copy 84 unchanged artboards.
- Two versions are designed at the same time (0.6.x fixes and the 0.7.1 rename). With a copy per version, a fix is made twice or lost in one copy.
- Documents and issues link to artboards. A new canvas per version breaks those links or leaves them on an old copy.

A copy of the whole canvas works (tried on 2026-12-21), but only as an archive: a copy runs on the newest release of the editor, so an old copy can look a little different later.

## Three states

Each artboard is on a page whose name gives its state.

| State | Pages | What is on them |
|---|---|---|
| **Current** | `Current: …`, one per area (Main window, Dialogs, Shell states, Telemetry and agents, Profiles, App lifecycle) | What `main` and the latest release show |
| **Next** | `Next <version>: <epic>`, for example `Next 0.7.1: Rename to Rusterm` | Approved screens that are not released yet |
| **Archive** | `Archive` | Screens that were replaced or removed. The title says why and names the last version that used it, for example `(archived: removed in #62, last in 0.4.0)` |

`Explorations` holds comparisons that were never meant as a screen.

Rules:

- A new screen starts on a Next page. The user approves it there (step 3 of `AGENTS.md`).
- An artboard is never deleted. A replaced one moves to Archive, with its link unchanged.
- No two artboards on one page overlap.
- Approvals are recorded in the document of the feature in `docs/`, with the artboard links, as today.

## At a release that changes a screen

A release that changes nothing on the screen skips these steps and says so in its notes.

1. Move the released artboards from their Next page to the Current page of their area. Move the ones they replace to Archive, with the version in the title.
2. Save the canvas, and write its version id in the release notes: `Design: Rusterm Design, version <id>`. The id is in the result of each save, and `get_artifact` gives it.
3. Read the source of every Current artboard and `project/canvas.json` from the canvas, and commit them under `design/<tag>/`, for example `design/v0.7.1/`, with their paths unchanged. This is the snapshot: the `.dc.html` files are the exact screens, and a diff between two tags shows what changed. They need the Claude Design runtime to render, so they are not previews.
4. Optional: export the Current pages as PNG with Share › Export in the canvas, by hand, and add them to the same folder.

Tried on 2026-12-21: the 84 artboards and `canvas.json` read as 85 files, 1.5 MB, with the same sha256 as the canvas. The artboards use no uploaded pictures or fonts, only Google Fonts, so the source is complete.

## History

- Until 2026-12-18 the design was in the Stitch project "Hangar Design". The files in `design/*.html` and `design/*.png` are exports from that time and are not updated.
- 2026-12-18: ported to Claude Design.
- 2026-12-21: the canvas became "Rusterm Design" and got the Current, Next and Archive pages. `docs/rename.md` planned the new title for Rename 10 (#162). It was set early, because the link does not change. The other documents get the new name in Rename 10.
- There is no snapshot of 0.6.2 or earlier: the canvas keeps no history that can be read. The first snapshot is `design/v0.7.1/`.
