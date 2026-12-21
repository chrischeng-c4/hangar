"""The whole update, in the sandbox of sandbox.sb, started by
scripts/try-rename.sh:

    move_trial.py <root> <version> <old program> <old window> <out> \\
        <new program> <new window and move> <the same as a release build>

The old rush daemons are beside the new program, as rush-<version>.

A real old app with 40 tabs is moved by the real code, ended at each stop
point and started again. `trial.py` has the parts for the old app."""

import concurrent.futures
import ctypes
import json
import os
import re
import signal
import subprocess
import sys
import threading
import time
import traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import trial  # noqa: E402

NEW, MOVE, RELEASE = sys.argv[6:9]
NEW_DATA = "home/Library/Application Support/rusterm"
STEPS = ("copy_file", "check", "confirm", "copy_profiles", "set_aside",
         "last_check", "stop_send", "stop_wait", "stop_rush", "commit")
STOPPED = 70
# The exit code of a test that failed: the move ended on another screen.
NOT_MOVED = 101
PROFILE = "0123456789abcdef0123456789abcdef"
# What a user has in the home folder. The move changes none of it.
SETTINGS = {
    ".zshrc": "alias h=hangar\n",
    ".claude.json": "{\"mcpServers\":{\"hangar\":{}}}\n",
    ".claude/settings.json": "{\"hooks\":{}}\n",
    ".claude/CLAUDE.md": "Use hangar tab list.\n",
    ".codex/config.toml": "[mcp_servers.hangar]\ncommand = \"hangar\"\n",
}
RUSHES = ("protocol-1", "0.3.2", "0.3.3", "0.7.0")
AT_ONCE = 4
# A case has 40 tabs and up to 5 more, on one side of the move at a time.
CASE_TERMINALS = 50
# The whole Mac shares one limit. This many stay free for its user.
FREE_TERMINALS = 150
lock = threading.Lock()
room = threading.Lock()
reserved = 0
free_at_start = 0


def free_terminals():
    """How many terminals this Mac can still open."""
    most, size = ctypes.c_int(), ctypes.c_size_t(4)
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.sysctlbyname(b"kern.tty.ptmx_max", ctypes.byref(most),
                         ctypes.byref(size), None, ctypes.c_size_t(0)):
        sys.exit("the limit of terminals cannot be read")
    used = sum(bool(re.fullmatch(r"ttys\d{3,}", n)) for n in os.listdir("/dev"))
    return most.value - used


def take_room():
    """Waits until this case leaves enough terminals to the user. A case that
    runs counts whole, also when it has not opened its tabs yet."""
    global reserved
    end = time.monotonic() + 120
    while True:
        with room:
            planned = free_at_start - reserved
            if min(planned, free_terminals()) - CASE_TERMINALS >= FREE_TERMINALS:
                reserved += CASE_TERMINALS
                return
        check(time.monotonic() < end, "too few free terminals on this Mac")
        time.sleep(0.5)


def give_room():
    global reserved
    with room:
        reserved -= CASE_TERMINALS


class Wrong(Exception):
    pass


def check(true, *words):
    if not true:
        raise Wrong(" ".join(str(w) for w in words))


def read(path):
    try:
        with open(path, "rb") as file:
            return file.read()
    except FileNotFoundError:
        return None


class Case:
    def __init__(self, name, saving="1", background=None):
        self.path = trial.make_case(name)
        self.note = None
        os.makedirs(self.path + "/home/.standin")
        # Each claude writes its transcript when its tab ends.
        with open(self.path + "/home/.standin/save_on_hangup", "w") as file:
            file.write(saving)
        for setting, text in SETTINGS.items():
            path = f"{self.path}/home/{setting}"
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as file:
                file.write(text)
        # Files that the old app wrote after a move began.
        self.written = []
        # Empty tabs that the old app opened by itself in the meantime.
        self.extra = 0
        if background:
            os.makedirs(self.path + "/home/.standin/background")
            with open(f"{self.path}/home/.standin/background/{background}", "w"):
                pass
        self.old = self.path + "/" + trial.FILE
        self.new = f"{self.path}/{NEW_DATA}/workspaces.json"
        self.daemon = trial.start_daemon(self.path)
        self.rustermd = None
        trial.run_window(self.path)
        self.before = read(self.old)
        self.seen = len(trial.starts(self.path))
        check(self.seen == 30, "the old window opened", self.seen, "claudes")

    def aside(self):
        return self.old + ".moved-to-rusterm"

    def run(self, action, stop=None, seconds=12, program=MOVE,
            codes=(0, STOPPED)):
        env = dict(trial.environment(self.path), TRIAL_ACTION=action,
                   TRIAL_SECONDS=str(seconds),
                   RUSTERM_PTY_SOCKET=self.path + "/n.sock",
                   RUSTERM_SOCKET=self.path + "/nc.sock")
        if stop:
            env["RUSTERM_TRIAL_STOP"] = stop
        done = subprocess.run(
            [program, "trial_move", "--exact", "--ignored", "--nocapture"],
            env=env, cwd=self.path, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180)
        with open(self.path + "/move.log", "ab") as log:
            log.write(f"--- {action} {stop}\n".encode() + done.stdout)
        if done.returncode not in codes:
            raise Wrong(action, done.stdout.decode()[-1500:])
        return done.returncode

    def old_bytes_are_kept(self):
        check(self.before in (read(self.old), read(self.aside())),
              "the old file is gone or changed")

    def all_tabs_run(self):
        """Before the stop is sent, nothing of the old app has ended."""
        check(self.daemon.poll() is None, "the old background program ended")
        check(len(claudes(self.path)) == 30,
              "claudes left:", len(claudes(self.path)))

    def open_old_app(self):
        """0.6.2 is opened and closed again. Without its background program it
        starts one, with one empty tab, and never resumes a conversation."""
        starts = len(trial.starts(self.path))
        in_place = read(self.old) == self.before
        if self.daemon.poll() is not None:
            self.daemon = trial.start_daemon(self.path)
            self.extra += 1
        trial.run_window(self.path)
        typed = trial.starts(self.path)[starts:]
        check(not typed, "the old app resumed", len(typed), "conversations")
        if in_place:
            self.old_app_saved()
        check(self.before in (read(self.old), read(self.aside())),
              "the set-aside file changed")
        if read(self.old) not in (None, self.before):
            self.written.append(read(self.old))

    def old_app_saved(self):
        """An old app that finds its file in place writes it again."""
        self.compare(self.saved("before.json", self.before), self.old)
        self.before = read(self.old)

    def nothing_is_lost(self):
        """No file of the old app was overwritten, and none of the user."""
        kept = {read(os.path.join(base, name))
                for folder in (os.path.dirname(self.old),
                               f"{self.path}/{NEW_DATA}")
                for base, _, names in os.walk(folder) for name in names
                if os.path.isfile(os.path.join(base, name))}
        check(all(text in kept for text in self.written),
              "a file that the old app wrote is gone")
        for setting, text in SETTINGS.items():
            check(read(f"{self.path}/home/{setting}") == text.encode(),
                  "the move changed", setting)

    def only_extra_tabs(self, said):
        """Whether the differences are the empty tabs of the old app, each at
        the end of its workspace."""
        new = [line for line in said.splitlines() if line.strip()]
        ends = {str(w["tabs"][-1 - n].get("tab_id"))
                for w in json.loads(read(self.new))["workspaces"]
                for n in range(min(self.extra, len(w["tabs"])))
                if not w["tabs"][-1 - n].get("claude_session_id")}
        return len(new) == self.extra and all(
            " has a new tab " in line and line.split()[-1] in ends
            for line in new)

    def compare(self, before, after, *more):
        done = subprocess.run(
            [trial.PYTHON, "-I", "-B", trial.HERE + "/compare.py", before,
             after, *more], capture_output=True, text=True)
        if done.returncode == 1 and self.extra and after == self.new:
            check(self.only_extra_tabs(done.stdout), "compare:", done.stdout)
            return
        check(done.returncode == 0, "compare:", done.stdout, done.stderr)
        check(not self.extra or after != self.new,
              "the empty tab of the old app is not in the new file")

    def saved(self, name, data):
        path = f"{self.path}/{name}"
        with open(path, "wb") as file:
            file.write(data)
        return path

    def chains(self):
        """Saved ids that went on under another id, from the transcripts."""
        found = {}
        for base, _, names in os.walk(self.path + "/home/.claude/projects"):
            for name in names:
                for line in read(os.path.join(base, name)).splitlines():
                    record = json.loads(line)
                    if record.get("type") == "continued-in":
                        found[record["sessionId"]] = record["continuedInSessionId"]
        return found

    def moved(self, held=()):
        """The file is moved, and the new window resumes each conversation,
        but not the one that is `held`, under any of its ids, by a process in
        the background."""
        check(self.daemon.poll() is not None, "the old program still runs")
        self.old_bytes_are_kept()
        before = self.saved("before.json", self.before)
        chains = self.saved("chains.json", json.dumps(self.chains()).encode())
        self.compare(before, self.new, "--chains", chains)
        log = open(self.path + "/rustermd.log", "ab")
        self.rustermd = subprocess.Popen(
            [NEW, "daemon", "serve", "--socket", self.path + "/n.sock"],
            env=dict(trial.environment(self.path)), cwd=self.path,
            stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        trial.started.append(self.rustermd)
        trial.wait_for("rustermd", lambda: os.path.exists(self.path + "/n.sock"))
        ids = sorted({t["claude_session_id"]
                      for w in json.loads(self.before)["workspaces"]
                      for t in w["tabs"] if t.get("claude_session_id")}
                     - set(held))
        self.run("window")
        after = trial.starts(self.path)[self.seen:]
        check(after, "the new window resumed nothing")
        self.compare(
            before, self.new,
            "--starts", self.saved("after.log", json.dumps(after).encode()),
            "--resumed", self.saved("ids.json", json.dumps(ids).encode()),
            "--chains", chains)
        check(len(after) == 30 - bool(held), len(after), "claudes were started")
        self.nothing_is_lost()

    def stop_rustermd(self):
        self.rustermd.terminate()
        self.rustermd.wait(timeout=30)
        trial.wait_for("end of the new claudes", lambda: not claudes(self.path))


def claudes(case):
    folder = case + "/home/.claude/sessions"
    return [name for name in os.listdir(folder)
            if trial.alive(int(name.split(".")[0]))]


def whole(name):
    case = Case(name)
    case.run("move")
    case.moved()


def before_the_stop(step, edge):
    return (STEPS + ("restore",)).index(step) < STEPS.index("stop_send") or (
        (step, edge) == ("stop_send", "before"))


def stopped_at(case, step, edge):
    code = case.run("move", f"{step}:{edge}")
    check(code == STOPPED, "the move did not stop at", step, edge)
    case.old_bytes_are_kept()
    if before_the_stop(step, edge):
        case.all_tabs_run()


def interrupted(name, step, edge):
    case = Case(name)
    stopped_at(case, step, edge)
    case.run("move")
    case.moved()


def cut(case, action, point, kill):
    """Ends `action` at `point`: by its own exit, or with SIGKILL from outside
    while it stands there."""
    if not kill:
        check(case.run(action, point) == STOPPED, "no stop at", point)
        return
    env = dict(trial.environment(case.path), TRIAL_ACTION=action,
               RUSTERM_TRIAL_STOP=f"{point}:hold",
               RUSTERM_PTY_SOCKET=case.path + "/n.sock",
               RUSTERM_SOCKET=case.path + "/nc.sock")
    with open(case.path + "/held.log", "wb") as log:
        mover = subprocess.Popen(
            [MOVE, "trial_move", "--exact", "--ignored", "--nocapture"],
            env=env, cwd=case.path, stdin=subprocess.DEVNULL, stdout=log,
            stderr=log)
    trial.started.append(mover)
    trial.wait_for(f"hold at {point}", lambda:
                   f"held at {point}:hold".encode()
                   in read(case.path + "/held.log"), 60)
    mover.kill()
    check(mover.wait(timeout=30) == -signal.SIGKILL, "the move ended by itself")


def killed(name, step, edge):
    """The same as `interrupted`, with SIGKILL."""
    case = Case(name)
    cut(case, "move", f"{step}:{edge}", True)
    case.old_bytes_are_kept()
    if before_the_stop(step, edge):
        case.all_tabs_run()
    case.run("move")
    case.moved()


def old_app_opened(name, step, edge):
    """0.6.2 is opened after the interruption, and closed again."""
    case = Case(name)
    stopped_at(case, step, edge)
    case.open_old_app()
    case.run("move")
    case.moved()


def second_round(name, step):
    """0.6.2 was opened after its tabs had been stopped, and the round that
    moves its new tab is interrupted too."""
    case = Case(name)
    stopped_at(case, "stop_wait", "after")
    case.open_old_app()
    check(case.run("move", f"{step}:before") == STOPPED, "no stop at", step)
    case.run("move")
    case.moved()


def restored(name, edge, kill=False):
    """The next start puts the old file back, and is interrupted there. Then
    0.6.2 is opened."""
    case = Case(name)
    stopped_at(case, "set_aside", "after")
    cut(case, "move", f"restore:{edge}", kill)
    case.old_bytes_are_kept()
    case.all_tabs_run()
    case.open_old_app()
    case.run("move")
    case.moved()


def old_app_stays_open(name):
    """0.6.2 is open while Rusterm starts: nothing is stopped or changed."""
    case = Case(name)
    window = subprocess.Popen(
        [trial.WINDOW, "record_window", "--exact", "--nocapture"],
        env=trial.environment(case.path), cwd=case.path,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL)
    trial.started.append(window)
    trial.wait_for("window", lambda: os.path.exists(case.path + "/c.sock"))
    # The old app that is open saves its own file, which `old_app_saved`
    # compares below.
    not_moved(case, "Found { tabs: 31, window: Open", may_write=(case.old,))
    check(window.poll() is None, "the old window closed too early")
    check(window.wait(timeout=60) == 0, "the old window failed")
    case.old_app_saved()
    case.run("move")
    case.moved()


def profile(name, stop=None):
    """A file of a build from `main`, with a profile that has a folder."""
    case = Case(name)
    document = json.loads(case.before)
    folder = case.path + "/work/w1"
    os.makedirs(folder, exist_ok=True)
    document.update(version=2, profile_index=0, inactive=[{
        "profile": {"id": PROFILE, "name": "Work", "features": {},
                    "compact": False, "source": "oauth", "configured": True},
        "selected": 0,
        "workspaces": [{"name": "w", "folder": folder, "selected": 0, "tabs": [
            {"tab_id": "11111111-0000-4000-8000-000000000099",
             "folder": folder, "auth_source": "oauth"}]}]}])
    case.before = json.dumps(document, indent=2).encode()
    with open(case.old, "wb") as file:
        file.write(case.before)
    files = {"claude/settings.json": b"{}",
             "claude/projects/w/a.jsonl": b"{\"type\":\"user\"}\n"}
    old, new = (f"{case.path}/home/.{app}/profiles/{PROFILE}"
                for app in ("hangar", "rusterm"))
    for file_name, text in files.items():
        os.makedirs(os.path.dirname(f"{old}/{file_name}"), exist_ok=True)
        with open(f"{old}/{file_name}", "wb") as file:
            file.write(text)
    if stop:
        stopped_at(case, "copy_profiles", stop)
    case.run("move")
    check("sign_in_again: true" in read(case.path + "/move.log").decode(),
          "the result does not say to sign in again")
    for file_name, text in files.items():
        for place in (old, new):
            check(read(f"{place}/{file_name}") == text,
                  "a file of the profile is missing:", place, file_name)
    case.moved()


def release(name):
    """A release build has no stop points: the variable does nothing."""
    case = Case(name)
    code = case.run("move", "check:before", program=RELEASE)
    check(code == 0, "a release build stopped")
    case.moved()


def slow(name):
    """Each claude needs five seconds to save after its terminal is gone."""
    case = Case(name, saving="5")
    case.run("move")
    case.moved()


def not_moved(case, screen, may_write=()):
    """This start changes nothing, and ends no tab. The files in `may_write`
    are written by somebody else meanwhile."""
    folders = [f"{case.path}/{NEW_DATA}", os.path.dirname(case.old)]

    def files():
        return {path: read(path) for folder in folders
                for base, _, names in os.walk(folder)
                for path in (os.path.join(base, n) for n in names)
                if os.path.isfile(path)}
    before, running = files(), claudes(case.path)
    case.run("move", codes=(NOT_MOVED,))
    said = read(case.path + "/move.log").decode().rsplit("--- move", 1)[1]
    check(f"screen: {screen}" in said, "another screen:", said[-600:])
    after = files()
    changed = [p for p in set(before) | set(after)
               if before.get(p) != after.get(p) and not p.endswith(".lock")
               and not (p in may_write and p in after)]
    check(not changed, "files changed:", changed)
    check(claudes(case.path) == running and len(running) == 30,
          "a claude ended")


def silent(name):
    """The old background program does not answer."""
    case = Case(name)
    case.daemon.send_signal(signal.SIGSTOP)
    try:
        not_moved(case, "CannotReach")
    finally:
        case.daemon.send_signal(signal.SIGCONT)
    case.run("move")
    case.moved()


def damaged(name):
    """move.json cannot be read in the middle of a move."""
    case = Case(name)
    check(case.run("move", "last_check:before") == STOPPED, "no stop")
    state = f"{case.path}/{NEW_DATA}/move.json"
    good = read(state)
    with open(state, "wb") as file:
        file.write(good[:len(good) // 2])
    not_moved(case, "FailedAfter")
    with open(state, "wb") as file:
        file.write(good)
    case.run("move")
    case.moved()


def lost(name):
    """The file that was set aside is gone: the copy takes its place."""
    case = Case(name)
    check(case.run("move", "set_aside:after") == STOPPED, "no stop")
    os.remove(case.aside())
    case.run("move")
    case.moved()


def old_rush(name, version, stop=None):
    """The rush daemon of the old app is stopped, and its records stay. One of
    protocol 1 cannot say who uses it: while any Claude service runs on this
    Mac, also outside of the trial, it is left running, and the result says so.
    """
    case = Case(name)
    folder = case.path + "/home/Library/Application Support/hangar/rush"
    os.makedirs(folder, mode=0o700)
    with open(case.path + "/rush.log", "ab") as log:
        rush = subprocess.Popen(
            [f"{os.path.dirname(NEW)}/rush-{version}", "--daemon", "--dir",
             folder], env=trial.environment(case.path), cwd=case.path,
            stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    trial.started.append(rush)
    trial.wait_for("rush", lambda: os.path.exists(folder + "/rpc.sock"))
    if stop:
        check(case.run("move", stop) == STOPPED, "no stop at", stop)
    case.run("move")
    said = read(case.path + "/move.log").decode()
    # The records of protocol 2 are in a folder of their own.
    source = folder if version == "protocol-1" else folder + "/state"
    check(f'rush_source: Some("{source}")' in said,
          "the result does not name the records:", said[-600:])
    if "rush_left: None" in said:
        check(rush.poll() is not None, "the old rush daemon still runs")
    else:
        check(version == "protocol-1"
              and "a background conversation of Claude may still use it" in said,
              "the old rush daemon was left:", said[-600:])
        check(rush.poll() is None, "a daemon that was left has ended")
        case.note = "the old rush daemon was left running, as the result says"
    case.moved()
    return case.note


IN_BACKGROUND = "22222222-0000-4000-8000-000000000017"


def background(name, ends):
    """A conversation that goes on without a terminal: its process gets no
    signal, and it is resumed only when that process has ended by itself."""
    case = Case(name, background=IN_BACKGROUND)
    job = case.chains()[IN_BACKGROUND]
    folder = case.path + "/home/.claude/sessions"
    pid = next(p["pid"] for p in (json.loads(read(f"{folder}/{n}"))
                                  for n in os.listdir(folder))
               if p["sessionId"] == job)
    case.run("move")
    check(trial.alive(pid), "the background conversation was ended")
    if ends:
        os.kill(pid, signal.SIGKILL)
        trial.wait_for("its end", lambda: not trial.alive(pid))
    case.moved(held=() if ends else (IN_BACKGROUND, job))
    check(ends or trial.alive(pid), "the background conversation was ended")


def sandboxed_agent(name):
    """A command of an agent that may not write to ~/Library, and so reaches no
    daemon, still runs. The sandbox of the trial forbids the same."""
    folder = trial.make_case(name)
    forbidden = "/Library/Application Support/rusterm-trial/rush"
    env = dict(trial.environment(folder), RUSH_DAEMON_DIR=forbidden,
               RUSTERM_SESSION_ID="1", RUSTERM_SOCKET=folder + "/none.sock")
    done = subprocess.run(
        [os.path.dirname(NEW) + "/rush-0.7.1", "--agent-prefix", "echo it ran"],
        env=env, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True,
        text=True, timeout=60)
    check(done.returncode == 0 and "it ran" in done.stdout,
          "the command did not run:", done.returncode, done.stdout, done.stderr)
    check(not os.path.exists(forbidden), "the sandbox let it write")
    return "the command runs without a daemon, so without gate and telemetry"


def later(name, stop=None, kill=False):
    """"Start without them", and the move later."""
    case = Case(name)
    case.run("without")
    check(read(case.new) is not None, "Rusterm has no file")
    check(case.daemon.poll() is None and len(claudes(case.path)) == 30,
          "starting without them ended a tab")
    if stop:
        cut(case, "again", stop, kill)
        check(os.path.exists(case.new) == stop.endswith("before"),
              "the file of Rusterm is in the wrong place")
    if os.path.exists(case.new):
        case.run("again")
    case.run("move")
    case.moved()


def way_back(name, stop=None, kill=False):
    """The move, the way back, a use of 0.6.2, and the move again."""
    case = Case(name)
    case.run("move")
    case.moved()
    case.stop_rustermd()
    if stop:
        cut(case, "back", stop, kill)
    # The last stop point is after the whole way back.
    if stop == "move_back:after":
        check(not os.path.exists(case.aside()), "the way back did not end")
    else:
        case.run("back")
    check(read(case.old) is not None, "the old file is not back")
    case.compare(case.saved("before.json", case.before), case.old)
    first = len(trial.starts(case.path))
    case.daemon = trial.start_daemon(case.path)
    trial.run_window(case.path)
    typed = trial.starts(case.path)[first:]
    check(len(typed) == 30, "0.6.2 resumed", len(typed))
    check(not any(s["open"] for s in typed), "resumed while it was open")
    case.before = read(case.old)
    case.seen = len(trial.starts(case.path))
    check(not os.path.exists(case.new), "Rusterm's file is still in place")
    case.run("move")
    case.moved()


def programs(name):
    """Tabs that ignore the hangup end, a job in the background does not."""
    case = Case(name)
    pids, _, _ = trial.ready_programs(case.path, [
        "ignores_sighup", "foreground_job_ignores_sighup", "background_job",
        "background_job_ignores_sighup", "own_session_no_terminal"])
    case.run("move")
    lives = {n for n, pid in pids.items() if trial.alive(pid)}
    check(lives == {"background_job", "background_job_ignores_sighup",
                    "own_session_no_terminal"}, "alive after the move:", lives)
    before = json.loads(case.before)
    tabs = {t["tab_id"] for w in before["workspaces"] for t in w["tabs"]}
    after = json.loads(read(case.new))
    # A tab that only the background program knew has no id of its own yet.
    now = [t.get("tab_id") for w in after["workspaces"] for t in w["tabs"]]
    check(tabs <= set(now), "a tab is lost")
    check(len(now) == len(tabs) + 5, len(now), "tabs after the move")


def cases():
    yield "whole", whole, ()
    yield "programs", programs, ()
    for step in STEPS:
        for edge in ("before", "after"):
            yield f"{step}-{edge}", interrupted, (step, edge)
            yield f"killed-{step}-{edge}", killed, (step, edge)
    for step in ("check", "confirm", "last_check", "stop_send", "stop_wait"):
        yield f"second-{step}", second_round, (step,)
    for edge in ("before", "after"):
        yield f"restored-{edge}", restored, (edge,)
        yield f"killed-restore-{edge}", restored, (edge, True)
    yield "open", old_app_stays_open, ()
    yield "profile", profile, ()
    for edge in ("before", "after"):
        yield f"profile-{edge}", profile, (edge,)
    for step, edge in (("set_aside", "after"), ("last_check", "before"),
                       ("stop_wait", "after"), ("stop_rush", "before"),
                       ("commit", "before")):
        yield f"opened-{step}-{edge}", old_app_opened, (step, edge)
    yield "back", way_back, ()
    for stop in ("move_back:before", "move_back:after", "restore:before",
                 "restore:after"):
        yield "back-" + stop.replace(":", "-"), way_back, (stop,)
        # The way back has its own restore: killed there too.
        yield "killed-back-" + stop.replace(":", "-"), way_back, (stop, True)
    yield "later", later, ()
    for edge in ("before", "after"):
        yield f"later-{edge}", later, (f"move_in:{edge}",)
        yield f"killed-later-{edge}", later, (f"move_in:{edge}", True)
    for case in (release, slow, silent, damaged, lost):
        yield case.__name__, case, ()
    yield "background-lives", background, (False,)
    yield "background-ends", background, (True,)
    yield "sandboxed-agent", sandboxed_agent, ()
    for version in RUSHES:
        # Short: the path of a socket has at most 103 bytes.
        short = version.replace("protocol-", "p")
        yield f"rush-{short}", old_rush, (version,)
        for edge in ("before", "after"):
            yield (f"rush-{short}-{edge}", old_rush,
                   (version, f"stop_rush:{edge}"))


def end_case(folder):
    """Ends the programs of one case, so that it holds no terminal."""
    if os.path.isdir(folder):
        trial.sweep_trial(folder)
    for daemon in trial.started:
        daemon.poll()


def last_words(folder):
    said = []
    for log in ("move.log", "window.log", "daemon.log", "rustermd.log",
                "rush.log", "held.log"):
        text = (read(f"{folder}/{log}") or b"").decode(errors="replace")
        if text.strip():
            said.append(f"  {log}: ...{text.strip()[-900:]}")
    return "\n".join(said)


def one(name, function, arguments):
    folder = os.path.join(trial.ROOT, f"{trial.VERSION}-{name}")
    took = False
    try:
        take_room()
        took = True
        note = function(f"{trial.VERSION}-{name}", *arguments)
        result = f"ok: {note}" if note else "ok"
    except (Wrong, SystemExit, Exception) as error:  # noqa: BLE001
        known = isinstance(error, (Wrong, SystemExit))
        result = str(error) if known else traceback.format_exc()
        result += "\n" + last_words(folder)
    finally:
        end_case(folder)
        if took:
            give_room()
    with lock:
        print(f"{trial.VERSION} {name}: {result}", flush=True)
    return name, result


def main():
    global free_at_start
    free_at_start = free_terminals()
    only = [n for n in os.environ.get("TRIAL_ONLY", "").split(",") if n]
    unknown = set(only) - {c[0] for c in cases()}
    if unknown:
        sys.exit(f"no such cases: {sorted(unknown)}")
    chosen = [c for c in cases() if not only or c[0] in only]
    try:
        with concurrent.futures.ThreadPoolExecutor(AT_ONCE) as pool:
            results = dict(pool.map(lambda c: one(*c), chosen))
    finally:
        for daemon in trial.started:
            if daemon.poll() is None:
                daemon.terminate()
        for daemon in trial.started:
            daemon.wait(timeout=30)
        trial.sweep_trial()
    with open(os.path.join(trial.OUT, "move.json"), "w") as file:
        json.dump(results, file, indent=2)
        file.write("\n")
    sys.exit(any(r.split(":")[0] != "ok" for r in results.values()))


if __name__ == "__main__":
    main()
