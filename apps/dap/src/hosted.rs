//! Windows that show the Web UI of the connected server.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[cfg(target_os = "macos")]
use tauri::menu::Menu;
#[cfg(not(target_os = "macos"))]
use tauri::menu::MenuBuilder;
use tauri::menu::{MenuItem, MenuItemBuilder};
use tauri::utils::config::WindowConfig;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

static PAGES: AtomicUsize = AtomicUsize::new(1);

/// Keeps a window on its server, except while a sign-in provider has it.
struct Navigation {
    server: Url,
    signing_in: AtomicBool,
}

impl Navigation {
    fn new(server: &Url) -> Self {
        Self {
            server: server.clone(),
            signing_in: AtomicBool::new(false),
        }
    }

    /// A provider's address names the page on this server to return to. From there the provider
    /// may use pages of its own until it does.
    fn allows(&self, next: &Url) -> bool {
        if next.origin() == self.server.origin() {
            self.signing_in.store(false, Ordering::Relaxed);
            return true;
        }
        if next.scheme() != "https" {
            return false;
        }
        let returns = next.query_pairs().any(|(_, value)| {
            Url::parse(&value).is_ok_and(|url| url.origin() == self.server.origin())
        });
        if returns {
            self.signing_in.store(true, Ordering::Relaxed);
        }
        returns || self.signing_in.load(Ordering::Relaxed)
    }
}

pub fn open(app: &AppHandle, config: &WindowConfig, url: Url) -> tauri::Result<()> {
    let mut config = config.clone();
    config.url = WebviewUrl::External(url.clone());
    let navigation = Navigation::new(&url);

    let (handle, page) = (app.clone(), config.clone());
    let window = WebviewWindowBuilder::from_config(app, &config)?
        .on_navigation(move |next| navigation.allows(next))
        .on_new_window(move |next, _| {
            follow(&handle, &page, &url, next);
            NewWindowResponse::Deny
        });

    // WKWebView cancels downloads without a handler. It saves them to the downloads folder.
    #[cfg(target_os = "macos")]
    let window = window.on_download(|_, _| true);

    // Menu events reach every window, so each has its own id.
    #[cfg(not(target_os = "macos"))]
    let window = {
        let id = format!("reload-{}", config.label);
        let menu = MenuBuilder::new(app)
            .item(&reload_item(app, &id)?)
            .build()?;
        window.menu(menu).on_menu_event(move |window, event| {
            if event.id().as_ref() == id
                && let Some(webview) = window.app_handle().get_webview_window(window.label())
            {
                reload(&webview);
            }
        })
    };

    window.build()?;
    Ok(())
}

/// macOS has one menu for the whole app: the usual one, with Reload for the window in front.
#[cfg(target_os = "macos")]
pub fn menu(app: &AppHandle) -> tauri::Result<()> {
    const RELOAD: &str = "reload";

    let menu = Menu::default(app)?;
    for item in menu.items()? {
        if let Some(view) = item.as_submenu()
            && view.text()? == "View"
        {
            view.prepend(&reload_item(app, RELOAD)?)?;
        }
    }
    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        if event.id().as_ref() == RELOAD
            && let Some(window) = app
                .webview_windows()
                .values()
                .find(|window| window.is_focused().unwrap_or(false))
        {
            reload(window);
        }
    });
    Ok(())
}

fn reload_item(app: &AppHandle, id: &str) -> tauri::Result<MenuItem<tauri::Wry>> {
    MenuItemBuilder::with_id(id, "Reload")
        .accelerator("CmdOrCtrl+R")
        .build(app)
}

fn reload(window: &WebviewWindow) {
    if let Err(error) = window.reload() {
        tracing::warn!(error = %error, "native.window.reload.failed");
    }
}

/// Links that ask for a new tab: Milestones pages get a window, the rest go to the browser.
fn follow(app: &AppHandle, config: &WindowConfig, server: &Url, next: Url) {
    if next.origin() == server.origin() {
        let mut config = config.clone();
        config.label = format!("page-{}", PAGES.fetch_add(1, Ordering::Relaxed));
        config.visible = true;
        let handle = app.clone();
        // WebView2 cannot create a window inside this event, so another thread asks for it.
        std::thread::spawn(move || {
            if let Err(error) = open(&handle, &config, next) {
                tracing::warn!(error = %error, "native.window.open.failed");
            }
        });
    } else if matches!(next.scheme(), "https" | "http")
        && let Err(error) = tauri_plugin_opener::open_url(next.as_str(), None::<&str>)
    {
        tracing::warn!(error = %error, "native.link.open.failed");
    }
}

#[cfg(test)]
mod tests {
    use tauri::Url;

    use crate::hosted::Navigation;

    const PROVIDER: &str = "https://auth.example.com/authorize?redirect_uri=https%3A%2F%2Fmilestones.example.com%2Fauth%2Fcallback";

    fn url(value: &str) -> Url {
        Url::parse(value).expect("address")
    }

    #[test]
    fn stays_on_the_server() {
        let navigation = Navigation::new(&url("https://milestones.example.com"));
        assert!(navigation.allows(&url("https://milestones.example.com/#/projects")));
        for other in [
            "https://example.com/",
            "https://milestones.example.com:8443/",
            "https://example.com/?next=https://milestones.example.com.example.com/",
            "http://auth.example.com/?rd=https://milestones.example.com/",
        ] {
            assert!(!navigation.allows(&url(other)), "allowed {other}");
        }
    }

    #[test]
    fn follows_a_provider_until_it_returns() {
        let navigation = Navigation::new(&url("https://milestones.example.com"));
        let consent = url("https://auth.example.com/consent");
        assert!(!navigation.allows(&consent));
        assert!(navigation.allows(&url(PROVIDER)));
        assert!(navigation.allows(&consent));
        assert!(!navigation.allows(&url("http://auth.example.com/consent")));
        assert!(navigation.allows(&url("https://milestones.example.com/auth/callback?code=1")));
        assert!(!navigation.allows(&consent));
    }
}
