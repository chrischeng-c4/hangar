use std::{cell::RefCell, rc::Rc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = surface_app::Runtime::new(hangar::Hangar::default())?;
    let mut options = surface_platform::Options {
        width: 1280,
        height: 800,
        ..Default::default()
    };
    // `--smoke`：畫兩個 frame 就關閉，用來確認視窗開得起來。
    if std::env::args().any(|arg| arg == "--smoke") {
        options.close_after_frames = Some(2);
    }
    surface_platform::run_runtime(Rc::new(RefCell::new(runtime)), options)?;
    Ok(())
}
