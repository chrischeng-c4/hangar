//! Sample workspaces, shown until hangar can start real sessions.

use crate::Program::{Claude, Codex, Shell};
use crate::Status::{Done, Idle, Running, Waiting};
use crate::{Session, Workspace};

pub fn workspaces() -> Vec<Workspace> {
    let s = Session::new;
    vec![
        Workspace::new(
            "checkout-platform",
            vec![
                s(
                    "~/dev/checkout-platform/api-gateway",
                    Some("feat/jwt-rotation"),
                    Claude,
                    Waiting,
                ),
                s(
                    "~/dev/checkout-platform/web-checkout",
                    Some("fix/cart-total"),
                    Claude,
                    Running,
                ),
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
