//! The window of the app: the bundled page asks for a server, and its Web UI takes over from there.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use milestones_native::navigation::Navigation;
use milestones_native::{MAIN, server};
use tauri::webview::DownloadEvent;
use tauri::{AppHandle, Manager, State, Url, Webview, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// The address the Web UI opens to choose another server (`apps/web/src/ios/app.ts`).
const CHANGE_SERVER: &str = "milestones:change-server";
/// The bundled page, which connects by itself unless the person came to change the server.
const CHOOSE: &str = "tauri://localhost/?choose";
/// Tells the Web UI that it runs in this app, and keeps its links in the one window there is.
const SCRIPT: &str = r#"
Object.defineProperty(globalThis, "__MILESTONES_IOS__", { value: true });
addEventListener("click", ({ target }) => {
  const link = target instanceof Element && target.closest("a[target=_blank]");
  if (link && link.origin === location.origin) link.target = "_self";
}, true);
"#;

/// The server that the window may show, once the person connected to one.
#[derive(Clone, Default)]
pub struct Connected(Arc<Mutex<Option<Navigation>>>);

impl Connected {
    fn allows(&self, next: &Url) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|navigation| navigation.allows(next))
    }

    fn set(&self, server: &Url) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Navigation::new(server));
    }
}

pub fn open(app: &AppHandle) -> tauri::Result<()> {
    let connected = Connected::default();
    app.manage(connected.clone());
    let handle = app.clone();
    WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
        .initialization_script(SCRIPT)
        .on_navigation(move |next| follow(&handle, &connected, next))
        .on_download(|webview, event| save(&webview, event))
        .build()?;
    Ok(())
}

/// Whether the window goes to `next`. Other sites open in the browser.
fn follow(app: &AppHandle, connected: &Connected, next: &Url) -> bool {
    if next.scheme() == "tauri" || connected.allows(next) {
        return true;
    }
    if next.as_str() == CHANGE_SERVER {
        // The web view is still deciding about this address, so it gets the next one afterwards.
        let app = app.clone();
        tauri::async_runtime::spawn(async move { choose(&app) });
    } else if matches!(next.scheme(), "https" | "http" | "mailto" | "tel")
        && let Err(error) = app.opener().open_url(next.as_str(), None::<&str>)
    {
        tracing::warn!(error = %error, "native.link.open.failed");
    }
    false
}

fn choose(app: &AppHandle) {
    let page = Url::parse(CHOOSE).map_err(tauri::Error::InvalidUrl);
    if let Err(error) = page.and_then(|page| go(app, page)) {
        tracing::warn!(error = %error, "native.window.navigate.failed");
    }
}

fn go(app: &AppHandle, page: Url) -> tauri::Result<()> {
    app.get_webview_window(MAIN)
        .ok_or(tauri::Error::WindowNotFound)?
        .navigate(page)
}

/// Keeps a download in the app's folder in Files.
fn save(webview: &Webview, event: DownloadEvent<'_>) -> bool {
    match event {
        DownloadEvent::Requested { destination, .. } => {
            let folder = webview.path().document_dir();
            let prepared = folder.and_then(|folder| {
                std::fs::create_dir_all(&folder)?;
                Ok(folder)
            });
            match prepared {
                Ok(folder) => {
                    *destination = unused(&folder, destination);
                    true
                }
                Err(error) => {
                    tracing::warn!(error = %error, "native.download.folder.failed");
                    false
                }
            }
        }
        DownloadEvent::Finished { success, .. } => {
            let message = if success {
                "Saved in the Files app, under On My iPhone, Milestones."
            } else {
                "Couldn’t save the file. Try again."
            };
            webview.dialog().message(message).show(|_| {});
            true
        }
        _ => true,
    }
}

/// `suggested` in `folder`, with a number if there is such a file.
fn unused(folder: &Path, suggested: &Path) -> PathBuf {
    let name = suggested.file_name().unwrap_or("download".as_ref());
    let (stem, extension) = (Path::new(name).file_stem(), Path::new(name).extension());
    let stem = stem.unwrap_or(name).to_string_lossy();
    let extension = extension.map_or(String::new(), |extension| {
        format!(".{}", extension.to_string_lossy())
    });
    let numbered = (2..).map(|number| folder.join(format!("{stem} {number}{extension}")));
    std::iter::once(folder.join(name))
        .chain(numbered)
        .find(|path| !path.exists())
        .unwrap_or_else(|| folder.join(name))
}

/// The server that the person connected to before.
#[tauri::command]
pub fn server(app: AppHandle) -> Option<String> {
    let folder = app.path().app_config_dir().ok()?;
    let saved = server::read(&folder).unwrap_or_else(|error| {
        tracing::warn!(error = %error, "native.server.read.failed");
        None
    })?;
    Some(saved.origin().ascii_serialization())
}

/// Opens the server and remembers it. The bundled page stays when the server does not answer.
#[tauri::command]
pub fn connect(
    app: AppHandle,
    connected: State<'_, Connected>,
    address: &str,
) -> Result<(), &'static str> {
    let server = server::parse(address)?;
    let folder = app.path().app_config_dir().map_err(|_| "No app folder")?;
    server::save(&folder, &server).map_err(|error| {
        tracing::error!(error = %error, "native.server.save.failed");
        "Couldn’t save the server"
    })?;
    connected.set(&server);
    go(&app, server).map_err(|error| {
        tracing::error!(error = %error, "native.window.navigate.failed");
        "Couldn’t open the server"
    })
}

#[cfg(test)]
mod tests {
    use crate::hosted::unused;

    #[test]
    fn numbers_a_download_that_exists() {
        let folder = std::env::temp_dir().join(format!("milestones-ipa-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let suggested = folder.join("elsewhere/plan.zip");
        assert_eq!(unused(&folder, &suggested), folder.join("plan.zip"));
        std::fs::write(folder.join("plan.zip"), "").unwrap();
        assert_eq!(unused(&folder, &suggested), folder.join("plan 2.zip"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
