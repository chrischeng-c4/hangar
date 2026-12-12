use std::{cell::RefCell, rc::Rc};
use surface_app::Runtime;
use surface_platform::{HostError, Options};

fn main() -> Result<(), HostError> {
    let mut options = Options {
        width: 1280,
        height: 800,
        ..Default::default()
    };
    // `--smoke`：畫兩個 frame 就關閉，用來確認視窗開得起來。
    if std::env::args().any(|arg| arg == "--smoke") {
        options.close_after_frames = Some(2);
    }
    surface_platform::run_with_wake(options, |wake| {
        let app = hangar::app(move || wake.wake(), hangar::Hangar::default());
        let runtime = Runtime::new(app).map_err(|error| HostError::new(error.to_string()))?;
        Ok(Rc::new(RefCell::new(runtime)))
    })
}
