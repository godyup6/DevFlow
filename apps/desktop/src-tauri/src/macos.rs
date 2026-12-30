use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};
use std::path::Path;
use tauri::{Context, TitleBarStyle, Wry, utils::config::LogicalPosition};

pub fn configure(mut context: Context<Wry>) -> Context<Wry> {
    if let Some(main) = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|window| window.label == "main")
    {
        main.title_bar_style = TitleBarStyle::Overlay;
        main.hidden_title = true;
        main.traffic_light_position = Some(LogicalPosition { x: 17.0, y: 29.0 });
    }
    context
}

pub fn default_application(path: &Path) -> Option<String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let name = NSWorkspace::sharedWorkspace()
        .URLForApplicationToOpenURL(&url)?
        .lastPathComponent()?;
    Some(name.to_string().trim_end_matches(".app").to_string())
}
