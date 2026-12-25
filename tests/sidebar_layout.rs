//! The width of the sidebar's contents, measured with the fonts of the app.

#[path = "support/home.rs"]
mod home;

use std::sync::Once;

use rusterm::{Program, Rusterm, Session, Status, Workspace};
use surface::{NodeId, Rect, TextMeasurer as _};
use surface_app::Runtime;
use surface_wgpu::TextSystem;
use weave_desktop::WeaveApp;

/// The sidebar is 264px wide and has 12px at each side.
const CONTENT: f32 = 240.;
const LEFT: f32 = 12.;
const KINDS: [Status; 4] = [
    Status::Failed,
    Status::Waiting,
    Status::Running,
    Status::Done,
];
const LONG: &str = "customer-checkout-platform-services";

struct Window {
    runtime: Runtime<WeaveApp>,
    fonts: TextSystem,
}

/// A workspace with `count` tabs of each of `kinds`.
fn workspace(name: &str, kinds: &[Status], count: usize) -> Workspace {
    let tabs = kinds
        .iter()
        .flat_map(|kind| std::iter::repeat_n(*kind, count))
        .map(|kind| Session::new("~/x", Some("main"), Program::Claude, kind))
        .collect();
    Workspace::new(name, tabs)
}

impl Window {
    /// The workspace is the first of two, so that the width of another row is
    /// seen too.
    fn open(first: Workspace, fill: impl FnOnce(&mut Rusterm)) -> Self {
        // With the button of the pipelines, which is off in the app.
        static HIVE: Once = Once::new();
        HIVE.call_once(|| std::env::set_var("RUSTERM_HIVE", "1"));
        let mut rusterm = Rusterm::new(vec![first, Workspace::new("b", vec![])]);
        fill(&mut rusterm);
        let mut fonts = TextSystem::default();
        for font in rusterm::fonts() {
            fonts.add_font(font);
        }
        let mut runtime = Runtime::new(rusterm::app(|| {}, rusterm)).expect("a window");
        for _ in 0..4 {
            runtime
                .render_extended(1280., 800., &mut fonts)
                .expect("a frame");
        }
        Self { runtime, fonts }
    }

    fn node(&self, id: &str) -> NodeId {
        let node = self.runtime.dom().by_id(id);
        node.unwrap_or_else(|| panic!("no {id}"))
    }

    fn bounds_of(&self, node: NodeId) -> Rect {
        self.runtime.computed().expect("a layout").nodes[node.index()].bounds
    }

    fn bounds(&self, id: &str) -> Rect {
        self.bounds_of(self.node(id))
    }

    /// The nodes under `id`, in the order of the page.
    fn under(&self, id: &str) -> Vec<NodeId> {
        let dom = self.runtime.dom();
        let mut left = vec![self.node(id)];
        let mut found = Vec::new();
        while let Some(node) = left.pop() {
            found.push(node);
            let children: Vec<_> = dom.children(node).collect();
            left.extend(children.into_iter().rev());
        }
        found
    }

    /// The texts under `id`, with their place and the width that they need.
    fn texts(&mut self, id: &str) -> Vec<(String, Rect, f32)> {
        let nodes = self.under(id);
        let mut found = Vec::new();
        for node in nodes {
            let data = self.runtime.dom().get(node).unwrap();
            if let Some(text) = data.text_value().filter(|text| !text.is_empty()) {
                let (need, _) = self
                    .fonts
                    .measure_text(text, &data.style().text_style(), None);
                found.push((text.to_owned(), self.bounds_of(node), need));
            }
        }
        found
    }

    /// Everything in the sidebar is inside its 240px, and every text has the
    /// width that it needs.
    fn check(&mut self, what: &str) {
        for id in ["workspace-list", "hive-button", "app-settings-button"] {
            let at = self.bounds(id);
            assert!(
                (at.x - LEFT).abs() < 0.5 && (at.width - CONTENT).abs() < 0.5,
                "{what}: {id} is at {at:?}"
            );
        }
        for id in ["workspace-0", "workspace-1"] {
            if self.runtime.dom().by_id(id).is_some() {
                let at = self.bounds(id);
                assert!((at.width - CONTENT).abs() < 0.5, "{what}: {id} {at:?}");
            }
        }
        for node in self.under("sidebar").into_iter().skip(1) {
            let at = self.bounds_of(node);
            let name = self.runtime.dom().get(node).unwrap().name().to_owned();
            // The space at the right of the contents is a part too.
            assert!(
                at.x + at.width <= LEFT + CONTENT + 12.5,
                "{what}: {name:?} ends outside of the sidebar: {at:?}"
            );
        }
        for (text, at, need) in self.texts("sidebar") {
            assert!(
                at.x + at.width <= LEFT + CONTENT + 0.5,
                "{what}: {text:?} at {at:?}"
            );
            // Beside very large numbers there is no room for a name at all.
            assert!(
                need <= at.width + 0.5 || text == "…",
                "{what}: {text:?} {need} {at:?}"
            );
            assert!(at.height <= 24.5, "{what}: {text:?} wraps: {at:?}");
        }
    }
}

#[test]
fn the_contents_are_as_wide_as_the_sidebar_for_every_name_and_state() {
    // A pair can be wider than a run of each of its characters.
    let wide = [
        "W", "m", "@", "長", "😀", "a/", "a\"", "a'", "é", "Ж", "Ш", "д",
    ]
    .map(|letters| letters.repeat(40));
    let names = ["a", "checkout-platform", "customer-checkout-platform", LONG];
    for name in names.into_iter().chain(wide.iter().map(String::as_str)) {
        for (kinds, count) in [
            (&[][..], 0),
            (&KINDS[2..3], 1),
            (&KINDS[..], 1),
            (&KINDS[..], 99),
        ] {
            for bits in 0..8 {
                let (compact, pinned, other) = (bits & 1 > 0, bits & 2 > 0, bits & 4 > 0);
                let mut first = workspace(name, kinds, count);
                first.pinned = pinned;
                let mut window = Window::open(first, |rusterm| {
                    rusterm.profile.compact = compact;
                    rusterm.selected = usize::from(other);
                });
                let what = format!(
                    "{name} with {} x {count}, compact {compact}, pinned {pinned}, selected {}",
                    kinds.len(),
                    !other
                );
                window.check(&what);
                let texts = window.texts("workspace-0");
                let shown = &texts[0].0;
                assert!(
                    shown == name
                        || shown
                            .strip_suffix('…')
                            .is_some_and(|start| name.starts_with(start)),
                    "{what}: {shown}"
                );
                // The icons and the numbers are complete, and not over the name.
                let end = texts[0].1.x + texts[0].1.width;
                let numbers = &texts[texts.len() - kinds.len().max(1)..];
                let expected = if kinds.is_empty() {
                    "idle".to_owned()
                } else {
                    count.to_string()
                };
                assert!(numbers.iter().all(|t| t.0 == expected), "{what}: {texts:?}");
                for kind in kinds {
                    let icon = window.bounds(&format!("workspace-0-{}", kind.label()));
                    assert!((icon.width - 16.).abs() < 0.5, "{what}: {icon:?}");
                    assert!(icon.x >= end - 0.5, "{what}: {icon:?} {end}");
                }
            }
        }
    }
}

#[test]
fn a_name_is_cut_only_when_it_has_no_room() {
    for (name, kinds, whole) in [
        ("checkout-platform", &KINDS[2..3], true),
        ("customer-checkout-platform", &KINDS[2..3], true),
        ("Документация проекта", &KINDS[2..3], true),
        ("Résumé façade première", &KINDS[2..3], true),
        (LONG, &KINDS[2..3], false),
        ("customer-checkout-platform", &KINDS[..], false),
    ] {
        let mut window = Window::open(workspace(name, kinds, 1), |_| {});
        let shown = window.texts("workspace-0").remove(0).0;
        assert_eq!(shown == name, whole, "{name}: {shown}");
        assert_eq!(shown.ends_with('…'), !whole, "{name}: {shown}");
        // A screen reader gets all of it.
        let row = window.node("workspace-0");
        assert_eq!(window.runtime.dom().get(row).unwrap().name(), name);
    }
}

#[test]
fn a_name_with_slashes_is_not_clipped() {
    for name in ["acme/web/checkout/api/v2/tes", "acme/web/checkout/api"] {
        let mut window = Window::open(workspace(name, &KINDS[2..3], 1), |_| {});
        window.check(name);
    }
}

#[test]
fn a_change_of_state_does_not_change_the_width() {
    for compact in [false, true] {
        let measure = |kinds: &[Status]| {
            let mut first = workspace(LONG, &[Status::Idle; 4], 1);
            for (session, kind) in first.sessions.iter_mut().zip(kinds) {
                session.status = *kind;
            }
            let window = Window::open(first, |rusterm| rusterm.profile.compact = compact);
            [
                "sidebar",
                "workspace-filter",
                "workspace-sort",
                "workspace-list",
                "workspace-0",
                "workspace-1",
                "app-settings-button",
                "main",
            ]
            .map(|id| window.bounds(id))
        };
        let before = measure(&[]);
        for count in 1..=4 {
            assert_eq!(before, measure(&KINDS[..count]), "{count} kinds, {compact}");
        }
    }
}

#[test]
fn a_long_profile_name_and_a_long_filter_do_not_widen_the_contents() {
    for letter in ["W", "m", "長", "a"] {
        let long = letter.repeat(60);
        let mut window = Window::open(workspace("a", &KINDS, 1), |rusterm| {
            rusterm.profile.name = long.clone();
        });
        window.check(&format!("a profile {letter}"));
        let button = window.bounds("profile-menu-button");
        assert!((button.width - CONTENT).abs() < 0.5, "{letter}: {button:?}");
        let arrow = window.bounds("profile-arrow");
        assert!(arrow.x + arrow.width <= LEFT + CONTENT - 9.5, "{arrow:?}");
        let label = window.texts("profile-menu-button").remove(0).0;
        assert!(label.ends_with('…'), "{letter}: {label}");

        let mut window = Window::open(workspace("a", &KINDS, 1), |rusterm| {
            rusterm.filter = long.clone();
        });
        for id in ["workspace-list", "app-settings-button"] {
            let at = window.bounds(id);
            assert!((at.width - CONTENT).abs() < 0.5, "{letter}: {id} {at:?}");
        }
        let (field, sort) = (
            window.bounds("workspace-filter"),
            window.bounds("workspace-sort"),
        );
        assert!(field.x + field.width <= sort.x, "{letter}: {field:?}");
        let texts = window.texts("workspace-list");
        assert_eq!(texts[0].0, "No workspace matches.");
        assert!(texts[0].2 <= CONTENT, "{texts:?}");
        // The button for a new workspace is at its right.
        assert!(
            sort.x + sort.width <= LEFT + CONTENT - 32.,
            "{letter}: {sort:?}"
        );
    }
}
