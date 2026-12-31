use super::*;
use nsh_engine::{EngineConfig, Root};
use nsh_testing::{Headless, LayoutNode, TouchAction, TouchPointer};

fn app() -> Headless {
    let mut ui = window();
    ui.press("id:debug").unwrap();
    ui
}

fn window() -> Headless {
    let mut config = EngineConfig::new(Root::of::<Workspace>());
    config.clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    config.viewport = size(px(1400.), px(860.));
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

fn observe_map_curves(ui: &mut Headless) -> std::sync::mpsc::Receiver<usize> {
    use nsh_core::canvas::{CanvasOp, PathOp};

    let layer = layout(ui, "minimap-edges").id;
    let (send, received) = std::sync::mpsc::channel();
    ui.observe(move |_, batch| {
        for item in &batch.items {
            if let nsh_core::MountItem::Canvas { id, drawing } = item
                && *id == layer
            {
                let curves = drawing
                    .ops
                    .iter()
                    .filter(|op| matches!(op, CanvasOp::Path(PathOp::CubicTo(_))))
                    .count();
                assert!(drawing.ops.contains(&CanvasOp::Stroke(None)));
                send.send(curves).unwrap();
            }
        }
    });
    received
}

// Inspect the card's drawing, since the inspector can show the same task title.
fn observe_card_text(ui: &mut Headless, task: usize) -> std::sync::mpsc::Receiver<String> {
    use nsh_core::canvas::CanvasOp;

    let layer = layout(ui, &format!("node-{task}")).id;
    let (send, received) = std::sync::mpsc::channel();
    ui.observe(move |_, batch| {
        for item in &batch.items {
            if let nsh_core::MountItem::Canvas { id, drawing } = item
                && *id == layer
            {
                let text = drawing
                    .ops
                    .iter()
                    .filter_map(|op| match op {
                        CanvasOp::FillText { text, .. } => Some(text.as_ref()),
                        _ => None,
                    })
                    .collect::<String>();
                send.send(text).unwrap();
            }
        }
    });
    received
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
    let card = observe_card_text(&mut ui, 0);
    ui.press("id:fit").unwrap();
    ui.wait_for("id:node-499").unwrap();
    let text = card.try_iter().last().unwrap();
    assert!(
        text.contains("模块01 · 任务001") && text.contains("Web · "),
        "{text}"
    );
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
fn zoomed_out_cards_keep_titles_platforms_ports_and_drafts() {
    let mut ui = app();
    let card = observe_card_text(&mut ui, 3);
    ui.press("id:zoom-in").unwrap();
    assert!(
        card.try_iter()
            .last()
            .unwrap()
            .contains("方案 A · 并行请求与结果合并")
    );
    for _ in 0..14 {
        ui.press("id:zoom-out").unwrap();
    }
    ui.wait_for("15%").unwrap();
    let text = card.try_iter().last().unwrap();
    assert!(
        text.contains("接口并发优化") && text.contains("Web · "),
        "{text}"
    );
    assert!(!text.contains("方案 A"));
    let port = on_card(&ui, 0, 0.5, 1.);
    let destination = on_card(&ui, 4, 0.5, 0.5);
    drag(&mut ui, port, destination);
    ui.wait_for("7 个任务   ·   9 条依赖").unwrap();
    let append = on_card(&ui, 5, 0.5, 1. + 35. / graph::HEIGHT);
    tap(&mut ui, append);
    ui.wait_for("8 个任务   ·   10 条依赖").unwrap();
    let draft = observe_card_text(&mut ui, 7);
    ui.press("id:zoom-in").unwrap();
    let text = draft.try_iter().last().unwrap();
    for label in ["未命名任务", "待配置", "配置节点", "暂不执行"] {
        assert!(text.contains(label), "{text}");
    }
}

#[test]
fn zoomed_out_plan_group_keeps_versions_and_expands_in_place() {
    let mut ui = app();
    ui.press("id:flow-1").unwrap();
    let card = observe_card_text(&mut ui, 3);
    for _ in 0..8 {
        ui.press("id:zoom-out").unwrap();
    }
    let text = card.try_iter().last().unwrap();
    for label in [
        "iOS 笔记列表",
        "展开",
        "按最近编辑排序",
        "现行",
        "双列笔记网格",
        "候选",
        "按笔记标题排序",
        "废案",
    ] {
        assert!(text.contains(label), "{text}");
    }
    let toggle = on_card(&ui, 3, 0.85, 0.09);
    tap(&mut ui, toggle);
    let expanded = card.try_iter().last().unwrap();
    for label in ["收起", "架构图", "回退", "添加方案"] {
        assert!(expanded.contains(label), "{expanded}");
    }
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
    let port = on_card(&ui, 0, 0.5, 1.);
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
    ui.wait_for("当前工作流").unwrap();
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
    ui.press("id:clear-selection").unwrap();
    ui.press("id:quick-add").unwrap();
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
    let dock = layout(&ui, "dock").bounds;
    let stage = layout(&ui, "stage").bounds;
    assert!(layout(&ui, "node-0").bounds.origin.y > dock.bottom());
    assert!(layout(&ui, "node-6").bounds.bottom() < stage.bottom());
    let plan_action = |ui: &Headless, row: usize, count: usize, diagram: bool| {
        let w = 520.;
        let h = workspace::PLAN_TOP + workspace::PLAN_ROW * count as f32 + 52.;
        let x = if diagram { w - 198. } else { w - 49. };
        let y = workspace::PLAN_TOP + workspace::PLAN_ROW * row as f32 + 109.;
        on_card(ui, 3, x / w, y / h)
    };
    // A is live, C is a candidate, B is retired. B moves to the top after rollback.
    let row2 = plan_action(&ui, 2, 3, false);
    tap(&mut ui, row2);
    ui.wait_for("现行方案 · 按笔记标题排序").unwrap();
    let row1 = plan_action(&ui, 2, 3, true);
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
    let row4 = plan_action(&ui, 1, 4, false);
    tap(&mut ui, row4);
    ui.wait_for("现行方案 · 按分类分组").unwrap();
    ui.press("id:undo").unwrap();
    assert!(
        ui.screen()
            .texts()
            .windows(3)
            .any(|items| items == ["A", "按最近编辑排序", "现行"])
    );
    ui.press("id:plans").unwrap();
    ui.wait_for("展开 4 个方案").unwrap();
    ui.press("id:flow-0").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
}

#[test]
fn wire_insertion_and_deletion_are_atomic() {
    let mut ui = app();
    let curves = observe_map_curves(&mut ui);
    let a = on_card(&ui, 0, 0.5, 1.);
    let b = on_card(&ui, 2, 0.5, 0.);
    let midpoint = point((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    tap(&mut ui, midpoint);
    ui.wait_for("已选中依赖").unwrap();
    ui.press("id:remove").unwrap();
    ui.wait_for("7 个任务   ·   7 条依赖").unwrap();
    assert_eq!(curves.try_iter().last(), Some(7));
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    assert_eq!(curves.try_iter().last(), Some(8));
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
    let curves = observe_map_curves(&mut ui);
    ui.press("id:flow-2").unwrap();
    let map = layout(&ui, "minimap");
    assert_eq!(curves.try_iter().last(), Some(1000));
    let initial = updates(&ui);
    ui.wait(Duration::from_millis(600)).unwrap();
    assert!(updates(&ui) > initial);
    assert!(curves.try_recv().is_err(), "progress redrew map edges");
    touches(
        &mut ui,
        vec![
            TouchAction::Down {
                target: "id:minimap".into(),
                position: Some(point(px(26.), px(44.))),
            },
            TouchAction::Move {
                position: point(px(110.), px(96.)),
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

#[test]
fn desktop_controls_keep_canvas_and_input_in_place() {
    let mut ui = app();
    let stage = layout(&ui, "stage");
    let map = layout(&ui, "minimap").bounds;
    assert!((map.right().0 - stage.bounds.right().0 + 18.).abs() < 1.);
    assert!((map.bottom().0 - stage.bounds.bottom().0 + 12.).abs() < 1.);
    assert!(layout(&ui, "dock").bounds.origin.y > stage.bounds.origin.y);
    let old = on_card(&ui, 0, 0.5, 0.5);
    assert!(old.y < on_card(&ui, 2, 0.5, 0.5).y);
    drag(&mut ui, old, old + point(px(37.), px(7.)));
    ui.press("id:layout").unwrap();
    assert!((on_card(&ui, 0, 0.5, 0.5).x - old.x).0.abs() < 1.);
    ui.press("id:map").unwrap();
    assert!(
        !ui.screen()
            .layout_nodes()
            .iter()
            .any(|n| n.test_id.as_deref() == Some("minimap"))
    );
    ui.press("id:map").unwrap();
    ui.wait_for("id:minimap").unwrap();
    let field = layout(&ui, "draft").id;
    ui.press("id:flow-1").unwrap();
    let selected = layout(&ui, "node-3");
    ui.press("id:platform-Android").unwrap();
    assert_eq!(layout(&ui, "node-3").id, selected.id);
    assert_eq!(layout(&ui, "node-3").bounds, selected.bounds);
    ui.press("id:platform-全部平台").unwrap();
    ui.press("id:tab-1").unwrap();
    ui.wait_for("本地样例暂无关联的代码文件").unwrap();
    ui.press("id:tab-2").unwrap();
    ui.wait_for("最近一次模拟更新").unwrap();
    ui.press("id:tab-0").unwrap();
    ui.press("id:new-flow").unwrap();
    ui.type_text("id:flow-name", "空白工作流").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("0 个任务   ·   0 条依赖").unwrap();
    ui.type_text("id:draft", "独立实现").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("1 个任务   ·   0 条依赖").unwrap();
    ui.type_text("id:draft", "后续开发").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("2 个任务   ·   1 条依赖").unwrap();
    ui.press("id:clear-selection").unwrap();
    ui.wait_for("当前工作流").unwrap();
    assert_eq!(layout(&ui, "draft").id, field);
    assert_eq!(layout(&ui, "stage").id, stage.id);
}

#[test]
fn terminal_plus_and_hand_mode_use_vertical_geometry() {
    let mut ui = app();
    let bottom = on_card(&ui, 5, 0.5, 1.);
    let at = on_card(&ui, 5, 0.5, 1. + 35. / graph::HEIGHT);
    assert!(at.y > bottom.y);
    tap(&mut ui, at);
    ui.wait_for("8 个任务   ·   9 条依赖").unwrap();
    ui.wait_for("待配置 · 暂停执行").unwrap();
    ui.press("id:cancel-edit").unwrap();
    ui.press("id:hand").unwrap();
    let origin = on_card(&ui, 7, 0.5, 0.5);
    let other = layout(&ui, "node-5").bounds;
    drag(&mut ui, origin, origin + point(px(20.), px(12.)));
    assert!(
        (layout(&ui, "node-5").bounds.origin.x - other.origin.x - px(20.))
            .0
            .abs()
            < 1.
    );
    ui.wait_for("未命名任务").unwrap();
    ui.press("id:select").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
}

#[test]
fn compact_window_and_collapsible_panels_keep_a_clear_viewport() {
    let mut ui = window();
    ui.set_viewport(size(px(990.), px(650.))).unwrap();
    ui.wait(Duration::from_millis(300)).unwrap();
    let stage = layout(&ui, "stage").bounds;
    let input = layout(&ui, "draft").id;
    let dock = layout(&ui, "dock").bounds;
    assert!(
        dock.origin.y >= layout(&ui, "platforms").bounds.bottom(),
        "stage {stage:?} dock {dock:?} filter {:?}",
        layout(&ui, "platforms").bounds
    );
    assert!(dock.bottom() < on_card(&ui, 0, 0.5, 0.).y + stage.origin.y);
    let map = layout(&ui, "minimap").bounds;
    let tail = on_card(&ui, 6, 1., 1.) + stage.origin;
    assert!(tail.x < map.origin.x || tail.y < map.origin.y);
    ui.press("id:info-toggle").unwrap();
    ui.wait(Duration::from_millis(300)).unwrap();
    assert!(layout(&ui, "stage").bounds.size.width > stage.size.width);
    ui.press("id:sidebar-toggle").unwrap();
    ui.wait(Duration::from_millis(300)).unwrap();
    ui.press("id:info-toggle").unwrap();
    ui.press("id:sidebar-toggle").unwrap();
    ui.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(stage, layout(&ui, "stage").bounds);
    assert_eq!(input, layout(&ui, "draft").id);
    ui.press("id:debug").unwrap();
    assert!(layout(&ui, "workflow-list").bounds.size.height >= px(88.));
    assert!(layout(&ui, "diagnostics").bounds.bottom() <= px(650.));
    ui.press("id:simulate-runs").unwrap();
    assert!(layout(&ui, "close-dialog").bounds.origin.y >= px(0.));
}

#[test]
fn composer_switches_agent_and_keeps_versions_in_the_same_task() {
    let mut ui = app();
    ui.press("id:agent-choice").unwrap();
    ui.choose_menu_item("Claude Code").unwrap();
    ui.type_text("id:draft", "补充性能验证").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("执行者        Claude Code").unwrap();
    ui.press("id:mode-choice").unwrap();
    ui.choose_menu_item("新建平行方案").unwrap();
    ui.type_text("id:draft", "另一种验证方式").unwrap();
    ui.press("id:add").unwrap();
    ui.wait_for("另一种验证方式").unwrap();
    ui.wait_for("8 个任务   ·   9 条依赖").unwrap();
    ui.press("id:snapshot").unwrap();
    ui.choose_menu_item("保存快照").unwrap();
    ui.press("id:blank").unwrap();
    ui.wait_for("9 个任务   ·   9 条依赖").unwrap();
    ui.press("id:snapshot").unwrap();
    ui.choose_menu_item("恢复快照").unwrap();
    ui.wait_for("8 个任务   ·   9 条依赖").unwrap();
    ui.wait_for("另一种验证方式").unwrap();
}

fn flow_action(ui: &mut Headless, id: usize, item: &str) {
    ui.right_click(&format!("id:flow-{id}")).unwrap();
    ui.choose_menu_item(item).unwrap();
}

fn visible(ui: &Headless, id: &str) -> bool {
    ui.screen()
        .layout_nodes()
        .iter()
        .any(|node| node.test_id.as_deref() == Some(id))
}

#[test]
fn storage_preview_only_cleans_selected_items_and_restores_once() {
    let mut ui = window();
    let original = layout(&ui, "node-3").id;
    ui.press("id:project-menu").unwrap();
    ui.press("id:worktree-storage").unwrap();
    ui.wait_for("2 GiB").unwrap();
    ui.press("id:protected").unwrap();
    assert!(!visible(&ui, "space-3"));
    ui.press("id:paths-0").unwrap();
    ui.wait_for("Worktrees/Web/history-1").unwrap();
    ui.press("id:select-accepted").unwrap();
    ui.wait_for("已选 2 项 · 1.88 GiB").unwrap();
    ui.press("id:space-2").unwrap();
    ui.press("id:select-accepted").unwrap();
    ui.wait_for("已选 1 项 · 128 MiB").unwrap();
    ui.press("id:select-accepted").unwrap();
    ui.press("id:space-2").unwrap();
    ui.press("id:clean-storage").unwrap();
    ui.wait_for("已清理 2 项 · 1.88 GiB").unwrap();
    ui.press("id:rescan").unwrap();
    assert!(!visible(&ui, "space-0") && !visible(&ui, "space-1") && visible(&ui, "space-2"));
    ui.press("id:close-dialog").unwrap();
    ui.press("id:history").unwrap();
    ui.press("id:record-0").unwrap();
    ui.press("id:restore-worktree").unwrap();
    ui.press("id:restore-worktree").unwrap();
    ui.wait_for("Worktrees/Web/history-1-accepted").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.press("id:locate").unwrap();
    ui.type_text("id:search-input", "工作区空间").unwrap();
    ui.press_key("enter").unwrap();
    ui.wait_for("所有项目组 · 预计可回收").unwrap();
    ui.press("id:close-dialog").unwrap();
    assert_eq!(layout(&ui, "node-3").id, original);
}

#[test]
fn project_retention_and_worktree_overrides_follow_settings_and_undo() {
    let mut ui = window();
    ui.press("id:project-settings").unwrap();
    assert_eq!(
        ui.screen().input_text("id:retention-days").unwrap(),
        Some("7")
    );
    ui.clear("id:retention-days").unwrap();
    ui.type_text("id:retention-days", "366").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("失败工作区保留天数应为 0 到 365 的整数")
        .unwrap();
    ui.clear("id:retention-days").unwrap();
    ui.type_text("id:retention-days", "0").unwrap();
    for value in ["0", "4294967296"] {
        ui.type_text("id:min-free", value).unwrap();
        ui.press("id:confirm-flow").unwrap();
        ui.wait_for("最低可用空间请填写正整数").unwrap();
        ui.clear("id:min-free").unwrap();
    }
    ui.type_text("id:min-free", "2048").unwrap();
    ui.press("id:auto-clean").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:project-settings").unwrap();
    assert_eq!(ui.screen().input_text("id:min-free").unwrap(), Some("2048"));
    assert_eq!(
        ui.screen().input_text("id:retention-days").unwrap(),
        Some("0")
    );
    ui.press("id:cancel-flow").unwrap();
    ui.press("id:flow-settings").unwrap();
    ui.press("id:flow-worktree").unwrap();
    ui.choose_menu_item("同仓串行共享").unwrap();
    ui.press("id:assist-device").unwrap();
    ui.press("id:assist-verifier").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("请填写独立验收会话 ID 和工作目录绝对路径")
        .unwrap();
    ui.type_text("id:verifier-id", "test-review").unwrap();
    ui.type_text("id:verifier-cwd", "/sample").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("节点配置 · 同仓串行共享").unwrap();
    ui.press("id:task-settings").unwrap();
    ui.press("id:task-worktree").unwrap();
    ui.choose_menu_item("按任务独立").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("节点配置 · 按任务独立").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("节点配置 · 同仓串行共享").unwrap();
    ui.press("id:flow-settings").unwrap();
    assert_eq!(
        ui.screen().input_text("id:verifier-id").unwrap(),
        Some("test-review")
    );
    ui.press("id:cancel-flow").unwrap();
    ui.press("id:debug").unwrap();
    ui.press("id:simulate-runs").unwrap();
    assert!(visible(&ui, "approval-5") && !visible(&ui, "approval-6"));
    ui.press("id:single-5-Retry").unwrap();
    ui.press("id:confirm-decision").unwrap();
    ui.wait(Duration::from_secs(11)).unwrap();
    ui.wait_for("id:approval-6").unwrap();
}

#[test]
fn approval_selection_stays_in_one_workflow_and_respects_network_denial() {
    let mut ui = app();
    let at = on_card(&ui, 1, 0.5, 0.5);
    tap(&mut ui, at);
    ui.press("id:task-settings").unwrap();
    ui.press("id:task-network").unwrap();
    ui.choose_menu_item("限制联网").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:simulate-runs").unwrap();
    assert!(!visible(&ui, "single-6-Network") && !visible(&ui, "single-6-Approve"));
    ui.press("id:close-dialog").unwrap();
    ui.press("id:flow-1").unwrap();
    ui.press("id:simulate-runs").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.press("id:assistance").unwrap();
    ui.press("id:approval-5").unwrap();
    assert!(visible(&ui, "approval-9"));
    let _ = ui.press("id:approval-9");
    assert!(!visible(&ui, "batch-Retry"));
    ui.wait_for("已选 1 项").unwrap();
    ui.press("id:approval-6").unwrap();
    ui.wait_for("已选 2 项").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.press("id:run").unwrap();
    ui.press("id:assistance").unwrap();
    assert!(!visible(&ui, "approval-5") && !visible(&ui, "single-5-Retry"));
}

#[test]
fn approval_batches_exclude_verification_and_keep_retry_history() {
    let mut ui = app();
    let node = layout(&ui, "node-3").id;
    ui.press("id:simulate-runs").unwrap();
    assert!(!visible(&ui, "approval-7"));
    ui.press("id:approval-5").unwrap();
    ui.press("id:approval-6").unwrap();
    assert!(visible(&ui, "batch-Retry") && !visible(&ui, "batch-Network"));
    ui.press("id:batch-Retry").unwrap();
    ui.press("id:back-approval").unwrap();
    ui.press("id:batch-Retry").unwrap();
    ui.press("id:confirm-decision").unwrap();
    assert!(!visible(&ui, "approval-5") && !visible(&ui, "approval-6"));
    ui.press("id:single-7-Approve").unwrap();
    ui.press("id:confirm-decision").unwrap();
    ui.wait_for("请填写独立验收会话 ID 和工作目录绝对路径")
        .unwrap();
    ui.press("id:back-approval").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.press("id:failures").unwrap();
    ui.press("id:retry-8").unwrap();
    ui.wait_for("浏览器启动失败，已保留工作区和检查点").unwrap();
    ui.press("id:retry-workspace").unwrap();
    ui.choose_menu_item("沿用原工作区，保留修改和依赖").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("Worktrees/Web/run-8").unwrap();
    ui.wait_for("正在诊断 · 1/3").unwrap();
    ui.wait_for("待补测场景　性能基线对比").unwrap();
    ui.wait(Duration::from_secs(9)).unwrap();
    ui.wait_for("已验收").unwrap();
    ui.press("id:close-dialog").unwrap();
    assert!(!visible(&ui, "failures"));
    ui.wait(Duration::from_secs(5)).unwrap();
    ui.wait_for("已完成    100%").unwrap();
    assert_eq!(layout(&ui, "node-3").id, node);
    ui.press("id:assistance").unwrap();
    ui.press("id:single-7-Reject").unwrap();
    ui.press("id:confirm-decision").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.press("id:failures").unwrap();
    ui.press("id:retry-7").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("Worktrees/Web/run-10").unwrap();
}

#[test]
fn recovery_stays_bound_to_its_platform_after_a_scope_change() {
    let mut ui = app();
    ui.press("id:new-flow").unwrap();
    ui.type_text("id:flow-name", "平台恢复演示").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.type_text("id:draft", "三端任务").unwrap();
    ui.press("id:add").unwrap();
    ui.press("id:simulate-runs").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.wait_for("Android · 等待审批    iOS · 待执行    鸿蒙 · 待执行")
        .unwrap();
    for role in ["仅参考", "开发"] {
        ui.press("id:flow-settings").unwrap();
        ui.press("id:role-Android").unwrap();
        ui.choose_menu_item(role).unwrap();
        ui.press("id:confirm-flow").unwrap();
        assert_eq!(visible(&ui, "assistance"), role == "开发");
    }
    ui.press("id:assistance").unwrap();
    ui.press("id:single-5-Retry").unwrap();
    ui.press("id:confirm-decision").unwrap();
    ui.press("id:close-dialog").unwrap();
    ui.wait(Duration::from_secs(12)).unwrap();
    ui.wait_for("Android · 已完成    iOS · 待执行    鸿蒙 · 待执行")
        .unwrap();
    ui.wait_for("进行中    33%").unwrap();
}

#[test]
fn settings_and_archive_conflict_keep_the_original_graph() {
    let mut ui = window();
    let stage = layout(&ui, "stage").id;
    let card = layout(&ui, "node-3").id;
    ui.press("id:flow-0").unwrap();
    ui.press("id:flow-0").unwrap();
    ui.wait_for("工作流设置").unwrap();
    ui.press("id:flow-category").unwrap();
    ui.choose_menu_item("业务需求").unwrap();
    ui.type_text("id:flow-name", "纸月笔记改版").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("已有同名工作流，请换一个名称").unwrap();
    ui.clear("id:flow-name").unwrap();
    ui.type_text("id:flow-name", "首屏验证").unwrap();
    ui.submit("id:flow-name").unwrap();
    ui.wait_for("首屏验证").unwrap();
    assert_eq!(layout(&ui, "node-3").id, card);
    assert!(layout(&ui, "flow-0").bounds.origin.y < layout(&ui, "flow-1").bounds.origin.y);
    ui.press_key("mod+s").unwrap();
    ui.wait_for("已保存当前工作流的本地快照").unwrap();
    ui.type_text("id:draft", "留在原工作流").unwrap();
    flow_action(&mut ui, 0, "归档");
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("iOS 笔记列表").unwrap();
    ui.press("id:new-flow").unwrap();
    ui.type_text("id:flow-name", "临时工作流").unwrap();
    ui.press("id:confirm-flow").unwrap();
    assert!(!visible(&ui, "minimap"));
    flow_action(&mut ui, 3, "重命名");
    ui.type_text("id:flow-name", "首屏验证").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:archives").unwrap();
    ui.press("id:restore-0").unwrap();
    ui.wait_for("重命名并恢复").unwrap();
    assert_eq!(
        ui.screen().input_text("id:flow-name").unwrap(),
        Some("首屏验证 · 恢复")
    );
    ui.type_text("id:flow-name", "首屏验证").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("已有同名工作流，请换一个名称").unwrap();
    ui.clear("id:flow-name").unwrap();
    ui.type_text("id:flow-name", "恢复的首屏验证").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("恢复的首屏验证").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("留在原工作流")
    );
    assert_eq!(layout(&ui, "stage").id, stage);
    ui.press("id:remove").unwrap();
    ui.press("id:snapshot").unwrap();
    ui.choose_menu_item("恢复快照").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    ui.press("id:flow-3").unwrap();
    ui.wait_for("0 个任务   ·   0 条依赖").unwrap();
}

#[test]
fn deleting_and_archiving_the_last_flow_leave_a_usable_window() {
    let mut ui = window();
    let current = layout(&ui, "node-3");
    flow_action(&mut ui, 1, "删除");
    ui.press("id:cancel-flow").unwrap();
    ui.wait_for("id:flow-1").unwrap();
    flow_action(&mut ui, 1, "删除");
    ui.press("id:confirm-flow").unwrap();
    assert_eq!(layout(&ui, "node-3").id, current.id);
    assert!(!visible(&ui, "flow-1"));
    for id in [2, 0] {
        flow_action(&mut ui, id, "归档");
        ui.press("id:confirm-flow").unwrap();
    }
    ui.wait_for("所有工作流均已归档").unwrap();
    ui.press("id:browse-archives").unwrap();
    ui.press("id:restore-2").unwrap();
    ui.wait_for("500 个任务   ·   1000 条依赖").unwrap();
    flow_action(&mut ui, 2, "删除");
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:archives").unwrap();
    ui.press("id:restore-0").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    flow_action(&mut ui, 0, "删除");
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("新建第一条工作流").unwrap();
    ui.press("id:first-flow").unwrap();
    ui.type_text("id:flow-name", "新工作流").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.type_text("id:draft", "新图任务").unwrap();
    ui.submit("id:draft").unwrap();
    ui.wait_for("1 个任务   ·   0 条依赖").unwrap();
}

#[test]
fn search_reveals_an_offscreen_node_and_retired_plan_during_updates() {
    let mut ui = window();
    ui.press("id:flow-2").unwrap();
    ui.type_text("id:draft", "保留输入").unwrap();
    ui.press_key("mod+k").unwrap();
    ui.wait_for("id:search-input").unwrap();
    let search = layout(&ui, "search-input").id;
    ui.press("id:next-page").unwrap();
    ui.press("id:previous-page").unwrap();
    ui.type_text("id:search-input", "T-500 节点").unwrap();
    ui.wait(Duration::from_secs(1)).unwrap();
    assert_eq!(layout(&ui, "search-input").id, search);
    ui.submit("id:search-input").unwrap();
    ui.wait_for("id:node-499").unwrap();
    ui.wait_for("模块20 · 任务500").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("保留输入")
    );
    ui.press("id:flow-1").unwrap();
    ui.press("id:platform-Android").unwrap();
    ui.press("id:locate").unwrap();
    ui.type_text("id:search-input", "ios 方案 笔记 列表")
        .unwrap();
    ui.press_key("down").unwrap();
    ui.wait_for("2 / 3").unwrap();
    ui.clear("id:search-input").unwrap();
    ui.type_text("id:search-input", "ios 废案").unwrap();
    ui.submit("id:search-input").unwrap();
    ui.wait_for("方案 B · 废案 · 按笔记标题排序").unwrap();
    ui.wait_for("收起方案").unwrap();
    ui.press("id:locate").unwrap();
    ui.type_text("id:search-input", "没有这条任务").unwrap();
    ui.wait_for("没有匹配的节点、方案或命令").unwrap();
    ui.press_key("escape").unwrap();
    ui.wait_for("iOS 笔记列表").unwrap();
    ui.press("id:locate").unwrap();
    ui.type_text("id:search-input", "隐藏小地图").unwrap();
    ui.submit("id:search-input").unwrap();
    assert!(!visible(&ui, "minimap"));
}

#[test]
fn category_rules_follow_moves_and_restore_independent_overrides() {
    let mut ui = window();
    let original = layout(&ui, "node-3").id;
    ui.press("id:new-category").unwrap();
    ui.type_text("id:category-name", "缺陷修复").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("任务划分规则应为 1 至 4000 个字符").unwrap();
    ui.type_text("id:category-rule", "复现、定位、修复、回归")
        .unwrap();
    ui.press("id:confirm-flow").unwrap();
    assert_eq!(layout(&ui, "node-3").id, original);
    ui.press("id:flow-settings").unwrap();
    ui.press("id:flow-category").unwrap();
    ui.choose_menu_item("缺陷修复").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:clear-selection").unwrap();
    ui.wait_for("复现、定位、修复、回归").unwrap();
    ui.right_click("id:category-3").unwrap();
    ui.choose_menu_item("编辑组别").unwrap();
    ui.clear("id:category-rule").unwrap();
    ui.type_text("id:category-rule", "先写回归用例").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("先写回归用例").unwrap();
    ui.press("id:run-settings").unwrap();
    ui.type_text("id:flow-rule", "先验证性能").unwrap();
    ui.press("id:confirm-flow").unwrap();
    flow_action(&mut ui, 0, "归档");
    ui.press("id:confirm-flow").unwrap();
    ui.right_click("id:category-3").unwrap();
    ui.choose_menu_item("删除组别").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:archives").unwrap();
    ui.press("id:restore-0").unwrap();
    ui.wait_for("先验证性能").unwrap();
    assert!(visible(&ui, "category-2"));
    ui.press("id:overview-task-3").unwrap();
    ui.wait_for("接口并发优化").unwrap();
}

#[test]
fn templates_and_quick_add_commit_one_chain_at_a_time() {
    let mut ui = window();
    ui.press("id:new-flow-1").unwrap();
    ui.type_text("id:flow-name", "架构演示").unwrap();
    ui.press("id:flow-seed").unwrap();
    ui.choose_menu_item("按需求类型生成示例").unwrap();
    ui.press("id:flow-mode").unwrap();
    ui.choose_menu_item("手动").unwrap();
    ui.press("id:enhancement").unwrap();
    ui.choose_menu_item("Swarm 并行执行").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("4 个任务   ·   3 条依赖").unwrap();
    ui.wait_for("接口与协议").unwrap();
    ui.wait_for("手动").unwrap();
    ui.wait_for("Swarm").unwrap();
    ui.type_text("id:draft", "定义契约，开发 → 集成验收")
        .unwrap();
    ui.press("id:quick-add").unwrap();
    ui.wait_for("7 个任务   ·   5 条依赖").unwrap();
    ui.press("id:undo").unwrap();
    ui.wait_for("4 个任务   ·   3 条依赖").unwrap();
    ui.press("id:new-flow-0").unwrap();
    ui.type_text("id:flow-name", "覆盖规则").unwrap();
    ui.press("id:flow-seed").unwrap();
    ui.choose_menu_item("按需求类型生成示例").unwrap();
    ui.type_text("id:flow-rule", "仅补测试").unwrap();
    ui.wait_for("空白画布").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("0 个任务   ·   0 条依赖").unwrap();
    ui.wait_for("仅补测试").unwrap();
}

#[test]
fn subflow_tracks_the_owning_plan_and_cascades_with_its_root() {
    let mut ui = window();
    ui.press("id:new-child-0").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("id:ancestor-0").unwrap();
    ui.type_text("id:draft", "验证并发顺序").unwrap();
    ui.submit("id:draft").unwrap();
    ui.press("id:toggle-flow-0").unwrap();
    assert!(!visible(&ui, "flow-3"));
    ui.press("id:ancestor-0").unwrap();
    ui.wait_for("id:child-3").unwrap();
    ui.press("id:remove").unwrap();
    ui.wait_for("请先删除选中任务关联的子工作流").unwrap();
    ui.press("id:show-children-3").unwrap();
    ui.press("id:child-3-task-0").unwrap();
    ui.wait_for("验证并发顺序").unwrap();
    flow_action(&mut ui, 0, "归档");
    ui.press("id:confirm-flow").unwrap();
    assert!(!visible(&ui, "flow-3"));
    ui.press("id:archives").unwrap();
    assert!(!visible(&ui, "restore-3"));
    ui.press("id:restore-0").unwrap();
    ui.press("id:child-3").unwrap();
    ui.wait_for("验证并发顺序").unwrap();
    flow_action(&mut ui, 3, "删除");
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("id:new-child-0").unwrap();
}

#[test]
fn marquee_scrolls_beyond_the_viewport_and_cancel_restores_origin() {
    let mut ui = window();
    ui.press("id:flow-2").unwrap();
    ui.press("id:box").unwrap();
    let origin = layout(&ui, "node-0").bounds;
    let middle = layout(&ui, "node-21").bounds;
    let stage = layout(&ui, "stage").bounds;
    let end = point(stage.size.width - px(1.), stage.size.height - px(1.));
    touches(
        &mut ui,
        vec![
            start(point(px(4.), px(70.))),
            TouchAction::Move { position: end },
        ],
    );
    ui.wait(Duration::from_millis(240)).unwrap();
    let moved = layout(&ui, "node-21").bounds;
    assert!(moved.origin.x < middle.origin.x && moved.origin.y < middle.origin.y);
    assert!(!visible(&ui, "node-0"));
    ui.press_key("escape").unwrap();
    touches(&mut ui, vec![TouchAction::Up]);
    assert_eq!(layout(&ui, "node-0").bounds, origin);
    ui.wait_for("模块01 · 任务001").unwrap();
}

#[test]
fn double_click_background_creates_a_draft_and_double_click_title_edits() {
    let mut ui = window();
    let at = point(px(46.), px(178.));
    tap(&mut ui, at);
    tap(&mut ui, at);
    ui.wait_for("待配置 · 暂停执行").unwrap();
    ui.type_text("id:draft", "临时任务").unwrap();
    ui.submit("id:draft").unwrap();
    let title = on_card(&ui, 7, 0.4, 0.24);
    tap(&mut ui, title);
    tap(&mut ui, title);
    ui.wait_for("id:cancel-edit").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("临时任务")
    );
}

#[test]
fn projects_isolate_flows_notes_and_drafts_across_archive_and_restore() {
    let mut ui = window();
    let title_color = |ui: &Headless| {
        layout(ui, "selection").text.unwrap().text.spans[0]
            .style
            .color
            .0
    };
    ui.type_text("id:draft", "首屏草稿").unwrap();
    ui.press("id:memory").unwrap();
    ui.type_text("id:memory-note", "仅在首屏项目使用").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:project-menu").unwrap();
    ui.press("id:appearance-深色").unwrap();
    assert_eq!(title_color(&ui), 0xeff1ffff);
    ui.press("id:new-project").unwrap();
    ui.type_text("id:project-name", "网站开发").unwrap();
    ui.type_text("id:project-directory", "sample/site").unwrap();
    ui.press("id:project-platforms").unwrap();
    ui.choose_menu_item("Web").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("新建第一条工作流").unwrap();
    ui.press("id:memory").unwrap();
    ui.wait_for("暂无项目约定或方案决策").unwrap();
    ui.press("id:cancel-flow").unwrap();
    ui.press("id:first-flow").unwrap();
    ui.type_text("id:flow-name", "首屏性能优化").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("id:platform-Web").unwrap();
    assert_eq!(title_color(&ui), 0xeff1ffff);
    ui.press("id:project-crumb").unwrap();
    ui.type_text("id:project-search", "site").unwrap();
    assert!(!visible(&ui, "project-0"));
    ui.press("id:archive-project-1").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    assert_eq!(
        ui.screen().input_text("id:draft").unwrap(),
        Some("首屏草稿")
    );
    ui.press("id:memory").unwrap();
    ui.wait_for("仅在首屏项目使用").unwrap();
    ui.press("id:cancel-flow").unwrap();
    ui.press("id:project-menu").unwrap();
    ui.press("id:archive-project-0").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("选择一个项目组开始").unwrap();
    ui.press("id:browse-projects").unwrap();
    ui.press("id:restore-project-1").unwrap();
    ui.wait_for("0 个任务   ·   0 条依赖").unwrap();
    ui.press("id:project-menu").unwrap();
    ui.press("id:project-archives").unwrap();
    ui.press("id:restore-project-0").unwrap();
    ui.wait_for("7 个任务   ·   8 条依赖").unwrap();
    assert_eq!(title_color(&ui), 0xeff1ffff);
    ui.press("id:project-menu").unwrap();
    ui.press("id:appearance-浅色").unwrap();
    assert_eq!(title_color(&ui), 0x212534ff);
}

#[test]
fn template_roles_are_validated_and_skip_reference_progress() {
    let mut ui = window();
    ui.press("id:new-flow").unwrap();
    ui.type_text("id:flow-name", "单端开发").unwrap();
    ui.press("id:flow-seed").unwrap();
    ui.choose_menu_item("从一个空白节点开始").unwrap();
    for target in ["Android", "iOS", "鸿蒙"] {
        ui.press(&format!("id:role-{target}")).unwrap();
        ui.choose_menu_item(if target == "iOS" {
            "仅参考"
        } else {
            "跳过"
        })
        .unwrap();
    }
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("请至少选择一个开发平台").unwrap();
    ui.press("id:role-Android").unwrap();
    ui.choose_menu_item("开发").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.wait_for("1 个任务   ·   0 条依赖").unwrap();
    ui.press("id:overview-task-0").unwrap();
    ui.press("id:rename").unwrap();
    ui.type_text("id:draft", "搜索").unwrap();
    ui.submit("id:draft").unwrap();
    ui.wait_for("开发范围    Android").unwrap();
    ui.wait(Duration::from_secs(1)).unwrap();
    ui.press("id:history").unwrap();
    ui.press("id:history-0").unwrap();
    ui.wait_for("最近一次模拟更新").unwrap();
}

#[test]
fn snapshot_cannot_relink_a_child_to_a_reused_plan_letter() {
    let mut ui = window();
    for name in ["旧候选", "新候选"] {
        ui.press("id:mode-choice").unwrap();
        ui.choose_menu_item("新建平行方案").unwrap();
        ui.type_text("id:draft", name).unwrap();
        ui.press("id:add").unwrap();
        ui.wait_for(name).unwrap();
        if name == "旧候选" {
            ui.press("id:snapshot").unwrap();
            ui.choose_menu_item("保存快照").unwrap();
            ui.press("id:undo").unwrap();
        }
    }
    ui.press("id:new-child-1").unwrap();
    ui.press("id:confirm-flow").unwrap();
    ui.press("id:ancestor-0").unwrap();
    ui.press("id:snapshot").unwrap();
    ui.choose_menu_item("恢复快照").unwrap();
    ui.wait_for("此快照缺少已关联子工作流的任务或方案").unwrap();
    ui.wait_for("新候选").unwrap();
    ui.press("id:child-3").unwrap();
    ui.wait_for("0 个任务   ·   0 条依赖").unwrap();
}
