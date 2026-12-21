//! Whether ⌘+Click opens a file or only shows it in Finder.
//!
//! The path comes from the text of a terminal, so it is not the user's choice
//! of a program. Only what is known to be a document is opened. Everything
//! else is shown, and so is what is on the lists of things that run, whatever
//! its type says.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

/// What macOS says about a file or a folder.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    /// The bundle identifier of the application that opens it.
    pub(crate) app: Option<String>,
    /// Its type, and the types of [`KNOWN_TYPES`] that one conforms to.
    pub(crate) kinds: Vec<String>,
    /// A folder that Finder shows as one file.
    pub(crate) package: bool,
}

pub(crate) type System<'a> = &'a dyn Fn(&Path) -> Facts;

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
    "cdr",
    "class",
    "configprofile",
    "docm",
    "jnlp",
    "ovpn",
    "pptm",
    "rdp",
    "sparsebundle",
    "sparseimage",
    "vsix",
    "webarchive",
    "xlsm",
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
    "com.apple.JavaLauncher",
    "com.apple.mcx.ProfileHelper",
    "com.apple.AutomatorInstaller",
    "com.apple.DiskImageMounter",
    "com.googlecode.iterm2",
    "org.python.PythonLauncher",
    "com.github.wez.wezterm",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "dev.warp.Warp-Stable",
];

/// Editors: the only programs a file that can run is opened in. JetBrains is
/// taken by its prefix.
const EDITORS: &[&str] = &[
    "com.apple.TextEdit",
    "com.apple.dt.Xcode",
    "com.apple.ScriptEditor2",
    "com.microsoft.VSCode",
    "com.microsoft.VSCodeInsiders",
    "com.vscodium",
    "com.todesktop.230313mzl4w4u92",
    "com.google.antigravity",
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
    "org.gnu.Emacs",
];

/// Text: source code and data that is read.
const TEXT: &[&str] = &[
    "public.plain-text",
    "public.source-code",
    "public.script",
    "public.json",
    "public.xml",
    "public.yaml",
    "public.toml",
    "public.delimited-values-text",
    "public.comma-separated-values-text",
    "public.rtf",
    "public.html",
];

/// Documents that are shown by the program that opens them and run nothing.
/// Office formats that can hold macros are not among them.
const DOCUMENTS: &[&str] = &[
    "public.image",
    "public.svg-image",
    "com.adobe.pdf",
    "public.audiovisual-content",
    "org.openxmlformats.wordprocessingml.document",
    "org.openxmlformats.spreadsheetml.sheet",
    "org.openxmlformats.presentationml.presentation",
    "com.apple.iwork.pages.sffpages",
    "com.apple.iwork.numbers.sffnumbers",
    "com.apple.iwork.keynote.sffkey",
];

/// Archives, which open when Archive Utility unpacks them.
const ARCHIVES: &[&str] = &["public.zip-archive", "public.archive"];

const DISK_IMAGE: &str = "public.disk-image";
const FINDER: &str = "com.apple.finder";
const ARCHIVE_UTILITY: &str = "com.apple.archiveutility";

/// The types that the rules ask about.
fn known_types() -> impl Iterator<Item = &'static str> {
    [TEXT, DOCUMENTS, ARCHIVES, &[DISK_IMAGE]]
        .into_iter()
        .flatten()
        .copied()
}

/// What macOS says about `path` now.
// The calls that replace these need a crate that Rusterm does not use.
#[allow(deprecated)]
pub(crate) fn facts(path: &Path) -> Facts {
    let Some(text) = path.to_str() else {
        return Facts::default();
    };
    let workspace = NSWorkspace::sharedWorkspace();
    let name = NSString::from_str(text);
    let mut kinds = Vec::new();
    if let Ok(kind) = workspace.typeOfFile_error(&name) {
        kinds.push(kind.to_string());
        kinds.extend(
            known_types()
                .filter(|base| workspace.type_conformsToType(&kind, &NSString::from_str(base)))
                .map(str::to_owned),
        );
    }
    Facts {
        app: default_app(path),
        kinds,
        package: workspace.isFilePackageAtPath(&name),
    }
}

/// The application `/usr/bin/open` would use for `path`.
fn default_app(path: &Path) -> Option<String> {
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

/// Whether `file` reads as text: UTF-8 with no control character that text
/// does not have.
fn reads_as_text(path: &Path) -> bool {
    let mut head = Vec::new();
    let read = std::fs::File::open(path).and_then(|file| file.take(4096).read_to_end(&mut head));
    if read.is_err() {
        return false;
    }
    let text = match std::str::from_utf8(&head) {
        Ok(text) => text,
        // The last character can be cut at the end of what was read.
        Err(error) if error.error_len().is_none() && head.len() == 4096 => {
            std::str::from_utf8(&head[..error.valid_up_to()]).unwrap_or("\0")
        }
        Err(_) => return false,
    };
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c' | '\x1b'))
}

/// Whether macOS has no real type for a file of these kinds.
fn unknown_type(kinds: &[String]) -> bool {
    kinds.first().is_none_or(|kind| {
        kind.starts_with("dyn.")
            || matches!(
                kind.as_str(),
                "public.data" | "public.item" | "public.content" | "public.unix-executable"
            )
    })
}

/// Whether opening `path` shows its content and runs nothing.
pub(crate) fn only_shows(path: &Path, system: System) -> bool {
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
        // Only a plain folder, which Finder itself opens.
        let facts = system(&real);
        return !facts.package
            && facts.app.as_deref() == Some(FINDER)
            && !real.join("Contents/Info.plist").exists();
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
    let facts = system(&real);
    let Some(app) = facts.app.as_deref() else {
        return false;
    };
    if RUNNERS.contains(&app) {
        return false;
    }
    let is = |types: &[&str]| {
        facts
            .kinds
            .iter()
            .any(|kind| types.contains(&kind.as_str()))
    };
    // A picture or a film is not run, whatever its execute bit says: every
    // file of some volumes has it.
    if is(DOCUMENTS) {
        return true;
    }
    let editor = EDITORS.contains(&app) || app.starts_with("com.jetbrains.");
    if is(TEXT) {
        let can_run = metadata.permissions().mode() & 0o111 != 0
            || head.starts_with(b"#!")
            || is(&["public.script"]);
        return !can_run || editor;
    }
    // Text of a type that macOS does not know goes to an editor only, so that
    // a system that stops telling the types shows files and opens none.
    if unknown_type(&facts.kinds) && reads_as_text(&real) {
        return editor;
    }
    is(ARCHIVES) && !is(&[DISK_IMAGE]) && app == ARCHIVE_UTILITY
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

    const FINDER: &str = "com.apple.finder";

    fn says(path: &Path, app: Option<&str>, kinds: &[&str], package: bool) -> bool {
        only_shows(path, &|_| Facts {
            app: app.map(str::to_owned),
            kinds: kinds.iter().map(|&kind| kind.to_owned()).collect(),
            package,
        })
    }

    /// A file of a type that macOS does not know, or a folder that is no
    /// package.
    fn opened_by(path: &Path, app: Option<&str>) -> bool {
        says(path, app, &[], false)
    }

    /// These only read what macOS knows about files of the test.
    #[test]
    fn macos_tells_about_files_and_folders() {
        let scratch = Scratch::new("real");
        let file = facts(&scratch.file("notes.txt", b"a", 0o644));
        assert!(file.app.is_some_and(|app| app.contains('.')));
        assert!(
            file.kinds.iter().any(|kind| kind == "public.plain-text"),
            "{:?}",
            file.kinds
        );
        let script = facts(&scratch.file("a.sh", b"#!/bin/sh\n", 0o755));
        assert!(
            script.kinds.iter().any(|kind| kind == "public.script"),
            "{:?}",
            script.kinds
        );
        let image = facts(&scratch.file("a.png", b"\x89PNG\r\n", 0o644));
        assert!(
            image.kinds.iter().any(|kind| kind == "public.image"),
            "{:?}",
            image.kinds
        );
        let folder = facts(&scratch.folder("src"));
        assert_eq!(
            (folder.app.as_deref(), folder.package),
            (Some(FINDER), false)
        );
        assert!(facts(&scratch.folder("A.app")).package);
    }

    #[test]
    fn ordinary_files_and_folders_open() {
        let scratch = Scratch::new("ordinary");
        for name in ["notes.txt", "README", "main.rs"] {
            let file = scratch.file(name, b"a", 0o644);
            assert!(opened_by(&file, Some(EDITOR)), "{name}");
        }
        let image = scratch.file("a.png", b"\x89PNG\r\n", 0o644);
        assert!(opened_by_kinds(
            &image,
            "com.apple.Preview",
            &["public.image"]
        ));
        assert!(opened_by(&scratch.folder("src"), Some(FINDER)));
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

    #[test]
    fn a_folder_opens_only_in_finder_and_when_it_is_no_package() {
        let scratch = Scratch::new("folders");
        let plain = scratch.folder("plain");
        assert!(says(&plain, Some(FINDER), &["public.folder"], false));
        assert!(
            !says(&plain, Some(FINDER), &["public.folder"], true),
            "package"
        );
        for app in [None, Some("com.apple.DiskImageMounter"), Some(EDITOR)] {
            assert!(!says(&plain, app, &["public.folder"], false), "{app:?}");
        }
        let image = scratch.folder("d.sparsebundle");
        assert!(!says(&image, Some(FINDER), &["public.folder"], false));
    }

    #[test]
    fn documents_open() {
        let scratch = Scratch::new("documents");
        let binary = scratch.file("a.bin", b"\0\x01\x02", 0o644);
        for kind in [
            "public.plain-text",
            "public.source-code",
            "public.json",
            "public.comma-separated-values-text",
            "public.toml",
            "public.html",
            "public.svg-image",
            "public.image",
            "com.adobe.pdf",
            "public.audiovisual-content",
            "org.openxmlformats.wordprocessingml.document",
            "com.apple.iwork.pages.sffpages",
        ] {
            assert!(
                says(&binary, Some("com.apple.Preview"), &[kind], false),
                "{kind}"
            );
        }
        let zip = ["public.zip-archive", "public.archive"];
        assert!(says(&binary, Some("com.apple.archiveutility"), &zip, false));
        assert!(!says(&binary, Some("com.example.other"), &zip, false));
        let image = ["public.disk-image", "public.archive"];
        assert!(!says(
            &binary,
            Some("com.apple.archiveutility"),
            &image,
            false
        ));
    }

    #[test]
    fn what_is_not_known_as_a_document_is_only_shown() {
        let scratch = Scratch::new("unknown");
        let binary = scratch.file("a.bin", b"\0\x01\x02", 0o644);
        for kinds in [
            &[][..],
            &["public.data"],
            &["dyn.ah62d4rv4ge80k2u"],
            &["com.microsoft.word.doc"],
            &["com.example.document"],
        ] {
            assert!(!says(&binary, Some(EDITOR), kinds, false), "{kinds:?}");
        }
        // Text of a type that declares something else.
        let text = scratch.file("a.ics", b"BEGIN:VCALENDAR\n", 0o644);
        assert!(!says(
            &text,
            Some("com.apple.iCal"),
            &["com.apple.ical.ics"],
            false
        ));
    }

    #[test]
    fn text_of_a_type_that_is_not_known_opens() {
        let scratch = Scratch::new("plain");
        for (name, content) in [
            ("Makefile", "all:\n\tcc\n"),
            ("log", "中文\x1b[0m\n"),
            ("e", ""),
        ] {
            let file = scratch.file(name, content.as_bytes(), 0o644);
            for kinds in [&[][..], &["public.data"], &["dyn.ah62d4rv4ge80k2u"]] {
                assert!(opened_by_kinds(&file, EDITOR, kinds), "{name} {kinds:?}");
            }
        }
        let binary = scratch.file("core", b"abc\0def", 0o644);
        assert!(!opened_by_kinds(&binary, EDITOR, &["public.data"]));
    }

    fn opened_by_kinds(path: &Path, app: &str, kinds: &[&str]) -> bool {
        says(path, Some(app), kinds, false)
    }

    #[test]
    fn a_picture_or_a_pdf_with_the_execute_bit_opens() {
        // As every file of an exFAT or SMB volume has it.
        let scratch = Scratch::new("bits");
        for (name, kind) in [("a.pdf", "com.adobe.pdf"), ("a.png", "public.image")] {
            let file = scratch.file(name, b"\x89data", 0o755);
            assert!(
                opened_by_kinds(&file, "com.apple.Preview", &[kind]),
                "{name}"
            );
        }
        let script = scratch.file("x.js", b"x\n", 0o644);
        assert!(!opened_by_kinds(
            &script,
            "com.apple.Safari",
            &["public.script"]
        ));
        assert!(opened_by_kinds(
            &script,
            "com.google.antigravity",
            &["public.script"]
        ));
    }

    #[test]
    fn more_kinds_and_programs_that_run_are_only_shown() {
        let scratch = Scratch::new("more");
        for name in [
            "a.sparseimage",
            "a.cdr",
            "a.class",
            "a.jnlp",
            "a.configprofile",
            "a.rdp",
            "a.ovpn",
            "a.vsix",
            "a.docm",
            "a.xlsm",
            "a.pptm",
            "a.webarchive",
        ] {
            let file = scratch.file(name, b"a", 0o644);
            assert!(
                !opened_by_kinds(&file, EDITOR, &["public.plain-text"]),
                "{name}"
            );
        }
        let file = scratch.file("a.txt", b"a", 0o644);
        for app in [
            "com.apple.JavaLauncher",
            "com.apple.mcx.ProfileHelper",
            "com.apple.AutomatorInstaller",
        ] {
            assert!(
                !opened_by_kinds(&file, app, &["public.plain-text"]),
                "{app}"
            );
        }
    }

    #[test]
    fn text_of_a_type_that_is_not_known_needs_an_editor() {
        let scratch = Scratch::new("unknown-app");
        let text = scratch.file("notes", b"hello\n", 0o644);
        for kinds in [&[][..], &["public.data"], &["dyn.ah62d4rv4ge80k2u"]] {
            assert!(
                !opened_by_kinds(&text, "com.example.unknown", kinds),
                "{kinds:?}"
            );
            assert!(opened_by_kinds(&text, EDITOR, kinds), "{kinds:?}");
        }
        // A type that macOS does know does not ask for an editor.
        for (app, kinds) in [
            (
                "com.apple.Console",
                &["com.apple.log", "public.plain-text"][..],
            ),
            ("com.example.sheet", &["public.comma-separated-values-text"]),
            (
                "com.example.viewer",
                &["net.daringfireball.markdown", "public.plain-text"],
            ),
        ] {
            assert!(opened_by_kinds(&text, app, kinds), "{app}");
        }
    }

    #[test]
    fn a_program_named_as_a_document_is_only_shown() {
        let scratch = Scratch::new("disguised");
        for (name, kind) in [("a.pdf", "com.adobe.pdf"), ("a.png", "public.image")] {
            for mode in [0o644, 0o755] {
                let program = scratch.file(name, b"\xcf\xfa\xed\xfe0000", mode);
                assert!(
                    !opened_by_kinds(&program, "com.apple.Preview", &[kind]),
                    "{name} {mode:o}"
                );
                std::fs::remove_file(program).unwrap();
            }
        }
    }

    #[test]
    fn a_chain_of_links_is_judged_by_its_end() {
        let scratch = Scratch::new("chain");
        let program = scratch.file("real", b"\xcf\xfa\xed\xfe0000", 0o755);
        symlink(&program, scratch.0.join("middle")).unwrap();
        symlink(scratch.0.join("middle"), scratch.0.join("notes.txt")).unwrap();
        for name in ["middle", "notes.txt"] {
            let link = scratch.0.join(name);
            assert!(
                !opened_by_kinds(&link, EDITOR, &["public.plain-text"]),
                "{name}"
            );
        }
    }
}
