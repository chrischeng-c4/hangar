//! Native Hive controls. Only an open Runs panel polls, using the existing
//! metrics pulse. RPCs use their own connection off the render thread.
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use surface::{Align, Color, Insets, Length, Node, Role, Style};
use surface_app::{CursorStyle, ModalDismissal, View};
use surface_material::{MaterialSymbol, OutlinedTextFieldOptions};
use surface_platform::Clipboard;
use unicode_width::UnicodeWidthChar;
use weave_desktop::{action, Action, Sender};

use crate::copies::Copies;
use crate::hive::{
    config::{Access, Config, Provider},
    run::{Run, State, Summary},
    Request, Settings,
};
use crate::look::*;
use crate::view::{group, inline, medium, mono, pad, spacer, symbol, text, V};
use crate::{DaemonClient, Rusterm, Shared, Ui};

pub(crate) struct Link {
    pub socket: PathBuf,
    pub tx: Sender<Reply>,
    pub clipboard: Clipboard,
    /// The copies of the window.
    pub copies: Copies,
}

#[derive(Default)]
pub(crate) struct Panel {
    profiles: bool,
    roles: bool,
    request: Option<u64>,
    error: String,
    note: String,
    runs: Vec<Summary>,
    selected: Option<Run>,
    task: Option<String>,
    answer: String,
    confirm_cancel: bool,
    page: usize,
    task_page: usize,
    inspecting: bool,
    attempt_offset: usize,
    output_page: usize,
    settings: Option<Settings>,
    profile: String,
    check: String,
    role_page: usize,
    profile_page: usize,
    dirty: bool,
}

enum Data {
    Board(Vec<Summary>, Option<Box<Run>>),
    Profiles(Box<Settings>, bool),
    Login(String),
}
pub(crate) struct Reply(u64, Result<Data, String>);

enum Query {
    Board(Option<String>),
    Control(Request, String),
    Profiles(PathBuf),
    Save(Box<Config>, String),
    Probe(PathBuf, String),
}

fn fetch(
    client: &DaemonClient,
    query: Query,
    binding: crate::profiles::Binding,
) -> Result<Data, String> {
    let call = |r| {
        client
            .pipeline_for(r, Some(binding.clone()), None)
            .map_err(|e| e.to_string())
    };
    let selected = match query {
        Query::Profiles(project) => {
            return serde_json::from_value(call(Request::Profiles { project })?)
                .map(|s| Data::Profiles(s, false))
                .map_err(|e| e.to_string())
        }
        Query::Save(config, revision) => {
            return serde_json::from_value(call(Request::Configure { config, revision })?)
                .map(|s| Data::Profiles(s, true))
                .map_err(|e| e.to_string())
        }
        Query::Probe(project, profile) => {
            call(Request::Probe {
                project,
                profile: profile.clone(),
            })?;
            return Ok(Data::Login(profile));
        }
        Query::Control(req, id) => {
            call(req)?;
            Some(id)
        }
        Query::Board(id) => id,
    };
    let runs: Vec<Summary> = serde_json::from_value(call(Request::List { project: None })?)
        .map_err(|e| e.to_string())?;
    let id = selected.or_else(|| runs.first().map(|r| r.id.clone()));
    let run = match id {
        Some(id) => {
            Some(serde_json::from_value(call(Request::Status { id })?).map_err(|e| e.to_string())?)
        }
        None => None,
    };
    Ok(Data::Board(runs, run))
}

fn send(app: &mut Rusterm, query: Query) {
    let Some(panel) = &mut app.hive else {
        return;
    };
    let Some(link) = &app.hive_link else {
        panel.error = concat!(
            "Connect to ",
            crate::names::daemon!(),
            " to use local pipelines."
        )
        .into();
        return;
    };
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    panel.request = Some(ticket);
    panel.error.clear();
    let socket = link.socket.clone();
    let binding = app.profile.binding();
    let reply = link.tx.clone();
    std::thread::spawn(move || {
        let result = DaemonClient::connect(socket)
            .map_err(|e| e.to_string())
            .and_then(|client| fetch(&client, query, binding));
        reply.send(Reply(ticket, result));
    });
}

pub(crate) fn refresh_if_open(app: &mut Rusterm) {
    if let Some(p) = app
        .hive
        .as_ref()
        .filter(|p| !p.profiles && p.request.is_none() && p.error.is_empty())
    {
        send(app, Query::Board(p.selected.as_ref().map(|r| r.id.clone())));
    }
}

pub(crate) fn receive(app: &mut Rusterm, reply: Reply) {
    let Some(p) = app.hive.as_mut().filter(|p| p.request == Some(reply.0)) else {
        return;
    };
    p.request = None;
    match reply.1 {
        Err(e) => p.error = e,
        Ok(Data::Board(list, run)) => {
            p.runs = list;
            if p.selected.as_ref().map(|r| &r.id) != run.as_ref().map(|r| &r.id) {
                p.task = None;
                p.answer.clear();
                p.task_page = 0;
                p.inspecting = false;
                p.confirm_cancel = false;
                p.note.clear();
            }
            p.selected = run.map(|r| *r);
        }
        Ok(Data::Login(profile)) => p.note = format!("{profile} login available"),
        Ok(Data::Profiles(settings, saved)) => {
            if let Some(cfg) = &settings.config {
                if !cfg.profiles.contains_key(&p.profile) {
                    p.profile = cfg
                        .roles
                        .get("dev")
                        .map(|r| r.profile.clone())
                        .or_else(|| cfg.profiles.keys().next().cloned())
                        .unwrap_or_default();
                }
                p.check = cfg
                    .checks
                    .get("project-tests")
                    .map(|args| serde_json::json!(args).to_string())
                    .unwrap_or_default();
            }
            p.settings = Some(*settings);
            p.dirty = false;
            p.note = if saved {
                "Agent profiles saved".into()
            } else {
                String::new()
            };
        }
    }
}

pub(crate) fn open(state: Shared, profiles: bool) -> Action {
    action(move || {
        state.1.update(|app| {
            let project = app.current().and_then(|ws| {
                ws.current()
                    .and_then(|s| s.path.clone())
                    .or_else(|| ws.folder.clone())
            });
            app.app_settings_open = false;
            app.hive = Some(Panel {
                profiles,
                ..Panel::default()
            });
            if profiles {
                if let Some(project) = project {
                    send(app, Query::Profiles(project));
                } else {
                    app.hive.as_mut().unwrap().error = "Select a Git checkout first.".into();
                }
            } else {
                send(app, Query::Board(None));
            }
        })
    })
}

fn change(state: Shared, update: impl Fn(&mut Panel) + 'static) -> Action {
    action(move || {
        state.1.update(|app| {
            if let Some(p) = &mut app.hive {
                update(p);
            }
        })
    })
}

fn query(state: Shared, build: impl Fn(&Panel) -> Query + 'static) -> Action {
    action(move || {
        state.1.update(|app| {
            if let Some(p) = app.hive.as_ref() {
                send(app, build(p));
            }
        })
    })
}

fn copy(state: Shared, value: String) -> Action {
    action(move || {
        state.1.update(|app| {
            if let (Some(p), Some(link)) = (&mut app.hive, &app.hive_link) {
                match link.copies.put(&link.clipboard, &value) {
                    Ok(_) => p.note = "Copied to clipboard".into(),
                    Err(e) => p.error = e,
                }
            }
        })
    })
}

pub(crate) fn short(s: &str, n: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        used += ch.width().unwrap_or(0);
        if used > n {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn color(s: State) -> Color {
    match s {
        State::Passed => DONE,
        State::Running => PRIMARY,
        State::Rejected | State::Failed => ERROR,
        State::Paused => WAITING,
        _ => ON_SURFACE_VARIANT,
    }
}

pub(crate) fn button(id: &str, label: &str, tint: Color, press: Action) -> V {
    let (fill, fg) = if tint == PRIMARY {
        (PRIMARY, SURFACE_LOWEST)
    } else {
        (SECONDARY_CONTAINER, tint)
    };
    View::new(
        crate::look::focusable(
            Role::Button,
            label,
            Style::row()
                .height(Length::Px(30.))
                .radius(15.)
                .align(Align::Center)
                .background(fill)
                .foreground(fg)
                .state_layer(fg),
        )
        .id(id),
    )
    .children([pad(11.), medium(label, 12., fg), pad(11.)])
    .cursor(CursorStyle::Pointer)
    .on_press(press)
}

fn item(id: &str, label: &str, selected: bool, children: Vec<V>, press: Action) -> V {
    View::new(
        crate::look::focusable(
            Role::Button,
            label,
            Style::row()
                .radius(9.)
                .padding(8.)
                .gap(7.)
                .align(Align::Center)
                .clip(true)
                .background(if selected {
                    SECONDARY_CONTAINER
                } else {
                    SURFACE_HIGH
                })
                .state_layer(ON_SURFACE),
        )
        .id(id),
    )
    .children(children)
    .cursor(CursorStyle::Pointer)
    .on_press(press)
}

fn field(id: &str, label: &str, value: &str, state: Shared, update: fn(&mut Panel, String)) -> V {
    crate::dialog::theme()
        .outlined_text_field_with_submit(
            OutlinedTextFieldOptions::new(id, label, value),
            move |s| change(state, move |p| update(p, s.clone())),
            || None,
        )
        .unwrap_or_else(|| text(label, 12., ERROR))
}

fn pager(
    prefix: &str,
    page: usize,
    len: usize,
    size: usize,
    state: Shared,
    update: fn(&mut Panel, usize),
) -> V {
    let pages = len.div_ceil(size).max(1);
    let page = page.min(pages - 1);
    let mut controls = vec![
        mono(
            &format!("{} / {}", page + 1, pages),
            11.,
            ON_SURFACE_VARIANT,
        ),
        spacer(),
    ];
    if page > 0 {
        controls.push(button(
            &format!("{prefix}-prev"),
            "Prev",
            ON_SURFACE,
            change(state, move |p| update(p, page - 1)),
        ));
    }
    if page + 1 < pages {
        controls.push(button(
            &format!("{prefix}-next"),
            "Next",
            ON_SURFACE,
            change(state, move |p| update(p, page + 1)),
        ));
    }
    inline(6., controls)
}

fn col(width: f32, children: Vec<V>) -> V {
    let base = Style::column().gap(8.).clip(true);
    group(
        "",
        if width > 0. {
            base.width(Length::Px(width))
        } else {
            base.grow(1.)
        },
        children,
    )
}

fn board(p: &Panel, state: Shared, width: f32, height: f32) -> V {
    let per = if height < 520. { 4 } else { 6 };
    let left_width = (width * 0.3).min(242.);
    let mut left = vec![mono(
        &format!("RECENT RUNS   {}", p.runs.len()),
        11.,
        ON_SURFACE_VARIANT,
    )];
    for (i, run) in p.runs.iter().enumerate().skip(p.page * per).take(per) {
        let id = run.id.clone();
        left.push(item(
            &format!("hive-run-{i}"),
            &run.name,
            p.selected.as_ref().is_some_and(|s| s.id == run.id),
            vec![group(
                "",
                Style::column().grow(1.).gap(2.),
                [
                    medium(
                        &short(&run.name, (left_width / 8.8) as usize),
                        13.,
                        ON_SURFACE,
                    ),
                    inline(
                        5.,
                        [
                            mono(run.status.label(), 11., color(run.status)),
                            spacer(),
                            mono(
                                &format!("{}/{}", run.done, run.total),
                                11.,
                                ON_SURFACE_VARIANT,
                            ),
                        ],
                    ),
                ],
            )],
            query(state, move |_| Query::Board(Some(id.clone()))),
        ));
    }
    left.push(spacer());
    if p.runs.len() > per {
        left.push(pager(
            "hive-runs",
            p.page,
            p.runs.len(),
            per,
            state,
            |p, i| p.page = i,
        ));
    }
    let Some(run) = &p.selected else {
        return group(
            "",
            Style::column().grow(1.).gap(12.).align(Align::Center),
            [
                spacer(),
                symbol("hive-empty-icon", MaterialSymbol::CallSplit, PRIMARY),
                medium(
                    if p.request.is_some() {
                        "Loading pipelines…"
                    } else {
                        "No local runs yet"
                    },
                    18.,
                    ON_SURFACE,
                ),
                text(
                    "Set up a checkout in Agent profiles, then submit a pipeline from your CLI.",
                    13.,
                    ON_SURFACE_VARIANT,
                ),
                mono(
                    concat!(crate::names::cli!(), " pipeline submit pipeline.json"),
                    13.,
                    PRIMARY,
                ),
                spacer(),
            ],
        );
    };
    let w = ((width - left_width - 78.) / 7.6).max(30.) as usize;
    let mut right = vec![
        inline(
            8.,
            [
                medium(&short(&run.pipeline.name, w / 2), 16., ON_SURFACE),
                spacer(),
                mono(run.status.label(), 12., color(run.status)),
                button(
                    "hive-copy-id",
                    "Copy ID",
                    ON_SURFACE,
                    copy(state, run.id.clone()),
                ),
            ],
        ),
        mono(
            &short(
                &format!("{}  ·  {}", &run.id[..8], run.project.display()),
                w,
            ),
            11.,
            ON_SURFACE_VARIANT,
        ),
    ];
    if p.inspecting {
        report_view(p, run, state, w, height, &mut right);
        return group(
            "",
            Style::row().gap(20.).grow(1.).clip(true),
            [col(left_width, left), col(0., right)],
        );
    }
    if !run.pipeline.goal.is_empty() && height >= 540. && run.status != State::Paused {
        right.push(text(&short(&run.pipeline.goal, w), 12., ON_SURFACE));
    }
    let mut heading = vec![
        mono(
            &format!("TASKS    {} / {}", run.summary().done, run.states.len()),
            11.,
            ON_SURFACE_VARIANT,
        ),
        spacer(),
    ];
    let size: usize = match (height < 535., run.status == State::Paused) {
        (true, true) => 1,
        (true, false) => 3,
        (false, true) => 3,
        (false, false) => 5,
    };
    let page = p.task_page.min((run.states.len() - 1) / size);
    if run.states.len() > size {
        heading.push(pager(
            "hive-tasks",
            page,
            run.states.len(),
            size,
            state,
            |p, i| p.task_page = i,
        ));
    }
    right.push(inline(8., heading));
    let active = p.task.as_deref().or_else(|| {
        run.attempts
            .iter()
            .rev()
            .find(|a| a.status == State::Paused)
            .filter(|_| run.status == State::Paused)
            .or_else(|| run.attempts.last())
            .map(|a| a.task.as_str())
    });
    for (i, t) in run
        .pipeline
        .tasks
        .iter()
        .enumerate()
        .skip(page * size)
        .take(size)
    {
        let id = t.id.clone();
        let s = run.states[&id];
        let worker = run
            .attempts
            .iter()
            .rev()
            .find(|a| a.task == id)
            .map(|a| a.profile.as_str())
            .filter(|s| !s.is_empty())
            .or(t.check.as_deref())
            .or(t.role.as_deref())
            .unwrap_or("");
        right.push(item(
            &format!("hive-task-{i}"),
            &t.id,
            active == Some(id.as_str()),
            vec![
                mono(&format!("{:02}", i + 1), 11., ON_SURFACE_VARIANT),
                medium(&short(&id, w / 3), 12., ON_SURFACE),
                spacer(),
                mono(&short(worker, w / 4), 11., ON_SURFACE_VARIANT),
                mono(s.label(), 11., color(s)),
            ],
            change(state, move |p| {
                p.task = Some(id.clone());
                p.attempt_offset = 0;
                p.output_page = 0;
            }),
        ));
    }
    if let Some(a) = run
        .attempts
        .iter()
        .rev()
        .find(|a| Some(a.task.as_str()) == active)
    {
        let count = run.attempts.iter().filter(|x| x.task == a.task).count();
        let detail = if !run.reason.is_empty() && p.task.is_none() {
            &run.reason
        } else {
            &a.summary
        };
        let task = a.task.clone();
        right.push(inline(
            6.,
            [
                mono(
                    &format!("{}  ·  #{count}", short(&a.task, (w / 4).min(20))),
                    11.,
                    ON_SURFACE_VARIANT,
                ),
                spacer(),
                button(
                    "hive-view-output",
                    "Details",
                    ON_SURFACE,
                    change(state, move |p| {
                        p.task = Some(task.clone());
                        p.inspecting = true;
                        p.attempt_offset = 0;
                        p.output_page = 0;
                    }),
                ),
                button(
                    "hive-copy-output",
                    "Copy output",
                    ON_SURFACE,
                    copy(state, detail.clone()),
                ),
            ],
        ));
        right.push(text(
            &short(detail, w),
            12.,
            if a.status == State::Paused {
                WAITING
            } else {
                ON_SURFACE
            },
        ));
    } else if !run.reason.is_empty() {
        right.push(text(&short(&run.reason, w), 12., WAITING));
    }
    right.push(spacer());
    let id = run.id.clone();
    let mut controls = Vec::new();
    if run.status == State::Paused {
        right.push(field(
            "hive-answer",
            "Decision or instructions (optional)",
            &p.answer,
            state,
            |p, s| p.answer = s,
        ));
        let key = id.clone();
        controls.push(button(
            "hive-resume",
            "Resume",
            PRIMARY,
            query(state, move |p| {
                Query::Control(
                    Request::Resume {
                        id: key.clone(),
                        answer: p.answer.clone(),
                    },
                    key.clone(),
                )
            }),
        ));
    } else if run.status.active() {
        let key = id.clone();
        controls.push(button(
            "hive-pause",
            "Pause",
            ON_SURFACE,
            query(state, move |_| {
                Query::Control(Request::Pause { id: key.clone() }, key.clone())
            }),
        ));
    }
    if let Some(result) = &run.result {
        controls.push(button(
            "hive-copy-result",
            "Copy worktree path",
            PRIMARY,
            copy(state, result.display().to_string()),
        ));
    }
    controls.push(button(
        "hive-copy-head",
        "Copy SHA",
        ON_SURFACE,
        copy(state, run.head.clone()),
    ));
    controls.push(spacer());
    if !run.status.terminal() {
        if p.confirm_cancel {
            controls.push(button(
                "hive-keep",
                "Keep",
                ON_SURFACE,
                change(state, |p| p.confirm_cancel = false),
            ));
            controls.push(button(
                "hive-confirm-cancel",
                "Stop run",
                ERROR,
                query(state, move |_| {
                    Query::Control(Request::Cancel { id: id.clone() }, id.clone())
                }),
            ));
        } else {
            controls.push(button(
                "hive-cancel",
                "Cancel run",
                ERROR,
                change(state, |p| p.confirm_cancel = true),
            ));
        }
    }
    right.push(inline(6., controls));
    group(
        "",
        Style::row().gap(20.).grow(1.).clip(true),
        [col(left_width, left), col(0., right)],
    )
}

fn edit(p: &mut Panel, apply: impl FnOnce(&mut Config)) {
    if let Some(cfg) = p.settings.as_mut().and_then(|s| s.config.as_mut()) {
        apply(cfg);
        p.dirty = true;
        p.note.clear();
        p.error.clear();
    }
}

fn save(state: Shared) -> Action {
    action(move || {
        state.1.update(|app| {
            let Some(p) = &mut app.hive else {
                return;
            };
            let Some(settings) = &p.settings else {
                return;
            };
            let Some(mut config) = settings.config.clone() else {
                return;
            };
            if p.check.trim().is_empty() {
                config.checks.remove("project-tests");
            } else {
                let Ok(argv) = serde_json::from_str::<Vec<String>>(&p.check) else {
                    p.error = "Use a JSON array of arguments for project-tests.".into();
                    return;
                };
                config.checks.insert("project-tests".into(), argv);
            }
            let revision = settings.revision.clone();
            send(app, Query::Save(Box::new(config), revision));
        })
    })
}

fn profiles(p: &Panel, state: Shared, width: f32, height: f32) -> V {
    let Some(settings) = &p.settings else {
        return col(
            0.,
            vec![text(
                if p.request.is_some() {
                    "Loading project…"
                } else {
                    "Select a Git checkout to configure its workers."
                },
                13.,
                ON_SURFACE_VARIANT,
            )],
        );
    };
    let mut left = vec![mono("WORKER PROFILES", 11., ON_SURFACE_VARIANT)];
    let Some(cfg) = &settings.config else {
        let mut providers = vec![];
        for provider in Provider::ALL {
            providers.push(button(
                &format!("hive-init-{}", provider.name()),
                provider.name(),
                ON_SURFACE,
                change(state, move |p| {
                    let Some(s) = &mut p.settings else {
                        return;
                    };
                    let cfg = Config::initial(s.project.clone(), provider);
                    p.check = cfg
                        .checks
                        .get("project-tests")
                        .map(|a| serde_json::json!(a).to_string())
                        .unwrap_or_default();
                    s.config = Some(cfg);
                    p.profile = provider.name().into();
                    p.dirty = true;
                }),
            ));
        }
        return group(
            "",
            Style::column().gap(12.).align(Align::Center).grow(1.),
            [
                spacer(),
                medium("Choose a starting profile", 18., ON_SURFACE),
                mono(
                    &short(&settings.project.display().to_string(), 72),
                    12.,
                    PRIMARY,
                ),
                text(
                    "All roles start on this CLI. Change individual roles before saving.",
                    13.,
                    ON_SURFACE_VARIANT,
                ),
                inline(8., providers),
                spacer(),
            ],
        );
    };
    let compact = height < 552.;
    let per = if compact { 4 } else { 6 };
    let page = p
        .profile_page
        .min(cfg.profiles.len().saturating_sub(1) / per);
    for (i, (name, profile)) in cfg.profiles.iter().enumerate().skip(page * per).take(per) {
        let value = name.clone();
        left.push(item(
            &format!("hive-profile-{i}"),
            name,
            !p.roles && name == &p.profile,
            vec![
                medium(&short(name, 19), 13., ON_SURFACE),
                spacer(),
                mono(&profile.max_parallel.to_string(), 11., PRIMARY),
            ],
            change(state, move |p| {
                p.profile = value.clone();
                p.roles = false;
                p.note.clear();
            }),
        ));
    }
    if cfg.profiles.len() > per {
        left.push(pager(
            "hive-profiles",
            page,
            cfg.profiles.len(),
            per,
            state,
            |p, i| p.profile_page = i,
        ));
    }
    left.push(button(
        "hive-role-config",
        "Roles and checks",
        if p.roles { PRIMARY } else { ON_SURFACE },
        change(state, |p| p.roles = true),
    ));
    left.push(spacer());
    left.push(button(
        "hive-config-path",
        "Copy settings path",
        ON_SURFACE,
        copy(state, settings.path.display().to_string()),
    ));
    let mut right = vec![mono(
        &short(
            &settings.project.display().to_string(),
            ((width - 292.) / 7.6) as usize,
        ),
        11.,
        ON_SURFACE_VARIANT,
    )];
    if p.roles {
        right.push(inline(
            10.,
            [
                mono("ROLE", 11., ON_SURFACE_VARIANT),
                spacer(),
                mono("ACCESS       PROFILE", 11., ON_SURFACE_VARIANT),
            ],
        ));
        let per = if compact { 3 } else { 5 };
        let page = p.role_page.min(cfg.roles.len().saturating_sub(1) / per);
        for (i, (name, role)) in cfg.roles.iter().enumerate().skip(per * page).take(per) {
            let key = name.clone();
            let rkey = key.clone();
            let access = match role.access {
                Access::Read => "Read",
                Access::Write => "Write",
                Access::Review => "Review",
            };
            let names: Vec<_> = cfg.profiles.keys().cloned().collect();
            right.push(inline(
                8.,
                [
                    medium(&short(name, 22), 13., ON_SURFACE),
                    spacer(),
                    button(
                        &format!("hive-access-{i}"),
                        access,
                        if role.access == Access::Write {
                            WAITING
                        } else {
                            ON_SURFACE
                        },
                        change(state, move |p| {
                            edit(p, |cfg| {
                                if let Some(r) = cfg.roles.get_mut(&rkey) {
                                    r.access = match r.access {
                                        Access::Read => Access::Write,
                                        Access::Write => Access::Review,
                                        Access::Review => Access::Read,
                                    };
                                }
                            })
                        }),
                    ),
                    button(
                        &format!("hive-assign-{i}"),
                        &format!("{}  ›", short(&role.profile, 14)),
                        ON_SURFACE,
                        change(state, move |p| {
                            edit(p, |cfg| {
                                if let Some(r) = cfg.roles.get_mut(&key) {
                                    if let Some(n) = names.iter().position(|v| v == &r.profile) {
                                        r.profile.clone_from(&names[(n + 1) % names.len()]);
                                    }
                                }
                            })
                        }),
                    ),
                ],
            ));
        }
        if cfg.roles.len() > per {
            right.push(pager(
                "hive-roles",
                page,
                cfg.roles.len(),
                per,
                state,
                |p, i| p.role_page = i,
            ));
        }
        right.push(field(
            "hive-check",
            "project-tests · trusted argument array",
            &p.check,
            state,
            |p, v| {
                p.check = v;
                p.dirty = true;
            },
        ));
        if !compact {
            right.push(text(
                "Click a value to cycle. Only use trusted local checks.",
                12.,
                ON_SURFACE_VARIANT,
            ));
        }
        right.push(inline(
            8.,
            [
                text("Project parallelism", 13., ON_SURFACE),
                spacer(),
                button(
                    "hive-project-less",
                    "−",
                    ON_SURFACE,
                    change(state, |p| {
                        edit(p, |c| c.max_parallel = (c.max_parallel - 1).max(1))
                    }),
                ),
                mono(&cfg.max_parallel.to_string(), 13., PRIMARY),
                button(
                    "hive-project-more",
                    "+",
                    ON_SURFACE,
                    change(state, |p| {
                        edit(p, |c| c.max_parallel = (c.max_parallel + 1).min(16))
                    }),
                ),
            ],
        ));
    } else if let Some(profile) = cfg.profiles.get(&p.profile) {
        right.push(inline(
            8.,
            [
                medium(&short(&p.profile, 24), 17., ON_SURFACE),
                spacer(),
                mono(profile.provider.name(), 12., PRIMARY),
            ],
        ));
        right.push(field(
            "hive-model",
            "Model · blank uses CLI default",
            &profile.model,
            state,
            |p, s| {
                let name = p.profile.clone();
                edit(p, |cfg| cfg.profiles.get_mut(&name).unwrap().model = s);
            },
        ));
        right.push(field(
            "hive-binary",
            "Official CLI path",
            &profile.binary.display().to_string(),
            state,
            |p, s| {
                let name = p.profile.clone();
                edit(p, |cfg| {
                    cfg.profiles.get_mut(&name).unwrap().binary = s.into()
                });
            },
        ));
        if profile.provider == Provider::Agy {
            right.push(text(
                "Uses the Antigravity CLI login on this Mac.",
                12.,
                ON_SURFACE_VARIANT,
            ));
        } else {
            right.push(field(
                "hive-config-dir",
                if profile.provider == Provider::Claude {
                    "CLAUDE_CONFIG_DIR · optional"
                } else {
                    "CODEX_HOME · optional"
                },
                &profile
                    .config_dir
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                state,
                |p, s| {
                    let name = p.profile.clone();
                    edit(p, |cfg| {
                        cfg.profiles.get_mut(&name).unwrap().config_dir =
                            (!s.is_empty()).then(|| s.into())
                    });
                },
            ));
        }
        let slots = |d: isize| {
            change(state, move |p| {
                let key = p.profile.clone();
                edit(p, |cfg| {
                    let profile = cfg.profiles.get_mut(&key).unwrap();
                    profile.max_parallel =
                        profile.max_parallel.saturating_add_signed(d).clamp(1, 16);
                });
            })
        };
        right.push(inline(
            8.,
            [
                text("Concurrent workers", 13., ON_SURFACE),
                spacer(),
                button("hive-less", "−", ON_SURFACE, slots(-1)),
                mono(&profile.max_parallel.to_string(), 13., PRIMARY),
                button("hive-more", "+", ON_SURFACE, slots(1)),
            ],
        ));
        right.push(text(
            "Sign in through the CLI. No tokens are stored in profiles.",
            12.,
            ON_SURFACE_VARIANT,
        ));
    }
    right.push(spacer());
    let mut footer = vec![];
    if !p.dirty && !p.roles {
        let project = cfg.project.clone();
        footer.push(button(
            "hive-probe",
            "Check login",
            ON_SURFACE,
            query(state, move |p| {
                Query::Probe(project.clone(), p.profile.clone())
            }),
        ));
    }
    footer.push(spacer());
    if p.dirty {
        footer.push(mono("Unsaved", 11., WAITING));
    }
    footer.push(button("hive-save", "Save profiles", PRIMARY, save(state)));
    right.push(inline(8., footer));
    group(
        "",
        Style::row().gap(20.).grow(1.).clip(true),
        [col(199., left), col(0., right)],
    )
}

pub(crate) fn dialog(app: &Rusterm, state: Shared, ui: &Ui) -> Option<V> {
    let p = app.hive.as_ref()?;
    let ui = ui.clone();
    let close = move || {
        let ui = ui.clone();
        action(move || {
            state.1.update(|app| app.hive = None);
            if let Some(s) = &ui {
                s.focus(state.0.with(Rusterm::shown_live));
            }
        })
    };
    let width = (app.window.0 - 32.).clamp(540., 886.);
    let height = (app.window.1 - 32.).clamp(448., 580.);
    let heading = inline(
        10.,
        [
            symbol("hive-title-icon", MaterialSymbol::CallSplit, PRIMARY),
            medium(
                if p.profiles {
                    "Agent profiles"
                } else {
                    "Pipelines"
                },
                19.,
                ON_SURFACE,
            ),
            spacer(),
            button(
                "hive-switch",
                if p.profiles { "Runs" } else { "Agent profiles" },
                ON_SURFACE,
                open(state, !p.profiles),
            ),
            button(
                "hive-refresh",
                "Refresh",
                ON_SURFACE,
                open(state, p.profiles),
            ),
            button("hive-close", "Close", ON_SURFACE, close()),
        ],
    );
    let (note, fg) = if !p.error.is_empty() {
        (p.error.as_str(), ERROR)
    } else if !p.note.is_empty() {
        (p.note.as_str(), DONE)
    } else if p.profiles {
        ("Settings are local to this checkout.", ON_SURFACE_VARIANT)
    } else {
        (
            "Local daemon   ·   Runs continue when you detach.",
            ON_SURFACE_VARIANT,
        )
    };
    let footer = text(&short(note, ((width - 48.) / 7.) as usize), 12., fg);
    let body = if p.profiles {
        profiles(p, state, width, height)
    } else {
        board(p, state, width, height)
    };
    let panel = View::new(
        Node::new(Role::Dialog, concat!(crate::names::app!(), " Hive"))
            .id("hive-dialog")
            .styled(
                Style::column()
                    .padding(20.)
                    .gap(14.)
                    .width(Length::Px(width))
                    .height(Length::Px(height))
                    .radius(18.)
                    .clip(true)
                    .background(DIALOG)
                    .foreground(ON_SURFACE)
                    .absolute(Insets {
                        left: Length::Px(((app.window.0 - width) / 2.).max(0.)),
                        top: Length::Px(((app.window.1 - height) / 2.).max(0.)),
                        right: Length::Auto,
                        bottom: Length::Auto,
                    }),
            ),
    )
    .children([heading, body, footer]);
    let backdrop = Node::new(Role::Group, "").id("hive-backdrop").styled(
        Style::default()
            .background(Color(0, 0, 0, 153))
            .absolute(Insets::all(0.)),
    );
    Some(
        panel
            .modal_with_backdrop(backdrop, close())
            .modal_dismissal(ModalDismissal::Escape)
            .modal_initial_focus("hive-close"),
    )
}

fn wrap(s: &str, columns: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0;
    for ch in s.chars() {
        let width = ch.width().unwrap_or(0);
        if ch == '\n' || col + width > columns {
            lines.push(String::new());
            col = 0;
        }
        if !ch.is_control() {
            lines.last_mut().unwrap().push(ch);
            col += width;
        }
    }
    lines
}

fn report_view(p: &Panel, run: &Run, state: Shared, width: usize, height: f32, right: &mut Vec<V>) {
    right.push(inline(
        8.,
        [
            button(
                "hive-back",
                "‹  Tasks",
                ON_SURFACE,
                change(state, |p| p.inspecting = false),
            ),
            spacer(),
            medium(
                &short(p.task.as_deref().unwrap_or_default(), width / 3),
                13.,
                ON_SURFACE,
            ),
        ],
    ));
    let attempts: Vec<_> = run
        .attempts
        .iter()
        .rev()
        .filter(|a| Some(&a.task) == p.task.as_ref())
        .collect();
    let Some(a) = attempts.get(p.attempt_offset) else {
        return;
    };
    let mut controls = vec![
        mono(
            &format!(
                "Attempt {} / {}",
                attempts.len() - p.attempt_offset,
                attempts.len()
            ),
            11.,
            ON_SURFACE_VARIANT,
        ),
        mono(a.status.label(), 11., color(a.status)),
        spacer(),
    ];
    if p.attempt_offset + 1 < attempts.len() {
        controls.push(button(
            "hive-older",
            "Older",
            ON_SURFACE,
            change(state, |p| {
                p.attempt_offset += 1;
                p.output_page = 0;
            }),
        ));
    }
    if p.attempt_offset > 0 {
        controls.push(button(
            "hive-newer",
            "Newer",
            ON_SURFACE,
            change(state, |p| {
                p.attempt_offset -= 1;
                p.output_page = 0;
            }),
        ));
    }
    right.push(inline(6., controls));
    let lines = wrap(&a.summary, width.saturating_sub(4).max(1));
    let per = ((height - 343.) / 16.).floor().max(4.) as usize;
    let page = p.output_page.min((lines.len() - 1) / per);
    let visible = lines
        .iter()
        .skip(page * per)
        .take(per)
        .map(|line| mono(line, 12., ON_SURFACE));
    right.push(group(
        "Worker output",
        Style::column()
            .padding(10.)
            .radius(8.)
            .background(SURFACE_LOWEST)
            .clip(true),
        visible,
    ));
    right.push(spacer());
    let mut actions = vec![button(
        "hive-copy-report",
        "Copy output",
        ON_SURFACE,
        copy(state, a.summary.clone()),
    )];
    if matches!(a.status, State::Paused | State::Running | State::Cancelled) {
        actions.push(button(
            "hive-copy-attempt",
            "Copy path",
            ON_SURFACE,
            copy(state, a.worktree.display().to_string()),
        ));
    }
    if lines.len() > per {
        actions.push(pager(
            "hive-report",
            page,
            lines.len(),
            per,
            state,
            |p, i| p.output_page = i,
        ));
    }
    right.push(inline(6., actions));
}
