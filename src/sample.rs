//! Sample workspaces, shown until rusterm can start real sessions.

use crate::rush_bridge::{FallbackTelemetry, FormTelemetry, SessionTelemetry, TelemetrySnapshot};
use crate::sys_metrics::{MemoryPressure, SessionMetrics, SystemMetrics};
use crate::Program::{Claude, Codex, Shell};
use crate::Status::{Done, Idle, Running, Waiting};
use crate::{Session, Workspace};

pub fn workspaces() -> Vec<Workspace> {
    let mut workspaces = sample_workspaces();
    let since = std::time::Instant::now();
    for session in workspaces.iter_mut().flat_map(|w| &mut w.sessions) {
        session.reported = session.program != Shell;
        session.status_since = session.reported.then_some(since);
    }
    workspaces
}

fn sample_workspaces() -> Vec<Workspace> {
    let s = Session::new;
    let mut first_api = s(
        "~/dev/checkout-platform/api-gateway",
        Some("feat/jwt-rotation"),
        Claude,
        Waiting,
    );
    first_api.task_summary = Some("Awaiting approval for JWT key rotation migration".to_owned());
    let mut second_web = s(
        "~/dev/checkout-platform/web-checkout",
        Some("fix/cart-total"),
        Claude,
        Running,
    );
    second_web.task_summary = Some("Running cart discount tests".to_owned());
    second_web.progress = Some(72);
    vec![
        Workspace::new(
            "checkout-platform",
            vec![
                first_api,
                second_web,
                s(
                    "~/dev/checkout-platform/payments-worker",
                    Some("main"),
                    Codex,
                    Running,
                ),
                s("~/notes", None, Shell, Done),
            ],
        ),
        Workspace::new(
            "data-pipeline",
            vec![
                s("~/dev/data/ingest", Some("feat/backfill"), Claude, Waiting),
                s(
                    "~/dev/data/transforms",
                    Some("fix/null-dates"),
                    Claude,
                    Waiting,
                ),
                s("~/dev/data/warehouse", Some("main"), Codex, Running),
                s("~/dev/data/dashboards", Some("main"), Shell, Idle),
                s("~/dev/data/schemas", Some("chore/bump"), Shell, Idle),
                s("~/dev/data", None, Shell, Idle),
            ],
        ),
        Workspace::new(
            "mobile-app",
            vec![
                s("~/dev/mobile/ios", Some("feat/onboarding"), Claude, Running),
                s(
                    "~/dev/mobile/android",
                    Some("feat/onboarding"),
                    Claude,
                    Running,
                ),
                s("~/dev/mobile/shared", Some("main"), Shell, Idle),
            ],
        ),
        Workspace::new(
            "design-system",
            vec![
                s(
                    "~/dev/design-system/tokens",
                    Some("feat/dark-theme"),
                    Claude,
                    Done,
                ),
                s("~/dev/design-system/docs", Some("main"), Shell, Idle),
            ],
        ),
        Workspace::new(
            "client: acme",
            vec![
                s(
                    "~/clients/acme/portal",
                    Some("fix/login-redirect"),
                    Claude,
                    Waiting,
                ),
                s("~/clients/acme/api", Some("main"), Shell, Idle),
                s("~/clients/acme/infra", Some("main"), Shell, Idle),
                s("~/clients/acme/reports", Some("main"), Shell, Idle),
                s("~/clients/acme", None, Shell, Idle),
            ],
        ),
        Workspace::new(
            "docs-site",
            vec![s("~/dev/docs-site", Some("main"), Shell, Idle)],
        ),
        Workspace::new(
            "side projects",
            vec![
                s("~/play/raytracer", Some("main"), Codex, Running),
                s("~/play/dotfiles", Some("main"), Shell, Idle),
                s("~/play/scratch", None, Shell, Idle),
            ],
        ),
    ]
}

/// Realistic sample telemetry data for `--sample` and visual verification.
pub fn telemetry() -> TelemetrySnapshot {
    TelemetrySnapshot {
        ok: true,
        build: Default::default(),
        candidate: false,
        state_ok: true,
        sync_state: "Synced".into(),
        daemon_pid: 42180,
        uptime_secs: 3842,
        total_calls: 18420,
        rush_inproc_calls: 14890,
        rush_daemon_calls: 675,
        rush_ext_calls: 2339,
        fallback_zsh_calls: 392,
        fallback_bash_calls: 108,
        fallback_sh_calls: 16,
        blocked_calls: 0,
        m1_no_shell_pct: 97.2,
        m2_inproc_pct: 84.5,
        total_cpu_us: 14_200_000,
        total_wall_us: 28_600_000,
        estimated_saved_cpu_us: 142_800_000,
        gate_limit: 6,
        gate_active: 3,
        gate_queued: 1,
        total_gate_wait_us: 412_000,
        sessions: vec![
            SessionTelemetry {
                id: "0".to_owned(),
                active_cmds: 4,
                total_calls: 5120,
                debug_trace: false,
            },
            SessionTelemetry {
                id: "1".to_owned(),
                active_cmds: 2,
                total_calls: 3840,
                debug_trace: true,
            },
        ],
        top_forms: vec![
            FormTelemetry {
                form: "grep -rn <pat> <dir> | head -n".to_owned(),
                count: 4210,
                route: "rush_inproc".to_owned(),
                total_cpu_us: 820_000,
                total_wall_us: 1_140_000,
                max_wall_us: 1_800,
            },
            FormTelemetry {
                form: "git status --porcelain".to_owned(),
                count: 3180,
                route: "rush_ext".to_owned(),
                total_cpu_us: 3_410_000,
                total_wall_us: 5_200_000,
                max_wall_us: 14_200,
            },
            FormTelemetry {
                form: "cat <file> | wc -l".to_owned(),
                count: 2640,
                route: "rush_inproc".to_owned(),
                total_cpu_us: 190_000,
                total_wall_us: 260_000,
                max_wall_us: 620,
            },
            FormTelemetry {
                form: "gh pr list --json".to_owned(),
                count: 675,
                route: "rush_daemon".to_owned(),
                total_cpu_us: 310_000,
                total_wall_us: 2_900_000,
                max_wall_us: 48_000,
            },
            FormTelemetry {
                form: "cargo test --lib".to_owned(),
                count: 148,
                route: "rush_ext".to_owned(),
                total_cpu_us: 6_800_000,
                total_wall_us: 11_400_000,
                max_wall_us: 820_000,
            },
            FormTelemetry {
                form: "ls -la <dir> | head -n".to_owned(),
                count: 1920,
                route: "rush_inproc".to_owned(),
                total_cpu_us: 210_000,
                total_wall_us: 340_000,
                max_wall_us: 950,
            },
            FormTelemetry {
                form: "shasum -a 256 <file>".to_owned(),
                count: 890,
                route: "rush_inproc".to_owned(),
                total_cpu_us: 440_000,
                total_wall_us: 510_000,
                max_wall_us: 3_400,
            },
            FormTelemetry {
                form: "sed -n <range> <file>".to_owned(),
                count: 1410,
                route: "rush_inproc".to_owned(),
                total_cpu_us: 260_000,
                total_wall_us: 380_000,
                max_wall_us: 1_100,
            },
            FormTelemetry {
                form: "git diff --stat".to_owned(),
                count: 1120,
                route: "rush_ext".to_owned(),
                total_cpu_us: 980_000,
                total_wall_us: 1_650_000,
                max_wall_us: 18_500,
            },
            FormTelemetry {
                form: "zsh -c <glob-qualifier>".to_owned(),
                count: 392,
                route: "fallback_zsh".to_owned(),
                total_cpu_us: 540_000,
                total_wall_us: 2_800_000,
                max_wall_us: 39_000,
            },
            FormTelemetry {
                form: "bash -c <array-expansion>".to_owned(),
                count: 108,
                route: "fallback_bash".to_owned(),
                total_cpu_us: 180_000,
                total_wall_us: 910_000,
                max_wall_us: 24_000,
            },
            FormTelemetry {
                form: "base64 -d <file>".to_owned(),
                count: 420,
                route: "rush_inproc".to_owned(),
                total_cpu_us: 60_000,
                total_wall_us: 95_000,
                max_wall_us: 410,
            },
        ],
        top_fallbacks: vec![
            FallbackTelemetry {
                reason: "zsh glob qualifier".to_owned(),
                count: 248,
            },
            FallbackTelemetry {
                reason: "process substitution".to_owned(),
                count: 144,
            },
            FallbackTelemetry {
                reason: "bash associative array".to_owned(),
                count: 108,
            },
            FallbackTelemetry {
                reason: "custom trap handler".to_owned(),
                count: 16,
            },
        ],
    }
}

/// Realistic sample macOS host + per-session resource metrics for `--sample`.
pub fn sys_metrics() -> SystemMetrics {
    const GIB: u64 = 1024 * 1024 * 1024;
    SystemMetrics {
        cpu_total_pct: 38.0,
        cpu_user_pct: 26.0,
        cpu_sys_pct: 12.0,
        gpu_util_pct: Some(14.0),
        gpu_wired_bytes: Some((1.2 * GIB as f64) as u64),
        mem_used_bytes: (46.2 * GIB as f64) as u64,
        mem_total_bytes: 64 * GIB,
        swap_used_bytes: (0.4 * GIB as f64) as u64,
        mem_pressure: MemoryPressure::Normal,
        disk_avail_bytes: (49.6 * GIB as f64) as u64,
        disk_total_bytes: 1000 * GIB,
        disk_read_mb_s: 184.0,
        disk_write_mb_s: 92.0,
        sessions: vec![
            SessionMetrics {
                session_id: 0,
                label: "checkout-platform / api-gateway".to_owned(),
                procs: 14,
                cpu_pct: 142.0,
                rss_bytes: (1.8 * GIB as f64) as u64,
            },
            SessionMetrics {
                session_id: 1,
                label: "checkout-platform / web-checkout".to_owned(),
                procs: 9,
                cpu_pct: 84.0,
                rss_bytes: (1.2 * GIB as f64) as u64,
            },
            SessionMetrics {
                session_id: 2,
                label: "checkout-platform / payments-worker".to_owned(),
                procs: 6,
                cpu_pct: 48.0,
                rss_bytes: (0.9 * GIB as f64) as u64,
            },
            SessionMetrics {
                session_id: 3,
                label: "data-pipeline / ingest".to_owned(),
                procs: 4,
                cpu_pct: 22.0,
                rss_bytes: (0.6 * GIB as f64) as u64,
            },
        ],
    }
}
