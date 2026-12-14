//! The "New workspace" dialog: Surface's basic dialog and outlined text
//! fields in the colors of hangar.

use std::rc::Rc;
use std::sync::OnceLock;

use surface::{Align, Length, Node, Role, Style};
use surface_app::{CursorStyle, DisplayContrast, Key, ModalDismissal, View};
use surface_material::shape::LayoutDirection;
use surface_material::{
    BasicDialogConfirmOptions, BasicDialogConfirmStyle, BasicDialogContent, BasicDialogOptions,
    MaterialSymbol, OutlinedTextFieldOptions, TextFieldAdornments, TextFieldAppearance, Theme,
};
use weave_desktop::action;

use crate::look::{
    DIALOG, ERROR, ON_SECONDARY_CONTAINER, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, PRIMARY,
    SECONDARY_CONTAINER, SURFACE_HIGH,
};
use crate::new_workspace::Form;
use crate::sessions::Sessions;
use crate::view::{group, mono, pad, spacer, symbol, V};
use crate::Shared;

const ROW_HEIGHT: f32 = 36.;
/// The rows in sight; the list scrolls to the others.
const ROWS_IN_SIGHT: usize = 5;

/// Surface's dark theme with the colors the dialog draws with.
pub(crate) fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let mut theme = Theme::dark();
        let colors = &mut theme.colors;
        colors.primary = PRIMARY;
        colors.secondary = PRIMARY;
        colors.surface = DIALOG;
        colors.surface_container_high = DIALOG;
        colors.on_surface = ON_SURFACE;
        colors.on_surface_variant = ON_SURFACE_VARIANT;
        colors.outline = OUTLINE;
        colors.error = ERROR;
        colors.on_error_container = ERROR;
        theme
    })
}

/// The dialog, to be mounted beside the window. `None` only for a window
/// that has no size.
pub(crate) fn new_workspace(form: &Form, state: Shared, sessions: &Rc<Sessions>) -> Option<V> {
    let theme = theme();
    let close = || {
        let sessions = Rc::clone(sessions);
        action(move || crate::close_workspace_dialog(state, &sessions))
    };
    let submit = {
        let sessions = Rc::clone(sessions);
        move || {
            let sessions = Rc::clone(&sessions);
            action(move || crate::submit_workspace(state, &sessions))
        }
    };

    let mut folder_opts =
        OutlinedTextFieldOptions::new(form.folder_field(), "Folder", &form.folder);
    folder_opts.error = form.error;
    let typed = Rc::clone(sessions);
    let key_sessions = Rc::clone(sessions);
    let enter = submit.clone();
    let folder = theme
        .text_fields_for(DisplayContrast::Normal)
        .caret_at_end_on_value_change()
        .with_key_handler(move |press| {
            if !press.modifiers.is_empty() {
                return None;
            }
            match press.key {
                Key::ArrowDown => {
                    let sessions = Rc::clone(&key_sessions);
                    Some(action(move || crate::choose_folder(state, &sessions, true)))
                }
                Key::ArrowUp => {
                    let sessions = Rc::clone(&key_sessions);
                    Some(action(move || {
                        crate::choose_folder(state, &sessions, false)
                    }))
                }
                Key::Tab => {
                    let has_rows = state
                        .0
                        .with(|hangar| hangar.form.as_ref().is_some_and(|f| !f.rows.is_empty()));
                    if !has_rows {
                        return None;
                    }
                    let sessions = Rc::clone(&key_sessions);
                    Some(action(move || crate::complete_folder(state, &sessions)))
                }
                _ => None,
            }
        })
        .single_line(
            TextFieldAppearance::Outlined,
            folder_opts,
            TextFieldAdornments::default(),
            None,
            move |text| {
                let sessions = Rc::clone(&typed);
                action(move || crate::type_folder(state, &sessions, text.clone()))
            },
            move || Some(enter()),
        )?;

    let name = form.name_shown(sessions.home());
    let enter = submit.clone();
    let name = theme.outlined_text_field_with_submit(
        OutlinedTextFieldOptions::new("workspace-name", "Name", &name),
        move |text| {
            action(move || {
                state.1.update(|hangar| {
                    if let Some(form) = &mut hangar.form {
                        form.name = Some(text.clone());
                    }
                });
            })
        },
        move || Some(enter()),
    )?;

    let hint = View::new(
        Node::new(
            Role::Group,
            "↑↓ choose · Tab complete · Enter create · Esc cancel",
        )
        .id("workspace-dialog-hint")
        .styled(Style::row().height(Length::Px(18.)).align(Align::Center)),
    )
    .children([mono(
        "↑↓ choose · Tab complete · Enter create · Esc cancel",
        11.,
        ON_SURFACE_VARIANT,
    )]);

    let mut extra = vec![folder];
    if !form.rows.is_empty() {
        extra.push(list(form, state, sessions));
    }
    extra.push(name);
    extra.push(hint);

    theme.basic_dialog_with_confirm(
        BasicDialogOptions {
            id: "new-workspace-dialog",
            label: "New workspace",
            heading: Some("New workspace"),
            supporting: Some("New tabs in this workspace start in its folder."),
            icon: None,
            window_size: sessions.viewport(),
            preferred_width: 520.,
            direction: LayoutDirection::LeftToRight,
            dismissal: ModalDismissal::Escape,
            alert: false,
            initial_focus: Some(form.folder_field()),
            restore_focus_to: None,
        },
        BasicDialogContent {
            extra,
            confirm: ("Create", submit()),
            cancel: Some(("Cancel", close())),
            on_dismiss: close(),
        },
        BasicDialogConfirmOptions {
            style: BasicDialogConfirmStyle::Filled,
            disabled: form.checking,
        },
    )
}

/// The folders that match what is typed. A click takes one.
fn list(form: &Form, state: Shared, sessions: &Rc<Sessions>) -> V {
    let rows = &form.rows;
    let height = rows.len().min(ROWS_IN_SIGHT) as f32 * ROW_HEIGHT;
    let style = Style::column()
        .height(Length::Px(height))
        .radius(12.)
        .clip(true)
        .background(SURFACE_HIGH);
    let rows = rows.iter().enumerate().map(|(index, folder)| {
        let chosen = form.chosen() == Some(index);
        let ink = if chosen {
            ON_SECONDARY_CONTAINER
        } else {
            ON_SURFACE
        };
        let mut children = vec![
            pad(4.),
            symbol(
                &format!("folder-row-{index}-symbol"),
                MaterialSymbol::Folder,
                ON_SURFACE_VARIANT,
            ),
            mono(&folder.path, 13., ink),
            spacer(),
        ];
        if folder.git {
            children.push(mono("git", 11., OUTLINE));
        }
        children.push(pad(4.));
        let mut style = Style::row()
            .height(Length::Px(ROW_HEIGHT))
            .radius(8.)
            .gap(10.)
            .align(Align::Center)
            .state_layer(ON_SURFACE);
        if chosen {
            style = style.background(SECONDARY_CONTAINER);
        }
        let sessions = Rc::clone(sessions);
        let path = folder.path.clone();
        // Not a Tab stop: Tab goes from the field to the next one.
        let row = Node::new(Role::Button, &folder.path)
            .id(format!("folder-row-{index}"))
            .tab_index(-1)
            .styled(style);
        View::new(row)
            .children(children)
            .cursor(CursorStyle::Pointer)
            .on_press(action(move || {
                crate::take_folder(state, &sessions, path.clone())
            }))
    });
    let column = group("", Style::column(), rows);
    View::new(
        Node::new(Role::Group, "Folders")
            .id("folder-list")
            .styled(style),
    )
    .children([column])
    .vertical_touch_scroll()
    .accessibility_scroll_pages()
}
