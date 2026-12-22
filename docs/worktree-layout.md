# The layout `<repo>/main` with worktrees beside it

Issue #202, part of the 0.8.0 epic #214. Owner decision, 2026-12-22.

```
<repos>/<repo>/main     the main checkout
<repos>/<repo>/<name>   one folder for each worktree
```

## The rule

One function, `discover::workspace_defaults(folder)`, holds the rule. The app, `rusterm ws create`, MCP and the "name cleared" case all call it. It reads only the path, never the disk.

A folder is a **main checkout in a folder named `main`** when its last part is exactly `main` and it has a parent with a name. For such a folder:

| What | Value |
| --- | --- |
| Name, when the user gave none (or cleared it) | the name of the parent folder, so `<repos>/rusterm/main` is `rusterm` |
| Layout of a new workspace | `alongside` |

Any other folder keeps today's rule: the name is the last part of the folder (`~` when there is none) and a new workspace starts with `grouped`.

- A name that the user gave stays as it is. Only an empty name (or whitespace) takes the default.
- The layout is only the start value. The user can change it in the New workspace window, with `--worktree-layout` and with MCP `worktree_layout`. A layout that is given always wins.
- Existing workspaces keep their name and layout after an update. The rule runs when a workspace is created, when a name is cleared, and in the New workspace window while the name field is untouched.
- The rule does not look at git. A folder named `main` that is not a repository gets the same name and layout; the layout has no effect there.

## Where a worktree goes

`worktree_target` is the only place that decides. The app, `rusterm tab open --worktree`, `rusterm wt new` and MCP all call it, so they agree for both layouts, also when the start is a linked worktree (it goes to the main checkout first).

| Layout | Main checkout `<repos>/<repo>/main` | Worktree `<name>` |
| --- | --- | --- |
| `grouped` | as is | `<repos>/<repo>/main-wt/<name>` |
| `alongside` | as is | `<repos>/<repo>/<name>` |

A name that another folder already uses gives an error that names the folder.

## A workspace on `<repo>` itself (#202, item 3)

**Decision proposed: not supported.** A workspace is made on `<repo>/main`.

Reason: the folder `<repo>` is not a git repository. `discover` reads it as a `group` and lists `main` and each worktree as separate repos, which is correct for a group. A name and a layout need one main checkout, and `<repo>` has none. To treat it as one repository, Rusterm would have to guess which child is the main checkout and which are its worktrees. The user can get the same view by making the workspace on `<repo>/main`: `ws discover` reads all worktrees from git, wherever they are.

If the owner wants it later, it is a separate issue: `discover_workspace` would report a `repo` for a folder whose child `main` is a main checkout and whose other children are its linked worktrees.

## Design

The New workspace window and the workspace settings do not look different. The Name field and the Worktree location control show the default values for a folder named `main` (the repo name, and Alongside). No artboard changes.
