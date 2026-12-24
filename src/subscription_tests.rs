//! The first answer to a subscription (#322), with a stand-in for `rustermd`
//! that is silent, slow or breaks off. Every wait here has an end: a test like
//! this once hung for ever.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{channel, Receiver};

use super::*;
use crate::daemon_client::requests_of_this_thread;

const OK: &[u8] = b"{\"kind\":\"ok\"}\n";
/// The limit where it is reached.
const SHORT: Duration = Duration::from_millis(400);
/// The limit where the "ok" is in time and the news are not.
const LONGER: Duration = Duration::from_secs(2);
/// Much longer than anything here takes, also on a busy Mac.
const PATIENCE: Duration = Duration::from_secs(20);
const PID: u32 = 42;

/// Answers each greeting. What a subscription gets is up to the test.
struct StandIn {
    path: PathBuf,
    subscribed: Arc<AtomicUsize>,
    greeted: Arc<AtomicUsize>,
    pid: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl StandIn {
    /// `answer` gets the number of the subscription, from 0, and its
    /// connection, which ends when `answer` returns.
    fn start(answer: impl Fn(usize, &mut UnixStream) + Send + Sync + 'static) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("/tmp/rt-sub-{}-{n}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let standin = Self {
            path,
            subscribed: Arc::default(),
            greeted: Arc::default(),
            pid: Arc::new(AtomicU64::new(PID.into())),
            stop: Arc::default(),
        };
        let (subscribed, greeted) = (
            Arc::clone(&standin.subscribed),
            Arc::clone(&standin.greeted),
        );
        let (pid, stop) = (Arc::clone(&standin.pid), Arc::clone(&standin.stop));
        let answer = Arc::new(answer);
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let (subscribed, greeted) = (Arc::clone(&subscribed), Arc::clone(&greeted));
                let (pid, answer) = (Arc::clone(&pid), Arc::clone(&answer));
                thread::spawn(move || {
                    stream.set_read_timeout(Some(PATIENCE)).unwrap();
                    let requests = BufReader::new(stream.try_clone().unwrap());
                    for line in requests.lines().map_while(Result::ok) {
                        if line.contains("\"subscribe\"") {
                            let number = subscribed.fetch_add(1, Ordering::AcqRel);
                            answer(number, &mut stream);
                            let _ = stream.shutdown(Shutdown::Both);
                            return;
                        }
                        greeted.fetch_add(1, Ordering::AcqRel);
                        let hello = serde_json::json!({"kind": "hello",
                            "protocol_version": DAEMON_PROTOCOL_VERSION,
                            "daemon_pid": pid.load(Ordering::Acquire),
                            "uptime_secs": 1, "session_count": 0});
                        if writeln!(stream, "{hello}").is_err() {
                            return;
                        }
                    }
                });
            }
        });
        standin
    }

    fn client(&self) -> Arc<DaemonClient> {
        Arc::new(DaemonClient::connect(&self.path).unwrap())
    }

    fn subscribed(&self) -> usize {
        self.subscribed.load(Ordering::Acquire)
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Waits until the client closes, or for as long as a test may take.
fn silent(stream: &mut UnixStream) {
    let _ = stream.read(&mut [0; 16]);
}

fn wake(id: SessionId) -> Vec<u8> {
    let mut line = serde_json::to_vec(&DaemonPush::Wake { session_id: id }).unwrap();
    line.push(b'\n');
    line
}

/// What `act` returns, or a failed test when it takes too long. The thread of
/// the test never waits in the code under test.
fn in_time<T: Send + 'static>(limit: Duration, act: impl FnOnce() -> T + Send + 'static) -> T {
    let (tell, told) = channel();
    thread::spawn(move || {
        let _ = tell.send(act());
    });
    told.recv_timeout(limit)
        .unwrap_or_else(|_| panic!("no end within {limit:?}"))
}

/// Subscribes, and says how long that took.
fn opens(path: &Path, limit: Duration) -> (io::Result<Subscription>, Duration) {
    let client = DaemonClient::connect(path).unwrap();
    in_time(PATIENCE, move || {
        let start = Instant::now();
        let opened = client.open_subscription_within(limit);
        (opened, start.elapsed())
    })
}

/// The messages of a subscription, and at its end what `hear` said.
fn hears(mut subscription: Subscription) -> Receiver<Result<DaemonPush, bool>> {
    let (tell, told) = channel();
    thread::spawn(move || {
        let push = tell.clone();
        let ended = subscription.hear(&move |message| {
            let _ = push.send(Ok(message));
        });
        let _ = tell.send(Err(ended));
    });
    told
}

fn next_wake(told: &Receiver<Result<DaemonPush, bool>>) -> SessionId {
    match told.recv_timeout(PATIENCE).expect("a message in time") {
        Ok(DaemonPush::Wake { session_id }) => session_id,
        other => panic!("not a wake: {other:?}"),
    }
}

fn is_late(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "timeout: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// The limit that the app uses.
#[test]
fn a_subscription_without_an_answer_ends_with_an_error_after_the_limit() {
    let standin = StandIn::start(|_, stream| silent(stream));
    let client = standin.client();
    let (error, took) = in_time(CLIENT_IO_TIMEOUT + PATIENCE / 4, move || {
        let start = Instant::now();
        (client.open_subscription().err(), start.elapsed())
    });
    let error = error.expect("an error");
    assert!(is_late(&error), "{error:?}");
    assert!(took > CLIENT_IO_TIMEOUT / 2, "{took:?}");
}

#[test]
fn an_answer_in_pieces_does_not_start_the_limit_again() {
    let standin = StandIn::start(|_, stream| {
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end && stream.write_all(b" ").is_ok() {
            thread::sleep(SHORT / 8);
        }
    });
    let (opened, took) = opens(&standin.path, SHORT);
    let error = opened.err().expect("an error");
    assert!(is_late(&error), "{error:?}");
    assert!(took >= SHORT, "{took:?}");
}

#[test]
fn an_answer_in_pieces_within_the_limit_is_taken() {
    let standin = StandIn::start(|_, stream| {
        for piece in [&OK[..5], &OK[5..OK.len() - 1], &OK[OK.len() - 1..]] {
            stream.write_all(piece).unwrap();
            thread::sleep(Duration::from_millis(20));
        }
        stream.write_all(&wake(7)).unwrap();
        silent(stream);
    });
    // Twenty times the pauses, so that a busy Mac does not decide it.
    let opened = opens(&standin.path, PATIENCE / 2).0;
    assert_eq!(next_wake(&hears(opened.unwrap())), 7);
}

#[test]
fn news_later_than_the_limit_still_arrive() {
    let standin = StandIn::start(|_, stream| {
        stream.write_all(OK).unwrap();
        for id in 1..=2 {
            thread::sleep(LONGER * 5 / 4);
            stream.write_all(&wake(id)).unwrap();
        }
        silent(stream);
    });
    let subscription = opens(&standin.path, LONGER).0.unwrap();
    // The window keeps a copy of the connection, to end it.
    let copy = subscription.stream().unwrap();
    assert_eq!(copy.read_timeout().unwrap(), None);
    let told = hears(subscription);
    assert_eq!((next_wake(&told), next_wake(&told)), (1, 2));
    copy.shutdown(Shutdown::Both).unwrap();
    assert!(matches!(told.recv_timeout(PATIENCE), Ok(Err(false))));
}

/// Then all of it is read at once.
#[test]
fn news_that_come_together_with_the_ok_are_heard() {
    let standin = StandIn::start(|_, stream| {
        let half = wake(2);
        let all = [OK, &wake(1), &half[..9]].concat();
        stream.write_all(&all).unwrap();
        thread::sleep(LONGER * 5 / 4);
        stream.write_all(&half[9..]).unwrap();
        silent(stream);
    });
    let told = hears(opens(&standin.path, LONGER).0.unwrap());
    assert_eq!((next_wake(&told), next_wake(&told)), (1, 2));
}

/// macOS refuses to change the limit of a connection whose other end is gone.
#[test]
fn an_end_right_after_the_ok_is_heard_as_the_end() {
    for _ in 0..20 {
        let standin = StandIn::start(|_, stream| {
            let mut all = OK.to_vec();
            all.extend(serde_json::to_vec(&DaemonPush::Shutdown).unwrap());
            all.push(b'\n');
            stream.write_all(&all).unwrap();
        });
        let told = hears(opens(&standin.path, PATIENCE / 2).0.unwrap());
        let message = told.recv_timeout(PATIENCE);
        assert!(
            matches!(message, Ok(Ok(DaemonPush::Shutdown))),
            "{message:?}"
        );
        assert!(matches!(told.recv_timeout(PATIENCE), Ok(Err(true))));
    }
}

#[test]
fn a_connection_that_ends_without_an_answer_is_an_error_at_once() {
    for start in [&b""[..], &OK[..5]] {
        let standin = StandIn::start(move |_, stream| stream.write_all(start).unwrap());
        let client = standin.client();
        // With a limit that would fail this test.
        let opened = in_time(PATIENCE / 2, move || {
            client.open_subscription_within(PATIENCE)
        });
        let error = opened.err().expect("an error");
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{error:?}");
    }
}

/// A window on the stand-in, with the numbers of the wakes it heard.
struct Window {
    listener: Listener,
    readers: Arc<Readers>,
    wakes: Receiver<SessionId>,
}

fn window(standin: &StandIn, pid: Option<u32>, limit: Duration) -> Window {
    let client = standin.client();
    let readers = Readers::start(&client, || {}, |_| {}).unwrap();
    let (tell, wakes) = channel();
    let (of, before) = (Arc::clone(&readers), standin.subscribed());
    let (listener, asked) = in_time(PATIENCE / 2, move || {
        let started = Listener::start_within(&client, &of, pid, limit, move |message| {
            if let DaemonPush::Wake { session_id } = message {
                let _ = tell.send(session_id);
            }
        });
        (started.unwrap(), requests_of_this_thread())
    });
    assert_eq!(before, 0, "one window for each stand-in");
    assert_eq!(asked, [] as [String; 0], "the thread of the window asked");
    Window {
        listener,
        readers,
        wakes,
    }
}

#[test]
fn the_start_does_not_wait_and_a_silent_subscription_is_opened_again() {
    let times = Arc::<Mutex<Vec<Instant>>>::default();
    let seen = Arc::clone(&times);
    let standin = StandIn::start(move |number, stream| {
        lock(&seen).push(Instant::now());
        if number > 1 {
            stream.write_all(&[OK, &wake(5)].concat()).unwrap();
        }
        silent(stream);
    });
    let window = window(&standin, Some(PID), SHORT);
    assert_eq!(window.wakes.recv_timeout(PATIENCE), Ok(5));
    let times = lock(&times);
    assert!(times.len() > 2);
    for pair in times.windows(2) {
        let pause = pair[1] - pair[0];
        // Less than the limit and the pause: the stand-in may look late.
        assert!(pause > LATER / 2, "{pause:?}");
    }
    assert!(!window.readers.lost());
}

#[test]
fn a_subscription_that_ends_right_after_its_ok_is_not_opened_without_rest() {
    let standin = StandIn::start(|_, stream| {
        let _ = stream.write_all(OK);
    });
    let start = Instant::now();
    let window = window(&standin, Some(PID), SHORT);
    until("a second try", || standin.subscribed() > 1);
    thread::sleep(Duration::from_millis(1500));
    let most = 2 + start.elapsed().as_secs() as usize;
    assert!(standin.subscribed() <= most, "{}", standin.subscribed());
    drop(window.listener);
}

/// Its tabs have the same numbers as those of the one before.
#[test]
fn another_rustermd_is_never_subscribed_to() {
    let standin = StandIn::start(|_, stream| {
        let _ = stream.write_all(OK);
        silent(stream);
    });
    standin.pid.store(43, Ordering::Release);
    let window = window(&standin, Some(PID), SHORT);
    until("the end", || window.readers.lost());
    assert_eq!(standin.subscribed(), 0);
}

/// The window could not ask for the process at its start.
#[test]
fn without_a_known_process_the_first_one_that_answers_counts() {
    let standin = StandIn::start(|_, stream| {
        let _ = stream.write_all(&[OK, &wake(1)].concat());
        silent(stream);
    });
    let window = window(&standin, None, PATIENCE);
    assert_eq!(window.wakes.recv_timeout(PATIENCE), Ok(1));
    standin.pid.store(43, Ordering::Release);
    let connection = lock(&window.listener.0.now).0.take();
    let _ = connection.expect("a subscription").shutdown(Shutdown::Both);
    until("the end", || window.readers.lost());
    assert_eq!(standin.subscribed(), 1);
}

#[test]
fn a_window_that_ends_meanwhile_does_not_try_again() {
    let standin = StandIn::start(|_, stream| silent(stream));
    let window = window(&standin, Some(PID), SHORT);
    until("the first try", || standin.subscribed() == 1);
    drop(window.listener);
    let greeted = standin.greeted.load(Ordering::Acquire);
    thread::sleep(SHORT + LATER * 2);
    assert_eq!(standin.subscribed(), 1);
    assert_eq!(standin.greeted.load(Ordering::Acquire), greeted);
}
