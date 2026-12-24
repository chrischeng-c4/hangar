# The layout `<repo>/main` with worktrees beside it

Issue #202, part of the 0.8.0 epic #214. Owner decision, 2026-12-22. Symlinks, bare repositories and an early press: #228, part of the 0.9.0 epic #248.

```
<repos>/<repo>/main     the main checkout
<repos>/<repo>/<name>   one folder for each worktree
```

## The rule

A folder is **named `main`** when its last part is exactly `main` and the folder above it has a name. So `/main` does not count.

| What | Looks at | Folder named `main` | Any other folder |
| --- | --- | --- | --- |
| Name, when the user gave none (or cleared it) | the path of the workspace folder, with its symlinks followed | the name of the folder above, so `<repos>/rusterm/main` is `rusterm` | the last part of the folder (`~` when there is none), as before |
| Layout of a new workspace | the main checkout of the repository that holds the workspace folder | `alongside` | `grouped` |

The rule is in `src/discover.rs` and nowhere else: `default_name`, `real_name` (the same after the symlinks) and `default_layout`, over one test for "named `main`". The app, `rusterm ws create`, MCP and the "name cleared" case all call them.

- A name that the user gave stays as it is. Only an empty name (or whitespace) takes the default.
- The layout is only the start value. The user can change it in the New workspace window, with `--worktree-layout` and with MCP `worktree_layout`. A layout that is given always wins, also when the folder changes later in the window.
- Existing workspaces keep their name and layout after an update. The rule runs when a workspace is created, when a name is cleared, and in the New workspace window until the user edits the value. A new folder for an existing workspace does not change its layout.
- The layout follows the main checkout, because that is where `worktree_target` starts. A workspace on the linked worktree `<repo>/<name>`, or on a folder inside `<repo>/main`, also starts with `alongside`. Its name is its own last part, as before.
- A symlink counts as the folder that it leads to. With `~/link` → `<repo>/main` the workspace is called `<repo>`, in the window, with `rusterm ws create`, with MCP, and when its name is cleared. The window keeps the folder as it was typed, so a link that is changed later still works; the commands keep the resolved folder, as before.
- A bare repository has no main checkout. When a linked worktree of it has the worktree `main` of the same repository beside it, it starts with `alongside`: with `<repo>/.bare`, `<repo>/main` and `<repo>/feat`, a workspace on `feat` puts its worktrees into `<repo>/`, as one on `main` does. Without such a `main` it starts with `grouped`. Only the start value follows `main`: with `grouped`, a worktree from `<repo>/feat` still goes to `<repo>/feat-wt/<name>`, so nothing moves for a workspace that exists.
- A folder that is in no repository counts as its own main checkout. The layout has no effect until there is a repository.

### In the New workspace window

`default_name` reads only the path, so the Name field follows each key. `real_name` and `default_layout` read the disk, and the window never does that on its own thread: a disk may not answer. The answers of the two threads that look at the folder carry the name and the layout.

- The list of folders brings the name and the layout that the window shows. Until it comes, the name is that of the typed path, and the last layout stays, as the rows do.
- For the layout, three kinds of folder are not looked into, and only their path counts: a folder that macOS guards itself (`~/Documents`, a volume), everything below `~/Library`, and a link that leads into a guarded place. A folder that the user typed below another guarded one is looked into: `.git` of `~/Documents/x` is read.
- A press on a choice counts as a choice of the user, also on the one that is on. It holds when the list comes later, when the folder changes, and at Create.
- The check before Create brings the name and the layout that the workspace gets when the user chose none, so a fast Enter gives the right ones too.

## Where a worktree goes

`worktree_target` is the only place that decides. The app, `rusterm tab open --worktree`, `rusterm wt new` and MCP all call it, so they agree for both layouts, also when the start is a linked worktree (it goes to the main checkout first).

| Layout | Main checkout `<repos>/<repo>/main` | Worktree `<name>` |
| --- | --- | --- |
| `grouped` | as is | `<repos>/<repo>/main-wt/<name>` |
| `alongside` | as is | `<repos>/<repo>/<name>` |

A name that another folder already uses gives an error that names the folder.

## A workspace on `<repo>` itself (#202, item 3)

**Not supported** (owner decision, 2026-12-22). A workspace is made on `<repo>/main`.

Reason: the folder `<repo>` is not a git repository. `discover` reads it as a `group` and lists `main` and each worktree as separate repos, which is correct for a group. A name and a layout need one main checkout, and `<repo>` has none. To treat it as one repository, Rusterm would have to guess which child is the main checkout and which are its worktrees. The user can get the same view by making the workspace on `<repo>/main`: `ws discover` reads all worktrees from git, wherever they are.

Support for it would be a separate issue: `discover_workspace` would report a `repo` for a folder whose child `main` is a main checkout and whose other children are its linked worktrees.

## Design

The New workspace window and the workspace settings do not look different. Only the values that they start with differ: for `<repo>/main` the Name field shows the repo name, and Worktree location shows Alongside. No artboard changes.
