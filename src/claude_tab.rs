//! What a tab gets for Claude Code: the plugin with the Rusterm skills and the
//! startup text. One switch controls both (`docs/new-work.md`).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use crate::terminal::SpawnOptions;

/// The folders of more plugins that Claude Code loads (2.1.280 or later).
pub(crate) const PLUGIN_DIRS: &str = "CLAUDE_CODE_PLUGIN_DIRS";
/// The plugin, below the data folder of this installation.
const FOLDER: &str = "claude-plugin";

/// Writes the plugin of this build below `data` and returns its folder.
pub(crate) fn write_plugin(_data: &Path) -> io::Result<PathBuf> {
    Err(io::Error::other("not built yet"))
}

/// Sets what a new tab gets. `plugin` is the folder that was written, `on` the
/// switch, `inherited` the environment of this process.
pub(crate) fn apply(
    _options: &mut SpawnOptions,
    _plugin: Option<&Path>,
    _on: bool,
    _inherited: impl Fn(&str) -> Option<OsString>,
) {
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;
    use crate::names::var;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rt-ct-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut all = Vec::new();
        let mut open = vec![dir.to_path_buf()];
        while let Some(next) = open.pop() {
            for entry in fs::read_dir(next).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    open.push(path);
                } else {
                    all.push(path.strip_prefix(dir).unwrap().display().to_string());
                }
            }
        }
        all.sort();
        all
    }

    /// What a stand-in `claude` in a tab with these options sees.
    fn seen(on: bool, plugin: Option<&Path>, inherited: &[(&str, &str)]) -> HashMap<String, String> {
        let inherited: HashMap<String, String> = inherited
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let mut options = SpawnOptions::new("/bin/sh", "/");
        apply(&mut options, plugin, on, |name| {
            inherited.get(name).map(Into::into)
        });
        // As a terminal does it: what is inherited, without `env_remove`, with `env`.
        let mut command = Command::new("/usr/bin/env");
        command.env_clear().envs(&inherited);
        for name in &options.env_remove {
            command.env_remove(name);
        }
        command.envs(options.env.iter().map(|(k, v)| (k, v)));
        let out = command.output().unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    const PREVIEW: &str = "/Users/a/Library/Application Support/rusterm-preview/claude-plugin";
    const RELEASE: &str = "/Users/a/Library/Application Support/rusterm/claude-plugin";

    #[test]
    fn the_plugin_is_written_whole_and_again_after_an_update() {
        let data = temp("write");
        let folder = write_plugin(&data).unwrap();
        assert_eq!(folder, data.join("claude-plugin"));
        let expected = [".claude-plugin/plugin.json", "skills/new-wt/SKILL.md"];
        assert_eq!(files(&folder), expected);
        let manifest = folder.join(expected[0]);
        assert_eq!(
            fs::read_to_string(&manifest).unwrap(),
            include_str!("../plugin/.claude-plugin/plugin.json")
        );
        // An older version, and a file that is not of Rusterm.
        fs::write(&manifest, "old").unwrap();
        write_plugin(&data).unwrap();
        assert_ne!(fs::read_to_string(&manifest).unwrap(), "old");
        assert_eq!(files(&data).len(), 2, "no temporary folder stays");
        fs::write(folder.join("notes.txt"), "mine").unwrap();
        fs::write(&manifest, "old").unwrap();
        write_plugin(&data).unwrap();
        let kept: Vec<String> = files(&data)
            .into_iter()
            .filter(|f| f.ends_with("notes.txt"))
            .collect();
        assert_eq!(kept.len(), 1, "a file of somebody else is not removed");
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_symlink_in_its_place_is_refused() {
        let data = temp("link");
        let elsewhere = temp("elsewhere");
        symlink(&elsewhere, data.join("claude-plugin")).unwrap();
        assert!(write_plugin(&data).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        fs::remove_dir_all(data).unwrap();
        fs::remove_dir_all(elsewhere).unwrap();
    }

    #[test]
    fn on_adds_this_plugin_and_keeps_the_folders_of_the_user() {
        let own = Path::new(RELEASE);
        assert_eq!(seen(true, Some(own), &[])[PLUGIN_DIRS], RELEASE);
        let inherited = format!("/mine:{PREVIEW}:~/more");
        let got = seen(true, Some(own), &[(PLUGIN_DIRS, &inherited)]);
        assert_eq!(got[PLUGIN_DIRS], format!("/mine:~/more:{RELEASE}"));
    }

    #[test]
    fn off_is_a_plain_terminal_also_from_inside_a_rusterm_tab() {
        let inherited = [
            (PLUGIN_DIRS, RELEASE),
            (var!("AGENT_BRIEF"), "text"),
        ];
        let got = seen(false, Some(Path::new(RELEASE)), &inherited);
        assert!(!got.contains_key(PLUGIN_DIRS));
        assert!(!got.contains_key(var!("AGENT_BRIEF")));
        assert_eq!(got[var!("AGENT_CONTEXT")], "0");

        let both = format!("{RELEASE}:/mine");
        let got = seen(false, None, &[(PLUGIN_DIRS, &both)]);
        assert_eq!(got[PLUGIN_DIRS], "/mine");
    }

    #[test]
    fn on_again_drops_what_an_off_tab_left_but_not_what_the_user_set() {
        let mut options = SpawnOptions::new("/bin/sh", "/");
        apply(&mut options, None, false, |_| None);
        let off: Vec<(String, String)> = options
            .env
            .iter()
            .map(|(k, v)| {
                (
                    k.to_str().unwrap().to_owned(),
                    v.to_str().unwrap().to_owned(),
                )
            })
            .collect();
        let off: Vec<(&str, &str)> = off.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert!(!seen(true, None, &off).contains_key(var!("AGENT_CONTEXT")));
        let got = seen(true, None, &[(var!("AGENT_CONTEXT"), "0")]);
        assert_eq!(got[var!("AGENT_CONTEXT")], "0", "the user's own setting");
    }
}
