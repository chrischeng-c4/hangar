//! The window of a start (#352). See `docs/window-and-rustermd.md`.

use surface::CellGridFit;
use surface_app::{
    AnimationFrame, AnimationUpdate, Appearance, Application, CloseDecision, DisplayContrast,
    LayoutReport, Queue, Shortcut, View,
};
use weave_desktop::{Action, WeaveApp};

pub struct StartWindow {
    app: WeaveApp,
}

impl From<WeaveApp> for StartWindow {
    fn from(app: WeaveApp) -> Self {
        Self { app }
    }
}

impl Application for StartWindow {
    type Message = Action;

    fn title(&self) -> &str {
        self.app.title()
    }

    fn update(&mut self, action: Action) {
        self.app.update(action);
    }

    fn attach_queue(&mut self, queue: Queue<Action>) {
        self.app.attach_queue(queue);
    }

    fn wake(&mut self) {
        self.app.wake();
    }

    fn wake_on_redraw(&self) -> bool {
        self.app.wake_on_redraw()
    }

    fn wake_is_urgent(&self) -> bool {
        self.app.wake_is_urgent()
    }

    fn close_requested(&mut self) -> CloseDecision {
        self.app.close_requested()
    }

    fn text_scale(&self) -> f32 {
        self.app.text_scale()
    }

    fn viewport_changed(&mut self, width: f32, height: f32) -> bool {
        self.app.viewport_changed(width, height)
    }

    fn cell_grid_fit_changed(&mut self, id: &str, fit: CellGridFit) -> bool {
        self.app.cell_grid_fit_changed(id, fit)
    }

    fn layout_changed(&mut self, layout: LayoutReport<'_>) -> bool {
        self.app.layout_changed(layout)
    }

    fn display_contrast_changed(&mut self, contrast: DisplayContrast) -> bool {
        self.app.display_contrast_changed(contrast)
    }

    fn appearance_changed(&mut self, appearance: Appearance) -> bool {
        self.app.appearance_changed(appearance)
    }

    fn animation_frame(&mut self, frame: AnimationFrame<'_>) -> AnimationUpdate {
        self.app.animation_frame(frame)
    }

    fn cancel_transient(&mut self) -> bool {
        self.app.cancel_transient()
    }

    fn shortcuts(&self) -> Vec<Shortcut<Action>> {
        self.app.shortcuts()
    }

    fn view(&self) -> View<Action> {
        self.app.view()
    }
}
