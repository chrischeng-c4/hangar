# The layout `<repo>/main` with worktrees beside it

Issue #202, part of the 0.8.0 epic #214. Owner decision, 2026-12-22.

```
<repos>/<repo>/main     the main checkout
<repos>/<repo>/<name>   one folder for each worktree
```

## The rule

A folder is **named `main`** when its last part is exactly `main` and the folder above it has a name. So `/main` does not count.

| What | Looks at | Folder named `main` | Any other folder |
| --- | --- | --- | --- |
| Name, when the user gave none (or cleared it) | the path of the workspace folder | the name of the folder above, so `<repos>/rusterm/main` is `rusterm` | the last part of the folder (`~` when there is none), as before |
| Layout of a new workspace | the main checkout of the repository that holds the workspace folder | `alongside` | `grouped` |

The rule is in `src/discover.rs` and nowhere else: `default_name` and `default_layout`, over one test for "named `main`". The app, `rusterm ws create`, MCP and the "name cleared" case all call them.

- A name that the user gave stays as it is. Only an empty name (or whitespace) takes the default.
- The layout is only the start value. The user can change it in the New workspace window, with `--worktree-layout` and with MCP `worktree_layout`. A layout that is given always wins, also when the folder changes later in the window.
- Existing workspaces keep their name and layout after an update. The rule runs when a workspace is created, when a name is cleared, and in the New workspace window until the user edits the value. A new folder for an existing workspace does not change its layout.
- The layout follows the main checkout, because that is where `worktree_target` starts. A workspace on the linked worktree `<repo>/<name>`, or on a folder inside `<repo>/main`, also starts with `alongside`. Its name is its own last part, as before.
- A folder that is in no repository counts as its own main checkout. The layout has no effect until there is a repository.

### In the New workspace window

`default_name` reads only the path, so the Name field follows each key. `default_layout` reads the disk, and the window never does that on its own thread: a disk may not answer. The answers of the two threads that look at the folder carry the layout.

- The list of folders brings the layout that the window shows. Until it comes, the last one stays, as the rows do. A folder that macOS guards (`~/Documents`, a volume) is not looked into for this; only its path counts.
- Only a press on the other choice counts as a choice of the user: the control takes no press on the one that is on.
- The check before Create brings the layout that the workspace gets, so a fast Enter gives the right one too.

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
