//! The arguments that decide whether the program opens its window.
//!
//! The window is the default: no argument, `--restart <token>`, `--sample`
//! and `--smoke`. Anything else that is not a CLI command is an error, so a
//! mistyped command never attaches to the running background program.

/// Flags that take no value.
pub const WINDOW_FLAGS: &[&str] = &["--sample", "--smoke"];

/// The flag that takes one value: the token of a restart.
pub const RESTART_FLAG: &str = "--restart";

/// macOS passes these to an app as `-Name value` (for example
/// `-NSDocumentRevisionsDebugMode YES`). They are not ours, so they are skipped.
const MACOS_VALUE_FLAG_PREFIXES: &[&str] = &["-NS", "-Apple"];

/// What the program does with its arguments when they are not a CLI command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// Open the window.
    Window(WindowArgs),
    /// An argument the window does not know. Nothing is opened or touched.
    Unknown(String),
}

/// The options of a window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowArgs {
    /// `--sample`: show sample data and start no program.
    pub sample: bool,
    /// `--smoke`: draw two frames and close.
    pub smoke: bool,
    /// The token of `--restart <token>`.
    pub restart: Option<String>,
}

/// Decides from the arguments after the program name what to do.
pub fn classify(args: &[String]) -> Launch {
    let mut window = WindowArgs::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if WINDOW_FLAGS.contains(&arg.as_str()) {
            window.sample |= arg == "--sample";
            window.smoke |= arg == "--smoke";
        } else if arg == RESTART_FLAG {
            window.restart = rest.next().cloned();
        } else if arg.starts_with("-psn_") {
            // The process serial number macOS passes to an app bundle.
            continue;
        } else if MACOS_VALUE_FLAG_PREFIXES.iter().any(|p| arg.starts_with(p)) {
            rest.next();
        } else {
            return Launch::Unknown(arg.clone());
        }
    }
    Launch::Window(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn window(sample: bool, smoke: bool, restart: Option<&str>) -> Launch {
        Launch::Window(WindowArgs {
            sample,
            smoke,
            restart: restart.map(str::to_owned),
        })
    }

    #[test]
    fn no_argument_opens_the_window() {
        assert_eq!(classify(&s(&[])), window(false, false, None));
    }

    #[test]
    fn sample_and_smoke_open_the_window_with_their_option() {
        assert_eq!(classify(&s(&["--sample"])), window(true, false, None));
        assert_eq!(classify(&s(&["--smoke"])), window(false, true, None));
        assert_eq!(
            classify(&s(&["--sample", "--smoke"])),
            window(true, true, None)
        );
    }

    #[test]
    fn restart_takes_its_token() {
        assert_eq!(
            classify(&s(&["--restart", "123"])),
            window(false, false, Some("123"))
        );
        assert_eq!(classify(&s(&["--restart"])), window(false, false, None));
    }

    #[test]
    fn macos_arguments_do_not_stop_the_window() {
        assert_eq!(classify(&s(&["-psn_0_12345"])), window(false, false, None));
        assert_eq!(
            classify(&s(&["-NSDocumentRevisionsDebugMode", "YES"])),
            window(false, false, None)
        );
        assert_eq!(
            classify(&s(&["-AppleLanguages", "(en)"])),
            window(false, false, None)
        );
        assert_eq!(
            classify(&s(&["-ApplePersistenceIgnoreState", "YES"])),
            window(false, false, None)
        );
    }

    #[test]
    fn an_unknown_argument_is_reported_not_opened() {
        assert_eq!(classify(&s(&["--list"])), Launch::Unknown("--list".into()));
        assert_eq!(classify(&s(&["extra"])), Launch::Unknown("extra".into()));
        assert_eq!(classify(&s(&["-x"])), Launch::Unknown("-x".into()));
    }

    #[test]
    fn an_unknown_argument_next_to_known_ones_is_reported() {
        assert_eq!(
            classify(&s(&["--bogus", "--sample"])),
            Launch::Unknown("--bogus".into())
        );
        assert_eq!(
            classify(&s(&["--sample", "--bogus"])),
            Launch::Unknown("--bogus".into())
        );
        assert_eq!(
            classify(&s(&["--restart", "1", "extra"])),
            Launch::Unknown("extra".into())
        );
    }

    #[test]
    fn every_listed_flag_opens_the_window() {
        for flag in WINDOW_FLAGS {
            assert!(matches!(classify(&s(&[flag])), Launch::Window(_)), "{flag}");
        }
    }
}
