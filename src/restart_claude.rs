//! What a restart or a stop would take from the user: the tabs that end with
//! the window, and the Claude conversations that could not be resumed (#125).

use std::collections::BTreeMap;

use crate::claude_session::Detection;

/// What Claude runs under the shell of each pid. A table that cannot be read
/// says nothing, so every shell is unknown.
pub(crate) fn detect(pids: &[u32]) -> Vec<Detection> {
    let Some(dir) = crate::claude_session::default_sessions_dir() else {
        return vec![Detection::Unknown; pids.len()];
    };
    crate::claude_session::detect_trees_with(pids, &dir, crate::claude_session::list_pid_ppid)
        .unwrap_or_else(|| vec![Detection::Unknown; pids.len()])
}

/// The Claude conversations that stopping the hangard at `socket` would lose,
/// for tabs that are running. `saved` is what the saved state holds.
pub(crate) fn missing_at(
    socket: &std::path::Path,
    saved: &BTreeMap<String, SavedClaude>,
) -> Vec<String> {
    let Ok(status) = crate::daemon_client::DaemonClient::connect_any_version(socket)
        .and_then(|client| client.status())
    else {
        return Vec::new();
    };
    let running: Vec<_> = status
        .sessions
        .into_iter()
        .filter(|s| s.exit.is_none())
        .collect();
    let pids: Vec<u32> = running.iter().map(|s| s.pid.unwrap_or(0)).collect();
    let tabs: Vec<RunningTab> = running
        .into_iter()
        .map(|s| RunningTab {
            tab_id: s.tab_id,
            workspace: s.workspace,
        })
        .collect();
    missing_claude(&tabs, saved, &detect(&pids))
}

/// The saved Claude facts of every tab in a saved file, of every protocol.
pub(crate) fn saved_claude(file: &serde_json::Value) -> BTreeMap<String, SavedClaude> {
    let desks = std::iter::once(file).chain(file["inactive"].as_array().into_iter().flatten());
    desks
        .flat_map(|desk| desk["workspaces"].as_array().into_iter().flatten())
        .flat_map(|workspace| workspace["tabs"].as_array().into_iter().flatten())
        .filter_map(|tab| {
            let id = tab["tab_id"].as_str()?.to_owned();
            let claude = SavedClaude {
                id: tab["claude_session_id"].as_str().map(str::to_owned),
                name: tab["session_name"].as_str().map(str::to_owned),
            };
            Some((id, claude))
        })
        .collect()
}

/// A running tab as hangard reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningTab {
    pub tab_id: Option<String>,
    pub workspace: String,
}

/// What the saved file holds for one tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SavedClaude {
    pub id: Option<String>,
    pub name: Option<String>,
}

/// The names of the Claude tabs whose conversation the saved file cannot
/// resume. `found` is one detection for each tab, in the same order.
pub(crate) fn missing_claude(
    tabs: &[RunningTab],
    saved: &BTreeMap<String, SavedClaude>,
    found: &[Detection],
) -> Vec<String> {
    tabs.iter()
        .zip(found)
        .filter_map(|(tab, found)| {
            let kept = tab.tab_id.as_deref().and_then(|id| saved.get(id));
            let kept_id = kept.and_then(|k| k.id.as_deref());
            let name = match found {
                Detection::Gone => return None,
                Detection::Found(info) if kept_id == Some(info.id.as_str()) => return None,
                Detection::Found(info) => info.name.clone(),
                Detection::Unknown if kept_id.is_some() => return None,
                Detection::Unknown => None,
            };
            Some(
                name.or_else(|| kept.and_then(|k| k.name.clone()))
                    .unwrap_or_else(|| tab.workspace.clone()),
            )
        })
        .collect()
}

/// The warning line of the stop confirmation, when some id is missing.
pub(crate) fn missing_line(names: &[String]) -> Option<String> {
    const NAMED: usize = 3;
    let count = names.len();
    let head = match count {
        0 => return None,
        1 => "1 Claude conversation has no saved id and".to_owned(),
        n => format!("{n} Claude conversations have no saved id and"),
    };
    let mut list = names[..count.min(NAMED)].join(", ");
    if count > NAMED {
        list.push_str(&format!(" and {} more", count - NAMED));
    }
    Some(format!("{head} cannot be resumed automatically: {list}."))
}

/// The tabs that end when the window closes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WouldEnd {
    /// Private terminals, which never run in hangard.
    pub private: usize,
    /// Tabs that run in the window because no hangard is reachable.
    pub in_window: usize,
}

impl WouldEnd {
    pub(crate) fn total(self) -> usize {
        self.private + self.in_window
    }
}

/// `live` is every running session, `private` those of them that are private
/// terminals.
pub(crate) fn would_end(daemon: bool, live: usize, private: usize) -> WouldEnd {
    WouldEnd {
        private,
        in_window: if daemon {
            0
        } else {
            live.saturating_sub(private)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_session::ClaudeSessionInfo;

    fn tab(id: &str, workspace: &str) -> RunningTab {
        RunningTab {
            tab_id: Some(id.to_owned()),
            workspace: workspace.to_owned(),
        }
    }

    fn found(id: &str, name: Option<&str>) -> Detection {
        Detection::Found(ClaudeSessionInfo {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        })
    }

    fn saved(entries: &[(&str, Option<&str>, Option<&str>)]) -> BTreeMap<String, SavedClaude> {
        entries
            .iter()
            .map(|(tab, id, name)| {
                let claude = SavedClaude {
                    id: id.map(str::to_owned),
                    name: name.map(str::to_owned),
                };
                ((*tab).to_owned(), claude)
            })
            .collect()
    }

    #[test]
    fn saved_claude_reads_the_tabs_of_every_profile() {
        let file = serde_json::json!({
            "workspaces": [{ "tabs": [{ "tab_id": "1", "claude_session_id": "a" }] }],
            "inactive": [{ "workspaces": [{ "tabs": [{ "tab_id": "2", "session_name": "n" }] }] }],
        });
        let got = saved_claude(&file);
        assert_eq!(got["1"].id.as_deref(), Some("a"));
        assert_eq!(got["2"].name.as_deref(), Some("n"));
    }

    #[test]
    fn a_claude_tab_whose_saved_id_matches_is_not_missing() {
        let got = missing_claude(
            &[tab("1", "hangar")],
            &saved(&[("1", Some("aaa"), None)]),
            &[found("aaa", None)],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn a_claude_tab_without_or_with_another_saved_id_is_missing_by_name() {
        let got = missing_claude(
            &[tab("1", "hangar"), tab("2", "weave")],
            &saved(&[("1", None, None), ("2", Some("old"), Some("weave:console"))]),
            &[found("aaa", Some("hangar:links")), found("new", None)],
        );
        assert_eq!(got, ["hangar:links", "weave:console"]);
    }

    #[test]
    fn a_tab_without_claude_is_not_missing() {
        let got = missing_claude(&[tab("1", "x")], &saved(&[]), &[Detection::Gone]);
        assert!(got.is_empty());
    }

    #[test]
    fn an_unreadable_session_file_counts_when_nothing_is_saved() {
        let unsaved = missing_claude(&[tab("1", "x")], &saved(&[]), &[Detection::Unknown]);
        assert_eq!(unsaved, ["x"]);
        let held = missing_claude(
            &[tab("1", "x")],
            &saved(&[("1", Some("aaa"), None)]),
            &[Detection::Unknown],
        );
        assert!(held.is_empty());
    }

    #[test]
    fn a_tab_without_an_id_that_runs_claude_is_missing() {
        let unnamed = RunningTab {
            tab_id: None,
            workspace: "w".to_owned(),
        };
        assert_eq!(
            missing_claude(&[unnamed], &saved(&[]), &[found("a", None)]),
            ["w"]
        );
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_line_names_up_to_three_and_counts_the_rest() {
        assert_eq!(missing_line(&[]), None);
        assert_eq!(
            missing_line(&names(&["a"])).unwrap(),
            "1 Claude conversation has no saved id and cannot be resumed automatically: a."
        );
        assert_eq!(
            missing_line(&names(&["hangar:links", "weave:console"])).unwrap(),
            "2 Claude conversations have no saved id and cannot be resumed automatically: \
             hangar:links, weave:console."
        );
        assert_eq!(
            missing_line(&names(&["a", "b", "c", "d", "e"])).unwrap(),
            "5 Claude conversations have no saved id and cannot be resumed automatically: \
             a, b, c and 2 more."
        );
    }

    #[test]
    fn with_hangard_only_private_terminals_end() {
        assert_eq!(
            would_end(true, 9, 2),
            WouldEnd {
                private: 2,
                in_window: 0
            }
        );
        assert_eq!(would_end(true, 9, 0).total(), 0);
    }

    #[test]
    fn without_hangard_every_tab_ends() {
        assert_eq!(
            would_end(false, 3, 1),
            WouldEnd {
                private: 1,
                in_window: 2
            }
        );
    }
}
