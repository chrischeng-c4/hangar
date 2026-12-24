//! ⌘ held over a link: the underline and the hand (#117). The rules are in
//! docs/terminal-input-and-rendering.md, "⌘ held over a link".
//!
//! A script stands in for `/usr/bin/open`, the home folder is an empty one,
//! and every socket is a temporary one.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use support::slow_app::{self, command, empty_home, App};
use support::{sh, Scratch, Window, PATIENCE};
use surface::{CellFlags, CellGrid, Rect};
use surface_app::{
    CursorStyle, Event, Key, Modifiers, PointerButton, PointerInput, PointerPhase, Runtime,
    ScrollInput,
};
use weave_desktop::WeaveApp;

const NONE: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    meta: false,
};
const COMMAND: Modifiers = Modifiers { meta: true, ..NONE };
/// Long enough for an answer that must not come.
const A_WHILE: Duration = Duration::from_millis(400);

/// An empty home folder, and a program that notes what it is told to open.
fn opened() -> &'static PathBuf {
    static LOG: OnceLock<PathBuf> = OnceLock::new();
    empty_home();
    LOG.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("held-link");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (log, program) = (dir.join("opened"), dir.join("open"));
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display());
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(&log, "").unwrap();
        std::env::set_var("RUSTERM_OPEN_PROGRAM", &program);
        log
    })
}

fn was_opened(what: &str) -> bool {
    let log = std::fs::read_to_string(opened()).unwrap();
    log.lines().any(|line| line.ends_with(what))
}

fn window(script: &str) -> Window {
    opened();
    let mut window = Window::sh(script);
    window.see("READY");
    // The program gets the size of the window a moment later.
    window.settle(Duration::from_millis(300));
    window.draw();
    window
}

/// The middle of a cell of the shown terminal, in the window.
fn place(runtime: &Runtime<WeaveApp>, tab: u64, column: u32, row: u32) -> (f32, f32) {
    let dom = runtime.dom();
    let node = dom.by_id(&format!("terminal-grid-{tab}")).expect("a grid");
    let bounds = runtime.computed().expect("a layout").nodes[node.index()].bounds;
    let grid = dom.get(node).unwrap().cell_grid_value().unwrap();
    let height = bounds.height / grid.rows() as f32;
    (
        bounds.x + (column as f32 + 0.5) * 8.,
        bounds.y + (row as f32 + 0.5) * height.floor(),
    )
}

fn event(
    runtime: &mut Runtime<WeaveApp>,
    phase: PointerPhase,
    position: (f32, f32),
    modifiers: Modifiers,
) {
    let pressed = matches!(phase, PointerPhase::Down | PointerPhase::Up);
    runtime
        .dispatch_pointer_input(PointerInput {
            phase,
            button: pressed.then_some(PointerButton::Primary),
            position,
            bounds: Rect::default(),
            modifiers,
            click_count: u32::from(phase == PointerPhase::Down) as _,
        })
        .expect("the pointer is taken");
}

/// Moves the pointer to a cell of the first tab. As in the app, a change of
/// the keys is told before the move that carries them.
fn over(window: &mut Window, column: u32, row: u32, modifiers: Modifiers) {
    keys(window, modifiers);
    let at = place(window.runtime(), 0, column, row);
    event(window.runtime_mut(), PointerPhase::Move, at, modifiers);
    window.draw();
}

/// The keys change, and the pointer does not move.
fn keys(window: &mut Window, modifiers: Modifiers) {
    window.runtime_mut().dispatch_modifiers(modifiers).unwrap();
    window.draw();
}

fn cursor(window: &Window, column: u32, row: u32) -> CursorStyle {
    let (x, y) = place(window.runtime(), 0, column, row);
    window.runtime().cursor_at(x, y)
}

/// The underlined text of each row that has any.
fn underlined(grid: &CellGrid) -> Vec<String> {
    (0..grid.rows())
        .map(|row| {
            let line = grid.row(row).iter();
            line.filter(|cell| cell.flags.contains(CellFlags::UNDERLINE))
                .map(|cell| cell.character)
                .filter(|&c| c != '\0')
                .collect::<String>()
        })
        .filter(|text| !text.is_empty())
        .collect()
}

fn lines(window: &Window) -> Vec<String> {
    underlined(&window.grid())
}

/// Where `text` begins on the screen. Every character before it is narrow.
fn find(window: &Window, text: &str) -> (u32, u32) {
    let screen = window.grid().text();
    let mut rows = screen.lines().enumerate();
    let found = rows.find_map(|(row, line)| Some((line.find(text)? as u32, row as u32)));
    found.unwrap_or_else(|| panic!("no {text:?}:\n{screen}"))
}

const NOTHING: [&str; 0] = [];

#[test]
fn the_whole_address_is_underlined_on_every_row_while_command_is_held() {
    let address = format!("https://example.com/{}end", "0123456789/".repeat(25));
    let mut window = window(&format!("echo 'see {address} now'; echo READY; read x"));
    let first = find(&window, "https://");
    over(&mut window, first.0 + 3, first.1, NONE);
    assert_eq!(lines(&window), NOTHING);
    assert_eq!(cursor(&window, first.0 + 3, first.1), CursorStyle::Text);

    // The pointer is still.
    keys(&mut window, COMMAND);
    let rows = lines(&window);
    assert!(rows.len() >= 3, "{rows:?}");
    assert_eq!(rows.concat(), address);
    assert_eq!(cursor(&window, first.0 + 3, first.1), CursorStyle::Pointer);

    keys(&mut window, NONE);
    assert_eq!(lines(&window), NOTHING);
    assert_eq!(cursor(&window, first.0 + 3, first.1), CursorStyle::Text);

    // From its last row too, with the key down before the pointer comes.
    over(&mut window, 1, first.1 + 2, COMMAND);
    assert_eq!(lines(&window).concat(), address);

    // Another key does not count.
    let shift = Modifiers {
        shift: true,
        ..NONE
    };
    keys(&mut window, shift);
    assert_eq!(lines(&window), NOTHING);
}

#[test]
fn it_goes_away_when_the_pointer_leaves_and_when_the_window_loses_the_focus() {
    let mut window = window("echo 'https://example.com/a'; echo READY; read x");
    let shown = ["https://example.com/a"];

    over(&mut window, 3, 0, COMMAND);
    assert_eq!(lines(&window), shown);
    // To another part of the window, with the key still down.
    let outside = Event::PointerMove { x: 5., y: 5. };
    window.runtime_mut().dispatch(outside).unwrap();
    window.draw();
    assert_eq!(lines(&window), NOTHING);

    over(&mut window, 3, 0, COMMAND);
    assert_eq!(lines(&window), shown);
    window.runtime_mut().dispatch(Event::PointerLeave).unwrap();
    window.draw();
    assert_eq!(lines(&window), NOTHING);

    keys(&mut window, NONE);
    over(&mut window, 3, 0, NONE);
    keys(&mut window, COMMAND);
    assert_eq!(lines(&window), shown);
    // What the macOS host calls.
    window.runtime_mut().window_deactivated().unwrap();
    window.draw();
    assert_eq!(lines(&window), NOTHING);
    assert_eq!(cursor(&window, 3, 0), CursorStyle::Text);
    // Back in the window with the key still down.
    window.runtime_mut().window_activated().unwrap();
    over(&mut window, 4, 0, COMMAND);
    assert_eq!(lines(&window), shown);
}

#[test]
fn wide_characters_before_and_in_an_address_are_counted_right() {
    let mut window = window(
        "echo '請看中文 https://zh.wikipedia.org/wiki/中文 謝謝'; \
         echo '路徑：https://example.com/x請看'; echo READY; read x",
    );
    // Four wide characters and a blank are nine columns; the address has 29
    // narrow characters before its two wide ones.
    let address = "https://zh.wikipedia.org/wiki/中文";
    let narrow = address.chars().count() as u32 - 2;
    let (start, end) = (9, 9 + narrow + 4);
    for column in [start, start + narrow, start + narrow + 1, end - 1] {
        over(&mut window, column, 0, COMMAND);
        assert_eq!(lines(&window), [address], "column {column}");
        let grid = window.grid();
        let flags: Vec<bool> = (0..end + 2)
            .map(|at| {
                grid.row(0)[at as usize]
                    .flags
                    .contains(CellFlags::UNDERLINE)
            })
            .collect();
        let wanted: Vec<bool> = (0..end + 2).map(|at| (start..end).contains(&at)).collect();
        assert_eq!(flags, wanted, "both halves, and nothing beside it");
    }
    for column in [2, 7, 8, end, end + 1] {
        over(&mut window, column, 0, COMMAND);
        assert_eq!(lines(&window), NOTHING, "column {column}");
    }
    // Text that follows without a blank is not a part of it.
    over(&mut window, 8, 1, COMMAND);
    assert_eq!(lines(&window), ["https://example.com/x"]);
}

#[test]
fn text_without_a_link_has_none_and_a_plain_click_opens_nothing() {
    let mut window = window(
        "echo READY; read x; c=$(stty size | cut -d' ' -f2); echo 'plain text here'; \
         printf '  https://example.com/broken?'; \
         printf \"%$((c - 31))s=\\n\" '' | tr ' ' a; printf '  234567&page=2\\n'; \
         echo 'https://example.com/plain-click'; echo '! echo not-a-link'; echo END; read x",
    );
    window.enter();
    window.see("END");
    window.draw();
    let broken = find(&window, "https://example.com/broken");
    let whole = find(&window, "https://example.com/plain-click");
    let block = find(&window, "echo not-a-link");
    for (what, (column, row)) in [
        ("plain text", find(&window, "text here")),
        ("a blank", (60, whole.1)),
        (
            "an address that the program broke",
            (broken.0 + 4, broken.1),
        ),
        ("its second row", (4, broken.1 + 1)),
        ("a command", block),
    ] {
        over(&mut window, column, row, COMMAND);
        assert_eq!(lines(&window), NOTHING, "{what}");
        assert_eq!(cursor(&window, column, row), CursorStyle::Text, "{what}");
    }

    over(&mut window, whole.0 + 3, whole.1, COMMAND);
    assert_eq!(lines(&window), ["https://example.com/plain-click"]);
    keys(&mut window, NONE);
    let at = place(window.runtime(), 0, whole.0 + 3, whole.1);
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        event(window.runtime_mut(), phase, at, NONE);
        window.draw();
    }
    window.settle(A_WHILE);
    assert!(!was_opened("/plain-click"));
}

#[test]
fn it_follows_the_text_while_the_output_changes_under_a_still_pointer() {
    let mut window = window(
        "stty -echo; echo 'https://example.com/first'; echo READY; \
         read x; printf '\\033[H\\033[Konly text now, it is ONE'; \
         read x; printf '\\033[H\\033[Kgo to https://example.com/second TWO'; \
         read x; printf '\\033[H\\033[L\\033[6;1HTHREE'; \
         read x; printf '\\033[H\\033[M\\033[6;1HFOUR.'; read x",
    );
    over(&mut window, 10, 0, COMMAND);
    assert_eq!(lines(&window), ["https://example.com/first"]);

    let mut next = |mark: &str| {
        window.enter();
        // The first frame with the new text is right, and not only a later one.
        let grid = window.see(mark);
        underlined(&grid)
    };
    assert_eq!(next("ONE"), NOTHING);
    assert_eq!(next("TWO"), ["https://example.com/second"]);
    // The line moves away from the pointer, and back.
    assert_eq!(next("THREE"), NOTHING);
    assert_eq!(next("FOUR"), ["https://example.com/second"]);
    window.draw();
    assert_eq!(cursor(&window, 10, 0), CursorStyle::Pointer);
}

#[test]
fn it_follows_a_scroll_under_a_still_pointer() {
    let mut window = window(
        "echo 'https://example.com/top'; i=0; while [ $i -lt 90 ]; do echo row $i; i=$((i+1)); \
         done; echo READY; read x",
    );
    over(&mut window, 4, 0, COMMAND);
    assert_eq!(lines(&window), NOTHING);
    let at = place(window.runtime(), 0, 4, 0);
    let wheel = |window: &mut Window, delta: f32| {
        let input = ScrollInput {
            position: at,
            delta: (0., delta),
            modifiers: COMMAND,
        };
        window.runtime_mut().dispatch_scroll_input(input).unwrap();
        window.draw();
    };
    wheel(&mut window, -100_000.);
    assert_eq!(lines(&window), ["https://example.com/top"]);
    wheel(&mut window, 100_000.);
    assert_eq!(lines(&window), NOTHING);
}

/// `printf` text of an OSC 8 link.
fn osc(uri: &str, text: &str) -> String {
    format!("\\033]8;;{uri}\\033\\\\{text}\\033]8;;\\033\\\\")
}

#[test]
fn a_link_of_the_program_is_underlined_only_when_a_click_opens_it() {
    let same = "https://example.com/osc-same";
    let mut window = window(&format!(
        "printf '{}\\n{}\\n{}\\n'; echo READY; read x",
        osc(same, same),
        osc("https://example.com/osc-other", "the pull request"),
        osc(
            "https://evil.example/osc-bad",
            "https://example.com/osc-good"
        ),
    ));
    let click = |window: &mut Window, row: u32| {
        let at = place(window.runtime(), 0, 4, row);
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            event(window.runtime_mut(), phase, at, COMMAND);
            window.draw();
        }
    };
    for row in [1, 2] {
        over(&mut window, 4, row, COMMAND);
        assert_eq!(lines(&window), NOTHING, "row {row}");
        assert_eq!(cursor(&window, 4, row), CursorStyle::Text);
        click(&mut window, row);
    }
    over(&mut window, 4, 0, COMMAND);
    assert_eq!(lines(&window), [same]);
    assert_eq!(cursor(&window, 4, 0), CursorStyle::Pointer);
    click(&mut window, 0);
    // Opened after the two that must not be.
    let deadline = Instant::now() + PATIENCE;
    while !was_opened("/osc-same") {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    for not in ["osc-other", "osc-bad", "osc-good"] {
        assert!(!was_opened(not), "{not}");
    }
}

#[test]
fn a_program_that_reads_the_mouse_keeps_its_reports_and_its_links() {
    let mut window = window(
        "stty -echo -icanon; printf '\\033[?1003h\\033[?1006h'; \
         echo 'https://example.com/agent'; echo READY; exec cat -v",
    );
    over(&mut window, 4, 0, COMMAND);
    assert_eq!(lines(&window), ["https://example.com/agent"]);
    assert_eq!(cursor(&window, 4, 0), CursorStyle::Pointer);
    window.see("[<35;5;1M");
    // The same cell is reported once, also when the keys change over it.
    keys(&mut window, NONE);
    assert_eq!(lines(&window), NOTHING);
    keys(&mut window, COMMAND);
    over(&mut window, 4, 0, COMMAND);
    over(&mut window, 7, 0, COMMAND);
    window.see("[<35;8;1M");
    let text = window.grid().text();
    assert_eq!(text.matches("[<").count(), 2, "{text}");
}

#[test]
fn a_drag_that_selects_text_shows_none() {
    let mut window = window("echo 'text https://example.com/drag'; echo READY; read x");
    let from = place(window.runtime(), 0, 1, 0);
    let to = place(window.runtime(), 0, 12, 0);
    event(window.runtime_mut(), PointerPhase::Down, from, NONE);
    event(window.runtime_mut(), PointerPhase::Move, to, NONE);
    window.draw();
    keys(&mut window, COMMAND);
    assert_eq!(lines(&window), NOTHING);
    event(window.runtime_mut(), PointerPhase::Up, to, COMMAND);
    window.draw();
    assert_eq!(lines(&window), ["https://example.com/drag"]);
}

/// The release of the drag opens nothing, so nothing on the way is underlined.
#[test]
fn a_press_on_a_link_that_is_dragged_away_shows_none_until_the_button_is_up() {
    let mut window = window(
        "echo 'https://example.com/pressed'; echo 'https://example.com/passed'; \
         echo READY; read x",
    );
    over(&mut window, 4, 0, COMMAND);
    let from = place(window.runtime(), 0, 4, 0);
    event(window.runtime_mut(), PointerPhase::Down, from, COMMAND);
    window.draw();
    assert_eq!(lines(&window), ["https://example.com/pressed"]);
    for column in [6, 9, 12] {
        let to = place(window.runtime(), 0, column, 1);
        event(window.runtime_mut(), PointerPhase::Move, to, COMMAND);
        window.draw();
        assert_eq!(lines(&window), NOTHING, "column {column}");
        assert_eq!(cursor(&window, column, 1), CursorStyle::Text);
    }
    let to = place(window.runtime(), 0, 12, 1);
    event(window.runtime_mut(), PointerPhase::Up, to, COMMAND);
    window.draw();
    assert_eq!(lines(&window), ["https://example.com/passed"]);
    window.settle(A_WHILE);
    assert!(!was_opened("/pressed") && !was_opened("/passed"));
}

/// ⌘ goes up while something else is there, and Surface says nothing for a
/// node that is gone.
#[test]
fn a_terminal_that_was_away_comes_back_without_it() {
    let mut window = window("echo 'https://example.com/away'; echo READY; read x");
    let shift = Modifiers {
        shift: true,
        ..COMMAND
    };
    for (what, letter, held) in [
        ("the telemetry panel", "m", shift),
        ("a dialog", "p", COMMAND),
        ("the search", "f", COMMAND),
    ] {
        over(&mut window, 4, 0, COMMAND);
        assert_eq!(lines(&window), ["https://example.com/away"], "{what}");
        keys(&mut window, held);
        window.key(Key::Character(letter.into()), held);
        window.draw();
        assert_eq!(window.has("terminal-grid-0"), letter != "m", "{what}");
        keys(&mut window, NONE);
        window.key(Key::Escape, NONE);
        window.draw();
        assert_eq!(lines(&window), NOTHING, "{what}");
        assert_eq!(cursor(&window, 4, 0), CursorStyle::Text, "{what}");
    }
}

/// After a new size Surface does not know where the pointer is, and says
/// nothing of the keys until it moves.
#[test]
fn a_new_size_of_the_window_takes_it_away() {
    let mut window = window("echo 'https://example.com/size'; echo READY; read x");
    // The last one is too small a change for another number of cells.
    for (width, height) in [(1200., 700.), (900., 500.), (901., 500.)] {
        over(&mut window, 4, 0, COMMAND);
        assert_eq!(lines(&window), ["https://example.com/size"]);
        window.resize(width, height);
        window.settle(Duration::from_millis(200));
        window.draw();
        keys(&mut window, NONE);
        assert_eq!(lines(&window), NOTHING, "{width} x {height}");
        assert_eq!(cursor(&window, 4, 0), CursorStyle::Text);
    }
}

#[test]
fn a_file_is_underlined_with_its_line_when_it_exists() {
    opened();
    let dir = Scratch::new("held-link-file");
    let folder = dir.folder("project");
    std::fs::write(folder.join("main.rs"), "x").unwrap();
    let mut options = sh(
        "echo 'error at ./main.rs:42:7 and ./gone.rs:1:2 (FILE=main.rs)'; echo READY; \
         read x; rm main.rs; echo REMOVED; read x",
    );
    options.cwd = folder.clone();
    let mut window = Window::open(Ok(options));
    window.see("READY");
    window.settle(Duration::from_millis(300));

    let (column, row) = find(&window, "./main.rs");
    for at in [column, column + 12] {
        over(&mut window, at, row, COMMAND);
        window.wait("the file", |w| lines(w) == ["./main.rs:42:7"]);
        assert_eq!(cursor(&window, at, row), CursorStyle::Pointer);
        keys(&mut window, NONE);
        assert_eq!(lines(&window), NOTHING);
    }
    let (rhs, _) = find(&window, "main.rs)");
    over(&mut window, rhs + 2, row, COMMAND);
    window.wait("the path after the sign", |w| lines(w) == ["main.rs"]);
    let (gone, _) = find(&window, "./gone.rs");
    over(&mut window, gone + 3, row, COMMAND);
    window.settle(A_WHILE);
    window.draw();
    assert_eq!(lines(&window), NOTHING, "a file that is not there");

    // It is removed under a still pointer, and the output says so.
    over(&mut window, column + 3, row, COMMAND);
    window.wait("the file", |w| lines(w) == ["./main.rs:42:7"]);
    window.enter();
    window.see("REMOVED");
    window.wait("no file", |w| lines(w).is_empty());
}

#[test]
fn a_tab_without_a_terminal_takes_the_keys_and_shows_nothing() {
    opened();
    let mut window = Window::open(Err("no shell".into()));
    window.draw();
    let before = window.texts();
    for (x, y) in [(600., 100.), (600., 300.), (600., 550.)] {
        window
            .runtime_mut()
            .dispatch(Event::PointerMove { x, y })
            .unwrap();
        keys(&mut window, COMMAND);
        assert_eq!(window.texts(), before);
        keys(&mut window, NONE);
    }
    assert!(!window.has("terminal-grid-0"));
}

// Tabs of rustermd.

fn app_over(app: &mut App, tab: u64, column: u32, row: u32, modifiers: Modifiers) {
    app_keys(app, modifiers);
    let at = place(app.harness.runtime(), tab, column, row);
    event(app.harness.runtime_mut(), PointerPhase::Move, at, modifiers);
    app.harness.draw();
}

fn app_lines(app: &App, tab: u64) -> Vec<String> {
    let dom = app.harness.runtime().dom();
    let node = dom.by_id(&format!("terminal-grid-{tab}")).expect("a grid");
    underlined(dom.get(node).unwrap().cell_grid_value().unwrap())
}

fn app_keys(app: &mut App, modifiers: Modifiers) {
    let runtime = app.harness.runtime_mut();
    runtime.dispatch_modifiers(modifiers).unwrap();
    app.harness.draw();
}

/// Requests about a tab. Others, as the ones for the layout, have a rhythm of
/// their own, and so has `status`: it is about all tabs, and the search for the
/// conversations of Claude sends it at most once a second.
const OF_A_TAB: [&str; 8] = [
    "snapshot",
    "program_status",
    "text_between",
    "tail_lines",
    "logical_line",
    "prompt_state",
    "write_user",
    "acknowledge_status",
];

/// How many of `kinds` have reached `rustermd`, from any thread.
fn asked(app: &App, kinds: &[&str]) -> usize {
    let order = app.daemon.order();
    order
        .iter()
        .filter(|op| kinds.contains(&op.as_str()))
        .count()
}

#[test]
fn moving_the_pointer_asks_rustermd_for_nothing() {
    opened();
    let mut app = App::open("held-count");
    app.print(0, "https://example.com/count and /etc/hosts and text");
    slow_app::wait(&mut app.harness, "the line", |h| {
        slow_app::grid(h, 0).contains("got-https")
    });
    app.settle();
    let (here, all) = (requests_of_this_thread().len(), asked(&app, &OF_A_TAB));
    let (began, statuses) = (Instant::now(), asked(&app, &["status"]));
    let mut seen = 0;
    for modifiers in [NONE, COMMAND] {
        for column in 0..60 {
            for row in 0..3 {
                app_over(&mut app, 0, column, row, modifiers);
                seen += usize::from(!app_lines(&app, 0).is_empty());
            }
        }
    }
    for _ in 0..20 {
        app_keys(&mut app, NONE);
        app_keys(&mut app, COMMAND);
    }
    app.serve(A_WHILE);
    assert!(seen >= 20, "the address was underlined in {seen} places");
    assert_eq!(requests_of_this_thread()[here..], [] as [String; 0]);
    let order = app.daemon.order();
    assert_eq!(asked(&app, &OF_A_TAB) - all, 0, "{order:?}");
    // Not one for each move: there were hundreds.
    let by_the_clock = began.elapsed().as_secs() as usize + 1;
    let statuses = asked(&app, &["status"]) - statuses;
    assert!(statuses <= by_the_clock, "{statuses} in {order:?}");
}

#[test]
fn an_old_screen_of_a_tab_shows_none_until_the_current_one_is_there() {
    opened();
    let mut app = App::open("held-old");
    app.print(0, "https://example.com/old");
    slow_app::wait(&mut app.harness, "the line", |h| {
        slow_app::grid(h, 0).contains("example.com/old")
    });
    app.second_tab();
    app.settle();
    app.print(0, "more");
    app.daemon.hold(&["snapshot"], Duration::from_secs(60));
    command(&mut app.harness, "[", true);
    assert!(slow_app::grid(&app.harness, 0).contains("example.com/old"));
    app_over(&mut app, 0, 10, 1, COMMAND);
    assert_eq!(app_lines(&app, 0), NOTHING, "a click opens nothing now");
    // The current one comes under a still pointer.
    app.daemon.release();
    let shown = ["https://example.com/old"];
    let deadline = Instant::now() + PATIENCE;
    while app_lines(&app, 0) != shown {
        assert!(
            Instant::now() < deadline,
            "{}",
            slow_app::grid(&app.harness, 0)
        );
        app.serve(Duration::from_millis(20));
        app.harness.draw();
    }
}

#[test]
fn a_tab_that_was_hidden_with_the_key_down_shows_none_when_it_comes_back() {
    opened();
    let mut app = App::open("held-hidden");
    app.print(0, "https://example.com/hidden");
    slow_app::wait(&mut app.harness, "the line", |h| {
        slow_app::grid(h, 0).contains("example.com/hidden")
    });
    app.second_tab();
    command(&mut app.harness, "[", true);
    app.settle();
    app_over(&mut app, 0, 10, 1, COMMAND);
    assert_eq!(app_lines(&app, 0), ["https://example.com/hidden"]);
    // ⌘⇧] and ⌘⇧[: the pointer is still, and the key goes up over the other tab.
    command(&mut app.harness, "]", true);
    app_keys(&mut app, NONE);
    command(&mut app.harness, "[", true);
    app.settle();
    app.harness.draw();
    assert_eq!(app_lines(&app, 0), NOTHING);
}
