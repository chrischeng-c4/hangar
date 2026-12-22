//! The rush that is part of the app (docs/bundled-rush.md).
//!
//! The app holds one rush at `Contents/Helpers/rush`. Tabs do not run that
//! file: they run a copy in the state folder, one folder for each commit and
//! content, so that an update of the app, a drag of the app to another place
//! or an eject of the disk image never changes or removes the program of a
//! running tab or daemon.

use std::io;
use std::path::{Path, PathBuf};

/// The rush inside the app bundle that has the program `exe`, when there is one.
pub(crate) fn in_bundle(exe: &Path) -> Option<PathBuf> {
    let _ = exe;
    None
}

/// Makes the copy of `source` below `bin` (the folder of the copies) and
/// returns the path of the copy.
///
/// `commit` is the 40 hex digits of the paired rush commit. `legacy` is the
/// folder `~/.local/bin`, where the first copy looks for a rush that an older
/// daemon may still run.
pub(crate) fn install_copy(
    source: &Path,
    bin: &Path,
    commit: &str,
    legacy: Option<&Path>,
) -> io::Result<PathBuf> {
    let _ = (source, bin, commit, legacy);
    Err(io::Error::other("not written yet"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    const COMMIT: &str = "5890618e1fb2d7e28111c982e9f234eac0a18b2f";
    const OTHER: &str = "0123456789abcdef0123456789abcdef01234567";

    /// A folder of its own for one test, removed at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("rusterm-app-rush-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        /// The folder of the copies, private to this user.
        fn bin(&self) -> PathBuf {
            let bin = self.0.join("state/rush/bin");
            fs::create_dir_all(&bin).unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
            bin
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_rush_of_a_bundle_is_found_also_with_a_space_in_the_name() {
        let scratch = Scratch::new("bundle");
        for app in ["Rusterm.app", "Rusterm Preview.app"] {
            let rush = scratch.file(&format!("{app}/Contents/Helpers/rush"), b"rush");
            let exe = scratch.file(&format!("{app}/Contents/MacOS/rusterm"), b"app");
            assert_eq!(in_bundle(&exe), Some(rush));
        }
    }

    #[test]
    fn no_rush_without_a_bundle_or_without_the_file() {
        let scratch = Scratch::new("none");
        let loose = scratch.file("target/release/rusterm", b"app");
        assert_eq!(in_bundle(&loose), None);
        let bare = scratch.file("Rusterm.app/Contents/MacOS/rusterm", b"app");
        assert_eq!(in_bundle(&bare), None);
        // A folder, or a file that cannot run, is no rush.
        fs::create_dir_all(scratch.0.join("Rusterm.app/Contents/Helpers/rush")).unwrap();
        assert_eq!(in_bundle(&bare), None);
    }

    #[test]
    fn the_copy_is_the_same_program_in_a_folder_of_its_own() {
        let scratch = Scratch::new("copy");
        let source = scratch.file("app/rush", b"the program");
        let bin = scratch.bin();
        let copy = install_copy(&source, &bin, COMMIT, None).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"the program");
        assert_eq!(copy.file_name().unwrap(), "rush");
        let folder = copy.parent().unwrap();
        assert_eq!(folder.parent().unwrap(), bin);
        assert!(folder
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(&format!("{COMMIT}-")));
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_to_string(folder.join("rush.sha")).unwrap().trim(), COMMIT);
        // No temporary name is left behind.
        let names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(names.iter().all(|n| !n.contains("tmp")), "{names:?}");
    }

    #[test]
    fn a_copy_that_is_there_is_used_and_not_written_again() {
        let scratch = Scratch::new("again");
        let source = scratch.file("app/rush", b"the program");
        let bin = scratch.bin();
        let first = install_copy(&source, &bin, COMMIT, None).unwrap();
        let inode = fs::metadata(&first).unwrap().ino();
        let second = install_copy(&source, &bin, COMMIT, None).unwrap();
        assert_eq!(first, second);
        assert_eq!(fs::metadata(&second).unwrap().ino(), inode);
    }

    #[test]
    fn another_program_of_the_same_commit_gets_a_folder_and_the_first_stays() {
        let scratch = Scratch::new("signed");
        let bin = scratch.bin();
        let first = install_copy(&scratch.file("a/rush", b"unsigned"), &bin, COMMIT, None).unwrap();
        let second = install_copy(&scratch.file("b/rush", b"signed"), &bin, COMMIT, None).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), b"unsigned");
        assert_eq!(fs::read(&second).unwrap(), b"signed");
    }

    #[test]
    fn a_damaged_copy_is_refused_and_not_replaced() {
        let scratch = Scratch::new("damaged");
        let source = scratch.file("app/rush", b"the program");
        let bin = scratch.bin();
        let copy = install_copy(&source, &bin, COMMIT, None).unwrap();
        fs::write(&copy, b"cut short").unwrap();
        let error = install_copy(&source, &bin, COMMIT, None).unwrap_err();
        assert!(error.to_string().contains("does not match"), "{error}");
        assert_eq!(fs::read(&copy).unwrap(), b"cut short");
    }

    #[test]
    fn a_link_in_place_of_the_copy_is_refused() {
        let scratch = Scratch::new("link");
        let source = scratch.file("app/rush", b"the program");
        let bin = scratch.bin();
        let copy = install_copy(&source, &bin, COMMIT, None).unwrap();
        let target = scratch.file("elsewhere/rush", b"the program");
        fs::remove_file(&copy).unwrap();
        symlink(&target, &copy).unwrap();
        let error = install_copy(&source, &bin, COMMIT, None).unwrap_err();
        assert!(error.to_string().contains("link"), "{error}");
    }

    #[test]
    fn a_link_in_place_of_a_folder_is_refused() {
        let scratch = Scratch::new("folderlink");
        let source = scratch.file("app/rush", b"the program");
        let real = scratch.0.join("real-bin");
        fs::create_dir_all(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
        let bin = scratch.0.join("state-bin");
        symlink(&real, &bin).unwrap();
        let error = install_copy(&source, &bin, COMMIT, None).unwrap_err();
        assert!(error.to_string().contains("link"), "{error}");
        assert_eq!(fs::read_dir(&real).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_that_others_can_write_is_refused() {
        let scratch = Scratch::new("open");
        let source = scratch.file("app/rush", b"the program");
        let bin = scratch.bin();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o775)).unwrap();
        let error = install_copy(&source, &bin, COMMIT, None).unwrap_err();
        assert!(error.to_string().contains("others can write"), "{error}");
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);
        // The folder of one commit too.
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        let copy = install_copy(&source, &bin, COMMIT, None).unwrap();
        let folder = copy.parent().unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o757)).unwrap();
        let error = install_copy(&source, &bin, COMMIT, None).unwrap_err();
        assert!(error.to_string().contains("others can write"), "{error}");
    }

    #[test]
    fn a_commit_that_is_not_a_full_id_is_refused() {
        let scratch = Scratch::new("commit");
        let source = scratch.file("app/rush", b"the program");
        let bin = scratch.bin();
        for commit in ["", "abc", "../../x", &COMMIT.to_uppercase(), &format!("{COMMIT}0")] {
            assert!(install_copy(&source, &bin, commit, None).is_err(), "{commit}");
        }
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn a_missing_source_is_an_error_and_makes_nothing() {
        let scratch = Scratch::new("missing");
        let bin = scratch.bin();
        assert!(install_copy(&scratch.0.join("no/rush"), &bin, COMMIT, None).is_err());
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn the_previous_copy_is_kept_for_the_handover_and_the_current_one_moves() {
        let scratch = Scratch::new("previous");
        let bin = scratch.bin();
        let old = install_copy(&scratch.file("a/rush", b"old"), &bin, OTHER, None).unwrap();
        let new = install_copy(&scratch.file("b/rush", b"new"), &bin, COMMIT, None).unwrap();
        let previous = new.with_extension("previous");
        assert_eq!(fs::read(&previous).unwrap(), b"old");
        assert_eq!(fs::canonicalize(&previous).unwrap(), fs::canonicalize(&old).unwrap());
        assert_eq!(
            fs::canonicalize(bin.join("current")).unwrap(),
            fs::canonicalize(new.parent().unwrap()).unwrap()
        );
        // The same copy again does not make it its own previous.
        install_copy(&scratch.file("b/rush", b"new"), &bin, COMMIT, None).unwrap();
        assert_eq!(fs::read(&previous).unwrap(), b"old");
    }

    #[test]
    fn the_first_copy_takes_the_old_install_as_previous() {
        let scratch = Scratch::new("legacy");
        let bin = scratch.bin();
        let local = scratch.0.join("local-bin");
        scratch.file("local-bin/rush", b"installed by the script");
        scratch.file("local-bin/rush.previous", b"the one before");
        // The same program as the new one: the one before it is the previous.
        let new = install_copy(
            &scratch.file("a/rush", b"installed by the script"),
            &bin,
            COMMIT,
            Some(&local),
        )
        .unwrap();
        assert_eq!(fs::read(new.with_extension("previous")).unwrap(), b"the one before");
        // Another program: the installed one is the previous.
        let bin2 = scratch.0.join("state2-bin");
        fs::create_dir_all(&bin2).unwrap();
        fs::set_permissions(&bin2, fs::Permissions::from_mode(0o700)).unwrap();
        let newer =
            install_copy(&scratch.file("b/rush", b"newer"), &bin2, COMMIT, Some(&local)).unwrap();
        assert_eq!(
            fs::read(newer.with_extension("previous")).unwrap(),
            b"installed by the script"
        );
    }

    #[test]
    fn without_an_old_install_there_is_no_previous() {
        let scratch = Scratch::new("noprevious");
        let bin = scratch.bin();
        let new = install_copy(&scratch.file("a/rush", b"new"), &bin, COMMIT, Some(&scratch.0.join("none"))).unwrap();
        assert!(!new.with_extension("previous").exists());
    }
}
