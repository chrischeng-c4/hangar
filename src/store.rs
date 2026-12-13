//! The file that keeps the workspaces and their tabs after a restart. Its
//! place is always given by the caller.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The version of the format. A file with a higher one is left alone.
const VERSION: u32 = 1;

/// A write waits until no change came for this long,
const QUIET: Duration = Duration::from_millis(200);
/// but no longer than this while changes keep coming.
const LONGEST: Duration = Duration::from_secs(1);

/// All that is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    pub selected: usize,
    pub workspaces: Vec<SavedWorkspace>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedWorkspace {
    pub name: String,
    /// Where its new tabs start.
    #[serde(with = "folder")]
    pub folder: Option<PathBuf>,
    pub selected: usize,
    pub tabs: Vec<SavedTab>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedTab {
    /// Where its shell is. `None` is the folder of the launch.
    #[serde(with = "folder")]
    pub folder: Option<PathBuf>,
}

/// A folder as the file writes it: its text, or its bytes when it is not
/// UTF-8.
mod folder {
    use super::*;

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Name {
        Text(String),
        Bytes { bytes: Vec<u8> },
    }

    pub fn serialize<S: Serializer>(folder: &Option<PathBuf>, to: S) -> Result<S::Ok, S::Error> {
        let name = folder.as_deref().map(|folder| match folder.to_str() {
            Some(text) => Name::Text(text.to_owned()),
            None => Name::Bytes {
                bytes: folder.as_os_str().as_bytes().to_vec(),
            },
        });
        name.serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<PathBuf>, D::Error> {
        let name = Option::<Name>::deserialize(from)?;
        Ok(name.map(|name| match name {
            Name::Text(text) => text.into(),
            Name::Bytes { bytes } => OsString::from_vec(bytes).into(),
        }))
    }
}

#[derive(Serialize)]
struct Document<'a> {
    version: u32,
    #[serde(flatten)]
    saved: &'a Saved,
}

/// What the start of the window finds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Loaded {
    /// No file, or one that was set aside as damaged. It may be written.
    Nothing,
    Saved(Saved),
    /// A file that must stay as it is, and why.
    LeaveAlone(String),
}

/// Reads the file. A damaged one gets another name, so that no write
/// replaces it.
pub(crate) fn load(file: &Path) -> Loaded {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Loaded::Nothing,
        Err(error) => return Loaded::LeaveAlone(format!("cannot be read: {error}")),
    };
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    match serde_json::from_slice::<Version>(&bytes) {
        Ok(Version { version }) if version > VERSION => {
            return Loaded::LeaveAlone(format!("is of the newer version {version}"));
        }
        Ok(Version { version: VERSION }) => {
            if let Ok(saved) = serde_json::from_slice::<Saved>(&bytes) {
                if !saved.workspaces.is_empty() {
                    return Loaded::Saved(saved);
                }
            }
        }
        _ => {}
    }
    match set_aside(file) {
        Ok(kept) => {
            eprintln!(
                "hangar: {} is damaged; it is kept as {}",
                file.display(),
                kept.display()
            );
            Loaded::Nothing
        }
        Err(error) => Loaded::LeaveAlone(format!("is damaged and cannot be renamed: {error}")),
    }
}

/// Gives `file` a name that nothing has yet.
fn set_aside(file: &Path) -> io::Result<PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let kept = with_suffix(file, &format!("damaged-{}", now.as_nanos()));
    fs::rename(file, &kept)?;
    Ok(kept)
}

fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    name.into()
}

/// Replaces the file in one step: a temporary file beside it, of this process
/// alone, is filled, flushed to the disk and then renamed over it. So the
/// file is always a whole one, also with two windows.
pub(crate) fn write(file: &Path, saved: &Saved) -> io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let document = Document {
        version: VERSION,
        saved,
    };
    let bytes = serde_json::to_vec_pretty(&document)?;
    let temporary = with_suffix(file, &format!("{}.tmp", std::process::id()));
    let result = fill(&temporary, &bytes).and_then(|()| fs::rename(&temporary, file));
    if result.is_err() {
        // The error of the write is the one to report.
        let _ = fs::remove_file(&temporary);
        return result;
    }
    // So that the new name is on the disk too.
    File::open(folder)?.sync_all()
}

fn fill(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut to = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    to.write_all(bytes)?;
    to.sync_all()
}

/// Writes the newest state on a thread of its own: once for many changes in a
/// short time, and always the last one, also when it is dropped.
pub(crate) struct Saver {
    changes: Option<mpsc::Sender<Saved>>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    /// A saver for `file`, which holds `known` now.
    pub fn new(file: PathBuf, known: Option<Saved>) -> io::Result<Self> {
        Self::writing(QUIET, LONGEST, known, move |saved| write(&file, saved))
    }

    fn writing(
        quiet: Duration,
        longest: Duration,
        mut known: Option<Saved>,
        mut write: impl FnMut(&Saved) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (changes, inbox) = mpsc::channel::<Saved>();
        let thread = std::thread::Builder::new()
            .name("hangar-store".to_owned())
            .spawn(move || {
                let mut failed = None;
                while let Ok(mut newest) = inbox.recv() {
                    let latest = Instant::now() + longest;
                    loop {
                        let left = latest.saturating_duration_since(Instant::now());
                        match inbox.recv_timeout(quiet.min(left)) {
                            Ok(next) if !left.is_zero() => newest = next,
                            Ok(next) => {
                                newest = next;
                                break;
                            }
                            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                                break
                            }
                        }
                    }
                    if known.as_ref() == Some(&newest) {
                        continue;
                    }
                    match write(&newest) {
                        Ok(()) => {
                            known = Some(newest);
                            failed = None;
                        }
                        // The next change tries again. Each reason is said once.
                        Err(error) => {
                            let error = error.to_string();
                            if failed.as_ref() != Some(&error) {
                                eprintln!("hangar: cannot save the workspaces: {error}");
                            }
                            failed = Some(error);
                        }
                    }
                }
            })?;
        Ok(Self {
            changes: Some(changes),
            thread: Some(thread),
        })
    }

    pub fn save(&self, saved: Saved) {
        if let Some(changes) = &self.changes {
            // The thread ends only when this sender is gone.
            let _ = changes.send(saved);
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.changes = None;
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has said so already.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn saved(selected: usize) -> Saved {
        Saved {
            selected,
            workspaces: vec![SavedWorkspace {
                name: "home".to_owned(),
                folder: None,
                selected: 0,
                tabs: vec![SavedTab {
                    folder: Some("/tmp".into()),
                }],
            }],
        }
    }

    /// An empty folder for one test.
    fn scratch(test: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("hangar-store-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// A saver that notes what it writes, after failing `failures` times.
    fn noting(
        quiet: u64,
        longest: u64,
        failures: usize,
    ) -> (Saver, Arc<Mutex<Vec<usize>>>, mpsc::Receiver<()>) {
        let written = Arc::new(Mutex::new(Vec::new()));
        let (tried, tries) = mpsc::channel();
        let noted = Arc::clone(&written);
        let mut left = failures;
        let saver = Saver::writing(
            Duration::from_millis(quiet),
            Duration::from_millis(longest),
            Some(saved(0)),
            move |saved: &Saved| {
                let _ = tried.send(());
                if left > 0 {
                    left -= 1;
                    return Err(io::Error::other("the disk is full"));
                }
                noted.lock().unwrap().push(saved.selected);
                Ok(())
            },
        )
        .unwrap();
        (saver, written, tries)
    }

    #[test]
    fn many_changes_in_a_short_time_are_one_write() {
        let (saver, written, _) = noting(60_000, 60_000, 0);
        for selected in 1..=100 {
            saver.save(saved(selected));
        }
        drop(saver);
        assert_eq!(*written.lock().unwrap(), [100], "and the last one");
    }

    #[test]
    fn what_the_file_holds_is_not_written_again() {
        let (saver, written, _) = noting(60_000, 60_000, 0);
        saver.save(saved(0));
        drop(saver);
        assert!(written.lock().unwrap().is_empty());
    }

    #[test]
    fn changes_that_keep_coming_are_still_written() {
        let (saver, written, tries) = noting(60_000, 20, 0);
        let start = Instant::now();
        let mut selected = 0;
        while tries.try_recv().is_err() {
            assert!(start.elapsed() < Duration::from_secs(10), "never written");
            selected += 1;
            saver.save(saved(selected));
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(saver);
        assert_eq!(written.lock().unwrap().last(), Some(&selected));
    }

    #[test]
    fn a_write_that_failed_is_tried_again_with_the_next_change() {
        let (saver, written, tries) = noting(1, 1, 2);
        for selected in [1, 2, 3] {
            saver.save(saved(selected));
            tries.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        drop(saver);
        assert_eq!(*written.lock().unwrap(), [3]);
    }

    #[test]
    fn what_is_written_is_read_back() {
        let folder = scratch("round");
        let file = folder.join("deep/workspaces.json");
        let mut state = saved(0);
        state.workspaces[0].name = "退款 流程 🚀".to_owned();
        state.workspaces[0].folder = Some(OsString::from_vec(b"/a/\xff".to_vec()).into());
        write(&file, &state).unwrap();
        assert_eq!(load(&file), Loaded::Saved(state));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_write_that_cannot_finish_leaves_the_file_and_no_other() {
        let folder = scratch("cut");
        let file = folder.join("workspaces.json");
        // A folder where the file should be: the rename fails.
        fs::create_dir_all(file.join("in the way")).unwrap();
        assert!(write(&file, &saved(1)).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        assert!(matches!(load(&file), Loaded::LeaveAlone(_)));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_damaged_file_that_cannot_be_renamed_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let folder = scratch("stuck");
        let file = folder.join("workspaces.json");
        fs::write(&file, "garbage").unwrap();
        let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o500);
        let loaded = load(&file);
        mode(0o700);
        assert!(matches!(loaded, Loaded::LeaveAlone(_)), "{loaded:?}");
        assert_eq!(fs::read(&file).unwrap(), b"garbage");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn two_windows_that_write_at_once_leave_a_whole_file() {
        // Two processes have two temporary names. Threads of one process
        // share theirs, so the second writer stands for another process.
        let folder = scratch("two");
        let file = folder.join("workspaces.json");
        write(&file, &saved(0)).unwrap();
        let other = {
            let file = file.clone();
            let temporary = folder.join("workspaces.json.other.tmp");
            std::thread::spawn(move || {
                for selected in 0..50 {
                    let state = saved(selected);
                    let document = Document {
                        version: VERSION,
                        saved: &state,
                    };
                    fill(&temporary, &serde_json::to_vec(&document).unwrap()).unwrap();
                    fs::rename(&temporary, &file).unwrap();
                }
            })
        };
        for selected in 0..50 {
            write(&file, &saved(selected)).unwrap();
            assert!(matches!(load(&file), Loaded::Saved(_)));
        }
        other.join().unwrap();
        fs::remove_dir_all(folder).unwrap();
    }
}
