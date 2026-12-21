//! Local, single-user agent pipelines. Clients talk to rustermd directly so
//! closing the submitting terminal or detaching the GUI does not own the run.
pub(crate) mod cli;
pub(crate) mod config;
mod engine;
mod git;
pub(crate) mod process;
mod provider;
pub(crate) mod run;
mod store;
mod worker;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::daemon_client::DaemonClient;
use config::{Config, Provider, Submission};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Hive has not been released. Nothing is shown, stored or scheduled unless
/// the process was started with `RUSTERM_HIVE=1`, as scripts/hive-preview does.
pub(crate) fn enabled() -> bool {
    std::env::var_os(crate::names::var!("HIVE")).is_some_and(|v| v == "1")
}

pub(crate) const DISABLED: &str = concat!(
    "Hive pipelines are off in this ",
    crate::names::app!(),
    ". Use scripts/hive-preview to try them."
);

type Result<T> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn new_key() -> Result<String> {
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(error)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Submit(Submission),
    CheckIdle {
        profile_id: String,
    },
    List {
        project: Option<PathBuf>,
    },
    Status {
        id: String,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
        #[serde(default)]
        answer: String,
    },
    Cancel {
        id: String,
    },
    Profiles {
        project: PathBuf,
    },
    Init {
        project: PathBuf,
        provider: Provider,
        #[serde(default)]
        check: Vec<String>,
    },
    Configure {
        config: Box<Config>,
        revision: String,
    },
    Probe {
        project: PathBuf,
        profile: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Settings {
    pub project: PathBuf,
    pub path: PathBuf,
    pub available_templates: Vec<String>,
    pub config: Option<Config>,
    pub revision: String,
}

fn fingerprint<T: Serialize>(obj: &T) -> Result<String> {
    Ok(config::digest(&serde_json::to_vec(obj).map_err(error)?))
}

fn settings(home: &Path, project: &Path) -> Result<Settings> {
    let project = git::root(project)?;
    let path = Config::path(home, &project);
    let config = if path.try_exists().map_err(error)? {
        Some(Config::read(home, &project)?)
    } else {
        None
    };
    let revision = fingerprint(&config)?;
    Ok(Settings {
        project,
        path,
        available_templates: config
            .as_ref()
            .map(Config::available_templates)
            .unwrap_or_default(),
        config,
        revision,
    })
}

pub(crate) fn invoke(request: Request) -> Result<Value> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    if std::env::var_os(crate::names::var!("HIVE_WORKER")).is_some() {
        return Err("A Hive worker cannot control its scheduler".into());
    }
    let socket = crate::daemon::default_pty_socket_path();
    // Auto-spawn may remove a stale socket. Never treat a user file or
    // another account's listener as one, or send task data to that listener.
    match std::fs::symlink_metadata(&socket) {
        // SAFETY: geteuid has no preconditions.
        Ok(meta) if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } => {
            return Err(format!(
                "Refusing unsafe daemon socket {}",
                socket.display()
            ))
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(error(e)),
        _ => {}
    }
    let client = DaemonClient::connect_or_spawn(socket).map_err(error)?;
    client.pipeline(request).map_err(error)
}

fn storage(socket: &Path) -> Result<PathBuf> {
    if let Some(home) = std::env::var_os(crate::names::var!("HIVE_HOME")).filter(|p| !p.is_empty())
    {
        let dir = PathBuf::from(home);
        if !dir.is_absolute() {
            return Err(concat!(crate::names::var_prefix!(), "HIVE_HOME must be absolute").into());
        }
        return Ok(dir);
    }
    let mut dir = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?)
        .join("Library/Application Support")
        .join(crate::instance_name())
        .join("hive");
    if socket != crate::daemon::resolve_pty_socket_path(None) {
        dir.push(config::digest(socket.as_os_str().as_encoded_bytes()));
    }
    Ok(dir)
}

struct Handle {
    tx: mpsc::Sender<engine::Message>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Service {
    handle: Mutex<Lifecycle>,
}

#[derive(Default)]
enum Lifecycle {
    #[default]
    Idle,
    Running(Handle),
    Stopped,
}

impl Service {
    /// Old PTY-only users incur no scheduler, storage or polling until the
    /// first request. If the journal exists, restart recovery immediately.
    pub fn recover(&self, socket: &Path) -> Result<()> {
        let dir = storage(socket)?;
        if dir.join("runs.sqlite3").exists() {
            self.start(&dir)?;
        }
        Ok(())
    }

    fn start(&self, dir: &Path) -> Result<mpsc::Sender<engine::Message>> {
        let mut slot = self.handle.lock().map_err(error)?;
        match &*slot {
            Lifecycle::Running(h) => return Ok(h.tx.clone()),
            Lifecycle::Stopped => return Err("Hive is shutting down".into()),
            Lifecycle::Idle => {}
        }
        let (tx, rx) = mpsc::channel();
        let scheduler = engine::Engine::open(dir, tx.clone())?;
        let thread = thread::Builder::new()
            .name("hive-scheduler".into())
            .spawn(move || scheduler.serve(rx))
            .map_err(error)?;
        *slot = Lifecycle::Running(Handle {
            tx: tx.clone(),
            thread,
        });
        Ok(tx)
    }

    pub fn request(
        &self,
        socket: &Path,
        request: Request,
        binding: crate::profiles::Binding,
    ) -> Result<Value> {
        let home = storage(socket)?;
        if let Request::Probe { project, profile } = request {
            // CLI login checks can wait for Keychain. Never block the scheduler.
            let root = git::root(&project)?;
            let config = Config::read(&home, &root)?;
            let mut p = config
                .profiles
                .get(&profile)
                .ok_or("Unknown profile")?
                .clone();
            p.binding = binding;
            p.probe(&root, &std::sync::atomic::AtomicBool::new(false))?;
            return Ok(serde_json::json!({"profile":profile,"available":true}));
        }
        let (reply, rx) = mpsc::sync_channel(1);
        self.start(&home)?
            .send(engine::Message::Request(request, binding, reply))
            .map_err(error)?;
        rx.recv_timeout(Duration::from_secs(9)).map_err(error)?
    }

    pub fn shutdown(&self) {
        // Keep the lifecycle lock through the join. Repeated shutdown and
        // late requests cannot pass the first caller or restart a scheduler.
        let mut slot = self
            .handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Lifecycle::Running(h) = std::mem::replace(&mut *slot, Lifecycle::Stopped) {
            let _ = h.tx.send(engine::Message::Stop);
            let _ = h.thread.join();
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.shutdown();
    }
}
