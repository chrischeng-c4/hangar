//! What is typed in a new tab before its shell runs (#174). It is kept in
//! order and goes into the queue of the tab when the shell is there. A tab
//! that resumes a conversation takes no keys (#217): one before the resume
//! line would stop the resume. The rules are in
//! `docs/window-and-rustermd.md`, "New tabs by mouse or key".

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use surface::{Color, Insets, Length, Node, Role, Style};
use surface_app::{Key, KeyPress, Modifiers, View};
use weave_desktop::{action, Action};

use crate::copies::Copied;
use crate::input;
use crate::live::Live;
use crate::names::CLI;
use crate::sessions::Sessions;
use crate::terminal::{KeyboardFlags, INPUT_LIMIT};
use crate::view::V;
use crate::{Program, Rusterm, Session, Status};

/// The field that has the keyboard while a new tab starts.
pub(crate) const FIELD: &str = "starting-input";
const SCREEN: &str = "starting-screen";

const CLOSED: &str = "the tab was closed";
pub(crate) const NOT_STARTED: &str = "the shell did not start";
pub(crate) const WINDOW_ENDED: &str = "the window has ended";

/// One thing that the user did.
pub(crate) enum Typed {
    Key(KeyPress),
    /// Typed or committed by an input method.
    Text(String),
    /// What the clipboard had at ⌘V, or what a ⌘C that was on its way gives.
    Paste(Option<String>, Option<Arc<Copied>>),
}

impl Typed {
    fn bytes(&self) -> usize {
        match self {
            Self::Key(press) => {
                input::encode(press, false, KeyboardFlags::default()).map_or(0, |bytes| bytes.len())
            }
            Self::Text(text) => text.len(),
            Self::Paste(text, _) => text.as_ref().map_or(0, String::len),
        }
    }

    fn type_into(self, live: &Rc<Live>) {
        match self {
            Self::Key(press) => {
                if let Some(act) = live.key(&press) {
                    act();
                }
            }
            Self::Text(text) => live.text(&text),
            Self::Paste(text, late) => live.paste_text(text, late),
        }
    }
}

/// What a tab has kept. When it goes away without being typed, the log says
/// so, and never what it was.
pub(crate) struct Kept {
    tab_id: String,
    typed: Vec<Typed>,
    bytes: usize,
    refused: bool,
    why: &'static str,
}

impl Drop for Kept {
    fn drop(&mut self) {
        if !self.typed.is_empty() {
            eprintln!(
                "{CLI}: input of the tab {} was not typed, about {} bytes: {}",
                self.tab_id, self.bytes, self.why
            );
        }
    }
}

impl Kept {
    /// Types everything into the tab, in the order in which it came.
    pub(crate) fn type_into(mut self, live: &Rc<Live>) {
        for typed in std::mem::take(&mut self.typed) {
            typed.type_into(live);
        }
    }
}

impl Sessions {
    /// A new tab without a shell. It starts when it is shown, as a saved tab
    /// does (#217), so the thread of the window does not wait for it.
    pub(crate) fn unstarted(
        &self,
        folder: Option<&Path>,
        binding: &crate::profiles::Binding,
    ) -> Session {
        let shown = folder.map_or_else(|| "~".to_owned(), |path| self.shown_folder(path));
        let mut session = Session::new(&shown, None, Program::Shell, Status::Idle);
        session.path = folder.map(Path::to_path_buf);
        session.auth_source = binding.auth_source;
        session
    }

    /// Keeps it until the tab has its shell. The end of a composition can come
    /// after that, and goes in at once.
    pub(crate) fn keep(&self, tab_id: &str, typed: Typed) {
        if let Some(live) = self.live_of_tab(tab_id) {
            typed.type_into(&live);
            return;
        }
        let mut all = self.kept.borrow_mut();
        let kept = all.entry(tab_id.to_owned()).or_insert_with(|| Kept {
            tab_id: tab_id.to_owned(),
            typed: Vec::new(),
            bytes: 0,
            refused: false,
            why: CLOSED,
        });
        let bytes = typed.bytes();
        if kept.bytes + bytes > INPUT_LIMIT {
            if !std::mem::replace(&mut kept.refused, true) {
                eprintln!("{CLI}: the tab {tab_id} takes no more input while it starts");
            }
            return;
        }
        kept.bytes += bytes;
        kept.typed.push(typed);
    }

    pub(crate) fn take_kept(&self, tab_id: &str) -> Option<Kept> {
        self.kept.borrow_mut().remove(tab_id)
    }

    pub(crate) fn drop_kept(&self, tab_id: &str, why: Option<&'static str>) {
        if let Some(mut kept) = self.take_kept(tab_id) {
            kept.why = why.unwrap_or(CLOSED);
            drop(kept);
        }
    }

    /// A workspace has gone with its tabs.
    pub(crate) fn drop_kept_of_closed(&self, rusterm: &Rusterm) {
        let mut kept = self.kept.borrow_mut();
        kept.retain(|tab_id, _| rusterm.place_of(tab_id).is_some());
    }

    pub(crate) fn drop_all_kept(&self, why: &'static str) {
        for (_, mut kept) in self.kept.borrow_mut().drain() {
            kept.why = why;
            drop(kept);
        }
    }

    /// ⌘V, with the clipboard as it is now. Without a text there is nothing to
    /// keep: a shell has no use for a picture.
    fn keep_paste(&self, tab_id: &str) {
        let (text, late) = self.clipboard_now();
        if text.as_ref().is_some_and(|text| !text.is_empty()) || late.is_some() {
            self.keep(tab_id, Typed::Paste(text, late));
        }
    }
}

/// What a key does in a tab that starts, or `None` for a shortcut of the
/// window and for text, which the field gives.
fn keep_key(sessions: &Rc<Sessions>, tab_id: &str, press: &KeyPress) -> Option<Action> {
    let command = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    let (sessions, tab_id) = (Rc::clone(sessions), tab_id.to_owned());
    if press.modifiers == command {
        return match &press.key {
            Key::Character(c) if c.eq_ignore_ascii_case("v") => {
                Some(action(move || sessions.keep_paste(&tab_id)))
            }
            _ => None,
        };
    }
    input::encode(press, false, KeyboardFlags::default())?;
    let press = press.clone();
    Some(action(move || {
        sessions.keep(&tab_id, Typed::Key(press.clone()));
    }))
}

/// The nodes that take the keyboard while a new tab starts.
/// `on_press` gives the keyboard to the field: an input method writes only
/// into a text field.
pub(crate) fn keys_view(sessions: &Rc<Sessions>, tab_id: &str, on_press: Action) -> [V; 2] {
    let fill = Insets::all(0.);
    let screen = Node::new(Role::Group, "Terminal screen")
        .id(SCREEN)
        // Only a focusable node takes a press from the input under it.
        .tab_index(0)
        .focus_color(Color(0, 0, 0, 0))
        .styled(Style::default().absolute(fill));
    let (of, id) = (Rc::clone(sessions), tab_id.to_owned());
    let screen = View::new(screen)
        .on_press_then_focus(on_press, FIELD)
        .translate_command_keys()
        .on_key(move |press: &KeyPress| {
            if let Some(act) = keep_key(&of, &id, press) {
                return Some(act);
            }
            if press.modifiers.meta || press.modifiers.control {
                return None;
            }
            let text = match &press.key {
                Key::Space => " ".to_owned(),
                Key::Character(c) if !c.is_empty() => c.clone(),
                _ => return None,
            };
            let (of, id) = (Rc::clone(&of), id.clone());
            Some(action(move || of.keep(&id, Typed::Text(text.clone()))))
        });
    [field_view(sessions, tab_id), screen]
}

/// The field for the keys. It shows nothing: a composition of an input method
/// is not drawn.
pub(crate) fn field_view(sessions: &Rc<Sessions>, tab_id: &str) -> V {
    let style = Style::default()
        .absolute(Insets {
            left: Length::Px(16.),
            top: Length::Px(16.),
            right: Length::Auto,
            bottom: Length::Auto,
        })
        .width(Length::Px(1.))
        .height(Length::Px(16.))
        .foreground(Color(0, 0, 0, 0));
    let field = Node::new(Role::TextInput, "Terminal input")
        .id(FIELD)
        .text("")
        .focus_color(Color(0, 0, 0, 0))
        .text_input_caret_color(Color(0, 0, 0, 0))
        .styled(style);
    let (keys, key_tab) = (Rc::clone(sessions), tab_id.to_owned());
    let (text, text_tab) = (Rc::clone(sessions), tab_id.to_owned());
    View::new(field)
        .translate_command_keys()
        .on_key(move |press| keep_key(&keys, &key_tab, press))
        .on_input(move |typed| {
            let (of, id) = (Rc::clone(&text), text_tab.clone());
            action(move || of.keep(&id, Typed::Text(typed.clone())))
        })
}
