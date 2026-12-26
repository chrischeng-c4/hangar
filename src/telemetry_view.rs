//! Rush Shell Telemetry & Concurrency Gate Panel, using fixed-slot topology
//! virtualization so live updates and scrolling never rebuild `TaffyTree`.

use surface::{Align, Color, Length, Node, Role, Style};
use surface_app::{CursorStyle, ScrollInput, View};
use surface_material::MaterialSymbol;
use weave_desktop::action;

use crate::look::{
    DIALOG, DONE, ERROR, ON_SECONDARY_CONTAINER, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, PRIMARY,
    SECONDARY_CONTAINER, SURFACE, SURFACE_HIGH, SURFACE_LOWEST, UI_FONT_FAMILY, WAITING,
};
use crate::rush_bridge::{FallbackTelemetry, FormTelemetry, TelemetrySnapshot};
use crate::sys_metrics::{AlertLevel, SessionMetrics, SystemMetrics};
use crate::view::{group, mono, pad, spacer, symbol, V};
use crate::{
    adjust_gate, close_telemetry, reset_telemetry, toggle_debug_trace, toggle_telemetry, Rusterm,
    Shared, Ui,
};

/// Constant number of DOM row slots emitted for Top Command Forms.
pub(crate) const VISIBLE_FORM_ROWS: usize = 10;
/// Constant number of DOM row slots emitted for Fallback Reasons.
pub(crate) const VISIBLE_FALLBACK_ROWS: usize = 5;
/// Constant number of DOM row slots emitted for Session Swarm Resources.
pub(crate) const VISIBLE_SESSION_ROWS: usize = 6;

fn type_style(size: f32, color: Color, family: &str) -> Style {
    let line = match size {
        s if s >= 18. => 24.,
        s if s >= 14. => 20.,
        s if s >= 13. => 18.,
        _ => 16.,
    };
    Style::default()
        .font_family(surface::FontFamily::Named(family.to_owned()))
        .font_size(size)
        .line_height(line)
        .foreground(color)
}

fn text(content: &str, size: f32, color: Color) -> V {
    View::new(
        Node::new(Role::Text, content)
            .text(content)
            .styled(type_style(size, color, UI_FONT_FAMILY)),
    )
}

fn medium(content: &str, size: f32, color: Color) -> V {
    View::new(
        Node::new(Role::Text, content)
            .text(content)
            .styled(type_style(size, color, UI_FONT_FAMILY).font_weight(500)),
    )
}

fn control(id: &str, name: &str, style: Style, children: impl IntoIterator<Item = V>) -> V {
    View::new(crate::look::focusable(Role::Button, name, style).id(id))
        .children(children)
        .cursor(CursorStyle::Pointer)
}

/// Top-bar calm adaptive system health pill (`id="sys-capsule"`).
/// Always renders a fixed 1-node mono text layout so conditional GPU/Disk
/// segments never change `MicroDom` topology.
pub(crate) fn sys_capsule(app: &Rusterm, state: Shared, ui: &Ui) -> V {
    let (label, bg, fg) = match &app.sys_metrics {
        Some(sys) => {
            let label = sys.format_top_capsule();
            let bg = if app.telemetry_open {
                SECONDARY_CONTAINER
            } else {
                SURFACE_HIGH
            };
            let fg = match sys.alert_level() {
                AlertLevel::Critical => ERROR,
                AlertLevel::Warning => WAITING,
                AlertLevel::Normal => {
                    if app.telemetry_open {
                        ON_SECONDARY_CONTAINER
                    } else {
                        ON_SURFACE
                    }
                }
            };
            (label, bg, fg)
        }
        None => {
            let (bg, fg) = if app.telemetry_open {
                (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
            } else {
                (SURFACE_HIGH, ON_SURFACE_VARIANT)
            };
            ("CPU --% · Mem --".to_owned(), bg, fg)
        }
    };
    let style = Style::row()
        .height(Length::Px(32.))
        .radius(16.)
        .align(Align::Center)
        .background(bg)
        .foreground(fg)
        .state_layer(ON_SURFACE);
    control(
        "sys-capsule",
        &label,
        style,
        [pad(10.), mono(&label, 12., fg), pad(10.)],
    )
    .on_press(toggle_telemetry(state, ui))
}

/// Top-bar `rush` status capsule button. Highlights amber when commands are
/// queued behind the Heavy Build Gate, and uses `SECONDARY_CONTAINER` when the
/// Telemetry Panel is open.
pub(crate) fn top_capsule(app: &Rusterm, state: Shared, ui: &Ui) -> V {
    let (label, accent, bg, fg) = match &app.telemetry {
        Some(snap) => {
            let mut label = format!(
                "rush {:.1}% · Gate {}/{}",
                snap.m1_no_shell_pct, snap.gate_active, snap.gate_limit
            );
            if snap.gate_queued > 0 {
                label.push_str(&format!(" · {} queued", snap.gate_queued));
            }
            let accent = if snap.gate_queued > 0 {
                WAITING
            } else {
                PRIMARY
            };
            let (bg, fg) = if app.telemetry_open {
                (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
            } else if snap.gate_queued > 0 {
                (SURFACE_HIGH, WAITING)
            } else {
                (SURFACE_HIGH, ON_SURFACE)
            };
            (label, accent, bg, fg)
        }
        None => {
            let (bg, fg) = if app.telemetry_open {
                (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
            } else {
                (SURFACE_HIGH, ON_SURFACE_VARIANT)
            };
            ("rush · idle".to_owned(), OUTLINE, bg, fg)
        }
    };
    let style = Style::row()
        .height(Length::Px(32.))
        .radius(16.)
        .gap(6.)
        .align(Align::Center)
        .background(bg)
        .foreground(fg)
        .state_layer(ON_SURFACE);
    control(
        "rush-capsule",
        &label,
        style,
        [
            pad(8.),
            symbol("rush-capsule-icon", MaterialSymbol::Terminal, accent),
            medium(&label, 12., fg),
            pad(8.),
        ],
    )
    .on_press(toggle_telemetry(state, ui))
}

/// The way back to the terminal, at the top of the panel.
fn back(state: Shared, ui: &Ui) -> V {
    let style = Style::row()
        .height(Length::Px(32.))
        .radius(16.)
        .padding(7.)
        .align(Align::Center)
        .background(SECONDARY_CONTAINER)
        .foreground(ON_SECONDARY_CONTAINER)
        .state_layer(ON_SECONDARY_CONTAINER);
    let label = medium("Back to Terminal", 13., ON_SECONDARY_CONTAINER);
    let button = control("telemetry-close", "Back to Terminal", style, [label])
        .on_press(close_telemetry(state, ui));
    group("", Style::row(), [spacer(), button])
}

/// The full Telemetry & Concurrency Gate Control Panel, rendered in place of
/// the terminal pane while `app.telemetry_open` is true.
pub(crate) fn panel(app: &Rusterm, state: Shared, ui: &Ui) -> V {
    let empty_rush = TelemetrySnapshot::default();
    let snap = app.telemetry.as_ref().unwrap_or(&empty_rush);
    let empty_sys = SystemMetrics::default();
    let sys = app.sys_metrics.as_ref().unwrap_or(&empty_sys);
    let session_id = app
        .shown_live()
        .map_or_else(|| "0".to_owned(), |id| id.to_string());

    let hardware = host_hardware_cards(sys);
    let history = history_bar(app, state, snap);
    let window = app.history["current"]
        .is_object()
        .then(|| window_snapshot(snap, &app.history["current"]));
    let selected = window.as_ref().unwrap_or(snap);
    let metrics = metric_cards(selected, state, ui);
    let forms_card = top_forms_card(snap, app.telemetry_scroll, state);
    let right_column = group(
        "Telemetry side cards",
        Style::column().grow(1.).gap(10.).clip(true),
        [
            session_resources_card(app, sys),
            fallbacks_card(selected),
            debug_trace_card(snap, &session_id, state, ui),
        ],
    );
    let split = group(
        "Telemetry details",
        Style::row().grow(1.).gap(12.).clip(true),
        [forms_card, right_column],
    );

    let inner = View::new(
        Node::new(Role::Group, "Rush Telemetry Panel")
            .id("telemetry-panel")
            .styled(
                Style::column()
                    .grow(1.)
                    .padding(14.)
                    .gap(10.)
                    .radius(16.)
                    .clip(true)
                    .background(SURFACE_LOWEST),
            ),
    )
    .children([back(state, ui), hardware, history, metrics, split]);

    group(
        "",
        Style::row().grow(1.).clip(true),
        [pad(8.), inner, pad(8.)],
    )
}

fn host_hardware_cards(sys: &SystemMetrics) -> V {
    let card_style = || {
        Style::column()
            .grow(1.)
            .padding(10.)
            .gap(4.)
            .radius(12.)
            .background(DIALOG)
            .clip(true)
    };

    let cpu_color = if sys.cpu_total_pct >= 85.0 {
        WAITING
    } else {
        ON_SURFACE
    };
    let cpu = card(
        "hw-cpu",
        "Host CPU",
        card_style(),
        [
            text("Host CPU", 11., ON_SURFACE_VARIANT),
            medium(&format!("{:.0}%", sys.cpu_total_pct), 18., cpu_color),
            text(
                &format!(
                    "{:.0}% user · {:.0}% sys",
                    sys.cpu_user_pct, sys.cpu_sys_pct
                ),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    let (gpu_headline, gpu_sub) = match sys.gpu_util_pct {
        Some(util) => {
            let sub = if util < 20.0 {
                format!("{:.1} GB wired · Idle <20%", sys.gpu_wired_gb())
            } else {
                format!("{:.1} GB wired", sys.gpu_wired_gb())
            };
            (format!("{util:.0}%"), sub)
        }
        None => ("N/A".to_owned(), "IOAccelerator unavailable".to_owned()),
    };
    let gpu = card(
        "hw-gpu",
        "Apple GPU",
        card_style(),
        [
            text("Apple GPU", 11., ON_SURFACE_VARIANT),
            medium(&gpu_headline, 18., DONE),
            text(&gpu_sub, 11., ON_SURFACE_VARIANT),
        ],
    );

    let mem_color = match sys.mem_pressure {
        crate::sys_metrics::MemoryPressure::Critical => ERROR,
        crate::sys_metrics::MemoryPressure::Warn => WAITING,
        crate::sys_metrics::MemoryPressure::Normal => ON_SURFACE,
    };
    let mem = card(
        "hw-mem",
        "Memory",
        card_style(),
        [
            text("Memory", 11., ON_SURFACE_VARIANT),
            medium(
                &format!("{:.1} / {:.0} GB", sys.mem_used_gb(), sys.mem_total_gb()),
                18.,
                mem_color,
            ),
            text(
                &format!(
                    "Swap {:.1} GB · Pressure {}",
                    sys.swap_used_gb(),
                    sys.mem_pressure.label()
                ),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    let disk_gb = sys.disk_avail_gb();
    let disk_color = if sys.disk_total_bytes > 0 && disk_gb < 20.0 {
        ERROR
    } else if sys.disk_total_bytes > 0 && disk_gb < 60.0 {
        WAITING
    } else {
        ON_SURFACE
    };
    let disk = card(
        "hw-disk",
        "Disk",
        card_style(),
        [
            text("Disk", 11., ON_SURFACE_VARIANT),
            medium(&format!("{disk_gb:.1} GB free"), 18., disk_color),
            text(
                &format!(
                    "Read {:.0} MB/s · Write {:.0} MB/s",
                    sys.disk_read_mb_s, sys.disk_write_mb_s
                ),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    group(
        "Host Hardware",
        Style::row().gap(10.),
        [cpu, gpu, mem, disk],
    )
}

fn session_label(app: &Rusterm, entry: &SessionMetrics) -> String {
    if !entry.label.is_empty() {
        return entry.label.clone();
    }
    for ws in &app.workspaces {
        for s in &ws.sessions {
            if s.live == Some(entry.session_id) {
                return format!("{} / {}", ws.name, s.name());
            }
        }
    }
    format!("session-{}", entry.session_id)
}

fn session_resources_card(app: &Rusterm, sys: &SystemMetrics) -> V {
    let rows: Vec<V> = (0..VISIBLE_SESSION_ROWS)
        .map(|slot| session_row_slot(slot, app, sys.sessions.get(slot)))
        .collect();
    card(
        "telemetry-sessions-card",
        "Session Swarm Resources",
        Style::column()
            .padding(10.)
            .gap(4.)
            .radius(12.)
            .background(DIALOG)
            .clip(true),
        [
            medium("Session Swarm Resources", 13., ON_SURFACE),
            group("Session resource rows", Style::column().gap(3.), rows),
        ],
    )
}

fn session_row_slot(slot: usize, app: &Rusterm, item: Option<&SessionMetrics>) -> V {
    let (label, stats, fg, stat_fg) = match item {
        Some(entry) => {
            let label = session_label(app, entry);
            let rss_gb = entry.rss_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            let stats = format!("{}p · {:.0}% · {:.1}G", entry.procs, entry.cpu_pct, rss_gb);
            (label, stats, ON_SURFACE, PRIMARY)
        }
        None => (
            " ".to_owned(),
            " ".to_owned(),
            Color::TRANSPARENT,
            Color::TRANSPARENT,
        ),
    };
    View::new(
        Node::new(Role::Group, &label)
            .id(format!("telemetry-session-row-{slot}"))
            .styled(
                Style::row()
                    .height(Length::Px(22.))
                    .gap(8.)
                    .align(Align::Center)
                    .clip(true),
            ),
    )
    .children([text(&label, 11., fg), spacer(), mono(&stats, 11., stat_fg)])
}

fn card(id: &str, name: &str, style: Style, children: impl IntoIterator<Item = V>) -> V {
    View::new(Node::new(Role::Group, name).id(id).styled(style)).children(children)
}

fn metric_cards(snap: &TelemetrySnapshot, state: Shared, ui: &Ui) -> V {
    let card_style = || {
        Style::column()
            .grow(1.)
            .padding(12.)
            .gap(4.)
            .radius(12.)
            .background(DIALOG)
            .clip(true)
    };

    let no_shell = snap
        .rush_inproc_calls
        .saturating_add(snap.rush_daemon_calls)
        .saturating_add(snap.rush_ext_calls)
        .saturating_add(snap.blocked_calls);
    let rate = |p: f64| {
        if snap.total_calls == 0 {
            "N/A".to_string()
        } else {
            format!("{p:.1}%")
        }
    };
    let m1 = card(
        "metric-m1",
        "Shell-Free M1 Rate",
        card_style(),
        [
            text("Shell-Free M1 Rate", 11., ON_SURFACE_VARIANT),
            medium(&rate(snap.m1_no_shell_pct), 20., DONE),
            text(
                &format!(
                    "{no_shell} / {} calls bypassed zsh · {} blocked",
                    snap.total_calls, snap.blocked_calls
                ),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    let m2 = card(
        "metric-m2",
        "In-Process M2 Rate",
        card_style(),
        [
            text("In-Process M2 Rate", 11., ON_SURFACE_VARIANT),
            medium(&rate(snap.m2_inproc_pct), 20., PRIMARY),
            text(
                &format!(
                    "{} builtins & tools · {} pooled gh",
                    snap.rush_inproc_calls, snap.rush_daemon_calls
                ),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    let cpu_s = snap.total_cpu_us as f64 / 1_000_000.0;
    let wall_s = snap.total_wall_us as f64 / 1_000_000.0;
    let cpu = card(
        "metric-cpu",
        "CPU time",
        card_style(),
        [
            text("CPU time", 11., ON_SURFACE_VARIANT),
            medium(&format!("{cpu_s:.2} s"), 20., ON_SURFACE),
            text(
                &format!(
                    "{wall_s:.1}s wall · {} ext · {} fallback",
                    snap.rush_ext_calls,
                    snap.total_calls.saturating_sub(no_shell)
                ),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    let gate_color = if snap.gate_queued > 0 {
        WAITING
    } else {
        ON_SURFACE
    };
    let wait_ms = snap.total_gate_wait_us / 1_000;
    let stepper_style = || {
        Style::row()
            .width(Length::Px(24.))
            .height(Length::Px(24.))
            .radius(12.)
            .align(Align::Center)
            .justify(Align::Center)
            .background(SURFACE_HIGH)
            .foreground(ON_SURFACE)
            .state_layer(ON_SURFACE)
    };
    let dec = control(
        "gate-dec",
        "Decrease gate limit",
        stepper_style(),
        [mono("-", 13., ON_SURFACE)],
    )
    .on_press(adjust_gate(state, ui, -1));
    let inc = control(
        "gate-inc",
        "Increase gate limit",
        stepper_style(),
        [mono("+", 13., ON_SURFACE)],
    )
    .on_press(adjust_gate(state, ui, 1));
    let reset = control(
        "telemetry-reset",
        "Reset Stats",
        Style::row()
            .height(Length::Px(24.))
            .radius(12.)
            .align(Align::Center)
            .background(SURFACE_HIGH)
            .foreground(ON_SURFACE_VARIANT)
            .state_layer(ON_SURFACE),
        [
            pad(8.),
            text("Reset Stats", 11., ON_SURFACE_VARIANT),
            pad(8.),
        ],
    )
    .on_press(reset_telemetry(state, ui));

    let gate_header = group(
        "",
        Style::row().gap(6.).align(Align::Center),
        [
            text("Heavy Build Gate", 11., ON_SURFACE_VARIANT),
            spacer(),
            dec,
            inc,
        ],
    );
    let gate_footer = group(
        "",
        Style::row().gap(6.).align(Align::Center),
        [
            text(
                &format!("{} queued · {wait_ms} ms wait", snap.gate_queued),
                11.,
                if snap.gate_queued > 0 {
                    WAITING
                } else {
                    ON_SURFACE_VARIANT
                },
            ),
            spacer(),
            reset,
        ],
    );
    let gate = card(
        "metric-gate",
        "Heavy Build Gate",
        card_style(),
        [
            gate_header,
            medium(
                &format!("{} / {} active", snap.gate_active, snap.gate_limit),
                20.,
                gate_color,
            ),
            gate_footer,
        ],
    );

    group("Metrics", Style::row().gap(12.), [m1, m2, cpu, gate])
}

fn route_look(route: &str) -> (&'static str, Color, Color) {
    match route {
        "rush_inproc" => ("in-proc", DONE, SURFACE_HIGH),
        "rush_daemon" => ("daemon", PRIMARY, SECONDARY_CONTAINER),
        "rush_ext" => ("ext", ON_SURFACE_VARIANT, SURFACE_HIGH),
        "fallback_zsh" => ("zsh", WAITING, SURFACE_HIGH),
        "fallback_bash" => ("bash", WAITING, SURFACE_HIGH),
        "fallback_sh" => ("sh", WAITING, SURFACE_HIGH),
        "blocked" => ("blocked", WAITING, SURFACE_HIGH),
        _ => (" ", Color::TRANSPARENT, Color::TRANSPARENT),
    }
}

fn format_ms(us: u64) -> String {
    if us >= 1_000_000 {
        format!("{:.2}s", us as f64 / 1_000_000.0)
    } else if us >= 1_000 {
        format!("{:.1}ms", us as f64 / 1_000.0)
    } else {
        format!("{us}us")
    }
}

/// Top Command Forms card using strict **fixed-slot topology virtualization**:
/// always emits exactly `VISIBLE_FORM_ROWS` (10) structurally identical rows so
/// live updates and mouse-wheel scrolling never rebuild `TaffyTree`.
fn top_forms_card(snap: &TelemetrySnapshot, scroll: usize, (_, set_state): Shared) -> V {
    let total = snap.top_forms.len();
    let max_scroll = total.saturating_sub(VISIBLE_FORM_ROWS);
    let offset = scroll.min(max_scroll);

    let header = group(
        "Command Forms Header",
        Style::row()
            .height(Length::Px(26.))
            .gap(8.)
            .align(Align::Center),
        [
            group(
                "",
                Style::row().grow(1.).clip(true),
                [text("Command Shape", 11., ON_SURFACE_VARIANT)],
            ),
            group(
                "",
                Style::row().width(Length::Px(72.)).justify(Align::Center),
                [text("Route", 11., ON_SURFACE_VARIANT)],
            ),
            group(
                "",
                Style::row().width(Length::Px(56.)).justify(Align::End),
                [text("Calls", 11., ON_SURFACE_VARIANT)],
            ),
            group(
                "",
                Style::row().width(Length::Px(68.)).justify(Align::End),
                [text("Total CPU", 11., ON_SURFACE_VARIANT)],
            ),
            group(
                "",
                Style::row().width(Length::Px(68.)).justify(Align::End),
                [text("Max Wall", 11., ON_SURFACE_VARIANT)],
            ),
        ],
    );

    let rows: Vec<V> = (0..VISIBLE_FORM_ROWS)
        .map(|slot| form_row_slot(slot, snap.top_forms.get(offset + slot)))
        .collect();

    let table = View::new(
        Node::new(Role::Group, "Command Forms Table")
            .id("telemetry-forms-table")
            .styled(Style::column().grow(1.).gap(4.).clip(true)),
    )
    .children(rows)
    .on_scroll_input(move |input: ScrollInput| {
        if max_scroll == 0 {
            return None;
        }
        let step = if input.delta.1 > 0. {
            1isize
        } else if input.delta.1 < 0. {
            -1isize
        } else {
            return None;
        };
        Some(action(move || {
            set_state.update(|rusterm| {
                let limit = rusterm
                    .telemetry
                    .as_ref()
                    .map_or(0, |t| t.top_forms.len().saturating_sub(VISIBLE_FORM_ROWS));
                let next = (rusterm.telemetry_scroll as isize + step).clamp(0, limit as isize);
                rusterm.telemetry_scroll = next as usize;
            });
        }))
    });

    let title_row = group(
        "",
        Style::row().align(Align::Center).gap(8.),
        [
            medium("Top Command Forms", 13., ON_SURFACE),
            spacer(),
            text(
                &format!("{} shapes · cumulative", snap.top_forms.len()),
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    );

    card(
        "telemetry-forms-card",
        "Top Command Forms",
        Style::column()
            .grow(2.)
            .padding(12.)
            .gap(8.)
            .radius(12.)
            .background(DIALOG)
            .clip(true),
        [title_row, header, table],
    )
}

/// Emits one fixed-topology row slot (`telemetry-form-row-{slot}`). Empty slots
/// keep the exact same child tree with transparent/blank placeholders.
fn form_row_slot(slot: usize, item: Option<&FormTelemetry>) -> V {
    let (shape, route_label, route_fg, route_bg, calls, cpu, wall, row_bg) = match item {
        Some(entry) => {
            let (badge, fg, bg) = route_look(&entry.route);
            (
                entry.form.as_str(),
                badge,
                fg,
                bg,
                entry.count.to_string(),
                format_ms(entry.total_cpu_us),
                format_ms(entry.max_wall_us),
                if slot.is_multiple_of(2) {
                    SURFACE
                } else {
                    DIALOG
                },
            )
        }
        None => (
            " ",
            " ",
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            " ".to_owned(),
            " ".to_owned(),
            " ".to_owned(),
            Color::TRANSPARENT,
        ),
    };

    let shape_cell = group(
        "",
        Style::row().grow(1.).clip(true),
        [mono(
            shape,
            12.,
            if item.is_some() {
                ON_SURFACE
            } else {
                Color::TRANSPARENT
            },
        )],
    );
    let badge = group(
        "",
        Style::row()
            .width(Length::Px(72.))
            .height(Length::Px(20.))
            .radius(10.)
            .align(Align::Center)
            .justify(Align::Center)
            .background(route_bg),
        [medium(route_label, 11., route_fg)],
    );
    let calls_cell = group(
        "",
        Style::row().width(Length::Px(56.)).justify(Align::End),
        [mono(
            &calls,
            12.,
            if item.is_some() {
                ON_SURFACE_VARIANT
            } else {
                Color::TRANSPARENT
            },
        )],
    );
    let cpu_cell = group(
        "",
        Style::row().width(Length::Px(68.)).justify(Align::End),
        [mono(
            &cpu,
            12.,
            if item.is_some() {
                ON_SURFACE
            } else {
                Color::TRANSPARENT
            },
        )],
    );
    let wall_cell = group(
        "",
        Style::row().width(Length::Px(68.)).justify(Align::End),
        [mono(
            &wall,
            12.,
            if item.is_some() {
                ON_SURFACE_VARIANT
            } else {
                Color::TRANSPARENT
            },
        )],
    );

    View::new(
        Node::new(Role::Group, shape)
            .id(format!("telemetry-form-row-{slot}"))
            .styled(
                Style::row()
                    .height(Length::Px(28.))
                    .radius(6.)
                    .gap(8.)
                    .align(Align::Center)
                    .background(row_bg)
                    .clip(true),
            ),
    )
    .children([
        pad(4.),
        shape_cell,
        badge,
        calls_cell,
        cpu_cell,
        wall_cell,
        pad(4.),
    ])
}

fn fallbacks_card(snap: &TelemetrySnapshot) -> V {
    let rows: Vec<V> = (0..VISIBLE_FALLBACK_ROWS)
        .map(|slot| fallback_row_slot(slot, snap.top_fallbacks.get(slot)))
        .collect();
    card(
        "telemetry-fallbacks-card",
        "Fallback Reasons",
        Style::column()
            .grow(1.)
            .padding(12.)
            .gap(6.)
            .radius(12.)
            .background(DIALOG)
            .clip(true),
        [
            medium("Fallback Reasons", 13., ON_SURFACE),
            group("Fallback rows", Style::column().gap(4.), rows),
        ],
    )
}

fn fallback_row_slot(slot: usize, item: Option<&FallbackTelemetry>) -> V {
    let (reason, count, fg, count_fg) = match item {
        Some(entry) => (
            entry.reason.as_str(),
            entry.count.to_string(),
            ON_SURFACE,
            WAITING,
        ),
        None => (" ", " ".to_owned(), Color::TRANSPARENT, Color::TRANSPARENT),
    };
    View::new(
        Node::new(Role::Group, reason)
            .id(format!("telemetry-fallback-row-{slot}"))
            .styled(
                Style::row()
                    .height(Length::Px(24.))
                    .gap(8.)
                    .align(Align::Center)
                    .clip(true),
            ),
    )
    .children([text(reason, 12., fg), spacer(), mono(&count, 12., count_fg)])
}

fn debug_trace_card(snap: &TelemetrySnapshot, session_id: &str, state: Shared, ui: &Ui) -> V {
    let enabled = snap.debug_trace_for(session_id);
    let (label, bg, fg) = if enabled {
        ("ON", SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
    } else {
        ("OFF", SURFACE_HIGH, ON_SURFACE_VARIANT)
    };
    let toggle = control(
        "telemetry-debug-toggle",
        label,
        Style::row()
            .height(Length::Px(28.))
            .radius(14.)
            .align(Align::Center)
            .background(bg)
            .foreground(fg)
            .state_layer(ON_SURFACE),
        [pad(12.), medium(label, 12., fg), pad(12.)],
    )
    .on_press(toggle_debug_trace(state, ui, session_id.to_owned()));

    let header = group(
        "",
        Style::row().align(Align::Center).gap(8.),
        [
            medium("Session Debug Trace", 13., ON_SURFACE),
            spacer(),
            toggle,
        ],
    );

    card(
        "telemetry-debug-card",
        "Session Debug Trace",
        Style::column()
            .padding(12.)
            .gap(6.)
            .radius(12.)
            .background(DIALOG)
            .clip(true),
        [
            header,
            text(
                "Anonymized shapes only by default; tokens redacted",
                11.,
                ON_SURFACE_VARIANT,
            ),
        ],
    )
}

#[test]
fn window_keeps_live_gate() {
    let live = TelemetrySnapshot {
        gate_active: 3,
        total_calls: 500,
        ..Default::default()
    };
    let v = serde_json::json!({"calls":5,"m1":80.0,"m2":20.0,"blocked":1,"reasons":{"legacy":1}});
    let s = window_snapshot(&live, &v);
    assert_eq!((s.total_calls, s.gate_active, s.blocked_calls), (5, 3, 1));
    assert_eq!(s.top_fallbacks[0].count, 1);
}

fn window_snapshot(live: &TelemetrySnapshot, v: &serde_json::Value) -> TelemetrySnapshot {
    let n = |k: &str| v[k].as_u64().unwrap_or_default();
    let mut reasons: Vec<_> = v["reasons"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(reason, count)| FallbackTelemetry {
            reason: reason.clone(),
            count: count.as_u64().unwrap_or(0),
        })
        .collect();
    reasons.sort_by_key(|r| std::cmp::Reverse(r.count));
    TelemetrySnapshot {
        total_calls: n("calls"),
        rush_inproc_calls: n("rush_inproc"),
        rush_daemon_calls: n("rush_daemon"),
        rush_ext_calls: n("rush_ext"),
        blocked_calls: n("blocked"),
        fallback_zsh_calls: n("fallback_zsh"),
        fallback_bash_calls: n("fallback_bash"),
        fallback_sh_calls: n("fallback_sh"),
        total_cpu_us: n("cpu_us"),
        total_wall_us: n("wall_us"),
        m1_no_shell_pct: v["m1"].as_f64().unwrap_or_default(),
        m2_inproc_pct: v["m2"].as_f64().unwrap_or_default(),
        top_fallbacks: reasons,
        ..live.clone()
    }
}
fn history_bar(app: &Rusterm, state: Shared, snap: &TelemetrySnapshot) -> V {
    let (_, set) = state;
    let buttons = [
        (30, "30m"),
        (60, "1h"),
        (1440, "24h"),
        (10080, "7d"),
        (0, "Since upgrade"),
    ]
    .map(|(m, label)| {
        let active = m == app.history_minutes;
        control(
            &format!("history-{m}"),
            label,
            Style::row().padding(6.).radius(8.).background(if active {
                SECONDARY_CONTAINER
            } else {
                SURFACE_HIGH
            }),
            [text(
                label,
                11.,
                if active {
                    ON_SECONDARY_CONTAINER
                } else {
                    ON_SURFACE
                },
            )],
        )
        .on_press(action(move || {
            set.update(|h| {
                if h.history_minutes != m {
                    h.history_minutes = m;
                    h.history = serde_json::Value::Null;
                }
            })
        }))
    });
    let cur = &app.history["current"];
    let prev = &app.history["previous"];
    let delta = |k: &str| match (cur[k].as_f64(), prev[k].as_f64()) {
        (Some(a), Some(b)) => format!("{:+.1} pp", a - b),
        _ => "N/A".into(),
    };
    let comparison = if prev["calls"].as_u64().unwrap_or(0) > 0
        && cur["calls"].as_u64().unwrap_or(0) > 0
    {
        let diff =
            |k: &str| cur[k].as_f64().unwrap_or_default() - prev[k].as_f64().unwrap_or_default();
        format!(
            "vs prior {} min · CPU {:+.2}s · fallback {:+.0}",
            prev["covered"],
            diff("cpu_us") / 1e6,
            diff("fallbacks")
        )
    } else {
        "No comparison samples".into()
    };
    let coverage = if cur.is_object() {
        format!(
            "{} / {} min · M1 {} · M2 {}",
            cur["covered"],
            cur["minutes"],
            delta("m1"),
            delta("m2")
        )
    } else {
        "History unavailable · cumulative totals".into()
    };
    let sync = if snap.sync_state.is_empty() {
        "Restart required"
    } else {
        &snap.sync_state
    };
    let selections = group(
        "History window",
        Style::row().gap(6.).align(Align::Center),
        buttons.into_iter().chain([
            spacer(),
            text(&coverage, 11., ON_SURFACE_VARIANT),
            text(sync, 11., PRIMARY),
        ]),
    );
    let mut trends = Vec::new();
    let slots = cur["series"].as_array().map_or(0, Vec::len);
    let offset = 30usize.saturating_sub(slots);
    for i in 0usize..30 {
        let b = i
            .checked_sub(offset)
            .and_then(|n| cur["series"].get(n))
            .unwrap_or(&serde_json::Value::Null);
        let gap = b[3] != b[4] || b[3] == 0;
        let bar = |idx: usize, color: Color| {
            let height = b[idx].as_f64().unwrap_or(0.) as f32 * 0.24;
            group(
                "",
                Style::row()
                    .grow(1.)
                    .height(Length::Px(height.max(1.)))
                    .background(if b[idx].is_null() {
                        Color::TRANSPARENT
                    } else {
                        color
                    }),
                [],
            )
        };
        trends.push(group(
            "M1 and M2",
            Style::row()
                .grow(1.)
                .height(Length::Px(26.))
                .gap(1.)
                .align(Align::End)
                .background(if b[5] == true {
                    WAITING
                } else if gap {
                    SURFACE_HIGH
                } else {
                    Color::TRANSPARENT
                }),
            [bar(1, DONE), bar(2, PRIMARY)],
        ));
    }
    let graph = group(
        "History trend",
        Style::row().gap(3.).height(Length::Px(26.)),
        trends,
    );
    let versions = cur["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let a = v["client"].as_str().unwrap_or("unknown");
            let b = v["daemon"].as_str().unwrap_or("unknown");
            let stats = &v["stats"];
            format!(
                "{a:.7}/{b:.7} · {} calls · M1 {}% · M2 {}%",
                stats["calls"], stats["m1"], stats["m2"]
            )
        })
        .collect::<Vec<_>>()
        .join("   ");
    let legend = group(
        "Trend legend",
        Style::row().gap(8.).clip(true),
        [
            text("M1", 11., DONE),
            text("M2", 11., PRIMARY),
            text("Upgrade", 11., WAITING),
            text("Shaded gaps", 11., ON_SURFACE_VARIANT),
            text(&comparison, 11., ON_SURFACE_VARIANT),
            mono(&versions, 11., ON_SURFACE),
        ],
    );
    group(
        "Rush history",
        Style::column().gap(4.),
        [selections, graph, legend],
    )
}
