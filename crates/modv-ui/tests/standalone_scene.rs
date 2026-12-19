//! Kittest coverage for standalone Scenes.
//!
//! A standalone Scene is only ever shown whole-screen in Auto mode. Its
//! header and cells are highlighted (tinted header, dotted accent outline
//! around the column; also exposed on the header's accessibility label, since the
//! highlighting itself is painted), and the header's right-click menu
//! toggles the flag with a `scenes/setSceneStandalone` action.
use modv_ui::{SceneCellGroupView, SceneLayerView};

use egui::{Modifiers, PointerButton};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::{EngineSnapshot, SceneView, UiAction, UiState};

fn snapshot(standalone: bool) -> EngineSnapshot {
    EngineSnapshot {
        scenes: vec![SceneView {
            id: "scene-a".to_string(),
            name: "Alpha".to_string(),
            enabled: true,
            standalone,
            timing: None,
            layers: vec![SceneLayerView {
                row: 0,
                groups: vec![SceneCellGroupView {
                    name: "Background".to_string(),
                    module_names: vec!["Bands".to_string()],
                }],
                disabled: false,
            }],
        }],
        scene_rows: vec!["Background".to_string()],
        ..Default::default()
    }
}

/// Just the Scenes grid, which is enough for the header context menu.
fn grid_harness(snapshot: EngineSnapshot) -> Harness<'static, UiState> {
    let state = UiState::new();
    let harness = Harness::builder()
        .with_size([700.0, 480.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::panels::draw_scene_grid(
                    ui,
                    &snapshot,
                    &mut state.scene_grid,
                    None,
                    &mut state.actions,
                    &mut state.layout,
                );
            },
            state,
        );
    modv_ui::theme::apply(&harness.ctx);
    harness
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

fn find<'a>(actions: &'a [UiAction], name: &str) -> Vec<&'a UiAction> {
    actions
        .iter()
        .filter(|action| action.action == name)
        .collect()
}

#[test]
fn right_clicking_a_scene_header_makes_it_standalone() {
    let mut harness = grid_harness(snapshot(false));
    harness.run();

    let header = harness.get_by_label("Alpha").rect();
    secondary_click(&mut harness, header.center());

    harness.get_by_label("Make standalone scene").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let toggles = find(&actions, "scenes/setSceneStandalone");
    assert_eq!(
        toggles.len(),
        1,
        "making a Scene standalone dispatches exactly one setSceneStandalone: {actions:?}"
    );
    assert_eq!(
        toggles[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "standalone": true })
    );
}

#[test]
fn a_standalone_scene_header_is_marked_and_the_menu_turns_it_off() {
    let mut harness = grid_harness(snapshot(true));
    harness.run();

    // The painted highlighting is mirrored on the header's label.
    let header = harness.get_by_label("Alpha (standalone Scene)").rect();
    secondary_click(&mut harness, header.center());

    harness.get_by_label("Standalone scene (on)").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let toggles = find(&actions, "scenes/setSceneStandalone");
    assert_eq!(
        toggles.len(),
        1,
        "turning standalone off dispatches exactly one setSceneStandalone: {actions:?}"
    );
    assert_eq!(
        toggles[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "standalone": false })
    );
}

#[test]
fn clicking_a_standalone_scene_cell_applies_the_whole_scene() {
    let mut harness = grid_harness(snapshot(true));
    harness.run();

    harness.get_by_label("Alpha Group 1").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let whole = find(&actions, "scenes/applyScene");
    let row = find(&actions, "scenes/applySceneRow");
    assert_eq!(
        whole.len(),
        1,
        "clicking a standalone Scene cell applies the whole Scene: {actions:?}"
    );
    assert_eq!(
        whole[0].payload,
        serde_json::json!({ "sceneId": "scene-a" })
    );
    assert!(
        row.is_empty(),
        "a standalone cell must not dispatch a per-row apply: {actions:?}"
    );
}

#[test]
fn clicking_an_ordinary_scene_cell_applies_that_row() {
    let mut harness = grid_harness(snapshot(false));
    harness.run();

    harness.get_by_label("Alpha Group 1").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let whole = find(&actions, "scenes/applyScene");
    let row = find(&actions, "scenes/applySceneRow");
    assert_eq!(
        row.len(),
        1,
        "an ordinary Scene cell dispatches one row apply: {actions:?}"
    );
    assert_eq!(
        row[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "rowIndex": 0 })
    );
    assert!(
        whole.is_empty(),
        "an ordinary cell must not apply the whole Scene: {actions:?}"
    );
}
