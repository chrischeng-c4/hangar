//! A home folder for each test program, so that no test reads or writes the
//! home of the user (#346, #183). The rules are in docs/test-homes.md.
//!
//! Every file in `tests/` and the unit tests in `src/` include this file. That
//! is enough for whatever inherits the environment of the test program: it is
//! set before `main`. A program that must not inherit it is started with
//! [`Alone::alone`].

// Each test program uses its own part of this.
#![allow(dead_code)]

use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use rusterm::terminal::SpawnOptions;

/// Set for a test program that has its home, and for what it starts. It counts
/// in two cases: a test started this program with a temporary home, or it took
/// the `HOME` away. Then the program keeps all that the test gave it. With any
/// other home, the variable came from somewhere else and changes nothing.
const KEPT: &str = "RUSTERM_TEST_HOME";
/// A made-up folder that stands for the home of the user.
pub const USER: &str = "RUSTERM_TEST_USER_HOME";

/// What a tab of Rusterm hands down: the socket of the running app, the folder
/// of its rush, the settings of Claude Code. A test that forgot one of them
/// could reach the window of the user. By prefix, so a new one is covered.
const OF_THE_TAB: &[&str] = &["RUSTERM_", "RUSH_", "CLAUDE_", "CLAUDECODE"];
/// The exceptions, also by prefix.
const ON_PURPOSE: &[&str] = &[
    // Between a test and the program that it starts, KEPT and USER too.
    "RUSTERM_TEST_",
    // A person asks tests/rush_pair.rs for more rounds,
    "RUSTERM_RACE_ROUNDS",
    // and the window tests for the numbers that they count.
    "RUSTERM_COUNT_REDRAWS",
];

/// They name files of the user, wherever the home is.
const NAMES_FILES_OF_THE_USER: &[&str] = &[
    "BASH_ENV",
    "ENV",
    "GIT_CONFIG_GLOBAL",
    "INPUTRC",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "ZDOTDIR",
];

static MADE: OnceLock<PathBuf> = OnceLock::new();

/// The loader of macOS calls this before `main`, while there is one thread:
/// no test can start too early, and none can forget it.
#[used]
#[link_section = "__DATA,__mod_init_func,mod_init_funcs"]
static BEFORE_MAIN: extern "C" fn() = make;

extern "C" fn make() {
    let given = std::env::var_os("HOME");
    let is_temporary = given.as_ref().is_some_and(is_temporary);
    if std::env::var_os(KEPT).is_some() && (is_temporary || given.is_none()) {
        return;
    }
    for (name, _) in std::env::vars_os() {
        let is_one_of = |prefixes: &[&str]| {
            let name = name.as_bytes();
            prefixes.iter().any(|one| name.starts_with(one.as_bytes()))
        };
        if is_one_of(OF_THE_TAB) && !is_one_of(ON_PURPOSE) {
            std::env::remove_var(&name);
        }
    }
    let user = of_the_user();
    if is_temporary {
        // The person chose it. Only what is in the real one goes.
        for name in NAMES_FILES_OF_THE_USER {
            if std::env::var_os(name).is_some_and(|file| Path::new(&file).starts_with(&user)) {
                std::env::remove_var(name);
            }
        }
        return;
    }
    let home = temporary().join(format!("rusterm-home-{}", std::process::id()));
    // Of an earlier program with the same number, which was killed.
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("a home folder for the tests");
    for name in NAMES_FILES_OF_THE_USER {
        std::env::remove_var(name);
    }
    // A script can call `cargo` or `rustc`. Without these they would look for
    // their toolchain in the new home, and download it.
    for (name, folder) in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")] {
        let folder = user.join(folder);
        if std::env::var_os(name).is_none() && folder.is_dir() {
            std::env::set_var(name, folder);
        }
    }
    for (name, value) in variables(home.clone()) {
        std::env::set_var(name, value);
    }
    MADE.set(home).expect("it is made once");
    // SAFETY: the function takes and returns nothing, and lives forever.
    unsafe { libc::atexit(remove) };
}

extern "C" fn remove() {
    if let Some(home) = MADE.get() {
        let _ = std::fs::remove_dir_all(home);
    }
}

/// bash and ksh write their history to `HISTFILE`. The one of zsh and tcsh is
/// in the home folder, whatever this says. Without the last one, a program that
/// uses CoreFoundation reads a file in the home of the user when it starts, and
/// takes that home from the user database.
fn variables(home: PathBuf) -> [(&'static str, OsString); 4] {
    // SAFETY: the call takes nothing and cannot fail.
    let user = unsafe { libc::getuid() };
    [
        (KEPT, home.clone().into()),
        ("HOME", home.into()),
        ("HISTFILE", "/dev/null".into()),
        (
            "__CF_USER_TEXT_ENCODING",
            format!("0x{user:X}:0x0:0x0").into(),
        ),
    ]
}

fn temporary() -> PathBuf {
    let folder = std::env::temp_dir();
    folder.canonicalize().unwrap_or(folder)
}

/// Whether the folder is one that a test made for itself.
fn is_temporary(folder: impl AsRef<Path>) -> bool {
    let folder = folder.as_ref();
    let real = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
    let made_up_user = std::env::var_os(USER).is_some_and(|user| Path::new(&user) == folder);
    let places = [
        temporary(),
        "/private/tmp".into(),
        "/private/var/folders".into(),
        env!("CARGO_MANIFEST_DIR").into(),
    ];
    !made_up_user && places.iter().any(|place| real.starts_with(place))
}

/// The home of the user, only to look for an installed program in it, never
/// for data. A program that is found there still gets the home of the test.
pub fn of_the_user() -> PathBuf {
    if let Some(user) = std::env::var_os(USER) {
        return user.into();
    }
    // SAFETY: the entry is read before the next call that could change it,
    // and its folder is a string that ends with a zero.
    let folder = unsafe {
        let entry = libc::getpwuid(libc::getuid());
        assert!(!entry.is_null(), "no entry for this user");
        CStr::from_ptr((*entry).pw_dir).to_bytes().to_owned()
    };
    PathBuf::from(OsStr::from_bytes(&folder))
}

/// The home of this test program: a folder of its own, or the one that the
/// test file chose with `set_var`.
pub fn home() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home = home.expect("a test program has a home folder");
    assert!(home != of_the_user(), "{} is of the user", home.display());
    home
}

/// Starting a program with an environment of its own.
pub trait Alone {
    /// The program inherits nothing. It gets only what the test gives it, the
    /// home of the test program, no history file and the usual text encoding.
    /// Without a `HOME` a shell takes the home of the user from the user
    /// database. What the test sets itself, before or after this for a tab and
    /// after it for a [`Command`], wins.
    fn alone(&mut self) -> &mut Self;
}

impl Alone for SpawnOptions {
    fn alone(&mut self) -> &mut Self {
        self.inherit_env = false;
        let ours = variables(home()).map(|(name, value)| (name.into(), value));
        self.env.splice(0..0, ours);
        self
    }
}

impl Alone for Command {
    fn alone(&mut self) -> &mut Self {
        self.env_clear().envs(variables(home()))
    }
}

/// The unit tests ask this for each tab that they start: `given` are the
/// variables of the program, where `None` removes one.
pub fn check<'a>(
    program: &Path,
    inherits: bool,
    given: impl Iterator<Item = (&'a OsStr, Option<&'a OsStr>)>,
) {
    let mut home = std::env::var_os("HOME").filter(|_| inherits);
    for (_, value) in given.filter(|(name, _)| *name == "HOME") {
        home = value.map(OsStr::to_owned);
    }
    assert!(
        home.is_some_and(|home| Path::new(&home) != of_the_user()),
        "a test starts {} with the home of the user: use `alone()` of \
         tests/support/home.rs",
        program.display()
    );
}
