use std::{cell::RefCell, ffi::OsString, path::PathBuf, rc::Rc};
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
    let args: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let file = kept_file(&args, std::env::var_os("HOME"));
    let mut config = HostConfig::new(options).with_left_option_as_meta();
    for font in hangar::fonts() {
        config = config.with_font(font);
    }
    surface_platform::run_with_host_config(config, move |wake, _| {
        let wake = move || wake.wake();
        let (launch, clipboard) = (hangar::shell_launch, Clipboard::system());
        let app = if sample {
            hangar::app(wake, hangar::Hangar::default())
        } else {
            hangar::live_app_with_notifier(
                wake,
                launch,
                clipboard,
                file,
                std::sync::Arc::new(hangar::notify::MacOsNotifier),
            )
        };
        let runtime = Runtime::new(app).map_err(|error| HostError::new(error.to_string()))?;
        Ok(Rc::new(RefCell::new(runtime)))
    })
}

/// Where the window keeps its workspaces. `None` for `--sample` and
/// `--smoke`, which neither read nor write it.
fn kept_file(args: &[String], home: Option<OsString>) -> Option<PathBuf> {
    let flag = |flag: &str| args.iter().any(|arg| arg == flag);
    if flag("--sample") || flag("--smoke") {
        return None;
    }
    let home = home.filter(|home| !home.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support/hangar/workspaces.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_window_has_a_file() {
        let at = |args: &[&str], home: Option<&str>| {
            let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
            kept_file(&args, home.map(OsString::from))
        };
        assert_eq!(
            at(&["hangar"], Some("/Users/a")),
            Some(PathBuf::from(
                "/Users/a/Library/Application Support/hangar/workspaces.json"
            ))
        );
        assert_eq!(at(&["hangar", "--sample"], Some("/Users/a")), None);
        assert_eq!(at(&["hangar", "--smoke"], Some("/Users/a")), None);
        assert_eq!(at(&["hangar"], None), None);
        assert_eq!(at(&["hangar"], Some("")), None);
    }
}
