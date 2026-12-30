use super::*;
use nsh_engine::{EngineConfig, Root};
use nsh_testing::{Headless, LayoutNode, TouchAction, TouchPointer};

fn app() -> Headless {
    let mut config = EngineConfig::new(Root::of::<Workspace>());
    config.clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    config.viewport = size(px(1400.0), px(860.0));
    config.environment.os = nsh_core::platform::Os::MacOs;
    let mut ui =
        Headless::start_with_text_engine(config, platform::CoreTextEngine::default).unwrap();
    ui.wait_for("id:node-3").unwrap();
    ui
}

fn layout(ui: &Headless, id: &str) -> LayoutNode {
    ui.screen()
        .layout_nodes()
        .into_iter()
        .find(|node| node.test_id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("missing {id}"))
}

fn touches(ui: &mut Headless, actions: Vec<TouchAction>) {
    ui.touch(&[TouchPointer::new(1, actions)]).unwrap();
}

fn start(at: Point<Points>) -> TouchAction {
    TouchAction::Down {
        target: "id:stage".into(),
        position: Some(at),
    }
}

fn updates(ui: &Headless) -> u64 {
    ui.screen()
        .texts()
        .iter()
        .find_map(|s| {
            s.strip_prefix("已接收 ")?
                .strip_suffix(" 次更新")?
                .parse()
                .ok()
        })
        .unwrap()
}

#[test]
fn active_window_keeps_ids_focus_and_draft() {
    let mut ui = app();
    ui.press("id:flow-2").unwrap();
    ui.wait_for("500 个任务   ·   1000 条依赖").unwrap();
    ui.type_text("id:draft", "原生输入").unwrap();
    let tracked = || ["draft", "edges", "node-0", "stage", "zoom", "selection"];
    let before = tracked().map(|key| layout(&ui, key));
    let initial = updates(&ui);
    ui.wait(Duration::from_secs(10)).unwrap();
    let received = updates(&ui) - initial;
    println!("stress events in ten virtual seconds = {received}");
    assert!((490..=510).contains(&received));
    for (key, original) in tracked().into_iter().zip(before) {
        let now = layout(&ui, key);
        assert_eq!(now.id, original.id, "identity changed for {key}");
        assert_eq!(now.bounds, original.bounds, "layout moved for {key}");
    }
    ui.press_char("A").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("原生输入A")
    );
    ui.press("id:toggle").unwrap();
    let paused = updates(&ui);
    ui.wait(Duration::from_millis(600)).unwrap();
    assert_eq!(paused, updates(&ui));
    ui.press("id:toggle").unwrap();
    ui.wait(Duration::from_millis(150)).unwrap();
    assert!(updates(&ui) > paused);
}

#[test]
fn overview_keeps_all_cards_and_selects_small_nodes() {
    let mut ui = app();
    ui.press("id:flow-2").unwrap();
    ui.press("id:fit").unwrap();
    ui.wait_for("id:node-499").unwrap();
    let ids = |ui: &Headless| {
        ui.screen()
            .layout_nodes()
            .into_iter()
            .filter(|node| {
                node.test_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("node-"))
            })
            .map(|node| node.id)
            .collect::<Vec<_>>()
    };
    let before = ids(&ui);
    assert_eq!(before.len(), 500);
    let stage = layout(&ui, "stage").bounds;
    let at = layout(&ui, "node-499").bounds.center() - stage.origin;
    touches(&mut ui, vec![start(at), TouchAction::Up]);
    ui.wait_for("模块20 · 任务500").unwrap();
    let initial = updates(&ui);
    ui.wait(Duration::from_millis(400)).unwrap();
    assert!(updates(&ui) > initial);
    assert_eq!(ids(&ui), before);
}

#[test]
fn drag_zoom_pan_and_wire_during_updates() {
    let mut ui = app();
    ui.press("id:rate-50").unwrap();
    let initial = updates(&ui);
    let stage = layout(&ui, "stage").bounds;
    let card = layout(&ui, "node-0");
    let middle = card.bounds.center() - stage.origin;
    let offset = point(px(28.0), px(10.0));
    touches(
        &mut ui,
        vec![
            start(middle),
            TouchAction::Move {
                position: middle + offset,
            },
        ],
    );
    ui.wait(Duration::from_millis(300)).unwrap();
    touches(&mut ui, vec![TouchAction::Up]);
    let moved = layout(&ui, "node-0");
    assert_eq!(card.id, moved.id);
    assert!(((moved.bounds.origin.x - card.bounds.origin.x).0 - 28.0).abs() < 1.0);
    ui.wait_for("加载性能基线").unwrap();
    let port = point(moved.bounds.right() - px(9.0), moved.bounds.center().y) - stage.origin;
    let dest = layout(&ui, "node-4").bounds.center() - stage.origin;
    touches(
        &mut ui,
        vec![start(port), TouchAction::Move { position: dest }],
    );
    ui.wait_for("松开以建立依赖").unwrap();
    ui.wait(Duration::from_millis(100)).unwrap();
    touches(&mut ui, vec![TouchAction::Up]);
    ui.wait_for("7 个任务   ·   9 条依赖").unwrap();
    let blank = point(px(6.0), px(6.0));
    touches(
        &mut ui,
        vec![
            start(blank),
            TouchAction::Move {
                position: blank + offset,
            },
            TouchAction::Up,
        ],
    );
    ui.wait_for("未选中任务").unwrap();
    let panned = layout(&ui, "node-0");
    assert!(((panned.bounds.origin.x - moved.bounds.origin.x).0 - 28.0).abs() < 1.0);
    ui.press("id:zoom-in").unwrap();
    assert!(layout(&ui, "node-0").bounds.size.width > panned.bounds.size.width);
    ui.press("id:fit").unwrap();
    assert!(updates(&ui) > initial);
}

#[test]
fn drafts_and_insertions_are_scoped_to_sample() {
    let mut ui = app();
    ui.type_text("id:draft", "排查首屏白屏").unwrap();
    ui.press("id:flow-1").unwrap();
    assert_eq!(ui.screen().input_text("id:draft").unwrap(), Some(""));
    ui.press("id:flow-0").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("排查首屏白屏")
    );
    ui.press("id:add").unwrap();
    ui.wait_for("排查首屏白屏").unwrap();
    ui.wait_for("8 个任务   ·   8 条依赖").unwrap();
    ui.wait_for("id:node-7").unwrap();
    assert_eq!(ui.screen().input_text("id:draft").unwrap(), Some(""));
    ui.press("id:flow-1").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    ui.press("id:flow-0").unwrap();
    ui.wait_for("id:node-7").unwrap();
}

fn tap(ui: &mut Headless, at: Point<Points>) {
    touches(ui, vec![start(at), TouchAction::Up]);
}

fn drag(ui: &mut Headless, from: Point<Points>, to: Point<Points>) {
    touches(
        ui,
        vec![
            start(from),
            TouchAction::Move { position: to },
            TouchAction::Up,
        ],
    );
}

fn on_card(ui: &Headless, id: usize, x: f32, y: f32) -> Point<Points> {
    let bounds = layout(ui, &format!("node-{id}")).bounds;
    bounds.origin - layout(ui, "stage").bounds.origin
        + point(
            px(9.0) + (bounds.size.width - px(18.0)) * x,
            px(9.0) + (bounds.size.height - px(18.0)) * y,
        )
}

#[test]
fn box_drag_resize_undo_and_delete_keep_other_identities() {
    let mut ui = app();
    ui.press("id:rate-50").unwrap();
    let first = on_card(&ui, 0, 0.0, 0.0);
    let last = on_card(&ui, 1, 1.0, 1.0);
    let other = layout(&ui, "node-3");
    ui.press("id:box").unwrap();
    drag(
        &mut ui,
        first - point(px(5.), px(5.)),
        last + point(px(5.), px(5.)),
    );
    ui.wait_for("已选中 2 个任务").unwrap();
    let start = on_card(&ui, 0, 0.5, 0.5);
    let delta = point(px(18.), px(12.));
    drag(&mut ui, start, start + delta);
    ui.wait(Duration::from_millis(150)).unwrap();
    assert!((on_card(&ui, 1, 1., 1.).x - last.x - delta.x).0.abs() < 1.);
    ui.press("id:undo").unwrap();
    assert!((on_card(&ui, 0, 0., 0.).x - first.x).0.abs() < 1.);
    ui.press("id:redo").unwrap();
    assert!((on_card(&ui, 0, 0., 0.).y - first.y - delta.y).0.abs() < 1.);
    ui.press("id:remove").unwrap();
    ui.wait_for("5 个任务   ·   4 条依赖").unwrap();
    assert_eq!(layout(&ui, "node-3").id, other.id);
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    let tip = on_card(&ui, 0, 1., 1.) - point(px(6.), px(6.));
    let old = layout(&ui, "node-0").bounds.size;
    drag(&mut ui, tip, tip + point(px(88.), px(30.)));
    assert!((layout(&ui, "node-0").bounds.size.width - old.width).0 > 80.0);
    ui.press("id:undo").unwrap();
    assert_eq!(layout(&ui, "node-0").bounds.size, old);
}

#[test]
fn plans_expand_create_activate_rollback_and_preserve_draft() {
    let mut ui = app();
    ui.press("id:flow-1").unwrap();
    ui.type_text("id:draft", "普通任务草稿").unwrap();
    let card = layout(&ui, "node-3");
    let input = layout(&ui, "draft").id;
    ui.press("id:plans").unwrap();
    let expanded = layout(&ui, "node-3");
    assert_eq!(card.id, expanded.id);
    assert!(expanded.bounds.size.height > card.bounds.size.height);
    let row2 = on_card(&ui, 3, 0.904, (48. + 97. + 62.) / 384.);
    tap(&mut ui, row2);
    ui.wait_for("现行方案 · 按笔记标题排序").unwrap();
    let row1 = on_card(&ui, 3, 0.90, 110. / 384.);
    tap(&mut ui, row1);
    ui.wait_for("现行方案 · 按最近编辑排序").unwrap();
    let add = on_card(&ui, 3, 0.5, 0.936);
    tap(&mut ui, add);
    ui.wait_for("保存").unwrap();
    ui.type_text("id:draft", "按分类分组").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("收起方案").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("普通任务草稿")
    );
    assert_eq!(layout(&ui, "draft").id, input);
    let row4 = on_card(&ui, 3, 0.9, (48. + 3. * 97. + 62.) / 481.);
    tap(&mut ui, row4);
    ui.wait_for("现行方案 · 按分类分组").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("现行方案 · 按最近编辑排序").unwrap();
    ui.press("id:plans").unwrap();
    ui.wait_for("展开 4 个方案").unwrap();
    ui.press("id:flow-0").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
}

#[test]
fn wire_insertion_and_deletion_are_atomic() {
    let mut ui = app();
    let a = on_card(&ui, 0, 1., 0.5);
    let b = on_card(&ui, 2, 0., 0.5);
    let midpoint = point((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    tap(&mut ui, midpoint);
    ui.wait_for("已选中依赖").unwrap();
    ui.press("id:remove").unwrap();
    ui.wait_for("7 个任务   ·   7 条依赖").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    tap(&mut ui, midpoint);
    tap(&mut ui, midpoint);
    ui.wait_for("8 个任务   ·   9 条依赖").unwrap();
    ui.wait_for("待配置 · 暂停执行").unwrap();
    ui.type_text("id:draft", "中间任务").unwrap();
    ui.press_key("backspace").unwrap();
    ui.wait_for("8 个任务   ·   9 条依赖").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("中间任").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("未命名任务").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    ui.press("id:redo").unwrap();
    ui.wait_for("8 个任务   ·   9 条依赖").unwrap();
}

#[test]
fn map_drags_in_stress_view_and_context_menu_creates_inert_node() {
    let mut ui = app();
    ui.press("id:flow-2").unwrap();
    let map = layout(&ui, "minimap");
    let initial = updates(&ui);
    touches(
        &mut ui,
        vec![
            TouchAction::Down {
                target: "id:minimap".into(),
                position: Some(point(px(26.), px(44.))),
            },
            TouchAction::Move {
                position: point(px(140.), px(60.)),
            },
        ],
    );
    ui.wait(Duration::from_millis(250)).unwrap();
    touches(&mut ui, vec![TouchAction::Up]);
    assert_eq!(layout(&ui, "minimap").id, map.id);
    assert!(updates(&ui) > initial);
    assert!(ui.screen().layout_nodes().iter().any(|n| {
        n.test_id
            .as_ref()
            .and_then(|s| s.strip_prefix("node-"))
            .and_then(|n| n.parse::<usize>().ok())
            .is_some_and(|i| i > 350)
    }));
    ui.press("id:flow-0").unwrap();
    drag(&mut ui, point(px(5.), px(5.)), point(px(5.), px(500.)));
    ui.right_click("id:stage").unwrap();
    ui.choose_menu_item("添加空白任务").unwrap();
    ui.wait_for("8 个任务   ·   8 条依赖").unwrap();
    ui.wait(Duration::from_secs(5)).unwrap();
    ui.wait_for("待配置 · 暂停执行").unwrap();
    ui.press("id:cancel-edit").unwrap();
    ui.press("id:rename").unwrap();
    ui.type_text("id:draft", "后续优化").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("后续优化").unwrap();
}

#[test]
fn keyboard_delete_undo_and_esc_during_active_drag() {
    let mut ui = app();
    ui.press("id:rate-50").unwrap();
    let bounds = layout(&ui, "node-3").bounds;
    let p = on_card(&ui, 3, 0.5, 0.5);
    touches(
        &mut ui,
        vec![
            start(p),
            TouchAction::Move {
                position: p + point(px(40.), px(11.)),
            },
        ],
    );
    ui.wait(Duration::from_millis(150)).unwrap();
    ui.press_key("escape").unwrap();
    touches(&mut ui, vec![TouchAction::Up]);
    assert_eq!(layout(&ui, "node-3").bounds, bounds);
    ui.press_key("backspace").unwrap();
    ui.wait_for("6 个任务   ·   4 条依赖").unwrap();
    ui.press_key("mod+z").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    ui.press_key("shift+mod+z").unwrap();
    ui.wait_for("6 个任务   ·   4 条依赖").unwrap();
    ui.type_text("id:draft", "新任务").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("id:node-7").unwrap();
    ui.wait_for("7 个任务   ·   4 条依赖").unwrap();
}

#[test]
fn shift_select_and_undo_preserve_live_progress() {
    let mut ui = app();
    ui.press("id:rate-50").unwrap();
    ui.hold_keys("shift", true).unwrap();
    let first = on_card(&ui, 0, 0.5, 0.5);
    tap(&mut ui, first);
    ui.wait_for("已选中 2 个任务").unwrap();
    tap(&mut ui, first);
    ui.hold_keys("shift", false).unwrap();
    ui.wait_for("接口并发优化").unwrap();
    let at = on_card(&ui, 3, 0.5, 0.5);
    drag(&mut ui, at, at + point(px(14.0), px(14.0)));
    ui.wait(Duration::from_millis(450)).unwrap();
    ui.press("id:toggle").unwrap();
    let progress = |ui: &Headless| {
        ui.screen()
            .texts()
            .into_iter()
            .find(|s| s.contains("    ") && s.ends_with('%'))
            .unwrap()
            .to_owned()
    };
    let before = progress(&ui);
    ui.press("id:undo").unwrap();
    assert_eq!(before, progress(&ui));
    ui.press("id:redo").unwrap();
    assert_eq!(before, progress(&ui));
    ui.press_key("mod+a").unwrap();
    ui.wait_for("已选中 7 个任务").unwrap();
    ui.press("id:remove").unwrap();
    ui.wait_for("0 个任务   ·   0 条依赖").unwrap();
    ui.press("id:toggle").unwrap();
    ui.wait(Duration::from_millis(150)).unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
}
