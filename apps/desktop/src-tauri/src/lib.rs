//! The apitorrent desktop app (Tauri 2).
//!
//! The window shows the same web UI the daemon serves, built once from `web/`. Every API
//! call and the sync socket go through Rust (see `commands`), to a remote daemon over
//! strictly verified TLS with a token from the OS keychain, or to the core running in this
//! process. The webview itself never talks to the network.

use apitorrent_text::{Text, text};
mod app_update;
mod backend;
mod commands;
mod finish;
mod language;
mod links;
mod local;
mod mapping;
mod media;
mod notify;
mod pairing;
mod profiles;
mod save_queue;
mod saving;
mod shares;
mod single_instance;
mod state;
#[cfg(any(windows, target_os = "macos"))]
mod system_trash;
mod theme;

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Emitter as _, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

use crate::state::{AppState, Dirs};

pub(crate) const MAIN_WINDOW: &str = "main";

/// Show, unminimise and focus the main window.
pub(crate) fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Pages the window may show: the app's own bundled UI (and Vite, in development builds).
/// Anything else opens in the default browser instead.
fn is_app_url(url: &url::Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    match url.scheme() {
        "tauri" => host == "localhost",
        "http" | "https" if host == "tauri.localhost" => true,
        "http" if cfg!(debug_assertions) => host == "localhost" && url.port() == Some(5173),
        _ => false,
    }
}

/// Open an address from a page in the default browser, or the mail program.
fn open_outside(url: &url::Url) {
    if !matches!(url.scheme(), "http" | "https" | "mailto") {
        return;
    }
    if let Err(e) = tauri_plugin_opener::open_url(url.as_str(), None::<&str>) {
        tracing::warn!(error = %e, "couldn't open a link");
    }
}

/// For automated GUI tests of a development build on Windows:
/// `APITORRENT_WEBVIEW_DEBUG_PORT=<port>` opens WebView2's DevTools protocol on
/// 127.0.0.1:<port> (Playwright attaches with `connect_over_cdp`) and mutes the webview.
/// Tauri passes its own browser arguments, so WebView2's environment variable for this is
/// ignored. Release builds never read it.
#[cfg(all(debug_assertions, windows))]
fn automation_args<R: Runtime, M: tauri::Manager<R>>(
    builder: WebviewWindowBuilder<'_, R, M>,
) -> WebviewWindowBuilder<'_, R, M> {
    let Some(port) = std::env::var("APITORRENT_WEBVIEW_DEBUG_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
    else {
        return builder;
    };
    tracing::warn!(
        port,
        "WebView2 DevTools protocol open on 127.0.0.1 (development build)"
    );
    // Wry's defaults first: setting the arguments replaces them.
    builder.additional_browser_args(&format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection          --remote-debugging-address=127.0.0.1 --remote-debugging-port={port} --mute-audio"
    ))
}

#[cfg(not(all(debug_assertions, windows)))]
fn automation_args<R: Runtime, M: tauri::Manager<R>>(
    builder: WebviewWindowBuilder<'_, R, M>,
) -> WebviewWindowBuilder<'_, R, M> {
    builder
}

/// Open one of the app's pages in a window: hidden until it has the saved theme (never a
/// white flash), and with links to anywhere else sent to the default browser.
fn app_window<R: Runtime, M: Manager<R>>(
    manager: &M,
    label: &str,
    url: WebviewUrl,
    title: &str,
    size: (f64, f64),
    min_size: (f64, f64),
) -> tauri::Result<WebviewWindow<R>> {
    let theme = theme::load(&manager.state::<AppState>().dirs.config);
    let builder = automation_args(WebviewWindowBuilder::new(manager, label, url));
    let window = builder
        .title(title)
        .inner_size(size.0, size.1)
        .min_inner_size(min_size.0, min_size.1)
        .theme(theme.window_theme())
        .visible(false)
        .on_navigation(|url| {
            if is_app_url(url) {
                return true;
            }
            open_outside(url);
            false
        })
        // Links for a new tab (`target="_blank"`) don't navigate. The app's own pages get
        // windows from `window_open` only.
        .on_new_window(|url, _| {
            if !is_app_url(&url) {
                open_outside(&url);
            }
            NewWindowResponse::Deny
        })
        .build()?;
    if let Err(e) = theme::apply(&window, theme) {
        tracing::warn!(error = %e, "couldn't apply the window theme");
    }
    window.show()?;
    Ok(window)
}

/// Labels of the windows opened by [`window_open`] start with this. The capability file
/// grants them the same as the main window.
const PAGE_WINDOW_PREFIX: &str = "page";

/// An app path a page window may open (`/torrent/<id>`, `/s/<slug>/torrent/<id>`): absolute,
/// no `..`, nothing but URL-safe path characters. Returns the window label for it: one
/// window per page.
fn page_window_label(path: &str) -> Option<String> {
    let ok = path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= 512
        && !path.split('/').any(|s| s == "." || s == "..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.~%".contains(&b));
    ok.then(|| {
        let tail: String = path
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("{PAGE_WINDOW_PREFIX}{tail}")
    })
}

/// Update the calling window's OS title bar text.
// Tauri hands commands their arguments by value.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
fn window_title<R: Runtime>(window: WebviewWindow<R>, title: &str) -> Result<(), Text> {
    let trimmed = title.trim();
    let next = if trimmed.is_empty() {
        "apitorrent"
    } else {
        trimmed
    };
    window.set_title(next).map_err(Text::raw)
}

/// Open an app page (a torrent's details) in a window of its own, or bring its window
/// forward. These windows don't depend on the main one: closing the main window (which only
/// hides it) leaves them open. Async, as Windows deadlocks building a window in a sync command.
#[tauri::command]
async fn window_open<R: Runtime>(app: AppHandle<R>, path: String) -> Result<(), Text> {
    let label = page_window_label(&path).ok_or(text!("not one of the app's pages"))?;
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let url = WebviewUrl::App(path.trim_start_matches('/').into());
    app_window(
        &app,
        &label,
        url,
        "apitorrent",
        (900.0, 680.0),
        (480.0, 360.0),
    )
    .map_err(Text::raw)?;
    Ok(())
}

fn dirs() -> Dirs {
    let project = directories::ProjectDirs::from("", "", "apitorrent")
        .expect("the OS reports a home directory");
    let desktop = project.data_dir().join("desktop");
    let downloads = directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| desktop.join("downloads"))
        .join("apitorrent");
    Dirs {
        config: project.config_dir().join("desktop"),
        data: desktop,
        downloads,
    }
}

const TRAY: &str = "main";

fn tray_menu<R: Runtime>(app: &impl tauri::Manager<R>) -> tauri::Result<Menu<R>> {
    let show = text!("Show apitorrent").shown();
    let show = MenuItem::with_id(app, "show", show, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", text!("Quit").shown(), true, None::<&str>)?;
    Menu::with_items(app, &[&show, &PredefinedMenuItem::separator(app)?, &quit])
}

/// The tray menu again, in the language that the app has now.
pub(crate) fn translate_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    match app.tray_by_id(TRAY) {
        Some(tray) => tray.set_menu(Some(tray_menu(app)?)),
        None => Ok(()),
    }
}

fn tray<R: Runtime>(app: &tauri::App<R>) -> tauri::Result<()> {
    let menu = tray_menu(app)?;
    let mut builder = TrayIconBuilder::with_id(TRAY)
        .tooltip("apitorrent")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// How files being saved reach their server and the windows.
fn save_links<R: Runtime>(app: &AppHandle<R>) -> save_queue::Links {
    let (asking, telling) = (app.clone(), app.clone());
    save_queue::Links {
        ask: Box::new(move |ask| {
            let app = asking.clone();
            Box::pin(async move {
                let state = app.state::<AppState>();
                let server = state.backend_of(&ask.profile).await?;
                server
                    .open(&ask.path, ask.range.as_deref(), ask.tag.as_deref())
                    .await
                    .map_err(save_queue::NoAnswer::Failed)
            })
        }),
        tell: Box::new(move |view| {
            if let Err(e) = telling.emit("apitorrent://saves", view) {
                tracing::warn!(error = %e, "couldn't tell the windows about the downloads");
            }
        }),
    }
}

pub fn run() {
    let dirs = dirs();
    apitorrent_text::set_default(language::load(&dirs.config));
    if single_instance::preflight() == single_instance::StartupAction::Exit {
        return;
    }

    apitorrent_log::init(
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
    );

    let app = tauri::Builder::default()
        // First, so a second launch hands its arguments over and exits before anything
        // else starts (a second core would fight over the database and ports).
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            // Magnet links in a second launch's arguments reach the deep-link handler below
            // (the plugin's `deep-link` feature forwards them); only files are taken here.
            let links = links::from_args(argv.iter().skip(1), std::path::Path::new(&cwd));
            state::deliver_links(app, links::without_magnets(links));
            show_main_window(app);
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
        // Only for `commands`, which ask where files are and go: the page has no dialog permission of its own.
        .plugin(tauri_plugin_dialog::init())
        .plugin(app_update::plugin())
        .manage(AppState::new(dirs, Arc::new(profiles::Keychain)))
        .manage(app_update::AppUpdates::default())
        .register_asynchronous_uri_scheme_protocol(media::SCHEME, |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(media::answer(&app, request).await);
            });
        })
        .invoke_handler(tauri::generate_handler![
            commands::desktop_state,
            commands::profile_save,
            commands::profile_delete,
            commands::profile_activate,
            commands::profile_disconnect,
            commands::trust_probe,
            commands::trust_pair,
            commands::api_request,
            commands::sync_open,
            commands::sync_close,
            commands::take_pending_links,
            commands::mappings_check,
            commands::mapping_suggestions,
            commands::path_action,
            commands::path_available,
            commands::pick_folder,
            commands::save_torrent,
            commands::save_backup,
            commands::save_log,
            commands::media_close,
            saving::check_content,
            saving::save_content,
            saving::saves_list,
            saving::saves_stop,
            saving::saves_remove,
            saving::saves_retry,
            saving::saves_clear,
            saving::saves_at_once,
            saving::saves_temporary_names,
            saving::save_playlist,
            saving::save_tv_config,
            commands::open_backup,
            commands::device_pair_start,
            commands::device_pair_poll,
            commands::device_pair_open,
            commands::device_pair_cancel,
            commands::browser_sign_in,
            theme::theme_set,
            language::language_set,
            window_open,
            window_title,
            app_update::app_update_check,
            app_update::app_update_install,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            app_window(
                app,
                MAIN_WINDOW,
                WebviewUrl::App("index.html".into()),
                "apitorrent",
                (1280.0, 800.0),
                (720.0, 480.0),
            )?;

            tray(app)?;

            // magnet: links while running: from macOS open events, or from a second launch
            // on Windows and Linux, forwarded by the single-instance plugin.
            {
                use tauri_plugin_deep_link::DeepLinkExt as _;
                let h = handle.clone();
                app.deep_link().on_open_url(move |event| {
                    state::deliver_links(&h, links::from_urls(&event.urls()));
                });
                // A development build isn't installed, so nothing registered the scheme.
                #[cfg(all(debug_assertions, any(windows, target_os = "linux")))]
                if let Err(e) = app.deep_link().register_all() {
                    tracing::warn!(error = %e, "couldn't register the magnet: handler");
                }
            }

            // Links on this launch's command line.
            let cwd = std::env::current_dir().unwrap_or_default();
            state::deliver_links(&handle, links::from_args(std::env::args().skip(1), &cwd));

            app_update::spawn_daily(handle.clone());
            app.state::<AppState>().saves.start(save_links(&handle));

            // Reconnect with the last profile.
            let state = app.state::<AppState>();
            let active = state.store.lock().expect("not poisoned").active().cloned();
            if let Some(profile) = active {
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let state = h.state::<AppState>();
                    if let Err(e) = state::connect(&h, &state, profile).await {
                        tracing::warn!(error = %e, "couldn't reconnect with the last profile");
                    }
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps apitorrent running in the tray: downloads go on, and
            // notifications still arrive. Quit from the tray menu.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == MAIN_WINDOW
            {
                api.prevent_close();
                let _ = window.hide();
            }
            // The OS theme changed under a window following it: repaint the background.
            if let WindowEvent::ThemeChanged(t) = event
                && let Some(w) = window.app_handle().get_webview_window(window.label())
            {
                theme::follow(&w, *t);
            }
        })
        .build(tauri::generate_context!())
        .expect("the app failed to start");

    app.run(|app, event| match event {
        tauri::RunEvent::ExitRequested { .. } => {
            // Save a local core's state before the process ends.
            let state = app.state::<AppState>();
            tauri::async_runtime::block_on(state::disconnect(&state));
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Opened { urls } => {
            // `.torrent` files; the deep-link plugin turns magnet URLs into its own event.
            state::deliver_links(app, links::without_magnets(links::from_urls(&urls)));
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_apps_own_pages_load_in_the_window() {
        let ok = |s: &str| is_app_url(&url::Url::parse(s).unwrap());
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/"));
        assert!(ok("https://tauri.localhost/account"));
        assert!(!ok("https://seedbox.example/"));
        assert!(!ok("http://tauri.localhost.evil.example/"));
        assert!(!ok("tauri://evil/"));
        assert!(!ok("file:///C:/x.html"));
        assert_eq!(ok("http://localhost:5173/"), cfg!(debug_assertions));
        assert!(!ok("http://localhost:8742/"));
    }

    #[test]
    fn page_windows_open_only_app_paths() {
        assert_eq!(
            page_window_label("/torrent/ab12").as_deref(),
            Some("page_torrent_ab12")
        );
        assert_eq!(
            page_window_label("/s/tv/torrent/ab12").as_deref(),
            Some("page_s_tv_torrent_ab12")
        );
        assert!(page_window_label("torrent/ab12").is_none());
        assert!(page_window_label("//evil.example/x").is_none());
        assert!(page_window_label("/torrent/../../x").is_none());
        assert!(page_window_label("/torrent/a?b").is_none());
        assert!(page_window_label(r"/torrent/a\b").is_none());
        assert!(page_window_label("https://evil.example/").is_none());
    }
}
