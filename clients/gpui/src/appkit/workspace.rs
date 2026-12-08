//! NSWorkspace for a file link's Open in ▸: the code editors macOS offers for a file, and opening
//! the file with one of them.
use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};

/// An app macOS offers for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// The bundle's file name without `.app`, as Finder shows it.
    pub name: String,
    pub bundle: String,
    /// The bundle's path.
    pub path: String,
}

fn file_url(path: &str) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(path))
}

/// The code editors (`link_menu::is_code_editor`) macOS offers to open `path` with, each once,
/// by name.
pub fn editors_for(path: &str) -> Vec<App> {
    let urls = NSWorkspace::sharedWorkspace().URLsForApplicationsToOpenURL(&file_url(path));
    let mut apps: Vec<App> = vec![];
    for url in urls.iter() {
        let Some(app_path) = url.path().map(|p| p.to_string()) else { continue };
        let Some(bundle) = NSBundle::bundleWithURL(&url).and_then(|b| b.bundleIdentifier()).map(|b| b.to_string()) else { continue };
        if !crate::link_menu::is_code_editor(&bundle) || apps.iter().any(|a| a.bundle == bundle) {
            continue;
        }
        let name = app_path.rsplit('/').next().unwrap_or(&app_path).trim_end_matches(".app").to_owned();
        apps.push(App { name, bundle, path: app_path });
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

/// The app macOS opens a file with extension `extension` in by default, by its bundle's path.
pub fn default_app_for(extension: &str) -> Option<String> {
    let name = NSString::from_str(&format!("file.{extension}"));
    let url = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&NSURL::fileURLWithPath(&name))?;
    url.path().map(|p| p.to_string())
}

/// Open web address `url` with the app bundle at `app`, or the system's handler for it when `app`
/// is empty.
pub fn open_url_with(url: &str, app: &str) {
    let ws = NSWorkspace::sharedWorkspace();
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else { return };
    if app.is_empty() {
        ws.openURL(&url);
        return;
    }
    let urls = NSArray::from_retained_slice(&[url]);
    ws.openURLs_withApplicationAtURL_configuration_completionHandler(&urls, &file_url(app), &NSWorkspaceOpenConfiguration::configuration(), None);
}

/// Open `path` with the app bundle at `app`.
pub fn open_with(path: &str, app: &str) {
    let ws = NSWorkspace::sharedWorkspace();
    let urls = NSArray::from_retained_slice(&[file_url(path)]);
    ws.openURLs_withApplicationAtURL_configuration_completionHandler(&urls, &file_url(app), &NSWorkspaceOpenConfiguration::configuration(), None);
}
