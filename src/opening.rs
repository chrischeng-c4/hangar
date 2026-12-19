//! Whether ⌘+Click opens a file or only shows it in Finder.

use std::path::Path;

/// The bundle identifier of the application that opens a file, when known.
pub(crate) type DefaultApp<'a> = &'a dyn Fn(&Path) -> Option<String>;

/// Whether opening `path` shows its content and runs nothing.
pub(crate) fn only_shows(_path: &Path, _default_app: DefaultApp) -> bool {
    true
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
