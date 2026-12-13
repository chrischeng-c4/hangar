//! Where the tab strip stands: which part of the tabs is in sight.
//!
//! Surface tells an app neither where a scroll container stands nor how wide
//! it laid a node out, so hangar keeps the offset itself and gives each tab a
//! width it measures with the fonts of the app (issue 6 lists what is
//! missing).

use std::cell::RefCell;
use std::collections::HashMap;

use surface::{FontFamily, TextMeasurer, TextStyle};
use surface_wgpu::TextSystem;

/// The space between two tabs.
pub(crate) const GAP: f32 = 6.;

/// The width of the fade at a cut-off side.
pub(crate) const FADE: f32 = 32.;

/// The width of tabs of these widths, side by side.
pub(crate) fn content(widths: &[f32]) -> f32 {
    let gaps = GAP * widths.len().saturating_sub(1) as f32;
    widths.iter().sum::<f32>() + gaps
}

/// Whether tabs are cut off to the left and to the right of a strip of the
/// width `view` that stands at `offset`.
pub(crate) fn cut(offset: f32, widths: &[f32], view: f32) -> (bool, bool) {
    (offset > 0., offset + view < content(widths))
}

/// How wide `text` is in the font of the window, at `size` and `weight`.
pub(crate) fn text_width(text: &str, size: f32, weight: u16) -> f32 {
    thread_local! {
        static FONTS: RefCell<Fonts> = RefCell::new(Fonts::new());
    }
    FONTS.with_borrow_mut(|fonts| fonts.width(text, size, weight))
}

/// The fonts as the window host loads them: those of Surface, then those of
/// hangar. The host never reads the fonts of the machine.
struct Fonts {
    system: TextSystem,
    /// Shaping a text costs more than the view should pay for every tab.
    widths: HashMap<(String, u32, u16), f32>,
}

impl Fonts {
    fn new() -> Self {
        let mut system = TextSystem::default();
        for font in crate::fonts() {
            system.add_font(font);
        }
        Self {
            system,
            widths: HashMap::new(),
        }
    }

    fn width(&mut self, text: &str, size: f32, weight: u16) -> f32 {
        let key = (text.to_owned(), size.to_bits(), weight);
        if let Some(&width) = self.widths.get(&key) {
            return width;
        }
        let style = TextStyle {
            font_size: size,
            line_height: None,
            weight,
            letter_spacing: 0.,
            family: FontFamily::Named(crate::look::UI_FONT_FAMILY.to_owned()),
        };
        let width = self.system.measure_text(text, &style, None).0.ceil();
        // Folder names come and go; the cache must not grow with them for
        // as long as the window is open.
        if self.widths.len() >= 4096 {
            self.widths.clear();
        }
        self.widths.insert(key, width);
        width
    }
}

/// The offset of the strip of one workspace, and what it was placed for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Strip {
    pub offset: f32,
    /// The count of the moves of the user and the width of the strip when the
    /// selected tab was last brought into view.
    seen: Option<(u64, f32)>,
}

// The tabs never change their place for anything else, such as a status.
impl Eq for Strip {}

impl Strip {
    /// The strip as it is drawn. After a move of the user or a change of the
    /// width, the selected tab comes fully into view, clear of the fades.
    pub fn placed(self, widths: &[f32], selected: usize, view: f32, moves: u64) -> Self {
        let mut offset = self.offset;
        if self.seen != Some((moves, view)) {
            if let Some(width) = widths.get(selected) {
                let start = widths[..selected].iter().sum::<f32>() + GAP * selected as f32;
                // Of a tab wider than the strip, the end shows: it has the
                // close button.
                offset = offset.min(start - FADE).max(start + width + FADE - view);
            }
        }
        Self {
            offset: offset.clamp(0., (content(widths) - view).max(0.)),
            seen: Some((moves, view)),
        }
    }

    /// The strip after the wheel turned by `delta`, or `None` when it stays
    /// where it is. Only the larger way counts, so that a swipe to the side
    /// that drifts up or down moves evenly.
    pub fn turned(self, delta: (f32, f32), widths: &[f32], view: f32) -> Option<Self> {
        let delta = if delta.0.abs() >= delta.1.abs() {
            delta.0
        } else {
            delta.1
        };
        let most = (content(widths) - view).max(0.);
        let offset = (self.offset + delta).clamp(0., most);
        (offset != self.offset).then_some(Self { offset, ..self })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use surface::{FontFamily, TextMeasurer, TextStyle};

    /// Ten tabs of 100px each, 6px apart: 1054px in all.
    const TEN: [f32; 10] = [100.; 10];

    #[test]
    fn tabs_that_fit_stay_at_the_start() {
        let strip = Strip::default().placed(&[100.; 3], 2, 400., 1);
        assert_eq!(strip.offset, 0.);
        assert_eq!(cut(strip.offset, &[100.; 3], 400.), (false, false));
        assert_eq!(strip.turned((50., 0.), &[100.; 3], 400.), None);
    }

    #[test]
    fn no_tabs_take_no_room() {
        assert_eq!(content(&[]), 0.);
        assert_eq!(Strip::default().placed(&[], 0, 400., 1).offset, 0.);
    }

    #[test]
    fn the_selected_tab_is_brought_in_clear_of_the_fade() {
        let strip = Strip::default().placed(&TEN, 5, 400., 1);
        // The tab starts at 530 and ends at 630.
        assert_eq!(strip.offset, 630. + FADE - 400.);
        let back = strip.placed(&TEN, 2, 400., 2);
        assert_eq!(back.offset, 212. - FADE);
    }

    #[test]
    fn the_ends_need_no_room_for_a_fade() {
        let last = Strip::default().placed(&TEN, 9, 400., 1);
        assert_eq!(last.offset, content(&TEN) - 400.);
        assert_eq!(cut(last.offset, &TEN, 400.), (true, false));
        let first = last.placed(&TEN, 0, 400., 2);
        assert_eq!(first.offset, 0.);
        assert_eq!(cut(first.offset, &TEN, 400.), (false, true));
    }

    #[test]
    fn only_a_new_move_or_width_brings_the_tab_back() {
        let strip = Strip::default().placed(&TEN, 0, 400., 1);
        let away = strip.turned((300., 0.), &TEN, 400.).unwrap();
        assert_eq!(away.placed(&TEN, 0, 400., 1).offset, 300.);
        // A tab whose name grew does not move the strip.
        let mut grown = TEN;
        grown[1] = 300.;
        assert_eq!(away.placed(&grown, 0, 400., 1).offset, 300.);
        assert_eq!(away.placed(&TEN, 0, 400., 2).offset, 0.);
        assert_eq!(away.placed(&TEN, 0, 300., 1).offset, 0.);
    }

    #[test]
    fn a_tab_wider_than_the_strip_shows_its_end_with_the_close_button() {
        let widths = [100., 500., 100.];
        let strip = Strip::default().placed(&widths, 1, 400., 1);
        // It ends at 606, and the fade after it takes 32 of the 400.
        assert_eq!(strip.offset, 238.);
    }

    /// How far the strip is after the wheel, or `None` when it stays.
    fn turned(offset: f32, delta: (f32, f32), widths: &[f32]) -> Option<f32> {
        let strip = Strip::default().placed(widths, 0, 400., 1);
        let strip = Strip { offset, ..strip };
        strip.turned(delta, widths, 400.).map(|strip| strip.offset)
    }

    #[test]
    fn the_larger_way_of_the_wheel_moves_the_strip() {
        assert_eq!(turned(100., (60., 30.), &TEN), Some(160.));
        assert_eq!(turned(100., (10., -40.), &TEN), Some(60.));
        assert_eq!(turned(100., (-30., 30.), &TEN), Some(70.), "a tie");
    }

    #[test]
    fn a_wheel_that_moves_nothing_says_so() {
        assert_eq!(turned(0., (0., -10.), &TEN), None);
        assert_eq!(turned(654., (0., 10.), &TEN), None);
        assert_eq!(turned(0., (50., 0.), &[100.; 3]), None, "all fit");
        assert_eq!(turned(0., (0., 0.), &TEN), None);
        assert_eq!(turned(0., (0., 10_000.), &TEN), Some(654.));
        assert_eq!(turned(654., (-10_000., 0.), &TEN), Some(0.));
    }

    #[test]
    fn the_kept_widths_do_not_grow_without_end() {
        let mut fonts = Fonts::new();
        for index in 0..4096 {
            fonts.widths.insert((index.to_string(), 0, 400), 0.);
        }
        assert!(fonts.width("name", 13., 500) > 0.);
        assert_eq!(fonts.widths.len(), 1);
    }

    #[test]
    fn a_text_is_as_wide_as_the_font_draws_it() {
        let mut system = surface_wgpu::TextSystem::default();
        for font in crate::fonts() {
            system.add_font(font);
        }
        let texts = [
            "a-very-long-worktree-name-that-goes-on",
            "worktree-0123456789",
            "feature-worktree-mmm",
            "WWWWMMMM@@%%",
            "修正退款流程的購物金問題",
            "refund-退款-42",
            "🚀🔥✅-deploy-👨‍👩‍👧",
            "",
        ];
        for text in texts {
            for size in [11., 12., 13.] {
                for weight in [400, 500] {
                    let style = TextStyle {
                        font_size: size,
                        line_height: None,
                        weight,
                        letter_spacing: 0.,
                        family: FontFamily::Named(crate::look::UI_FONT_FAMILY.to_owned()),
                    };
                    let drawn = system.measure_text(text, &style, None).0;
                    let taken = text_width(text, size, weight);
                    assert!(
                        taken >= drawn && taken <= drawn + 1.,
                        "{text:?} at {size}/{weight}: {taken} for {drawn}"
                    );
                }
            }
        }
    }
}
