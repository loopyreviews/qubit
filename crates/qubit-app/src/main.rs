// No console window behind the app on Windows (`--probe` output still goes to a redirected stream).
#![cfg_attr(windows, windows_subsystem = "windows")]
// In the browser, `start` below is the entry point.
#![cfg_attr(target_family = "wasm", no_main)]
// The browser build leaves out the desktop-only paths (agents socket, updater, PTYs) that use these.
#![cfg_attr(target_family = "wasm", allow(dead_code, unused_imports, unused_variables))]

//! Qubit — Native GPUI Kubernetes IDE styled 1:1 after https://www.Qubit design system.

mod platform;
mod kc;
mod agents;
mod clusters;
mod columns;
mod mesh;
mod onboarding;
mod settings;
mod snapshot;
mod ssh;
mod updater;
mod views;
#[cfg(target_family = "wasm")]
mod web;
mod workspace;

use gpui::{
    App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};
use qubit_ui::{Assets, Mode};
use workspace::{PopoutSpec, PopoutWindows, Quit, Workspace};

#[cfg(not(target_family = "wasm"))]
/// `QUBIT_LOG=debug` (or info, warn, error) prints gpui's and Qubit's log to stderr.
struct StderrLog(log::LevelFilter);

#[cfg(not(target_family = "wasm"))]
impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= self.0
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

#[cfg(not(target_family = "wasm"))]
fn init_log() {
    let Some(level) = std::env::var("QUBIT_LOG").ok().and_then(|v| v.parse::<log::LevelFilter>().ok()) else { return };
    if log::set_boxed_logger(Box::new(StderrLog(level))).is_ok() {
        log::set_max_level(level);
    }
}

#[cfg(not(target_family = "wasm"))]
fn main() {
    init_log();
    qubit_kube::ensure_cli_path();
    #[cfg(target_os = "linux")]
    appimage_integration();

    // Fast CLI diagnostic probe: `rex --probe <context>` tests live Kubernetes fetch speed & errors.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--probe") {
        let ctx_name = args.get(2).cloned().unwrap_or_else(|| {
            qubit_kube::list_contexts()
                .into_iter()
                .next()
                .map(|c| c.name)
                .unwrap_or_else(|| "demo".into())
        });
        let is_demo = ctx_name == "demo";
        let res = workspace::tokio_rt()
            .block_on(qubit_kube::fetch_cluster_snapshot(&ctx_name, is_demo));
        match res {
            Ok(snap) => {
                let ov = &snap.overview;
                println!(
                    "OK context={} version={} latency={}ms nodes={}/{} pods={}/{} deploys={}/{} services={} helm={} crds={} events={} warnings={}",
                    ov.context_name,
                    ov.k8s_version,
                    ov.latency_ms,
                    ov.nodes_ready,
                    ov.nodes_total,
                    ov.pods_running,
                    ov.pods_total,
                    ov.deployments_ready,
                    ov.deployments_total,
                    ov.services_total,
                    ov.helm_total,
                    ov.crds_total,
                    snap.rows(qubit_kube::ResourceKind::Events).len(),
                    snap.warnings.len()
                );
            }
            Err(e) => {
                eprintln!("ERR context={ctx_name}: {e:#}");
                std::process::exit(1);
            }
        }
        return;
    }

    let quiet = std::env::var_os("QUBIT_SNAPSHOT").is_some();
    let forced_mode = match std::env::var("QUBIT_MODE").ok().as_deref() {
        Some("light") => Some(Mode::Light),
        Some("dark") => Some(Mode::Dark),
        _ => None,
    };
    // `QUBIT_POPOUT=v1|pods|logs|ctx|ns|name|uid` opens the primary window as a panel.
    let initial_popout = std::env::var("QUBIT_POPOUT")
        .ok()
        .and_then(|v| PopoutSpec::parse(&v));
    run(forced_mode, quiet, initial_popout);
}

/// The browser build: reach the host on your Mac first (the contexts list is read synchronously
/// as the workspace opens), then the same app as on the desktop.
#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    // A panic leaves the app's state borrowed and every later frame failing, so the page shows it
    // (with Reload) instead of a frozen window. The previous hook still logs it to the console.
    let logged = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        logged(info);
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        web::signal("qubit-crash", Some(&msg));
    }));
    let popout = web::popout_from_url();
    wasm_bindgen_futures::spawn_local(async {
        if let Err(e) = web::connect().await {
            log::error!("couldn't reach the Qubit host: {e:#}");
            web::signal("qubit-error", Some(&format!("{e:#}")));
            return;
        }
        run(None, false, popout);
    });
}

fn run(forced_mode: Option<Mode>, quiet: bool, popout: Option<PopoutSpec>) {
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        qubit_ui::init(cx, forced_mode.unwrap_or(Mode::Light));
        workspace::bind_keys(cx);
        columns::init(cx);
        cx.set_global(PopoutWindows(std::collections::HashMap::new()));
        cx.on_action(|_: &Quit, cx| cx.quit());

        let asked: Vec<f32> = std::env::var("QUBIT_SIZE")
            .unwrap_or_default()
            .split('x')
            .filter_map(|v| v.parse().ok())
            .collect();
        let (width, height) = if asked.len() == 2 {
            (asked[0], asked[1])
        } else if popout.is_some() {
            (680.0, 920.0)
        } else {
            (1440.0, 900.0)
        };

        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(
                    popout
                        .as_ref()
                        .map(|s| s.title())
                        .unwrap_or_else(|| "Qubit".into())
                        .into(),
                ),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.0), px(15.0))),
            }),
            // A phone's browser is narrower than any desktop window (and QUBIT_SIZE can ask for one).
            window_min_size: (!cfg!(target_family = "wasm") && asked.len() != 2 && popout.is_none())
                .then(|| size(px(960.0), px(640.0))),
            focus: !quiet,
            // Linux: matches the installed app.tryloopy.qubit.desktop, so the dock shows Qubit's icon.
            app_id: Some("app.tryloopy.qubit".into()),
            ..Default::default()
        };

        cx.open_window(options, move |window, cx| {
            let mode = forced_mode.unwrap_or_else(|| Mode::from_appearance(window.appearance()));
            qubit_ui::set_mode(cx, mode);
            let view = cx.new(|cx| match &popout {
                Some(spec) => Workspace::new_popout_primary(window, cx, spec.clone()),
                None => Workspace::new(window, cx),
            });
            view.update(cx, |ws, cx| ws.start(cx));
            #[cfg(target_family = "wasm")]
            web::signal("qubit-ready", None);
            if !quiet {
                let fh = view.read(cx).focus_handle.clone();
                window.focus(&fh, cx);
            }
            view
        })
        .detach_and_log_err(cx);

        cx.on_window_closed(|cx, closed| {
            cx.global_mut::<PopoutWindows>()
                .0
                .retain(|_, h| h.window_id() != closed);
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        if !quiet {
            cx.activate(true);
        }
    });
}

/// Run from an AppImage, Qubit puts itself in the app launcher: a desktop entry pointing at the
/// AppImage (rewritten when it moves) and its icon, both under `~/.local/share`. A `.deb` install
/// already has its own entry, so this does nothing there.
#[cfg(target_os = "linux")]
fn appimage_integration() {
    const ID: &str = "app.tryloopy.qubit";
    let (Some(image), Some(appdir)) = (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR")) else { return };
    if std::path::Path::new(&format!("/usr/share/applications/{ID}.desktop")).exists() {
        return;
    }
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let image = std::path::PathBuf::from(image);
    let quoted = format!("\"{}\"", image.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Qubit\nComment=Kubernetes and SSH in one native app\nExec={quoted} %U\n\
         Icon={ID}\nTerminal=false\nCategories=Development;Network;System;\nStartupWMClass={ID}\nTryExec={}\n",
        image.display()
    );
    let apps = data.join("applications");
    let path = apps.join(format!("{ID}.desktop"));
    if std::fs::read_to_string(&path).ok().as_deref() != Some(entry.as_str()) {
        let _ = std::fs::create_dir_all(&apps);
        let _ = std::fs::write(&path, entry);
    }
    let icon_dir = data.join("icons/hicolor/256x256/apps");
    let icon = icon_dir.join(format!("{ID}.png"));
    if !icon.exists() {
        let _ = std::fs::create_dir_all(&icon_dir);
        let _ = std::fs::copy(std::path::Path::new(&appdir).join(format!("{ID}.png")), &icon);
    }
}
