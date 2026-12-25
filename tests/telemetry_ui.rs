//! Harness tests for the Rush Telemetry & Gate Control UI, Context Row, and
//! fixed-slot topology virtualization.

#[path = "support/home.rs"]
mod home;

use rusterm::rush_bridge::{FallbackTelemetry, FormTelemetry, SessionTelemetry, TelemetrySnapshot};
use rusterm::sys_metrics::{MemoryPressure, SessionMetrics, SystemMetrics};
use rusterm::Rusterm;
use surface_app::{Event, Key, KeyPress, Modifiers};
use weave_desktop::testing::Harness;

const WIDTH: f32 = 1280.;
const HEIGHT: f32 = 800.;

fn open_sample(rusterm: Rusterm) -> Harness {
    let mut harness = Harness::open(WIDTH, HEIGHT, move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    harness.draw();
    harness.draw();
    harness
}

fn texts(harness: &Harness) -> String {
    let dom = harness.runtime().dom();
    let mut stack = vec![dom.by_id("window").unwrap()];
    let mut out = String::new();
    while let Some(node) = stack.pop() {
        out.push_str(dom.get(node).unwrap().name());
        out.push('\n');
        stack.extend(dom.children(node));
    }
    out
}

fn subtree_node_count(harness: &Harness, root_id: &str) -> usize {
    let dom = harness.runtime().dom();
    let root = dom
        .by_id(root_id)
        .unwrap_or_else(|| panic!("missing node {root_id}"));
    let mut stack = vec![root];
    let mut count = 0;
    while let Some(node) = stack.pop() {
        count += 1;
        stack.extend(dom.children(node));
    }
    count
}

fn snapshot_with_forms(form_count: usize, fallback_count: usize) -> TelemetrySnapshot {
    TelemetrySnapshot {
        build: Default::default(),
        candidate: false,
        state_ok: true,
        sync_state: "Synced".into(),
        ok: true,
        daemon_pid: 99,
        uptime_secs: 120,
        total_calls: 1000,
        rush_inproc_calls: 850,
        rush_daemon_calls: 50,
        rush_ext_calls: 72,
        fallback_zsh_calls: 20,
        fallback_bash_calls: 8,
        fallback_sh_calls: 0,
        blocked_calls: 0,
        m1_no_shell_pct: 97.2,
        m2_inproc_pct: 90.0,
        total_cpu_us: 2_000_000,
        total_wall_us: 4_000_000,
        estimated_saved_cpu_us: 18_000_000,
        gate_limit: 6,
        gate_active: 3,
        gate_queued: 1,
        total_gate_wait_us: 25_000,
        sessions: vec![SessionTelemetry {
            id: "0".to_owned(),
            active_cmds: 4,
            total_calls: 200,
            debug_trace: false,
        }],
        top_forms: (0..form_count)
            .map(|i| FormTelemetry {
                form: format!("cmd-form-{i:03} <arg>"),
                count: (form_count - i) as u64,
                route: if i % 3 == 0 {
                    "rush_inproc".to_owned()
                } else if i % 3 == 1 {
                    "rush_daemon".to_owned()
                } else {
                    "fallback_zsh".to_owned()
                },
                total_cpu_us: 10_000 + i as u64 * 100,
                total_wall_us: 20_000 + i as u64 * 100,
                max_wall_us: 1_500 + i as u64 * 10,
            })
            .collect(),
        top_fallbacks: (0..fallback_count)
            .map(|i| FallbackTelemetry {
                reason: format!("fallback-reason-{i}"),
                count: (fallback_count - i) as u64,
            })
            .collect(),
    }
}

#[test]
fn top_capsule_toggles_telemetry_panel_and_context_row_shows_metadata() {
    let mut harness = open_sample(Rusterm::default());
    harness
        .runtime_mut()
        .activate("inspector-toggle-btn")
        .unwrap();
    harness.draw();
    let all = texts(&harness);
    assert!(
        harness.runtime().dom().by_id("rush-capsule").is_some(),
        "top bar must include rush-capsule button"
    );
    assert!(all.contains("97.2%"), "capsule shows M1 percentage:\n{all}");
    assert!(
        all.contains("Gate 3/6"),
        "capsule shows gate status:\n{all}"
    );
    assert!(
        all.contains("Awaiting approval for JWT key rotation migration"),
        "the Inspector shows the OSC 7501 task:\n{all}"
    );
    assert!(
        harness.runtime().dom().by_id("telemetry-panel").is_none(),
        "panel starts closed"
    );

    // Click capsule to open telemetry panel.
    harness.runtime_mut().activate("rush-capsule").unwrap();
    harness.draw();
    harness.draw();
    assert!(harness.runtime().dom().by_id("telemetry-panel").is_some());
    let panel_text = texts(&harness);
    assert!(panel_text.contains("Shell-Free M1 Rate"));
    assert!(panel_text.contains("Heavy Build Gate"));
    for id in [
        "history-30",
        "history-60",
        "history-1440",
        "history-10080",
        "history-0",
    ] {
        harness.runtime_mut().activate(id).unwrap();
        harness.draw();
    }
    assert!(panel_text.contains("Top Command Forms"));
    assert!(panel_text.contains("Fallback Reasons"));
    assert!(panel_text.contains("Session Debug Trace"));

    // Click Back to Terminal button to close.
    harness.runtime_mut().activate("telemetry-close").unwrap();
    harness.draw();
    harness.draw();
    assert!(harness.runtime().dom().by_id("telemetry-panel").is_none());

    // Command+Shift+M shortcut toggles it open again.
    let press = KeyPress::new(
        Key::Character("m".to_owned()),
        Modifiers {
            meta: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(harness.runtime_mut().shortcut(&press).unwrap());
    harness.draw();
    assert!(harness.runtime().dom().by_id("telemetry-panel").is_some());
}

#[test]
fn escape_closes_the_open_telemetry_panel() {
    let mut harness = open_sample(Rusterm::default());
    harness.runtime_mut().activate("rush-capsule").unwrap();
    harness.draw();
    harness.draw();
    assert!(harness.runtime().dom().by_id("telemetry-panel").is_some());

    // Escape is an application shortcut while the panel is open and no modal is.
    let escape = KeyPress::new(Key::Escape, Modifiers::default());
    assert!(harness.runtime_mut().shortcut(&escape).unwrap());
    harness.draw();
    harness.draw();
    assert!(
        harness.runtime().dom().by_id("telemetry-panel").is_none(),
        "Escape must close the telemetry panel"
    );
}

#[test]
fn telemetry_panel_maintains_constant_dom_topology_across_row_counts_and_scrolling() {
    let mut counts = Vec::new();
    for (forms, fallbacks) in [(0, 0), (5, 2), (10, 5), (100, 12)] {
        let mut rusterm = Rusterm::default();
        rusterm.telemetry = Some(snapshot_with_forms(forms, fallbacks));
        rusterm.telemetry_open = true;
        let harness = open_sample(rusterm);
        let dom = harness.runtime().dom();
        for slot in 0..10 {
            assert!(
                dom.by_id(&format!("telemetry-form-row-{slot}")).is_some(),
                "slot {slot} must always exist for forms={forms}"
            );
        }
        for slot in 0..5 {
            assert!(
                dom.by_id(&format!("telemetry-fallback-row-{slot}"))
                    .is_some(),
                "fallback slot {slot} must always exist for fallbacks={fallbacks}"
            );
        }
        counts.push(subtree_node_count(&harness, "telemetry-panel"));
    }
    assert!(
        counts.windows(2).all(|w| w[0] == w[1]),
        "fixed-slot virtualization must keep exact same MicroDom node count across 0/5/10/100 rows: {counts:?}"
    );

    // Scrolling the 100-row table must also keep the exact same node count while updating row text.
    let mut rusterm = Rusterm::default();
    rusterm.telemetry = Some(snapshot_with_forms(100, 5));
    rusterm.telemetry_open = true;
    let mut harness = open_sample(rusterm);
    let before_count = subtree_node_count(&harness, "telemetry-panel");
    assert!(texts(&harness).contains("cmd-form-000 <arg>"));

    let table_id = harness
        .runtime()
        .dom()
        .by_id("telemetry-forms-table")
        .unwrap();
    let bounds = harness.runtime().computed().unwrap().nodes[table_id.index()].bounds;
    harness
        .runtime_mut()
        .dispatch(Event::Scroll {
            x: bounds.x + bounds.width / 2.,
            y: bounds.y + bounds.height / 2.,
            delta_x: 0.,
            delta_y: 120.,
        })
        .unwrap();
    harness.draw();
    harness.draw();
    assert_eq!(
        subtree_node_count(&harness, "telemetry-panel"),
        before_count,
        "scrolling must not alter MicroDom topology"
    );
    assert!(
        !texts(&harness).contains("cmd-form-000 <arg>"),
        "scrolling must shift visible command forms window"
    );
}

#[test]
fn gate_steppers_reset_and_debug_toggle_update_state() {
    let mut rusterm = Rusterm::default();
    rusterm.telemetry_open = true;
    let mut harness = open_sample(rusterm);

    harness.runtime_mut().activate("gate-inc").unwrap();
    harness.draw();
    assert!(texts(&harness).contains("Gate 3/7"));

    harness.runtime_mut().activate("gate-dec").unwrap();
    harness.draw();
    assert!(texts(&harness).contains("Gate 3/6"));

    harness
        .runtime_mut()
        .activate("telemetry-debug-toggle")
        .unwrap();
    harness.draw();
    assert!(texts(&harness).contains("ON"));

    harness.runtime_mut().activate("telemetry-reset").unwrap();
    harness.draw();
    assert!(texts(&harness).contains("0 / 0 calls bypassed zsh"));
}

const GIB: u64 = 1024 * 1024 * 1024;

fn sample_sys_metrics(session_count: usize, gpu: f32, disk_gb: f64) -> SystemMetrics {
    SystemMetrics {
        cpu_total_pct: 38.0,
        cpu_user_pct: 26.0,
        cpu_sys_pct: 12.0,
        gpu_util_pct: Some(gpu),
        gpu_wired_bytes: Some((1.2 * GIB as f64) as u64),
        mem_used_bytes: (46.2 * GIB as f64) as u64,
        mem_total_bytes: 64 * GIB,
        swap_used_bytes: (0.4 * GIB as f64) as u64,
        mem_pressure: MemoryPressure::Normal,
        disk_avail_bytes: (disk_gb * GIB as f64) as u64,
        disk_total_bytes: 1000 * GIB,
        disk_read_mb_s: 184.0,
        disk_write_mb_s: 92.0,
        sessions: (0..session_count)
            .map(|i| SessionMetrics {
                session_id: i as u64,
                label: format!("session-tab-{i:02}"),
                procs: 14 + i,
                cpu_pct: 142.0 - i as f32,
                rss_bytes: (1.8 * GIB as f64) as u64,
            })
            .collect(),
    }
}

#[test]
fn sys_capsule_adaptive_format_toggle_and_fixed_topology() {
    let mut node_counts = Vec::new();
    for (gpu, disk_gb, expected) in [
        (14.0, 120.0, "CPU 38% · Mem 46.2G"),
        (42.0, 120.0, "CPU 38% · Mem 46.2G · GPU 42%"),
        (14.0, 49.6, "CPU 38% · Mem 46.2G · Disk 49.6G"),
        (42.0, 49.6, "CPU 38% · Mem 46.2G · GPU 42% · Disk 49.6G"),
    ] {
        let mut rusterm = Rusterm::default();
        rusterm.sys_metrics = Some(sample_sys_metrics(1, gpu, disk_gb));
        let harness = open_sample(rusterm);
        assert!(
            harness.runtime().dom().by_id("sys-capsule").is_some(),
            "sys-capsule must exist in top bar"
        );
        let all = texts(&harness);
        assert!(
            all.contains(expected),
            "expected {expected:?} in sys-capsule:\n{all}"
        );
        node_counts.push(subtree_node_count(&harness, "sys-capsule"));
    }
    assert!(
        node_counts.windows(2).all(|w| w[0] == w[1]),
        "sys-capsule must keep fixed 1-node text topology across all segment combinations: {node_counts:?}"
    );

    // Clicking sys-capsule toggles telemetry-panel open and closed.
    let mut harness = open_sample(Rusterm::default());
    harness.runtime_mut().activate("sys-capsule").unwrap();
    harness.draw();
    assert!(harness.runtime().dom().by_id("telemetry-panel").is_some());
    harness.runtime_mut().activate("sys-capsule").unwrap();
    harness.draw();
    assert!(harness.runtime().dom().by_id("telemetry-panel").is_none());
}

#[test]
fn context_row_and_telemetry_panel_hardware_and_fixed_six_session_rows() {
    let mut counts = Vec::new();
    for session_count in [0, 3, 6, 50] {
        let mut rusterm = Rusterm::default();
        rusterm.sys_metrics = Some(sample_sys_metrics(session_count, 14.0, 49.6));
        rusterm.telemetry_open = true;
        rusterm.inspector_open = true;
        let harness = open_sample(rusterm);
        let all = texts(&harness);
        assert!(all.contains("Host CPU"), "missing Host CPU card:\n{all}");
        assert!(all.contains("Apple GPU"), "missing Apple GPU card:\n{all}");
        assert!(all.contains("Memory"), "missing Memory card:\n{all}");
        assert!(all.contains("Disk"), "missing Disk card:\n{all}");
        assert!(
            all.contains("Session Swarm Resources"),
            "missing Session Swarm Resources card:\n{all}"
        );
        if session_count > 0 {
            assert!(
                all.contains("14 processes, 142% CPU, 1.8 GB"),
                "the Inspector is missing the process tree:\n{all}"
            );
        }
        let dom = harness.runtime().dom();
        for slot in 0..6 {
            assert!(
                dom.by_id(&format!("telemetry-session-row-{slot}"))
                    .is_some(),
                "session slot {slot} must always exist for session_count={session_count}"
            );
        }
        counts.push(subtree_node_count(&harness, "telemetry-panel"));
    }
    assert!(
        counts.windows(2).all(|w| w[0] == w[1]),
        "telemetry-panel topology must stay 100% invariant across 0/3/6/50 sessions: {counts:?}"
    );
}
