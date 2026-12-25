//! How `rustermd` waits for connections (#367). The tests count how often it
//! looks for one and do not measure how long it takes.

use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

use super::*;

const PATIENCE: Duration = Duration::from_secs(20);
/// How long a loop is watched while it should do nothing.
const WATCHED: Duration = Duration::from_millis(500);

/// What the loop did with its listener.
#[derive(Default)]
struct Seen {
    /// Each time it used the listener: to wait for it, or to take a connection.
    looks: AtomicUsize,
    /// It wanted to take a connection and nobody was there.
    in_vain: AtomicUsize,
    /// There is no file left for a connection.
    full: AtomicBool,
    /// The kernel has no memory for the wait.
    deaf: AtomicBool,
    /// How often it heard one of the two.
    refused: AtomicUsize,
}

struct Counted {
    listener: UnixListener,
    seen: Arc<Seen>,
}

impl AsRawFd for Counted {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.seen.looks.fetch_add(1, Ordering::SeqCst);
        self.listener.as_raw_fd()
    }
}

impl Door for Counted {
    fn wait(&self, stop: &UnixStream) -> io::Result<()> {
        if self.seen.deaf.load(Ordering::SeqCst) {
            self.seen.refused.fetch_add(1, Ordering::SeqCst);
            return Err(io::Error::from_raw_os_error(libc::EAGAIN));
        }
        wait_for_someone(self, stop)
    }

    fn take(&self) -> io::Result<UnixStream> {
        self.seen.looks.fetch_add(1, Ordering::SeqCst);
        // The connection stays, so the listener goes on to say that somebody is
        // there. macOS closes it instead; this is the harder case.
        if self.seen.full.load(Ordering::SeqCst) {
            self.seen.refused.fetch_add(1, Ordering::SeqCst);
            return Err(io::Error::from_raw_os_error(libc::EMFILE));
        }
        let taken = self.listener.take();
        if matches!(&taken, Err(err) if err.kind() == io::ErrorKind::WouldBlock) {
            self.seen.in_vain.fetch_add(1, Ordering::SeqCst);
        }
        taken
    }
}

/// A folder with a short path, because the path of a socket has a small limit.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let folder = PathBuf::from(format!("/tmp/hg-accept-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn socket(&self) -> PathBuf {
        self.0.join("d.sock")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A state that reads and writes nothing outside the folder of the test.
fn state() -> Arc<DaemonState> {
    let mut state = DaemonState::new();
    state.rush_dirs = None;
    Arc::new(state)
}

/// The loop alone, with a listener that counts.
struct Loop {
    folder: Folder,
    seen: Arc<Seen>,
    state: Arc<DaemonState>,
    ended: mpsc::Receiver<()>,
}

impl Loop {
    fn start(tag: &str) -> Self {
        let folder = Folder::new(tag);
        let listener = UnixListener::bind(folder.socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (seen, state) = (Arc::<Seen>::default(), state());
        let door = Counted {
            listener,
            seen: Arc::clone(&seen),
        };
        let (end, ended) = mpsc::channel();
        let (loop_state, socket) = (Arc::clone(&state), folder.socket());
        let stop = state.stop_signal().unwrap();
        thread::spawn(move || {
            accept_loop(door, stop, loop_state, socket);
            let _ = end.send(());
        });
        Self {
            folder,
            seen,
            state,
            ended,
        }
    }

    /// The loop has met the error that stays.
    fn wait_until_refused(&self) {
        let end = Instant::now() + PATIENCE;
        while self.seen.refused.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < end,
                "it did not try to take the connection"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn stop(&self) {
        self.state.shutdown();
        self.ended.recv_timeout(PATIENCE).expect("the loop goes on");
    }
}

impl Drop for Loop {
    fn drop(&mut self) {
        self.state.shutdown();
    }
}

fn connect(socket: &Path) -> UnixStream {
    let stream = UnixStream::connect(socket).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    stream
}

/// Asks for something on this connection and reads the answer.
fn ask(mut stream: &UnixStream, request: &DaemonRequest) -> DaemonResponse {
    write_json_line(&mut stream.try_clone().unwrap(), request).unwrap();
    let mut answer = Vec::new();
    let mut byte = [0];
    while byte != *b"\n" {
        io::Read::read_exact(&mut stream, &mut byte).expect("no answer");
        answer.push(byte[0]);
    }
    serde_json::from_slice(&answer).unwrap()
}

fn assert_answered(stream: &UnixStream) {
    let answer = ask(stream, &DaemonRequest::Status);
    assert!(matches!(answer, DaemonResponse::Status { .. }));
}

#[test]
fn rustermd_does_not_look_for_connections_while_nobody_connects() {
    let running = Loop::start("idle");
    // It runs, and it goes back to its place after somebody was there.
    assert_answered(&connect(&running.folder.socket()));

    let before = running.seen.looks.load(Ordering::SeqCst);
    thread::sleep(WATCHED);
    let looks = running.seen.looks.load(Ordering::SeqCst) - before;
    // One, when it was not back yet at the first count.
    assert!(looks <= 1, "it looked {looks} times for nobody");
    running.stop();
}

/// It never looks in vain, so it is the connection that wakes it, and there is
/// no fixed time after which it looks.
#[test]
fn each_connection_wakes_rustermd() {
    let running = Loop::start("wakes");
    for _ in 0..20 {
        assert_answered(&connect(&running.folder.socket()));
    }
    // Many at once are all taken too.
    let many: Vec<UnixStream> = (0..20).map(|_| connect(&running.folder.socket())).collect();
    for stream in &many {
        assert_answered(stream);
    }
    let in_vain = running.seen.in_vain.load(Ordering::SeqCst);
    assert_eq!(in_vain, 0, "it looked while nobody was there");
    running.stop();
}

/// Each error that can stay: of `accept`, and of the wait before it.
const ERRORS: [(&str, fn(&Seen) -> &AtomicBool); 2] =
    [("full", |seen| &seen.full), ("deaf", |seen| &seen.deaf)];

#[test]
fn an_error_that_stays_does_not_keep_the_loop_busy() {
    for (name, error) in ERRORS {
        error_that_stays(name, error);
    }
}

fn error_that_stays(name: &str, error: fn(&Seen) -> &AtomicBool) {
    let running = Loop::start(name);
    error(&running.seen).store(true, Ordering::SeqCst);
    // The first one ends a wait that had begun before.
    let first = connect(&running.folder.socket());
    running.wait_until_refused();
    let second = connect(&running.folder.socket());

    let since = Instant::now();
    let before = running.seen.refused.load(Ordering::SeqCst);
    thread::sleep(WATCHED);
    let tries = running.seen.refused.load(Ordering::SeqCst) - before;
    // A busy Mac makes this more time and not more tries.
    let most = (since.elapsed().as_millis() / ACCEPT_PAUSE.as_millis()) as usize + 1;
    assert!(tries <= most, "{name}: {tries} tries, {most} are enough");

    // The error is over: those that waited are served, and the next one.
    error(&running.seen).store(false, Ordering::SeqCst);
    assert_answered(&first);
    assert_answered(&second);
    assert_answered(&connect(&running.folder.socket()));
    running.stop();
}

#[test]
fn a_stop_ends_the_loop_also_while_an_error_stays() {
    for (name, error) in ERRORS {
        let running = Loop::start(&format!("{name}-stop"));
        error(&running.seen).store(true, Ordering::SeqCst);
        let _waiting = connect(&running.folder.socket());
        running.wait_until_refused();
        running.stop();
    }
}

/// How a stop is asked for.
#[derive(Clone, Copy, Debug)]
enum Way {
    Server,
    State,
    Request,
    Drop,
}

/// Ends a server in this way, after `change` did something to its socket file.
fn stop_after(tag: &str, way: Way, change: impl FnOnce(&Path)) -> Folder {
    let folder = Folder::new(tag);
    let server = DaemonServer::start_with_state(folder.socket(), state()).unwrap();
    let stream = connect(&folder.socket());
    assert_answered(&stream);
    change(&folder.socket());
    let (end, ended) = mpsc::channel();
    thread::spawn(move || {
        match way {
            Way::Server => server.shutdown(),
            Way::State => server.state().shutdown(),
            Way::Request => {
                let answer = ask(&stream, &DaemonRequest::Shutdown);
                assert!(matches!(answer, DaemonResponse::ShutdownAck));
            }
            Way::Drop => {}
        }
        match way {
            Way::Drop => drop(server),
            _ => server.join(),
        }
        let _ = end.send(());
    });
    let ended = ended.recv_timeout(PATIENCE);
    assert!(ended.is_ok(), "{way:?}: the server goes on");
    folder
}

const WAYS: [Way; 4] = [Way::Server, Way::State, Way::Request, Way::Drop];

#[test]
fn a_stop_does_not_need_the_socket_file() {
    for way in WAYS {
        let folder = stop_after("gone", way, |socket| fs::remove_file(socket).unwrap());
        assert!(!folder.socket().exists());
    }
}

/// Another `rustermd` has the path by then. It hears nothing of the stop, and
/// can still be reached after it.
#[test]
fn a_stop_leaves_another_rustermd_alone() {
    for way in WAYS {
        let mut other = None;
        let folder = stop_after("other", way, |socket| {
            fs::remove_file(socket).unwrap();
            let listener = UnixListener::bind(socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            other = Some(listener);
        });
        let other = other.unwrap();
        assert!(other.accept().is_err(), "{way:?}: the other one was called");
        let reached = UnixStream::connect(folder.socket()).and_then(|_| other.accept());
        assert!(reached.is_ok(), "{way:?}: its socket file is gone");
    }
}

/// The stop came before the loop could hear it.
#[test]
fn a_server_of_a_state_that_has_stopped_ends_by_itself() {
    let folder = Folder::new("late");
    let state = state();
    state.shutdown();
    let server = DaemonServer::start_with_state(folder.socket(), state).unwrap();
    let (end, ended) = mpsc::channel();
    thread::spawn(move || {
        server.join();
        let _ = end.send(());
    });
    ended.recv_timeout(PATIENCE).expect("the server goes on");
    assert!(!folder.socket().exists());
}
