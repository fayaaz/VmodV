//! Groups pane regression: every Group shows its module list, not only the
//! selected one. The per-Group editors stay selected-only.
//!
//! These are interaction/smoke tests, not golden images.

use egui::{Modifiers, PointerButton};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::model::{GROUP_ENABLED, InheritTarget};
use modv_ui::{EngineSnapshot, GroupView, ModuleView, SceneLayerView, SceneView, UiState};

fn group(id: &str, name: &str, module_id: &str) -> GroupView {
    GroupView {
        layer: 0,
        id: id.to_string(),
        name: name.to_string(),
        enabled: GROUP_ENABLED,
        hidden: false,
        alpha: 1.0,
        alpha_input_id: None,
        composite_operation: "normal".to_string(),
        composite_operation_input_id: None,
        inherit: true,
        inherit_from: InheritTarget::Previous,
        clearing: true,
        pipeline: false,
        module_ids: vec![module_id.to_string()],
    }
}

fn module(id: &str, name: &str, group_id: &str) -> ModuleView {
    ModuleView {
        id: id.to_string(),
        module_name: name.to_string(),
        group_id: group_id.to_string(),
        enabled: true,
        alpha: 1.0,
        alpha_input_id: None,
        composite_operation: "normal".to_string(),
        composite_operation_input_id: None,
        module_type: "shader".to_string(),
        props: Vec::new(),
    }
}

#[test]
fn group_module_count_has_a_hover_label() {
    let snapshot = EngineSnapshot {
        groups: vec![group("group-bg", "Background", "bands-1234")],
        modules: vec![module("bands-1234", "Bands", "group-bg")],
        ..Default::default()
    };

    let state = UiState::new();
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    harness.hover_at(leftmost_label(&harness, "1").center());
    harness.run();
    harness.get_by_label("1 module in this Group");
}

#[test]
fn unselected_groups_still_show_their_modules() {
    let snapshot = EngineSnapshot {
        groups: vec![
            group("group-bg", "Background", "bands-1234"),
            group("group-fx", "Effects", "ball-5678"),
        ],
        modules: vec![
            module("bands-1234", "Bands", "group-bg"),
            module("ball-5678", "Ball", "group-fx"),
        ],
        ..Default::default()
    };

    let mut state = UiState::new();
    // Only Background is selected; Effects is collapsed today, so its Ball row
    // must still be rendered by the always-on module list.
    state.selected_group = Some("group-bg".to_string());

    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    harness.get_by_label("Bands  (bands-12)");
    harness.get_by_label("Ball  (ball-567)");
}

#[test]
fn the_groups_panel_groups_groups_under_layer_headers() {
    let mut top = group("group-top", "Top", "bands-1234");
    top.layer = 0;
    let mut lower = group("group-lower", "Lower", "ball-5678");
    lower.layer = 2;

    let snapshot = EngineSnapshot {
        groups: vec![top, lower],
        modules: vec![
            module("bands-1234", "Bands", "group-top"),
            module("ball-5678", "Ball", "group-lower"),
        ],
        ..Default::default()
    };
    let state = UiState::new();
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    harness.get_by_label("Layer 1");
    harness.get_by_label("Layer 2");
    harness.get_by_label("Layer 3");
    assert_eq!(
        harness
            .query_all_by_label("No Groups in this Layer")
            .count(),
        1,
        "an empty Layer still appears so it can receive a saved Group"
    );
}

fn build_snapshot(groups: Vec<GroupView>, modules: Vec<ModuleView>) -> EngineSnapshot {
    EngineSnapshot {
        groups,
        modules,
        scenes: vec![SceneView {
            id: "scene-a".to_string(),
            name: "Alpha".to_string(),
            enabled: true,
            standalone: false,
            timing: None,
            layers: vec![SceneLayerView::default()],
        }],
        applied_scene_id: Some("scene-a".to_string()),
        ..Default::default()
    }
}

fn leftmost_label(harness: &Harness<'static, UiState>, label: &str) -> egui::Rect {
    harness
        .get_all_by_label(label)
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap_or_else(|| panic!("{label} is visible"))
        .rect()
}

fn secondary_click(harness: &mut Harness<'static, UiState>, pos: egui::Pos2) {
    harness.hover_at(pos);
    harness.run();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.run();
    }
}

fn drag(harness: &mut Harness<'static, UiState>, from: egui::Pos2, to: egui::Pos2) {
    harness.hover_at(from);
    harness.run();
    harness.drag_at(from);
    harness.run();
    harness.hover_at(to);
    harness.run();
    harness.event(egui::Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    harness.run();
}

#[test]
fn right_clicking_a_layer_saves_the_selected_group_into_the_applied_scene() {
    let mut top = group("group-top", "Top", "bands-1234");
    top.layer = 0;
    let mut lower = group("group-lower", "Lower", "ball-5678");
    lower.layer = 1;
    let snapshot = build_snapshot(
        vec![top, lower],
        vec![
            module("bands-1234", "Bands", "group-top"),
            module("ball-5678", "Ball", "group-lower"),
        ],
    );

    let mut state = UiState::new();
    state.group_selection = vec!["group-top".to_string()];
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    let layer = leftmost_label(&harness, "Layer 1").center();
    secondary_click(&mut harness, layer);
    harness
        .get_by_label("Save Group to Layer 1 of Alpha")
        .click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let save = actions
        .iter()
        .find(|action| action.action == "scenes/addGroupsToAppliedLayer")
        .expect("the menu queues the save action");
    assert_eq!(save.payload["layer"], serde_json::json!(0));
    assert_eq!(save.payload["groupIds"], serde_json::json!(["group-top"]));
    assert_ne!(save.payload["replace"], serde_json::json!(true));

    // "Save all Groups in this Layer" replaces the cell instead of appending.
    let layer = leftmost_label(&harness, "Layer 1").center();
    secondary_click(&mut harness, layer);
    harness
        .get_by_label("Save all Groups in this Layer (1)")
        .click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let replace = actions
        .iter()
        .find(|action| action.action == "scenes/addGroupsToAppliedLayer")
        .expect("the all-Groups item queues a save");
    assert_eq!(replace.payload["replace"], serde_json::json!(true));
    assert_eq!(
        replace.payload["groupIds"],
        serde_json::json!(["group-top"])
    );
}

#[test]
fn dragging_a_group_into_an_empty_layer_moves_it_there() {
    let mut top = group("group-top", "Top", "bands-1234");
    top.layer = 2;
    let snapshot = build_snapshot(vec![top], vec![module("bands-1234", "Bands", "group-top")]);

    let state = UiState::new();
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    let top_rect = leftmost_label(&harness, "Top").center();
    let layer_two = harness
        .get_all_by_label("Layer 2")
        .next()
        .expect("Layer 2 header")
        .rect()
        .center();
    drag(&mut harness, top_rect, layer_two);

    let actions = harness.state_mut().take_actions();
    let moved = actions
        .iter()
        .find(|action| action.action == "groups/moveGroupsToLayer")
        .expect("dropping on an empty Layer queues a layer move");
    assert_eq!(moved.payload["layer"], serde_json::json!(1));
    assert_eq!(moved.payload["index"], serde_json::json!(0));
    assert_eq!(moved.payload["groupIds"], serde_json::json!(["group-top"]));
    assert!(
        !actions
            .iter()
            .any(|action| action.action == "groups/orderByIds"),
        "drag-only ordering: no Vec ^/v action"
    );
}

#[test]
fn dragging_a_group_header_reorders_it_within_the_layer() {
    let mut top = group("group-top", "Top", "bands-1234");
    top.layer = 0;
    let mut lower = group("group-lower", "Lower", "ball-5678");
    lower.layer = 0;
    let snapshot = build_snapshot(
        vec![top, lower],
        vec![
            module("bands-1234", "Bands", "group-top"),
            module("ball-5678", "Ball", "group-lower"),
        ],
    );

    let state = UiState::new();
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    let lower = leftmost_label(&harness, "Lower").center();
    let top = leftmost_label(&harness, "Top");
    drag(
        &mut harness,
        lower,
        egui::pos2(top.center().x, top.top() + 2.0),
    );

    let actions = harness.state_mut().take_actions();
    let moved = actions
        .iter()
        .find(|action| action.action == "groups/moveGroupsToLayer")
        .expect("the drop queues a layer move");
    assert_eq!(moved.payload["layer"], serde_json::json!(0));
    assert_eq!(moved.payload["index"], serde_json::json!(0));
    assert_eq!(
        moved.payload["groupIds"],
        serde_json::json!(["group-lower"])
    );
}
