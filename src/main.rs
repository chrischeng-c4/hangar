use std::{cell::RefCell, rc::Rc};
use surface_app::Runtime;
use surface_platform::{Clipboard, HostConfig, HostError, Options};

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
    let mut config = HostConfig::new(options);
    // Surface draws with a default face when a font is missing or broken,
    // without an error, so at least a missing file is reported.
    match std::fs::read(hangar::FONT_FILE) {
        Ok(font) => config = config.with_font(font),
        Err(error) => eprintln!("hangar: cannot read {}: {error}", hangar::FONT_FILE),
    }
    surface_platform::run_with_host_config(config, |wake, _| {
        let app = hangar::app_with_shell(
            move || wake.wake(),
            hangar::Hangar::default(),
            hangar::shell_options(),
            Clipboard::system(),
        );
        let runtime = Runtime::new(app).map_err(|error| HostError::new(error.to_string()))?;
        Ok(Rc::new(RefCell::new(runtime)))
    })
}
