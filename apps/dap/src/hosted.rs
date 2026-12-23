//! Windows that show the Web UI of the connected server.

use std::sync::atomic::{AtomicUsize, Ordering};

use milestones_native::navigation::Navigation;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::utils::config::WindowConfig;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

static PAGES: AtomicUsize = AtomicUsize::new(1);

pub fn open(app: &AppHandle, config: &WindowConfig, url: Url) -> tauri::Result<()> {
    let mut config = config.clone();
    config.url = WebviewUrl::External(url.clone());
    let navigation = Navigation::new(&url);

    // Menu events reach every window, so each has its own id.
    let reload = format!("reload-{}", config.label);
    let item = MenuItemBuilder::with_id(&reload, "Reload")
        .accelerator("Ctrl+R")
        .build(app)?;
    let menu = MenuBuilder::new(app).item(&item).build()?;

    let (handle, page) = (app.clone(), config.clone());
    WebviewWindowBuilder::from_config(app, &config)?
        .on_navigation(move |next| navigation.allows(next))
        .on_new_window(move |next, _| {
            follow(&handle, &page, &url, next);
            NewWindowResponse::Deny
        })
        .menu(menu)
        .on_menu_event(move |window, event| {
            if event.id().as_ref() == reload
                && let Some(webview) = window.app_handle().get_webview_window(window.label())
                && let Err(error) = webview.reload()
            {
                tracing::warn!(error = %error, "native.window.reload.failed");
            }
        })
        .build()?;
    Ok(())
}

/// Links that ask for a new tab: Milestones pages get a window, the rest go to the browser.
fn follow(app: &AppHandle, config: &WindowConfig, server: &Url, next: Url) {
    if next.origin() == server.origin() {
        let mut config = config.clone();
        config.label = format!("page-{}", PAGES.fetch_add(1, Ordering::Relaxed));
        config.visible = true;
        let handle = app.clone();
        let opened = app.run_on_main_thread(move || {
            if let Err(error) = open(&handle, &config, next) {
                tracing::warn!(error = %error, "native.window.open.failed");
            }
        });
        if let Err(error) = opened {
            tracing::warn!(error = %error, "native.window.open.failed");
        }
    } else if matches!(next.scheme(), "https" | "http")
        && let Err(error) = tauri_plugin_opener::open_url(next.as_str(), None::<&str>)
    {
        tracing::warn!(error = %error, "native.link.open.failed");
    }
}
