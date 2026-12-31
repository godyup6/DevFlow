use nsh_core::prelude::*;
use nsh_platform_macos as platform;
mod canvas;
mod cards;
mod chrome;
mod flows;
mod graph;
mod icons;
mod interaction;
mod projects;
mod runs;
#[cfg(test)]
mod tests;
mod workspace;
use std::time::{Duration, Instant};

const APP_ID: &str = "local.devflow.nsh.prototype";

#[component]
pub fn Workspace() -> impl IntoElement {
    let overview = std::env::args().any(|a| a == "--probe-all");
    let probe = overview || std::env::args().any(|a| a == "--probe");
    let board = workspace::Board::new(probe || std::env::args().any(|a| a == "--stress"));
    set_interval(Duration::from_secs(2), move || board.advance_runs());
    let last_tick = stored(nsh_core::time::now());
    let pending = stored(0_u128);
    set_interval(Duration::from_millis(20), move || {
        let now = nsh_core::time::now();
        let elapsed = now.saturating_duration_since(last_tick.replace(now));
        board.pan_marquee(elapsed.as_secs_f32().min(0.05));
        if !board.running.get_untracked() || !untracked(|| board.has_active_flow()) {
            return;
        }
        // Count elapsed periods across delayed timer wakes. Limit catch-up
        // after a sleeping Mac to a quarter second of simulated updates.
        let due = pending.with(|value| {
            *value += elapsed.min(Duration::from_millis(250)).as_nanos()
                * u128::from(board.rate.get_untracked());
            let count = *value / 1_000_000_000;
            *value %= 1_000_000_000;
            count
        });
        for _ in 0..due {
            board.graph().tick();
        }
    });
    if probe {
        if overview {
            set_timeout(Duration::from_millis(500), move || board.fit());
        }
        set_timeout(Duration::from_secs(1), move || {
            let start = Instant::now();
            let graph = board.graph();
            let first = graph.count.get_untracked();
            let bounds = board.bounds.get_untracked();
            let camera = graph.camera.get_untracked();
            let visible = graph.tasks.with_untracked(|tasks| {
                tasks
                    .iter()
                    .filter(|t| camera.visible(t.snapshot_frame(), bounds))
                    .count()
            });
            let (mounts, cards, wires) = board.stats.with(|s| (s.mounts, s.cards, s.wires));
            println!(
                "viewport={}x{} visible={visible} scale={:.3}",
                bounds.x, bounds.y, camera.scale
            );
            set_timeout(Duration::from_secs(10), move || {
                let events = graph.count.get_untracked() - first;
                board.stats.with(|s| {
                    println!(
                        "seconds={:.3} events={} new_mounts={} card_paints={} edge_paints={}",
                        start.elapsed().as_secs_f64(),
                        events,
                        s.mounts - mounts,
                        s.cards - cards,
                        s.wires - wires
                    )
                });
                platform::quit_app();
            });
        });
    }
    let mut attributes = nsh_core::desktop::WindowAttributes::default();
    let mut title_bar = nsh_core::desktop::TitleBarOptions::default();
    title_bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
    title_bar.height = Some(px(54.));
    attributes.title_bar = Some(title_bar);
    attributes.min_size = Some(Some(size(px(990.0), px(650.0))));
    nsh_core::element::desktop::window()
        .id("main")
        .attributes(attributes)
        .title("DevFlow · NSH 原型".to_owned())
        .default_size(size(px(1400.0), px(860.0)))
        .content(move || chrome::shell(board))
}

fn main() -> std::process::ExitCode {
    platform::set_ui_sets(vec![nsh_base::registry()]);
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<Workspace>().app_id(APP_ID)),
        platform::AppOptions {
            title: "DevFlow · NSH 原型".into(),
            app_id: APP_ID.into(),
            size: (1400, 860),
            ..Default::default()
        },
    )
}
