# The home folder of the tests

No test may read from or write into the home folder of the person who runs it (#346, #183). It happened: bash saves its history when an interactive shell ends, and without a `HOME` it takes the home from the user database. The tests filled `~/.bash_history` that way and pushed the lines of the user out. The window also looks for Claude Code sessions in `~/.claude`, so the result of a test depended on what was open on the Mac.

On GitHub the home is empty and thrown away, so a mistake is not visible there.

## The rule

`tests/support/home.rs` is the one place for this.

- **Each test program has a home of its own.** The file sets `HOME` to a new folder below the temporary folder, before `main` starts, and removes it at the end. It also sets `HISTFILE=/dev/null` and removes the variables that name files of the user, for example `CLAUDE_CONFIG_DIR` and `ZDOTDIR`. A home that is temporary already is kept, without the variables that still name the real one. Whatever inherits the environment of the test is covered: a window, a `rustermd`, a tab, git.
- **The one exception is the Rust toolchain.** Some scripts call `cargo` or `rustc`, so `CARGO_HOME` and `RUSTUP_HOME` keep naming the folders of the user. In a new home they would download a toolchain.
- **A program with an environment of its own is started with `alone()`**, not with `env_clear()` or `inherit_env = false`. It exists for the options of a tab and for `Command`. It clears the environment and gives the program the home of the test, no history file, and `__CF_USER_TEXT_ENCODING`: without that one, the system libraries of macOS read `.CFUserTextEncoding` in the real home when a program starts. A `HOME` that the test sets itself wins.

The app does not change: a tab of the user keeps its history.

## A new test

- A new file in `tests/` has `mod support;` or, when it needs nothing else from there:

      #[path = "support/home.rs"]
      mod home;

- Unit tests in `src/` have it already, as `crate::home`.
- A test that needs something in the home makes it there: `home()` gives the folder. The tests of one file run side by side in it, so give a file a name of its own, and use another conversation id in each test.
- `of_the_user()` is only for looking for an installed program, for example a `rush`. The program still runs with the home of the test.

## What checks it

`tests/own_home.rs` reads the sources and fails when

- a file in `tests/` has no home of its own,
- a test uses `env_clear`, `inherit_env`, `env -i` or removes `HOME`. The few places that need it, all of the app itself included, are in a list with the reason and the number of uses, so one more is found too.

The unit tests also check each tab when it starts. A shell that a script of a test starts gets its environment from that script. The guard finds only `env -i` there, so look at `HOME` when you write one.

## Why not in another way

- A `runner` in `.cargo/config.toml` would change how every program of the repo is started, and a test that is started by hand would not have it.
- `set_var` at the start of each test can be forgotten, and it changes the environment while other tests run. Some files still do it for a home with a certain content; they do it once.
