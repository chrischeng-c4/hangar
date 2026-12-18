//! Single-writer scheduler. No engine mutex is held by a CLI, a test or a
//! waiting user. A dispatch must be durable before its process can start.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::config::{self, Config, Submission, Task};
use super::provider::Report;
use super::run::{Run, State};
use super::store::Store;
use super::worker::{Job, Kind};
use super::{error, fingerprint, git, new_key, settings, Request, Result};

type Ticket = (String, usize);
pub(super) enum Message {
    Request(
        Request,
        crate::profiles::Binding,
        mpsc::SyncSender<Result<Value>>,
    ),
    Progress(Ticket, String),
    Complete(Ticket, Result<(Report, String)>),
    Stop,
}

struct Active {
    project: PathBuf,
    profile: String,
    cancel: Arc<AtomicBool>,
    progress: String,
}

pub(super) struct Engine {
    db: Store,
    home: PathBuf,
    sender: mpsc::Sender<Message>,
    active: BTreeMap<Ticket, Active>,
}

impl Engine {
    pub fn open(dir: &Path, sender: mpsc::Sender<Message>) -> Result<Self> {
        let db = Store::open(dir)?;
        for mut run in db.active()? {
            if run.recover() {
                db.save(&run)?;
            }
        }
        Ok(Self {
            db,
            home: dir.canonicalize().map_err(error)?,
            sender,
            active: BTreeMap::new(),
        })
    }

    pub fn serve(mut self, rx: mpsc::Receiver<Message>) {
        let mut stopping = false;
        self.schedule();
        while let Ok(message) = rx.recv() {
            match message {
                Message::Request(request, binding, reply) => {
                    let changes = !matches!(
                        request,
                        Request::List { .. } | Request::Status { .. } | Request::Profiles { .. }
                    );
                    let result = self.handle(request, binding);
                    let dispatch = changes && result.is_ok();
                    let _ = reply.send(result);
                    if !dispatch {
                        continue;
                    }
                }
                Message::Progress(key, line) => {
                    if let Some(active) = self.active.get_mut(&key) {
                        active.progress = line;
                    }
                    continue;
                }
                Message::Complete(ticket, result) => {
                    self.active.remove(&ticket);
                    if !stopping {
                        if let Err(e) = self.complete(ticket, result) {
                            eprintln!("Hive: failed to record result: {e}");
                        }
                    }
                }
                Message::Stop => {
                    stopping = true;
                    for worker in self.active.values() {
                        worker.cancel.store(true, Ordering::Release);
                    }
                }
            }
            if stopping {
                if self.active.is_empty() {
                    break;
                }
            } else {
                self.schedule();
            }
        }
    }

    fn submit(&self, mut s: Submission, binding: crate::profiles::Binding) -> Result<Value> {
        if !config::id(&s.key) {
            return Err("Use a submission key of 1–64 letters, digits, '-' or '_'".into());
        }
        s.project = git::root(&s.project)?;
        // ':' cannot appear in a validated submission key. This preserves
        // all original Default deduplication keys without a table rebuild.
        let (key, fingerprint) = if binding == crate::profiles::Binding::default() {
            (s.key.clone(), fingerprint(&s)?)
        } else {
            (
                format!("{}:{}", binding.profile_id, s.key),
                fingerprint(&(&s, &binding))?,
            )
        };
        if let Some(run) = self.db.duplicate(&s.project, &key, &fingerprint)? {
            return Ok(json!(run.summary()));
        }
        let cfg = Config::read(&self.home, &s.project)?;
        let pipeline = cfg.resolve(&s)?;
        let base = git::head(&s.project)?;
        let mut run = Run::new(
            new_key()?,
            s.project.clone(),
            pipeline,
            super::fingerprint(&cfg)?,
            base,
        );
        run.binding = binding;
        self.db.create(&run, &key, &fingerprint)?;
        Ok(json!(run.summary()))
    }

    fn handle(&mut self, request: Request, binding: crate::profiles::Binding) -> Result<Value> {
        let owned = |id: &str| {
            let run = self.db.get(id)?;
            if run.binding.profile_id != binding.profile_id {
                return Err(format!("Unknown run {id}"));
            }
            Ok(run)
        };
        match request {
            Request::Submit(s) => self.submit(s, binding),
            Request::CheckIdle { profile_id } => {
                if self
                    .db
                    .active()?
                    .iter()
                    .any(|r| r.binding.profile_id == profile_id)
                {
                    return Err("Finish or cancel this profile’s pipelines first.".into());
                }
                Ok(json!(true))
            }
            Request::List { project } => {
                let project = project.as_deref().map(git::root).transpose()?;
                Ok(json!(self
                    .db
                    .list(project.as_deref(), &binding.profile_id)?))
            }
            Request::Status { id } => {
                let mut run = owned(&id)?;
                for ((owner, index), worker) in &self.active {
                    if owner == &id && run.attempts[*index].status == State::Running {
                        run.attempts[*index].summary.clone_from(&worker.progress);
                    }
                }
                Ok(json!(run))
            }
            Request::Pause { id } => {
                let mut run = owned(&id)?;
                if !run.status.active() {
                    return Err("Run is not active".into());
                }
                run.pause("Paused by user. In-flight tasks may finish.".into());
                self.db.save(&run)?;
                Ok(json!(run.summary()))
            }
            Request::Resume { id, answer } => {
                let mut run = owned(&id)?;
                if self.busy(&id) {
                    return Err("Wait for active workers to settle before resuming".into());
                }
                let cfg = Config::read(&self.home, &run.project)?;
                cfg.validate_pipeline(&run.pipeline)?;
                if run.policy != fingerprint(&cfg)? {
                    // Do not silently change accounts on a live run. A new
                    // submission is required after a project policy change.
                    return Err(
                        "Profile configuration changed. Restore it or submit a new pipeline."
                            .into(),
                    );
                }
                run.resume(&answer)?;
                self.db.save(&run)?;
                Ok(json!(run.summary()))
            }
            Request::Cancel { id } => {
                let mut run = owned(&id)?;
                if run.status.terminal() {
                    return Err("Run has ended".into());
                }
                run.cancel();
                self.db.save(&run)?;
                for ((owner, _), worker) in &self.active {
                    if owner == &id {
                        worker.cancel.store(true, Ordering::Release);
                    }
                }
                Ok(json!(run.summary()))
            }
            Request::Profiles { project } => Ok(json!(settings(&self.home, &project)?)),
            Request::Init {
                project,
                provider,
                check,
            } => {
                let project = git::root(&project)?;
                let mut cfg = Config::initial(project.clone(), provider);
                if !check.is_empty() {
                    cfg.checks.insert("project-tests".into(), check);
                }
                cfg.save(&self.home, false)?;
                Ok(json!(settings(&self.home, &project)?))
            }
            Request::Configure { config, revision } => {
                let old = settings(&self.home, &config.project)?;
                if old.project != config.project || old.revision != revision {
                    return Err("Project settings changed. Reload before saving.".into());
                }
                config.save(&self.home, true)?;
                Ok(json!(settings(&self.home, &config.project)?))
            }
            Request::Probe { .. } => Err("Probe requires the daemon connection".into()),
        }
    }

    fn busy(&self, id: &str) -> bool {
        self.active.keys().any(|(owner, _)| owner == id)
    }

    fn schedule(&mut self) {
        let runs = match self.db.active() {
            Ok(runs) => runs,
            Err(e) => {
                eprintln!("Hive storage unavailable: {e}");
                return;
            }
        };
        for mut run in runs {
            if !run.status.active() {
                continue;
            }
            if let Err(reason) = self.advance(&mut run) {
                run.pause(reason);
                if let Err(e) = self.db.save(&run) {
                    eprintln!("Hive cannot checkpoint: {e}");
                }
            }
        }
    }

    fn advance(&mut self, run: &mut Run) -> Result<()> {
        let cfg = Config::read(&self.home, &run.project)?;
        if fingerprint(&cfg)? != run.policy {
            return Err("Profile configuration changed. Restore it or submit again.".into());
        }
        if run.states.values().any(|s| *s == State::Rejected) {
            if self.busy(&run.id) {
                return Ok(());
            }
            run.correct(&cfg);
            self.db.save(run)?;
            if !run.status.active() {
                return Ok(());
            }
        }
        let dir = self.home.join("runs").join(&run.id);
        config::private_dir(&dir)?;
        if run.states.values().all(|s| *s == State::Passed) {
            if run.base != run.head {
                let result = dir.join("result");
                if !result.exists() {
                    git::checkout(&run.project, &result, &run.head)?;
                }
                if git::head(&result)? != run.head {
                    return Err("Result checkout changed. Inspect it before resuming.".into());
                }
                run.result = Some(result);
            }
            run.status = State::Passed;
            return self.db.save(run);
        }
        let ready: Vec<Task> = run.ready().cloned().collect();
        for task in ready {
            let slots = || self.active.values().filter(|a| a.project == run.project);
            if self.active.len() >= 16 || slots().count() >= cfg.max_parallel {
                break;
            }
            let profile = if let Some(role) = cfg.role(&task) {
                if slots().filter(|a| a.profile == role.profile).count()
                    >= cfg.profiles[&role.profile].max_parallel
                {
                    continue;
                }
                role.profile.clone()
            } else {
                String::new()
            };
            let kind = if let Some(check) = &task.check {
                Kind::Check(cfg.checks[check].clone())
            } else {
                let mut worker = cfg.profiles[&profile].clone();
                worker.binding = run.binding.clone();
                Kind::Agent {
                    profile: worker,
                    access: cfg.role(&task).unwrap().access,
                    prompt: run.prompt(&task, &cfg),
                }
            };
            let tree = dir.join(format!("{:04}-{}", run.attempts.len() + 1, task.id));
            let n = run.start(&task, profile.clone(), tree.clone());
            self.db.save(run)?;
            let job = Job {
                project: run.project.clone(),
                dir: tree,
                base: run.base.clone(),
                head: run.head.clone(),
                task: task.id,
                timeout: Duration::from_secs(cfg.timeout_seconds),
                kind,
            };
            let ticket = (run.id.clone(), n);
            let cancel = Arc::new(AtomicBool::new(false));
            let sender = self.sender.clone();
            let token = cancel.clone();
            let key = ticket.clone();
            let launch = thread::Builder::new()
                .name("hive-worker".into())
                .spawn(move || {
                    let outcome = std::panic::catch_unwind(|| {
                        let mut last: Option<Instant> = None;
                        job.execute(&token, |line| {
                            if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(200)) {
                                last = Some(Instant::now());
                                let _ = sender.send(Message::Progress(key.clone(), line));
                            }
                        })
                    });
                    let _ = sender.send(Message::Complete(
                        key,
                        outcome.unwrap_or_else(|_| Err("Worker panicked".into())),
                    ));
                });
            match launch {
                Ok(_) => {
                    self.active.insert(
                        ticket,
                        Active {
                            project: run.project.clone(),
                            profile,
                            cancel,
                            progress: "Preparing worktree".into(),
                        },
                    );
                }
                Err(e) => {
                    run.finish(n, Err(error(e)));
                    self.db.save(run)?;
                    break;
                }
            }
        }
        Ok(())
    }

    fn complete(&self, (id, index): Ticket, outcome: Result<(Report, String)>) -> Result<()> {
        let mut run = self.db.get(&id)?;
        if run.status == State::Cancelled {
            return Ok(());
        }
        let attempt = &run.attempts[index];
        let outcome = outcome.and_then(|(report, commit)| {
            let head = git::integrate(&run.project, &run.head, &attempt.start_head, &commit)?;
            if head != run.head {
                let expected = (run.head != run.base).then_some(run.head.as_str());
                git::pin(&run.project, &run.id, expected, &head)?;
            }
            Ok((report, head))
        });
        run.finish(index, outcome);
        self.db.save(&run)?;
        let a = &run.attempts[index];
        if a.status == State::Passed || a.status == State::Rejected {
            git::release(&run.project, &a.worktree);
        }
        Ok(())
    }
}
