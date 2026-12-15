use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hangar::auto_nudge::{attach_auto_nudge, AutoNudgeConfig};
use hangar::cli::{self, CallerContext, Command};
use hangar::control::{attach_control_plane, default_socket_path, ControlClient};
use hangar::daemon::{default_pty_socket_path, DaemonServer};
use hangar::daemon_client::DaemonClient;
use hangar::mcp;
use surface_app::Runtime;
use surface_platform::{Clipboard, HostConfig, HostError, Options};

static DAEMON_STOP_SIGNAL: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_daemon_signal(_sig: libc::c_int) {
    DAEMON_STOP_SIGNAL.store(true, Ordering::SeqCst);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    if args.get(1).map(String::as_str) == Some("daemon") {
        return run_daemon_cli(&args[2..]);
    }

    match cli::parse_args(&args[1..]) {
        Ok(Some(Command::Mcp)) => match mcp::serve_stdio() {
            Ok(()) => return ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("hangar mcp: {err}");
                return ExitCode::FAILURE;
            }
        },
        Ok(Some(cmd)) => {
            let client = ControlClient::from_env();
            let caller = CallerContext::from_env();
            match cli::execute(cmd, &client, &caller) {
                Ok(out) => {
                    if !out.is_empty() {
                        println!("{out}");
                    }
                    return ExitCode::SUCCESS;
                }
                Err(err) => {
                    eprintln!("hangar: {err}");
                    return ExitCode::FAILURE;
                }
            }
        }
        Ok(None) => {}
        Err(err) => {
            eprintln!("hangar: {err}");
            return ExitCode::from(2);
        }
    }

    match run_gui(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("hangar: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_socket_flag(args: &[String]) -> PathBuf {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--socket" {
            if let Some(val) = args.get(i + 1) {
                return PathBuf::from(val);
            }
        } else if let Some(val) = args[i].strip_prefix("--socket=") {
            return PathBuf::from(val);
        }
        i += 1;
    }
    default_pty_socket_path()
}

fn run_daemon_cli(args: &[String]) -> ExitCode {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.len() > 1 { &args[1..] } else { &[] };
    let socket = parse_socket_flag(rest);

    match sub {
        "serve" => {
            DAEMON_STOP_SIGNAL.store(false, Ordering::SeqCst);
            // SAFETY: `handle_daemon_signal` only stores an atomic bool.
            unsafe {
                libc::signal(
                    libc::SIGTERM,
                    handle_daemon_signal as *const () as libc::sighandler_t,
                );
                libc::signal(
                    libc::SIGINT,
                    handle_daemon_signal as *const () as libc::sighandler_t,
                );
            }
            let server = match DaemonServer::start(&socket) {
                Ok(server) => server,
                Err(err) => {
                    eprintln!("hangard: failed to start at {}: {err}", socket.display());
                    return ExitCode::FAILURE;
                }
            };
            let ctl_socket = default_socket_path();
            let _ctl_server = match attach_control_plane(server.state().clone(), &ctl_socket) {
                Ok(ctl) => Some(ctl),
                Err(err) => {
                    eprintln!(
                        "hangard: warning: failed to bind control plane at {}: {err}",
                        ctl_socket.display()
                    );
                    None
                }
            };
            let _auto_nudge = attach_auto_nudge(server.state().clone(), AutoNudgeConfig::default());
            let state = server.state().clone();
            let watch_socket = socket.clone();
            let _watcher = std::thread::Builder::new()
                .name("hangard-signal".into())
                .spawn(move || {
                    while !state.is_shutting_down() {
                        if DAEMON_STOP_SIGNAL.load(Ordering::SeqCst) {
                            state.shutdown();
                            let _ = std::os::unix::net::UnixStream::connect(&watch_socket);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                });
            server.join();
            ExitCode::SUCCESS
        }
        "status" => match DaemonClient::connect(&socket).and_then(|c| c.status()) {
            Ok(status) => {
                println!(
                    "hangard running (pid={}, protocol={}, uptime={}s, sessions={}, socket={})",
                    status.daemon_pid,
                    status.protocol_version,
                    status.uptime_secs,
                    status.sessions.len(),
                    socket.display()
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("hangard not running at {}: {err}", socket.display());
                ExitCode::FAILURE
            }
        },
        "stop" => match DaemonClient::connect(&socket).and_then(|c| c.shutdown()) {
            Ok(()) => {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while socket.exists() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(25));
                }
                println!("hangard stopped ({})", socket.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("hangard stop failed at {}: {err}", socket.display());
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("Usage: hangar daemon <serve|status|stop> [--socket <path>]");
            ExitCode::from(2)
        }
    }
}

fn run_gui(args: &[String]) -> Result<(), HostError> {
    let mut options = Options {
        width: 1280,
        height: 800,
        ..Default::default()
    };
    // `--sample`：顯示範例資料，不啟動任何程式。
    let sample = args.iter().any(|arg| arg == "--sample");
    // `--smoke`：畫兩個 frame 就關閉，用來確認視窗開得起來。
    let smoke = args.iter().any(|arg| arg == "--smoke");
    if smoke {
        options.close_after_frames = Some(2);
    }
    let file = kept_file(args, std::env::var_os("HOME"));
    let pty_socket = default_pty_socket_path();
    let mut config = HostConfig::new(options).with_left_option_as_meta();
    for font in hangar::fonts() {
        config = config.with_font(font);
    }
    surface_platform::run_with_host_config(config, move |wake, _| {
        let wake = move || wake.wake();
        let (launch, clipboard) = (hangar::shell_launch, Clipboard::system());
        let app = if sample {
            hangar::app(wake, hangar::Hangar::default())
        } else if smoke {
            hangar::live_app_with_notifier(
                wake,
                launch,
                clipboard,
                file,
                std::sync::Arc::new(hangar::notify::MacOsNotifier),
            )
        } else {
            hangar::live_app_auto_daemon(
                wake,
                launch,
                clipboard,
                file,
                std::sync::Arc::new(hangar::notify::MacOsNotifier),
                pty_socket,
            )
        };
        let runtime = Runtime::new(app).map_err(|error| HostError::new(error.to_string()))?;
        Ok(Rc::new(RefCell::new(runtime)))
    })
}

/// Where the window keeps its workspaces. `None` for `--sample` and
/// `--smoke`, which neither read nor write it.
fn kept_file(args: &[String], home: Option<OsString>) -> Option<PathBuf> {
    let flag = |flag: &str| args.iter().any(|arg| arg == flag);
    if flag("--sample") || flag("--smoke") {
        return None;
    }
    let home = home.filter(|home| !home.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support/hangar/workspaces.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_window_has_a_file() {
        let at = |args: &[&str], home: Option<&str>| {
            let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
            kept_file(&args, home.map(OsString::from))
        };
        assert_eq!(
            at(&["hangar"], Some("/Users/a")),
            Some(PathBuf::from(
                "/Users/a/Library/Application Support/hangar/workspaces.json"
            ))
        );
        assert_eq!(at(&["hangar", "--sample"], Some("/Users/a")), None);
        assert_eq!(at(&["hangar", "--smoke"], Some("/Users/a")), None);
        assert_eq!(at(&["hangar"], None), None);
        assert_eq!(at(&["hangar"], Some("")), None);
    }

    #[test]
    fn parse_socket_flag_reads_explicit_socket() {
        let args: Vec<String> = vec!["--socket".into(), "/tmp/test-pty.sock".into()];
        assert_eq!(
            parse_socket_flag(&args),
            PathBuf::from("/tmp/test-pty.sock")
        );
        let eq_args: Vec<String> = vec!["--socket=/tmp/test-eq.sock".into()];
        assert_eq!(
            parse_socket_flag(&eq_args),
            PathBuf::from("/tmp/test-eq.sock")
        );
    }
}
