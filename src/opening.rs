//! Whether ⌘+Click opens a file or only shows it in Finder.
//!
//! The path comes from the text of a terminal, so it is not the user's choice
//! of a program. Whatever could run one, or lead to another place, is only
//! shown; so is a file this cannot tell about.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

/// Extensions of files and packages that macOS runs, installs, mounts or
/// follows to another place when it opens them.
const RUNS_OR_LEADS: &[&str] = &[
    "action",
    "afploc",
    "app",
    "appex",
    "bundle",
    "command",
    "dmg",
    "exe",
    "fileloc",
    "ftploc",
    "inetloc",
    "iso",
    "jar",
    "kext",
    "mailloc",
    "mdimporter",
    "mobileconfig",
    "mpkg",
    "msi",
    "osax",
    "pkg",
    "plugin",
    "prefpane",
    "provisionprofile",
    "qlgenerator",
    "safariextz",
    "saver",
    "scpt",
    "scptd",
    "service",
    "shortcut",
    "terminal",
    "tool",
    "url",
    "vncloc",
    "wdgt",
    "webloc",
    "workflow",
    "xip",
];

/// Programs that run what they are given.
const RUNNERS: &[&str] = &[
    "com.apple.Terminal",
    "com.apple.installer",
    "com.apple.JarLauncher",
    "com.apple.DiskImageMounter",
    "com.googlecode.iterm2",
    "org.python.PythonLauncher",
    "com.github.wez.wezterm",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "dev.warp.Warp-Stable",
];

/// Editors: the only programs a file that can run is opened in.
const EDITORS: &[&str] = &[
    "com.apple.TextEdit",
    "com.apple.dt.Xcode",
    "com.apple.ScriptEditor2",
    "com.microsoft.VSCode",
    "com.microsoft.VSCodeInsiders",
    "com.todesktop.230313mzl4w4u92",
    "com.exafunction.windsurf",
    "com.google.android.studio",
    "com.sublimetext.3",
    "com.sublimetext.4",
    "com.macromates.TextMate",
    "com.barebones.bbedit",
    "com.coteditor.CotEditor",
    "com.panic.Nova",
    "dev.zed.Zed",
    "dev.zed.Zed-Preview",
    "org.vim.MacVim",
];

/// The application `/usr/bin/open` would use for `path`.
pub(crate) fn default_app(path: &Path) -> Option<String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
    Some(
        NSBundle::bundleWithURL(&app)?
            .bundleIdentifier()?
            .to_string(),
    )
}

fn runs_by_name(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            RUNS_OR_LEADS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Whether `head` starts a program, an installer package or a Finder alias.
fn runs_by_content(head: &[u8]) -> bool {
    const STARTS: &[&[u8]] = &[
        b"\xfe\xed\xfa\xce",
        b"\xfe\xed\xfa\xcf",
        b"\xce\xfa\xed\xfe",
        b"\xcf\xfa\xed\xfe",
        b"\xca\xfe\xba\xbe",
        b"\xca\xfe\xba\xbf",
        b"\xbe\xba\xfe\xca",
        b"xar!",
        b"book\0\0\0\0mark",
    ];
    STARTS.iter().any(|start| head.starts_with(start))
}

/// The bundle identifier of the application that opens a file, when known.
pub(crate) type DefaultApp<'a> = &'a dyn Fn(&Path) -> Option<String>;

/// Whether opening `path` shows its content and runs nothing.
pub(crate) fn only_shows(path: &Path, default_app: DefaultApp) -> bool {
    let Ok(real) = std::fs::canonicalize(path) else {
        return false;
    };
    let Ok(metadata) = std::fs::metadata(&real) else {
        return false;
    };
    if runs_by_name(path) || runs_by_name(&real) {
        return false;
    }
    if metadata.is_dir() {
        // A bundle without an extension of its own.
        return !real.join("Contents/Info.plist").exists();
    }
    // Reading a pipe or a device could wait for ever.
    if !metadata.is_file() {
        return false;
    }
    let mut head = Vec::new();
    let read = std::fs::File::open(&real).and_then(|file| file.take(16).read_to_end(&mut head));
    if read.is_err() || runs_by_content(&head) {
        return false;
    }
    let Some(app) = default_app(&real) else {
        return false;
    };
    if metadata.permissions().mode() & 0o111 != 0 || head.starts_with(b"#!") {
        EDITORS.contains(&app.as_str()) || app.starts_with("com.jetbrains.")
    } else {
        !RUNNERS.contains(&app.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::PathBuf;

    const EDITOR: &str = "com.apple.TextEdit";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("hg-open-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, content: &[u8], mode: u32) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, content).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        }

        fn folder(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn opened_by(path: &Path, app: Option<&str>) -> bool {
        only_shows(path, &|_| app.map(str::to_owned))
    }

    #[test]
    fn macos_names_the_application_of_a_text_file() {
        let scratch = Scratch::new("real");
        let file = scratch.file("notes.txt", b"a", 0o644);
        assert!(default_app(&file).is_some_and(|app| app.contains('.')));
    }

    #[test]
    fn ordinary_files_and_folders_open() {
        let scratch = Scratch::new("ordinary");
        for name in ["notes.txt", "README", "main.rs"] {
            let file = scratch.file(name, b"a", 0o644);
            assert!(opened_by(&file, Some(EDITOR)), "{name}");
        }
        let image = scratch.file("a.png", b"\x89PNG\r\n", 0o644);
        assert!(opened_by(&image, Some("com.apple.Preview")));
        assert!(opened_by(&scratch.folder("src"), None));
    }

    #[test]
    fn what_runs_or_leads_elsewhere_is_only_shown() {
        let scratch = Scratch::new("kinds");
        let mut opened = Vec::new();
        for name in [
            "a.command",
            "a.tool",
            "a.terminal",
            "a.webloc",
            "a.inetloc",
            "a.fileloc",
            "a.url",
            "a.pkg",
            "a.mpkg",
            "a.dmg",
            "a.jar",
            "a.scpt",
            "a.shortcut",
            "a.mobileconfig",
            "A.COMMAND",
        ] {
            if opened_by(&scratch.file(name, b"a", 0o644), Some(EDITOR)) {
                opened.push(name);
            }
        }
        for name in ["A.app", "a.workflow", "a.prefPane", "a.saver", "a.action"] {
            if opened_by(&scratch.folder(name), None) {
                opened.push(name);
            }
        }
        scratch.folder("Plain/Contents");
        scratch.file("Plain/Contents/Info.plist", b"a", 0o644);
        if opened_by(&scratch.0.join("Plain"), None) {
            opened.push("a bundle without an extension");
        }
        assert!(opened.is_empty(), "opened: {opened:?}");
    }

    #[test]
    fn the_content_counts_more_than_the_name() {
        let scratch = Scratch::new("content");
        for (what, content) in [
            ("Mach-O", &b"\xcf\xfa\xed\xfe0000"[..]),
            ("universal", b"\xca\xfe\xba\xbe0000"),
            ("package", b"xar!0000"),
            ("alias", b"book\0\0\0\0mark"),
        ] {
            let file = scratch.file(&format!("{what}.txt"), content, 0o644);
            assert!(!opened_by(&file, Some(EDITOR)), "{what}");
        }
    }

    #[test]
    fn a_link_is_judged_by_where_it_leads() {
        let scratch = Scratch::new("link");
        let target = scratch.file("run.command", b"a", 0o755);
        let link = scratch.0.join("notes.txt");
        symlink(target, &link).unwrap();
        assert!(!opened_by(&link, Some(EDITOR)));
        assert!(!opened_by(&scratch.0.join("gone"), Some(EDITOR)));
    }

    #[test]
    fn a_file_that_can_run_opens_only_in_an_editor() {
        let scratch = Scratch::new("run");
        let script = scratch.file("build.py", b"#!/usr/bin/env python3\n", 0o755);
        let bare = scratch.file("deploy", b"echo\n", 0o755);
        let shebang = scratch.file("x.sh", b"#!/bin/sh\n", 0o644);
        for file in [&script, &bare, &shebang] {
            assert!(opened_by(file, Some(EDITOR)), "{file:?}");
            assert!(opened_by(file, Some("com.microsoft.VSCode")), "{file:?}");
            for app in [
                "com.apple.Terminal",
                "org.python.PythonLauncher",
                "com.example.unknown",
            ] {
                assert!(!opened_by(file, Some(app)), "{file:?} {app}");
            }
        }
    }

    #[test]
    fn a_file_for_a_program_that_runs_it_or_for_none_is_only_shown() {
        let scratch = Scratch::new("app");
        let file = scratch.file("data.xyz", b"a", 0o644);
        for app in [
            None,
            Some("com.apple.Terminal"),
            Some("com.googlecode.iterm2"),
            Some("org.python.PythonLauncher"),
            Some("com.apple.installer"),
            Some("com.apple.JarLauncher"),
        ] {
            assert!(!opened_by(&file, app), "{app:?}");
        }
    }
}
