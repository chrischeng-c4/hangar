//! The processes of each tab, for the Processes page of the Inspector
//! (`docs/inspector.md`, section 3.1).
//!
//! The process tree walk belongs to the sampler (`sys_metrics`). This module
//! takes the walk's result and turns it into one [`TabProcesses`] per tab.
//! Command text and listening ports are read from the kernel only while
//! `detail` is on, through [`Probe`]. A process is identified by its pid and
//! its start time, because a pid can be used again.

use std::collections::HashMap;

use crate::sys_metrics::ProcSample;

/// What hides a secret in a command text.
pub(crate) const MASK: &str = "••••••";
/// The most characters of one command text, the ellipsis included.
pub(crate) const COMMAND_LIMIT: usize = 512;

/// Where a row comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowOrigin {
    /// In the process tree of the tab now.
    InTree,
    /// Left the tree of the tab, and has not ended yet.
    Detached,
    /// A command that rush runs for the tab.
    RushRun,
}

/// One process of a tab.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProcessRow {
    pub pid: u32,
    pub ppid: u32,
    /// Empty while the detail flag is off, or when the arguments cannot be read.
    /// Secrets are hidden here, before the text is stored.
    pub command: String,
    /// Kernel start time in Unix microseconds. With the pid, it identifies the process.
    pub started_us: u64,
    pub cpu_pct: f32,
    pub rss_bytes: u64,
    /// TCP ports in LISTEN state. Empty while the detail flag is off.
    pub ports: Vec<u16>,
    pub origin: RowOrigin,
}

/// The rows of one tab.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabProcesses {
    /// `HANGAR_TAB_ID`, not the session number.
    pub tab_id: String,
    pub rows: Vec<ProcessRow>,
}

/// The shell process of a tab, the root of its tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabRoot {
    pub tab_id: String,
    pub pid: u32,
}

/// A process that rush runs for a tab, marked by pid and start time. Rush does
/// not report its text (rush issue 93 may add the mark later). Nothing creates
/// these yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RushMark {
    pub pid: u32,
    pub started_us: u64,
}

/// What the kernel gives for one process: the arguments, and the listening
/// TCP ports. Behind a trait, so the tests can count the calls.
pub(crate) trait Probe {
    /// The arguments of `pid` (`argv`), without the environment. `None` when
    /// the process cannot be read (another user, or it has ended).
    fn arguments(&mut self, pid: u32) -> Option<Vec<Vec<u8>>>;
    /// The TCP ports of `pid` in LISTEN state. Empty when it cannot be read.
    fn listen_ports(&mut self, pid: u32) -> Vec<u16>;
}

/// The input of one tick of the sampler.
pub(crate) struct Input<'a> {
    pub roots: &'a [TabRoot],
    pub procs: &'a [ProcSample],
    /// Cumulative CPU time of each pid at the previous tick, in nanoseconds.
    pub prev_cpu: &'a HashMap<u32, u64>,
    pub elapsed_ns: u64,
    /// Whether command text and ports are read this tick.
    pub detail: bool,
    pub marks: &'a [RushMark],
}

/// Keeps, for each tab, the processes seen in its tree until they end.
#[derive(Default)]
pub(crate) struct Tracker {
    _seen: HashMap<String, Vec<(u32, u64)>>,
}

impl Tracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// One refresh: the rows of every tab in `input.roots`.
    pub(crate) fn update(&mut self, input: Input<'_>, probe: &mut dyn Probe) -> Vec<TabProcesses> {
        let _ = (input, probe);
        todo!("implemented after the tests are committed")
    }
}

/// The text of a command: control characters removed, secrets hidden, and
/// cut to [`COMMAND_LIMIT`] characters. Bytes that are not UTF-8 become U+FFFD.
pub(crate) fn command_text(argv: &[Vec<u8>]) -> String {
    let _ = argv;
    todo!("implemented after the tests are committed")
}

/// Hides secrets in a command line, best effort. See `docs/inspector.md`, 3.1.3.
pub(crate) fn mask_secrets(text: &str) -> String {
    let _ = text;
    todo!("implemented after the tests are committed")
}

/// The command that rush runs, from the arguments of a rush process. `None`
/// for a process that is not rush, and for an interactive rush.
pub(crate) fn rush_command(argv: &[String]) -> Option<String> {
    let _ = argv;
    todo!("implemented after the tests are committed")
}

/// The arguments of a `KERN_PROCARGS2` buffer. The environment after them is
/// never read. `None` when the buffer does not hold what its count says.
pub(crate) fn parse_procargs(buf: &[u8]) -> Option<Vec<Vec<u8>>> {
    let _ = buf;
    todo!("implemented after the tests are committed")
}

/// The local port of a `socket_fdinfo` buffer, when it is a TCP socket in
/// LISTEN state. `None` otherwise, and for a short buffer.
pub(crate) fn parse_listen_port(buf: &[u8]) -> Option<u16> {
    let _ = buf;
    todo!("implemented after the tests are committed")
}

/// The kernel calls of macOS. Each one reads a process other than this one.
#[derive(Default)]
pub(crate) struct MacProbe;

impl Probe for MacProbe {
    fn arguments(&mut self, pid: u32) -> Option<Vec<Vec<u8>>> {
        let _ = pid;
        todo!("implemented after the tests are committed")
    }

    fn listen_ports(&mut self, pid: u32) -> Vec<u16> {
        let _ = pid;
        todo!("implemented after the tests are committed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe that answers from tables and counts its calls.
    #[derive(Default)]
    struct Fake {
        args: HashMap<u32, Vec<Vec<u8>>>,
        unreadable: Vec<u32>,
        ports: HashMap<u32, Vec<u16>>,
        arg_calls: usize,
        port_calls: usize,
    }

    impl Probe for Fake {
        fn arguments(&mut self, pid: u32) -> Option<Vec<Vec<u8>>> {
            self.arg_calls += 1;
            if self.unreadable.contains(&pid) {
                return None;
            }
            self.args.get(&pid).cloned()
        }

        fn listen_ports(&mut self, pid: u32) -> Vec<u16> {
            self.port_calls += 1;
            self.ports.get(&pid).cloned().unwrap_or_default()
        }
    }

    fn proc(pid: u32, ppid: u32, started_us: u64) -> ProcSample {
        ProcSample {
            pid,
            ppid,
            rss_bytes: 1024,
            cpu_time_ns: 0,
            started_us,
        }
    }

    fn root(tab: &str, pid: u32) -> TabRoot {
        TabRoot {
            tab_id: tab.to_owned(),
            pid,
        }
    }

    fn tick(
        tracker: &mut Tracker,
        roots: &[TabRoot],
        procs: &[ProcSample],
        detail: bool,
        probe: &mut Fake,
    ) -> Vec<TabProcesses> {
        let prev = HashMap::new();
        tracker.update(
            Input {
                roots,
                procs,
                prev_cpu: &prev,
                elapsed_ns: 0,
                detail,
                marks: &[],
            },
            probe,
        )
    }

    fn rows_of<'a>(out: &'a [TabProcesses], tab: &str) -> &'a [ProcessRow] {
        out.iter()
            .find(|t| t.tab_id == tab)
            .map_or(&[], |t| t.rows.as_slice())
    }

    fn pids(rows: &[ProcessRow]) -> Vec<u32> {
        rows.iter().map(|r| r.pid).collect()
    }

    fn argv(parts: &[&str]) -> Vec<Vec<u8>> {
        parts.iter().map(|p| p.as_bytes().to_vec()).collect()
    }

    // Criterion 1: a command of one tab appears in that tab only.
    #[test]
    fn process_list_scoped_to_tab_id() {
        let procs = [
            proc(100, 1, 10),
            proc(101, 100, 11),
            proc(200, 1, 20),
            proc(201, 200, 21),
        ];
        let roots = [root("tab-a", 100), root("tab-b", 200)];
        let mut tracker = Tracker::new();
        let out = tick(&mut tracker, &roots, &procs, false, &mut Fake::default());
        assert_eq!(pids(rows_of(&out, "tab-a")), vec![100, 101]);
        assert_eq!(pids(rows_of(&out, "tab-b")), vec![200, 201]);
    }

    // Criterion 3: a process that leaves the tree stays under its tab, as detached,
    // until it ends. The walk keeps working while the detail flag is off.
    #[test]
    fn detached_process_remembered_until_exit() {
        let roots = [root("tab-a", 100)];
        let mut tracker = Tracker::new();
        let mut probe = Fake::default();

        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 100, 11)],
            false,
            &mut probe,
        );
        assert!(rows_of(&out, "tab-a")
            .iter()
            .all(|r| r.origin == RowOrigin::InTree));

        // 101 is reparented to launchd (pid 1): it has left the tree.
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 1, 11)],
            false,
            &mut probe,
        );
        let rows = rows_of(&out, "tab-a");
        let detached = rows.iter().find(|r| r.pid == 101).expect("101 stays listed");
        assert_eq!(detached.origin, RowOrigin::Detached);

        // The tab shell has ended, but 101 still runs: it stays under the tab.
        let out = tick(&mut tracker, &roots, &[proc(101, 1, 11)], false, &mut probe);
        assert_eq!(pids(rows_of(&out, "tab-a")), vec![101]);
        assert_eq!(rows_of(&out, "tab-a")[0].origin, RowOrigin::Detached);

        // Once 101 ends, it leaves the list.
        let out = tick(&mut tracker, &roots, &[], false, &mut probe);
        assert!(rows_of(&out, "tab-a").is_empty());
    }

    // Criterion 6: an ended process leaves the list at the next refresh, not later.
    #[test]
    fn ended_process_removed_at_next_refresh() {
        let roots = [root("tab-a", 100)];
        let mut tracker = Tracker::new();
        let mut probe = Fake::default();
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 100, 11)],
            false,
            &mut probe,
        );
        assert_eq!(pids(rows_of(&out, "tab-a")), vec![100, 101]);
        let out = tick(&mut tracker, &roots, &[proc(100, 1, 10)], false, &mut probe);
        assert_eq!(pids(rows_of(&out, "tab-a")), vec![100]);
    }

    // Criterion 6 with pid reuse: a new process with the old pid is not the old one.
    #[test]
    fn reused_pid_with_new_start_time_is_a_new_row() {
        let roots = [root("tab-a", 100)];
        let mut tracker = Tracker::new();
        let mut probe = Fake::default();
        tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(300, 100, 5)],
            false,
            &mut probe,
        );
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(300, 100, 9)],
            false,
            &mut probe,
        );
        let rows = rows_of(&out, "tab-a");
        assert_eq!(rows.len(), 2, "{rows:?}");
        let reused = rows.iter().find(|r| r.pid == 300).expect("300");
        assert_eq!(reused.started_us, 9);
        assert_eq!(reused.origin, RowOrigin::InTree);
    }

    // Criterion 7: with the page closed, no command text and no ports are collected.
    #[test]
    fn no_command_text_collected_while_closed() {
        let roots = [root("tab-a", 100)];
        let procs = [proc(100, 1, 10), proc(101, 100, 11)];
        let mut tracker = Tracker::new();
        let mut probe = Fake::default();
        probe.args.insert(101, argv(&["sleep", "8"]));
        probe.ports.insert(101, vec![8080]);
        for _ in 0..3 {
            let out = tick(&mut tracker, &roots, &procs, false, &mut probe);
            assert!(rows_of(&out, "tab-a")
                .iter()
                .all(|r| r.command.is_empty() && r.ports.is_empty()));
        }
        assert_eq!((probe.arg_calls, probe.port_calls), (0, 0));
    }

    // Criterion 4: a process listening on a TCP port shows the port.
    #[test]
    fn listening_port_shown() {
        let roots = [root("tab-a", 100)];
        let mut tracker = Tracker::new();
        let mut probe = Fake::default();
        probe.ports.insert(101, vec![8080]);
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 100, 11)],
            true,
            &mut probe,
        );
        let rows = rows_of(&out, "tab-a");
        assert_eq!(rows.iter().find(|r| r.pid == 101).unwrap().ports, vec![8080]);
        assert!(rows.iter().find(|r| r.pid == 100).unwrap().ports.is_empty());
    }

    // Criterion 2 (changed by hangar:console): rush does not report text, so a
    // command that rush runs shows the text of its arguments, marked as rush.
    #[test]
    fn rush_run_command_text_from_arguments() {
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["/usr/local/bin/rush-agent", "echo a; sleep 8"], Some("echo a; sleep 8")),
            (&["rush-agent"], Some("")),
            (&["rush", "-c", "echo a; sleep 8"], Some("echo a; sleep 8")),
            (&["rush", "--agent-prefix", "ls -la"], Some("ls -la")),
            (&["rush", "script.sh"], Some("script.sh")),
            (&["rush"], None),
            (&["rush", "-l"], None),
            (&["/bin/sleep", "8"], None),
        ];
        for (args, want) in cases {
            let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
            assert_eq!(rush_command(&owned).as_deref(), *want, "{args:?}");
        }
    }

    #[test]
    fn rush_run_row_is_marked_and_interactive_rush_is_not() {
        let roots = [root("tab-a", 100)];
        let procs = [proc(100, 1, 10), proc(101, 100, 11), proc(102, 100, 12)];
        let mut probe = Fake::default();
        probe.args.insert(100, argv(&["/bin/zsh", "-l"]));
        probe.args.insert(101, argv(&["rush-agent", "echo a; sleep 8"]));
        probe.args.insert(102, argv(&["/bin/sleep", "8"]));
        let mut tracker = Tracker::new();
        let out = tick(&mut tracker, &roots, &procs, true, &mut probe);
        let rows = rows_of(&out, "tab-a");
        let by = |pid| rows.iter().find(|r| r.pid == pid).unwrap();
        assert_eq!(by(101).origin, RowOrigin::RushRun);
        assert_eq!(by(101).command, "echo a; sleep 8");
        assert_eq!(by(100).origin, RowOrigin::InTree);
        assert_eq!(by(102).origin, RowOrigin::InTree);
        assert_eq!(by(102).command, "/bin/sleep 8");
    }

    #[test]
    fn rush_mark_by_pid_and_start_time_marks_a_row() {
        let roots = [root("tab-a", 100)];
        let procs = [proc(100, 1, 10), proc(101, 100, 11)];
        let marks = [RushMark {
            pid: 101,
            started_us: 11,
        }];
        let prev = HashMap::new();
        let mut probe = Fake::default();
        probe.args.insert(101, argv(&["sleep", "8"]));
        let out = Tracker::new().update(
            Input {
                roots: &roots,
                procs: &procs,
                prev_cpu: &prev,
                elapsed_ns: 0,
                detail: true,
                marks: &marks,
            },
            &mut probe,
        );
        assert_eq!(rows_of(&out, "tab-a")[1].origin, RowOrigin::RushRun);
    }

    // Criterion 5: a token or a password is hidden in every form.
    #[test]
    fn secrets_masked_in_args_and_env() {
        let cases = [
            ("--token abc123", "--token ••••••"),
            ("--password=hunter2", "--password=••••••"),
            ("GITHUB_TOKEN=ghp_x cmd", "GITHUB_TOKEN=•••••• cmd"),
            ("https://user:pw@example.com/x", "https://user:••••••@example.com/x"),
            (
                "curl -H Authorization: Bearer abc123 https://x",
                "curl -H Authorization: Bearer •••••• https://x",
            ),
            ("sh -c \"TOKEN=abc cmd\"", "sh -c \"TOKEN=•••••• cmd\""),
            ("--port=8080 PATH=/usr/bin", "--port=8080 PATH=/usr/bin"),
            ("--token", "--token"),
        ];
        for (raw, want) in cases {
            assert_eq!(mask_secrets(raw), want, "{raw}");
        }
    }

    #[test]
    fn secret_in_command_text_hidden_before_storage() {
        let roots = [root("tab-a", 100)];
        let mut probe = Fake::default();
        probe.args.insert(101, argv(&["sh", "-c", "TOKEN=abc cmd"]));
        let mut tracker = Tracker::new();
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 100, 11)],
            true,
            &mut probe,
        );
        let row = rows_of(&out, "tab-a").iter().find(|r| r.pid == 101).unwrap();
        assert_eq!(row.command, "sh -c TOKEN=•••••• cmd");
        assert!(!format!("{out:?}").contains("abc"));
    }

    #[test]
    fn command_text_sanitized_limited_and_lossy() {
        assert_eq!(command_text(&argv(&["echo", "a\u{7}b\nc"])), "echo abc");
        assert_eq!(command_text(&[]), "");
        assert_eq!(
            command_text(&[b"cat".to_vec(), vec![0xff, 0xfe]]),
            "cat \u{FFFD}\u{FFFD}"
        );
        let long = command_text(&[vec![b'a'; 600]]);
        assert_eq!(long.chars().count(), COMMAND_LIMIT);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn unreadable_process_gives_row_without_text_or_ports() {
        let roots = [root("tab-a", 100)];
        let mut probe = Fake {
            unreadable: vec![101],
            ..Fake::default()
        };
        let mut tracker = Tracker::new();
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 100, 11)],
            true,
            &mut probe,
        );
        let row = rows_of(&out, "tab-a").iter().find(|r| r.pid == 101).unwrap();
        assert!(row.command.is_empty());
        assert!(row.ports.is_empty());
    }

    #[test]
    fn cpu_and_memory_per_row() {
        let roots = [root("tab-a", 100)];
        let procs = [ProcSample {
            pid: 100,
            ppid: 1,
            rss_bytes: 4096,
            cpu_time_ns: 1_000_000_000,
            started_us: 10,
        }];
        let prev = HashMap::from([(100, 0)]);
        let out = Tracker::new().update(
            Input {
                roots: &roots,
                procs: &procs,
                prev_cpu: &prev,
                elapsed_ns: 2_000_000_000,
                detail: false,
                marks: &[],
            },
            &mut Fake::default(),
        );
        let row = &rows_of(&out, "tab-a")[0];
        assert!((row.cpu_pct - 50.0).abs() < 0.01);
        assert_eq!(row.rss_bytes, 4096);
    }

    #[test]
    fn parse_procargs_reads_arguments_not_environment() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/bin/echo\0\0\0echo\0hi\0PATH=/SECRETENV\0");
        assert_eq!(parse_procargs(&buf), Some(argv(&["echo", "hi"])));
        let none = parse_procargs(&0i32.to_ne_bytes()).expect("empty list");
        assert!(none.is_empty());
    }

    #[test]
    fn parse_procargs_rejects_bad_buffers() {
        assert_eq!(parse_procargs(&[1, 0]), None, "too short");
        let mut short = 3i32.to_ne_bytes().to_vec();
        short.extend_from_slice(b"/bin/x\0echo\0");
        assert_eq!(parse_procargs(&short), None, "count larger than data");
        let negative = (-1i32).to_ne_bytes();
        assert_eq!(parse_procargs(&negative), None);
        let huge = i32::MAX.to_ne_bytes();
        assert_eq!(parse_procargs(&huge), None);
    }

    fn socket_buffer(kind: i32, proto: i32, port: u16, state: i32) -> Vec<u8> {
        let mut buf = vec![0u8; 400];
        buf[256..260].copy_from_slice(&kind.to_ne_bytes());
        buf[180..184].copy_from_slice(&proto.to_ne_bytes());
        buf[268..272].copy_from_slice(&u32::from(port.swap_bytes()).to_ne_bytes());
        buf[344..348].copy_from_slice(&state.to_ne_bytes());
        buf
    }

    #[test]
    fn parse_listen_port_reads_only_tcp_listen_sockets() {
        assert_eq!(parse_listen_port(&socket_buffer(2, 6, 49889, 1)), Some(49889));
        assert_eq!(parse_listen_port(&socket_buffer(2, 6, 49889, 4)), None, "established");
        assert_eq!(parse_listen_port(&socket_buffer(0, 6, 49889, 1)), None, "not a tcp socket");
        assert_eq!(parse_listen_port(&socket_buffer(2, 17, 53, 1)), None, "udp");
        assert_eq!(parse_listen_port(&[0u8; 100]), None, "short buffer");
    }

    #[test]
    fn rush_row_debug_output_has_no_raw_secret() {
        let roots = [root("tab-a", 100)];
        let mut probe = Fake::default();
        probe.args.insert(101, argv(&["cmd", "--token", "hunter2"]));
        let mut tracker = Tracker::new();
        let out = tick(
            &mut tracker,
            &roots,
            &[proc(100, 1, 10), proc(101, 100, 11)],
            true,
            &mut probe,
        );
        assert!(!format!("{out:?}").contains("hunter2"));
    }

    /// A real child process on this Mac: its arguments and its listening port.
    #[cfg(target_os = "macos")]
    #[test]
    fn real_child_arguments_port_and_environment() {
        use std::io::BufRead;
        use std::process::{Command, Stdio};

        let script = "import socket,time; s=socket.socket(); s.bind(('127.0.0.1',0)); \
                      s.listen(); print(s.getsockname()[1], flush=True); time.sleep(20)";
        let mut child = Command::new("/usr/bin/python3")
            .args(["-c", script, "--token", "hunter2", "url=https://u:pw@h/x"])
            .env("HANGAR_TEST_ENV_SECRET", "envsecret")
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3");
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port: u16 = line.trim().parse().expect("port");
        let pid = child.id();

        let mut probe = MacProbe;
        let args = probe.arguments(pid).expect("own user may read the child");
        let text = command_text(&args);
        assert!(text.contains("--token ••••••"), "{text}");
        assert!(!text.contains("hunter2") && !text.contains("pw@h"), "{text}");
        assert!(!format!("{args:?}").contains("envsecret"));
        assert_eq!(probe.listen_ports(pid), vec![port]);

        // A process that cannot be read gives no text and no panic.
        assert_eq!(probe.arguments(1), None);
        let _ = child.kill();
        let _ = child.wait();
    }
}
