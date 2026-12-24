//! Tab strip scroll and edge-fade math.
//!
//! Surface owns both tab sizing (using the renderer's real fonts) and the
//! horizontal scroll position (`scroll_x`) of `#tabs`. This module only turns
//! Surface's reported geometry into scroll targets and edge-fade flags.

use std::cell::RefCell;
use std::rc::Rc;

use surface_app::{NodeGeometry, Queue, ScrollTarget};
use weave_desktop::Action;

/// The space between two tabs.
pub(crate) const GAP: f32 = 6.;

/// The width of the fade at a cut-off side.
pub(crate) const FADE: f32 = 32.;

/// Tolerance in logical pixels when comparing scroll offsets to bounds.
const EPS: f32 = 0.5;

/// Whether tabs are cut off to the left and to the right of a strip of width
/// `view` whose content has width `content` at horizontal scroll `scroll_x`.
pub(crate) fn cut(scroll_x: f32, view: f32, content: f32) -> (bool, bool) {
    (scroll_x > EPS, scroll_x + view < content - EPS)
}

/// The next horizontal scroll offset after a wheel/trackpad gesture `delta`,
/// or `None` if the strip is already at the limit. Only the larger axis counts,
/// so a sideways swipe that drifts vertically moves evenly.
pub(crate) fn wheel_target(scroll_x: f32, max_scroll: f32, delta: (f32, f32)) -> Option<f32> {
    let delta = if delta.0.abs() >= delta.1.abs() {
        delta.0
    } else {
        delta.1
    };
    let next = (scroll_x + delta).clamp(0., max_scroll.max(0.));
    ((next - scroll_x).abs() > 0.01).then_some(next)
}

/// The horizontal scroll offset that brings a tab at `[tab_start, tab_start + tab_width]`
/// fully into view, clear of the edge fades. For a tab wider than the strip,
/// its trailing end (with the close button) is shown.
pub(crate) fn reveal_target(
    scroll_x: f32,
    view: f32,
    content: f32,
    tab_start: f32,
    tab_width: f32,
) -> f32 {
    let max_scroll = (content - view).max(0.);
    scroll_x
        .min(tab_start - FADE)
        .max(tab_start + tab_width + FADE - view)
        .clamp(0., max_scroll)
}

/// Shared handle connecting `#tabs` scroll requests and Surface's post-layout
/// geometry reports. Surface remains the sole owner of `scroll_x`.
#[derive(Clone, Default)]
pub(crate) struct StripController {
    inner: Rc<RefCell<StripInner>>,
}

/// What the strip shows when its geometry changes.
#[derive(Clone, Copy)]
pub(crate) struct At {
    pub workspace: usize,
    /// Counts the moves of the user.
    pub moves: u64,
    /// Whether some tabs of the workspace are folded away.
    pub folded: bool,
}

#[derive(Default)]
struct StripInner {
    queue: Option<Queue<Action>>,
    tabs: Option<NodeGeometry>,
    selected: Option<NodeGeometry>,
    last_tabs_reveal: Option<(usize, u64, u32)>,
    last_sel_reveal: Option<(usize, u64, u32)>,
    held: bool,
    /// A change of the width that was not followed while the strip was held.
    missed: Option<(usize, u64, u32)>,
}

impl StripController {
    pub fn attach(&self, queue: Queue<Action>) {
        self.inner.borrow_mut().queue = Some(queue);
    }

    /// While the pointer is over a strip with folded tabs, a change of its
    /// width does not scroll it: the text of their number can get longer. The
    /// shown tab comes into view when the pointer has left. A move of the user
    /// scrolls it at once.
    pub fn hold(&self, held: bool) {
        let mut inner = self.inner.borrow_mut();
        inner.held = held;
        let missed = if held { None } else { inner.missed.take() };
        drop(inner);
        if let Some((workspace, moves, _)) = missed {
            self.reveal_now(workspace, moves);
        }
    }

    /// The strip is no longer there.
    pub fn end_hold(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.held = false;
        inner.missed = None;
    }

    /// Updates cached geometry from `Setup::node_geometry_changed`.
    /// Returns the current `(left, right)` edge-fade state when `#tabs` is known,
    /// and queues `Queue::scroll_to` when a new user move or width change needs
    /// to bring the selected tab into view.
    pub fn geometry_changed(
        &self,
        id: &str,
        geo: NodeGeometry,
        At {
            workspace,
            moves,
            folded,
        }: At,
    ) -> Option<(bool, bool)> {
        let mut inner = self.inner.borrow_mut();
        let is_selected = match id {
            "tabs" => {
                inner.tabs = Some(geo);
                false
            }
            "selected-tab-bounds" => {
                inner.selected = Some(geo);
                true
            }
            _ => return None,
        };
        let tabs = inner.tabs?;
        let view = tabs.bounds.width;
        let content = tabs.content_size.map_or(view, |(w, _)| w);
        let scroll_x = tabs.scroll_offset.0;
        let key = (workspace, moves, view.to_bits());
        let last = if is_selected {
            inner.last_sel_reveal
        } else {
            inner.last_tabs_reveal
        };
        let only_width = last.is_some_and(|last| (last.0, last.1) == (workspace, moves));
        let changed = last != Some(key);
        let miss = changed && only_width && folded && inner.held;
        if !is_selected {
            // The strip itself reports each change of its width.
            inner.missed = miss.then_some(key);
        }
        if changed && !miss {
            if let Some(selected) = inner.selected {
                let tab_start = selected.bounds.x - tabs.bounds.x + scroll_x;
                let target =
                    reveal_target(scroll_x, view, content, tab_start, selected.bounds.width);
                if is_selected {
                    inner.last_sel_reveal = Some(key);
                    inner.last_tabs_reveal = Some(key);
                } else {
                    inner.last_tabs_reveal = Some(key);
                }
                if (target - scroll_x).abs() > EPS {
                    if let Some(queue) = &inner.queue {
                        queue.scroll_to("tabs", ScrollTarget::Offset { x: target, y: 0. });
                    }
                }
            }
        }
        Some(cut(scroll_x, view, content))
    }

    /// Reveals the currently selected tab immediately when a user move targets
    /// the already-selected tab (e.g. `⌘J` after scrolling away), where
    /// `node_geometry_changed` would not otherwise fire.
    pub fn reveal_now(&self, workspace: usize, moves: u64) {
        let mut inner = self.inner.borrow_mut();
        let (Some(tabs), Some(selected)) = (inner.tabs, inner.selected) else {
            return;
        };
        let view = tabs.bounds.width;
        let content = tabs.content_size.map_or(view, |(w, _)| w);
        let scroll_x = tabs.scroll_offset.0;
        let tab_start = selected.bounds.x - tabs.bounds.x + scroll_x;
        let target = reveal_target(scroll_x, view, content, tab_start, selected.bounds.width);
        let key = (workspace, moves, view.to_bits());
        inner.last_tabs_reveal = Some(key);
        inner.last_sel_reveal = Some(key);
        if (target - scroll_x).abs() > EPS {
            if let Some(queue) = &inner.queue {
                queue.scroll_to("tabs", ScrollTarget::Offset { x: target, y: 0. });
            }
        }
    }

    /// Scrolls `#tabs` horizontally in response to a wheel/trackpad gesture.
    /// Returns `true` if a scroll was queued.
    pub fn wheel(&self, delta: (f32, f32)) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(tabs) = inner.tabs else {
            return false;
        };
        let view = tabs.bounds.width;
        let content = tabs.content_size.map_or(view, |(w, _)| w);
        let scroll_x = tabs.scroll_offset.0;
        let max_scroll = (content - view).max(0.);
        let Some(next) = wheel_target(scroll_x, max_scroll, delta) else {
            return false;
        };
        if let Some(key) = inner.missed.take() {
            // The user has chosen what to see at this width.
            inner.last_tabs_reveal = Some(key);
            inner.last_sel_reveal = Some(key);
        }
        if let Some(queue) = &inner.queue {
            queue.scroll_to("tabs", ScrollTarget::Offset { x: next, y: 0. });
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten tabs of 100px each, 6px apart: 1054px in all.
    const CONTENT: f32 = 10. * 100. + 9. * GAP;

    #[test]
    fn tabs_that_fit_have_no_fade_and_do_not_scroll() {
        assert_eq!(cut(0., 400., 312.), (false, false));
        assert_eq!(wheel_target(0., 0., (50., 0.)), None);
        assert_eq!(reveal_target(0., 400., 312., 212., 100.), 0.);
    }

    #[test]
    fn the_selected_tab_is_brought_in_clear_of_the_fade() {
        // Tab 5 starts at 530 and ends at 630.
        let forward = reveal_target(0., 400., CONTENT, 530., 100.);
        assert_eq!(forward, 630. + FADE - 400.);
        // Tab 2 starts at 212.
        let back = reveal_target(forward, 400., CONTENT, 212., 100.);
        assert_eq!(back, 212. - FADE);
    }

    #[test]
    fn the_ends_need_no_room_for_a_fade() {
        let last = reveal_target(0., 400., CONTENT, 954., 100.);
        assert_eq!(last, CONTENT - 400.);
        assert_eq!(cut(last, 400., CONTENT), (true, false));
        let first = reveal_target(last, 400., CONTENT, 0., 100.);
        assert_eq!(first, 0.);
        assert_eq!(cut(first, 400., CONTENT), (false, true));
    }

    #[test]
    fn a_tab_wider_than_the_strip_shows_its_end_with_the_close_button() {
        // Tabs: [100, 500, 100] with 6px gaps -> content = 712, tab 1 starts at 106.
        let offset = reveal_target(0., 400., 712., 106., 500.);
        assert_eq!(offset, 238.);
    }

    #[test]
    fn the_larger_way_of_the_wheel_moves_the_strip() {
        let max = CONTENT - 400.;
        assert_eq!(wheel_target(100., max, (60., 30.)), Some(160.));
        assert_eq!(wheel_target(100., max, (10., -40.)), Some(60.));
        assert_eq!(wheel_target(100., max, (-30., 30.)), Some(70.), "a tie");
    }

    #[test]
    fn a_wheel_that_moves_nothing_says_so() {
        let max = CONTENT - 400.;
        assert_eq!(wheel_target(0., max, (0., -10.)), None);
        assert_eq!(wheel_target(max, max, (0., 10.)), None);
        assert_eq!(wheel_target(0., 0., (50., 0.)), None, "all fit");
        assert_eq!(wheel_target(0., max, (0., 0.)), None);
        assert_eq!(wheel_target(0., max, (0., 10_000.)), Some(max));
        assert_eq!(wheel_target(max, max, (-10_000., 0.)), Some(0.));
    }
}
