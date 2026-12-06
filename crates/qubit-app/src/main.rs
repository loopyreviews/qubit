// No console window behind the app on Windows (`--probe` output still goes to a redirected stream).
#![cfg_attr(windows, windows_subsystem = "windows")]

//! Qubit — Native GPUI Kubernetes IDE styled 1:1 after https://www.Qubit design system.

mod platform;
mod kc;
mod agents;
mod onboarding;
mod settings;
mod snapshot;
mod ssh;
mod updater;
mod views;
mod workspace;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};
use qubit_ui::{Assets, Mode};
use workspace::{Quit, Workspace};

fn main() {
    qubit_kube::ensure_cli_path();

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

    Application::new().with_assets(Assets).run(move |cx: &mut App| {
        qubit_ui::init(cx, forced_mode.unwrap_or(Mode::Light));
        workspace::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let asked: Vec<f32> = std::env::var("QUBIT_SIZE")
            .unwrap_or_default()
            .split('x')
            .filter_map(|v| v.parse().ok())
            .collect();
        let (width, height) = if asked.len() == 2 {
            (asked[0], asked[1])
        } else {
            (1440.0, 900.0)
        };

        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Qubit".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.0), px(15.0))),
            }),
            window_min_size: Some(size(px(960.0), px(640.0))),
            focus: !quiet,
            ..Default::default()
        };

        cx.open_window(options, |window, cx| {
            let mode = forced_mode.unwrap_or_else(|| Mode::from_appearance(window.appearance()));
            qubit_ui::set_mode(cx, mode);
            let view = cx.new(|cx| Workspace::new(window, cx));
            view.update(cx, |ws, cx| ws.start(cx));
            if !quiet {
                let fh = view.read(cx).focus_handle.clone();
                window.focus(&fh);
            }
            view
        })
        .expect("Qubit window opens");

        cx.on_window_closed(|cx| {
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
