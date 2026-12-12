use std::{cell::RefCell, rc::Rc};
use surface_app::Runtime;
use surface_platform::{Clipboard, HostConfig, HostError, Options};

fn main() -> Result<(), HostError> {
    let mut options = Options {
        width: 1280,
        height: 800,
        ..Default::default()
    };
    // `--sample`：顯示範例資料，不啟動任何程式。
    let sample = std::env::args().any(|arg| arg == "--sample");
    // `--smoke`：畫兩個 frame 就關閉，用來確認視窗開得起來。
    if std::env::args().any(|arg| arg == "--smoke") {
        options.close_after_frames = Some(2);
    }
    let mut config = HostConfig::new(options);
    // Surface draws with a default face when a font is missing or broken,
    // without an error, so at least a missing file is reported.
    for file in hangar::FONT_FILES {
        match std::fs::read(file) {
            Ok(font) => config = config.with_font(font),
            Err(error) => eprintln!("hangar: cannot read {file}: {error}"),
        }
    }
    surface_platform::run_with_host_config(config, move |wake, _| {
        let wake = move || wake.wake();
        let app = if sample {
            hangar::app(wake, hangar::Hangar::default())
        } else {
            hangar::live_app(wake, hangar::shell_launch, Clipboard::system())
        };
        let runtime = Runtime::new(app).map_err(|error| HostError::new(error.to_string()))?;
        Ok(Rc::new(RefCell::new(runtime)))
    })
}
