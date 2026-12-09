//! Port of the `tests/e2e/spec/scenes/performanceGrid.spec.js` Scenes-grid
//! intents that the VmodV grid implements.
//!
//! The VmodV grid has no dialog-based cell editor: it exposes the same
//! operations through the cell/header context menus and a double-click on an
//! empty cell. These tests drive those widgets and assert the exact
//! `scenes/*` payload. The engine half of each operation (create/clear/capture/
//! rename) is covered by the `modv-app` scene tests; the mutable fixture below
//! applies the queued action the same way so the grid re-render is asserted
//! too.
//!
//! ## Cell-editor waiver
//!
//! Two JS intents are deliberately waived because VmodV has no in-cell module
//! editor or module drag into that editor:
//!
//! - `editing a grid cell saves added modules back into the Scene` — the JS
//!   dialog opens `Edit`, adds modules, and saves them back into the Scene.
//!   VmodV provides the same end state without the dialog: double-click an
//!   empty cell to queue `scenes/createSceneCellGroup` (which stamps the row's
//!   Group into the Scene), edit the live Group (Gallery/drag into the Groups
//!   pane), then `Capture live row into this cell`
//!   (`scenes/captureSceneRowToScene`) from the cell context menu, and
//!   `Clear cell` (`scenes/clearSceneCell`, now confirmed) to empty it. Those
//!   actions are asserted below and their store halves live in
//!   `modv-app`'s `scene_ops` tests.
//! - `the cell editor can drag a module from its panel into the Group` — there
//!   is no editor module panel to drag from. VmodV's equivalent drag exists
//!   already: a Gallery tile dropped on a Group block queues
//!   `ui/addModuleToGroup` (`tests/gallery_drag_drop.rs`), and a Library asset
//!   can be dragged onto its texture prop.
use modv_ui::SceneCellGroupView;

use std::sync::{Arc, Mutex};

use accesskit::Role;
use egui::{Modifiers, PointerButton};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use modv_ui::model::InheritTarget;
use modv_ui::panels::CellRef;
use modv_ui::{
    EngineSnapshot, GroupView, PerformanceView, PreviewRequest, PreviewTexture, SceneCellView,
    SceneView, UiAction, UiState, scene_preview_key,
};
fn scene(id: &str, name: &str, layers: Vec<SceneCellView>) -> SceneView {
    SceneView {
        id: id.to_string(),
        name: name.to_string(),
        enabled: true,
        standalone: false,
        timing: None,
        layers,
    }
}

fn populated(row: usize, names: &[&str]) -> SceneCellView {
    SceneCellView {
        row,
        groups: names
            .iter()
            .map(|name| SceneCellGroupView {
                name: (*name).to_string(),
                module_names: vec![(*name).to_string()],
            })
            .collect(),
        disabled: false,
    }
}

fn empty(row: usize) -> SceneCellView {
    SceneCellView {
        row,
        groups: Vec::new(),
        disabled: false,
    }
}

fn group(id: &str, name: &str, alpha: f32) -> GroupView {
    GroupView {
        layer: 0,
        id: id.to_string(),
        name: name.to_string(),
        enabled: 1,
        alpha,
        composite_operation: "normal".to_string(),
        ..Default::default()
    }
}

fn snapshot() -> EngineSnapshot {
    EngineSnapshot {
        scenes: vec![scene(
            "scene-a",
            "Alpha",
            vec![populated(0, &["Ball", "Bands"]), populated(1, &["Bands"])],
        )],
        scene_rows: vec!["Background".to_string(), "Foreground".to_string()],
        // The gutter resolves a row to its live Group by name, then position.
        // Reverse the vector order so a positional-only lookup cannot pass.
        groups: vec![
            group("group-foreground", "Foreground", 0.5),
            group("group-background", "Background", 0.75),
        ],
        performance: PerformanceView {
            // Performance off keeps the accessible cell label plain
            // (`Alpha row 1`); the LIVE suffix is not what these tests assert.
            enabled: false,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn build() -> (Harness<'static, UiState>, Arc<Mutex<EngineSnapshot>>) {
    build_with(snapshot())
}

fn build_with(
    snapshot_value: EngineSnapshot,
) -> (Harness<'static, UiState>, Arc<Mutex<EngineSnapshot>>) {
    let snapshot = Arc::new(Mutex::new(snapshot_value));
    let draw_snapshot = Arc::clone(&snapshot);
    let mut harness = Harness::builder()
        .with_size([700.0, 480.0])
        .with_step_dt(1.0 / 60.0)
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                let snapshot = draw_snapshot.lock().unwrap();
                modv_ui::panels::draw_scene_grid(
                    ui,
                    &snapshot,
                    &mut state.scene_grid,
                    None,
                    &mut state.actions,
                    &mut state.layout,
                );
            },
            UiState::new(),
        );
    modv_ui::theme::apply(&harness.ctx);
    harness.run();
    (harness, snapshot)
}

fn apply(snapshot: &Arc<Mutex<EngineSnapshot>>, action: &UiAction) {
    let mut snapshot = snapshot.lock().unwrap();
    match action.action.as_str() {
        "scenes/addEmptyScene" => {
            // `+ Scene` confirms with a trimmed name. Keep the fallback so the
            // fixture can also apply engine-named adds from older callers.
            let name = action.payload["name"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("Scene {}", snapshot.scenes.len() + 1));
            let id = format!("scene-new-{}", snapshot.scenes.len());
            snapshot.scenes.push(scene(&id, &name, Vec::new()));
        }
        "scenes/updateSceneName" => {
            let scene_id = action.payload["sceneId"].as_str().unwrap_or_default();
            if let Some(scene) = snapshot.scenes.iter_mut().find(|s| s.id == scene_id) {
                scene.name = action.payload["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
            }
        }
        "scenes/clearSceneCell" => {
            let scene_id = action.payload["sceneId"].as_str().unwrap_or_default();
            let row = action.payload["rowIndex"].as_u64().unwrap_or_default() as usize;
            if let Some(scene) = snapshot.scenes.iter_mut().find(|s| s.id == scene_id)
                && let Some(cell) = scene.layers.get_mut(row)
            {
                for group in &mut cell.groups {
                    group.module_names.clear();
                }
            }
        }
        _ => {}
    }
}

fn run_and_apply(
    harness: &mut Harness<'static, UiState>,
    snapshot: &Arc<Mutex<EngineSnapshot>>,
) -> Vec<UiAction> {
    harness.run();
    let actions = harness.state_mut().take_actions();
    for action in &actions {
        apply(snapshot, action);
    }
    harness.run();
    actions
}

fn find<'a>(actions: &'a [UiAction], name: &str) -> Vec<&'a UiAction> {
    actions
        .iter()
        .filter(|action| action.action == name)
        .collect()
}

fn open_scene_name_editor(harness: &mut Harness<'static, UiState>) {
    harness.get_by_label("+ Scene").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    assert!(
        find(&actions, "scenes/addEmptyScene").is_empty(),
        "+ Scene opens the name editor before anything is created: {actions:?}"
    );
    let input = harness.get_by_label("Scene name");
    assert!(
        input.value().as_deref().unwrap_or_default().is_empty(),
        "the new Scene-name input starts empty"
    );
}

fn enter_scene_name(harness: &mut Harness<'static, UiState>, name: &str) {
    {
        let input = harness.get_by_label("Scene name");
        input.focus();
        input.type_text(name);
    }
    harness.run();
    assert_eq!(
        harness.get_by_label("Scene name").value().as_deref(),
        Some(name),
        "the Scene-name input accepts free text"
    );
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

fn primary_click(harness: &mut Harness<'static, UiState>, pos: egui::Pos2) {
    harness.hover_at(pos);
    harness.run();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.run();
    }
}

fn double_click(harness: &mut Harness<'static, UiState>, pos: egui::Pos2) {
    harness.hover_at(pos);
    harness.run();
    for _ in 0..2 {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            harness.run();
        }
    }
}

#[test]
// `performanceGrid.spec.js`: "hovering a grid cell previews the saved group
// and leaves a still".
fn hovering_a_cell_previews_the_saved_group_and_keeps_the_still() {
    let (mut harness, snapshot) = build();
    let first_cell = CellRef::new("scene-a", 0);
    let second_cell = CellRef::new("scene-a", 1);

    let first = harness.get_by_label("Alpha Group 1").rect();
    harness.hover_at(first.center());
    harness.run();

    let requests = std::mem::take(&mut harness.state_mut().scene_grid.preview_requests);
    let last = requests
        .last()
        .expect("hovering a populated cell requests its preview");
    assert_eq!(
        last,
        &PreviewRequest::Scene {
            scene_id: "scene-a".to_string(),
            row_index: 0,
        },
        "the request names the saved Scene row, not the live composition"
    );
    assert!(
        harness
            .state()
            .scene_grid
            .paints_preview(&first_cell, false),
        "the first cell keeps painting its cached preview after the pointer moves"
    );

    // Hovering another cell asks for that row's preview. Both cells keep
    // painting: the legacy grid leaves a still per rendered cell, not just
    // the most recently hovered one.
    let second = harness.get_by_label("Alpha Group 2").rect();
    harness.hover_at(second.center());
    harness.run();
    let requests = std::mem::take(&mut harness.state_mut().scene_grid.preview_requests);
    assert_eq!(
        requests.last(),
        Some(&PreviewRequest::Scene {
            scene_id: "scene-a".to_string(),
            row_index: 1,
        })
    );
    assert!(
        harness
            .state()
            .scene_grid
            .paints_preview(&first_cell, false),
        "the first cell's still survives hovering the second cell"
    );

    // Leaving the grid stops new requests but keeps both previews painted.
    harness.remove_cursor();
    harness.run();
    let requests = std::mem::take(&mut harness.state_mut().scene_grid.preview_requests);
    assert!(
        requests.is_empty(),
        "no preview is requested when the pointer leaves the grid: {requests:?}"
    );
    assert!(
        harness
            .state()
            .scene_grid
            .paints_preview(&first_cell, false),
        "the first row keeps its still"
    );
    assert!(
        harness
            .state()
            .scene_grid
            .paints_preview(&second_cell, false),
        "the second row keeps its still"
    );

    // The still paints from the snapshot's cached texture.
    snapshot.lock().unwrap().scene_previews.insert(
        scene_preview_key("scene-a", 0),
        PreviewTexture {
            id: egui::TextureId::Managed(0),
            width: 320,
            height: 180,
        },
    );
    harness.run();
    assert!(
        snapshot
            .lock()
            .unwrap()
            .scene_previews
            .contains_key(&scene_preview_key("scene-a", 0)),
        "the first row's preview texture remains available as a still"
    );

    // Editing the saved cell drops its still; the cached frame no longer
    // matches what the Scene holds.
    snapshot.lock().unwrap().scenes[0].layers[1].groups[0].module_names = vec!["Ball".to_string()];
    harness.run();
    assert!(
        !harness
            .state()
            .scene_grid
            .paints_preview(&second_cell, false),
        "a changed cell stops painting the stale still"
    );
    assert!(
        harness
            .state()
            .scene_grid
            .paints_preview(&first_cell, false),
        "an unchanged cell keeps its still"
    );

    // Clearing the cell drops its still; the Scene no longer has a preview to
    // show.
    snapshot.lock().unwrap().scenes[0].layers[0].groups[0]
        .module_names
        .clear();
    harness.run();
    assert!(
        !harness
            .state()
            .scene_grid
            .paints_preview(&first_cell, false),
        "an emptied cell stops painting the stale still"
    );
}

#[test]
// `performanceGrid.spec.js`: "the Scenes grid adds a new empty Scene column".
fn the_grid_adds_a_named_empty_scene_and_scrolls_to_it() {
    let (mut harness, snapshot) = build();
    {
        let mut snapshot = snapshot.lock().unwrap();
        snapshot.scenes = (1..=10)
            .map(|index| {
                scene(
                    &format!("scene-{index:02}"),
                    &format!("Scene {index:02}"),
                    Vec::new(),
                )
            })
            .collect();
    }
    harness.run();
    assert_eq!(snapshot.lock().unwrap().scenes.len(), 10);

    // The controls sit directly above the Scene cells. Ten fixed-width columns
    // overflow the 700 px harness, so the last one starts outside the viewport.
    let controls_bottom = harness.get_by_label("+ Scene").rect().bottom();
    let header_top = harness.get_by_label("Scene 01").rect().top();
    assert!(
        controls_bottom <= header_top,
        "the grid controls sit above the layers: {controls_bottom} <= {header_top}"
    );
    let horizontal_scrollbar = harness
        .get_all_by_role(egui::Role::ScrollBar)
        .map(|node| node.rect())
        .find(|rect| rect.width() > rect.height())
        .expect("the populated Scene grid overflows horizontally");
    let last_before = harness.get_by_label("Scene 10").rect();
    assert!(
        last_before.left() > horizontal_scrollbar.right(),
        "the last existing Scene starts outside the viewport before creation: \
         {last_before:?} vs scrollbar {horizontal_scrollbar:?}"
    );

    open_scene_name_editor(&mut harness);
    enter_scene_name(&mut harness, "  Night Drive  ");
    harness.get_by_label("Add").click();
    let actions = run_and_apply(&mut harness, &snapshot);

    assert_eq!(
        actions,
        vec![UiAction::new(
            "scenes/addEmptyScene",
            serde_json::json!({ "name": "Night Drive" }),
        )],
        "confirming creates exactly one named Scene, without a follow-up rename"
    );

    let scenes = snapshot.lock().unwrap();
    assert_eq!(scenes.scenes.len(), 11);
    let added = &scenes.scenes[10];
    assert_eq!(added.name, "Night Drive", "the name is trimmed");
    assert!(added.layers.is_empty(), "a new Scene has no cells");
    drop(scenes);
    assert!(
        harness.query_by_label("Scene name").is_none(),
        "confirming closes the Scene-name box"
    );

    // Let the scroll request settle, then assert observable geometry rather
    // than the private one-shot scroll flag: the previous last column moved
    // left and the new header is fully inside the horizontal grid viewport.
    harness.run_steps(3);
    let last_after = harness.get_by_label("Scene 10").rect();
    let added_header = harness.get_by_label("Night Drive").rect();
    let gutter = harness.get_by_label("Layers").rect();
    assert!(
        last_after.left() < last_before.left() - 100.0,
        "creating the new Scene scrolls the existing columns left: \
         {last_before:?} -> {last_after:?}"
    );
    assert!(
        added_header.left() >= gutter.right() - 0.5
            && added_header.right() <= horizontal_scrollbar.right() + 0.5,
        "the new Scene header is visible in the grid viewport: \
         header {added_header:?}, pinned gutter {gutter:?}, scrollbar {horizontal_scrollbar:?}"
    );
}

#[test]
fn empty_or_cancelled_scene_names_do_not_queue_an_add() {
    let (mut harness, snapshot) = build();
    open_scene_name_editor(&mut harness);
    enter_scene_name(&mut harness, "   ");
    harness.get_by_label("Add").click();
    let actions = run_and_apply(&mut harness, &snapshot);
    assert!(
        find(&actions, "scenes/addEmptyScene").is_empty(),
        "whitespace-only input must not create a Scene: {actions:?}"
    );
    assert_eq!(
        snapshot.lock().unwrap().scenes.len(),
        1,
        "an empty name leaves the Scene count unchanged"
    );

    let (mut harness, snapshot) = build();
    open_scene_name_editor(&mut harness);
    enter_scene_name(&mut harness, "Discarded");
    harness.key_press(egui::Key::Escape);
    let actions = run_and_apply(&mut harness, &snapshot);
    assert!(
        actions.is_empty(),
        "Escape cancels without queuing an add or rename: {actions:?}"
    );
    assert!(
        harness.query_by_label("Scene name").is_none(),
        "Escape closes the Scene-name box"
    );
    assert_eq!(
        snapshot.lock().unwrap().scenes.len(),
        1,
        "cancelling leaves the Scene count unchanged"
    );
}

#[test]
// `performanceGrid.spec.js`: "clearing a grid cell removes its modules after
// confirmation".
fn clearing_a_cell_asks_for_confirmation_first() {
    let (mut harness, snapshot) = build();

    let cell = harness.get_by_label("Alpha Group 1").rect();
    secondary_click(&mut harness, cell.center());
    harness.get_by_label("Clear cell").click();
    harness.run();

    // The menu item only opens the confirmation; nothing is cleared yet.
    let actions = harness.state_mut().take_actions();
    assert!(
        find(&actions, "scenes/clearSceneCell").is_empty(),
        "the menu item does not clear the cell directly: {actions:?}"
    );
    assert!(
        harness.state().scene_grid.clear_cell_edit.is_some(),
        "the confirmation dialog is open"
    );
    assert_eq!(
        snapshot.lock().unwrap().scenes[0].layers[0].module_names(),
        ["Ball", "Bands"],
        "Cancel is available before anything is written"
    );

    // Cancel closes the dialog and leaves the saved cell alone.
    harness.get_by_label("Cancel").click();
    let actions = run_and_apply(&mut harness, &snapshot);
    assert!(
        find(&actions, "scenes/clearSceneCell").is_empty(),
        "Cancel does nothing: {actions:?}"
    );
    assert!(harness.state().scene_grid.clear_cell_edit.is_none());
    assert_eq!(
        harness
            .get_by_label("Alpha Group 1")
            .accesskit_node()
            .label(),
        Some("Alpha Group 1".to_string()),
        "the cell keeps its modules"
    );

    // Confirming queues the same payload the old direct item sent.
    secondary_click(&mut harness, cell.center());
    harness.get_by_label("Clear cell").click();
    harness.run();
    harness.get_by_label("Clear cell").click();
    let actions = run_and_apply(&mut harness, &snapshot);

    let clears = find(&actions, "scenes/clearSceneCell");
    assert_eq!(clears.len(), 1, "one clear action: {actions:?}");
    assert_eq!(
        clears[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "rowIndex": 0 })
    );
    assert!(
        snapshot.lock().unwrap().scenes[0].layers[0]
            .module_names()
            .is_empty(),
        "the saved cell no longer lists Ball/Bands"
    );
    assert_eq!(
        harness
            .get_by_label("Alpha Group 1")
            .accesskit_node()
            .label(),
        Some("Alpha Group 1".to_string()),
        "the cell stays, now empty"
    );
}

#[test]
// `performanceGrid.spec.js`: "editing a grid cell saves added modules back
// into the Scene" (VmodV live-capture path).
fn capturing_the_live_row_saves_the_added_modules_into_the_cell() {
    // Waived cell-editor intent: "editing a grid cell saves added modules
    // back into the Scene". VmodV has no in-cell editor dialog; its
    // equivalent "edit this cell" path is: add a module to the live Group
    // (Gallery), then capture that live row back into the saved cell. The
    // store half is covered by
    // scene_ops.rs:scene_cell_actions_create_capture_and_clear_rows.
    let (mut harness, _snapshot) = build();

    let cell = harness.get_by_label("Alpha Group 1").rect();
    secondary_click(&mut harness, cell.center());
    harness
        .get_by_label("Capture live Layer into this cell")
        .click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let captures = find(&actions, "scenes/captureSceneRowToScene");
    assert_eq!(captures.len(), 1, "one capture action: {actions:?}");
    assert_eq!(
        captures[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "rowIndex": 0 })
    );
}

#[test]
// `performanceGrid.spec.js`: "renaming a Scene column updates the grid and
// the Scene".
fn renaming_a_scene_column_updates_the_grid_and_the_scene() {
    let (mut harness, snapshot) = build();

    let header = harness.get_by_label("Alpha").rect();
    double_click(&mut harness, header.center());

    let name_input = harness
        .get_all_by_role(accesskit::Role::TextInput)
        .find(|node| node.value().as_deref() == Some("Alpha"))
        .expect("double-clicking the header opens the inline Scene-name editor");
    name_input.focus();
    name_input.set_text_value_accesskit("Renamed");
    harness.run();
    harness.key_press(egui::Key::Enter);

    let actions = run_and_apply(&mut harness, &snapshot);
    let renames = find(&actions, "scenes/updateSceneName");
    assert_eq!(renames.len(), 1, "one rename action: {actions:?}");
    assert_eq!(renames[0].payload["sceneId"], "scene-a");
    assert_eq!(renames[0].payload["name"], "Renamed");
    assert_eq!(snapshot.lock().unwrap().scenes[0].name, "Renamed");
    assert!(
        harness.get_all_by_label("Renamed").count() >= 1,
        "the grid header shows the new name"
    );
}

#[test]
// `performanceGrid.spec.js`: "editing an empty Scene cell creates a Group and
// saves its modules" (the create half).
fn editing_an_empty_cell_creates_a_group() {
    let (mut harness, snapshot) = build();
    // Make row 2 empty so the double-click has an empty cell to create in.
    snapshot.lock().unwrap().scenes[0].layers[1] = empty(1);
    harness.run();

    let cell = harness.get_by_label("Alpha Group 2").rect();
    double_click(&mut harness, cell.center());
    let actions = run_and_apply(&mut harness, &snapshot);

    let creates = find(&actions, "scenes/createSceneCellGroup");
    assert_eq!(creates.len(), 1, "one create action: {actions:?}");
    assert_eq!(
        creates[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "rowIndex": 1 })
    );
    assert!(
        !actions
            .iter()
            .any(|action| action.action == "scenes/applySceneRow"),
        "creating a Group does not apply the row: {actions:?}"
    );
}

#[test]
fn clicking_a_group_row_opens_options_to_the_right_and_escape_closes_them() {
    let (mut harness, _snapshot) = build();
    let row_rect = harness.get_by_label("Layer 1").rect();

    harness.get_by_label("Layer 1").click();
    harness.run();
    let actions = harness.state_mut().take_actions();
    assert!(
        actions.is_empty(),
        "opening options queues no edit: {actions:?}"
    );

    let name = harness.query_by_role_and_label(Role::TextInput, "Group name");
    assert!(
        name.is_some(),
        "clicking the gutter row opens the live Group name editor"
    );
    assert_eq!(
        name.as_ref().and_then(|node| node.value()),
        Some("Background".to_string()),
        "the editor is bound to the row's name-matched live Group"
    );

    let alpha = harness.query_by_role_and_label(Role::Slider, "Alpha");
    assert!(alpha.is_some(), "the gutter options expose an Alpha slider");
    let alpha_rect = alpha.as_ref().expect("Alpha exists").rect();
    assert!(
        alpha_rect.left() > row_rect.right(),
        "the options expand over the Scene cells to the right of the gutter: \
         Alpha {:?}, row {:?}",
        alpha_rect,
        row_rect
    );

    for label in ["Hidden", "Inherit", "Clear", "Pipeline"] {
        assert!(
            harness
                .query_by_role_and_label(Role::CheckBox, label)
                .is_some(),
            "the gutter options expose the Groups-pane {label} checkbox"
        );
    }
    assert!(
        harness
            .query_by_role_and_label(Role::ComboBox, "normal")
            .is_some(),
        "the gutter options expose the composite-operation dropdown"
    );

    harness.key_press(egui::Key::Escape);
    harness.run();
    let actions = harness.state_mut().take_actions();
    assert!(
        actions.is_empty(),
        "closing the options with Escape queues no edit: {actions:?}"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Slider, "Alpha")
            .is_none(),
        "Escape closes the expanded options"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, "Group name")
            .is_none(),
        "the Group name editor closes with the panel"
    );
}

#[test]
fn editing_gutter_hidden_updates_the_rows_live_group() {
    let (mut harness, snapshot) = build();
    harness.get_by_label("Layer 2").click();
    harness.run();

    let hidden = harness.query_by_role_and_label(Role::CheckBox, "Hidden");
    assert!(
        hidden.is_some(),
        "the Foreground gutter row opens its Group options"
    );
    hidden.expect("Hidden exists").click();
    let actions = run_and_apply(&mut harness, &snapshot);

    assert_eq!(actions.len(), 1, "one toggle queues one edit: {actions:?}");
    assert_eq!(
        actions[0].payload,
        serde_json::json!({
            "groupId": "group-foreground",
            "key": "hidden",
            "value": true,
        }),
        "Hidden edits the name-matched live Group for row 2"
    );
    assert_eq!(actions[0].action, "groups/UPDATE_GROUP_BY_KEY");
}

#[test]
fn applying_a_gutter_key_to_all_scenes_requires_confirmation() {
    let (mut harness, snapshot) = build();
    harness.get_by_label("Layer 2").click();
    harness.run();

    let alpha = harness.query_by_role_and_label(Role::Slider, "Alpha");
    assert!(alpha.is_some(), "the Foreground options expose Alpha");
    let alpha_rect = alpha.expect("Alpha exists").rect();
    secondary_click(&mut harness, alpha_rect.center());
    harness.run();
    assert_eq!(
        harness.query_all_by_label("Apply to All").count(),
        1,
        "right-clicking Alpha opens the Apply to All context-menu item"
    );
    assert!(
        harness.state_mut().take_actions().is_empty(),
        "opening the context menu does not edit the Group"
    );

    harness.get_by_label("Apply to All").click();
    harness.run();
    harness.run();
    assert!(
        harness.state_mut().take_actions().is_empty(),
        "choosing Apply to All only opens the warning"
    );
    assert!(
        harness.query_all_by_label_contains("all Scenes").count() > 0,
        "the destructive warning says it applies to all Scenes"
    );
    assert!(
        harness.query_all_by_label_contains("overwrites").count() > 0,
        "the destructive warning says it overwrites settings"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Button, "Apply to All Scenes")
            .is_some(),
        "the warning exposes the exact confirm button"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Button, "Cancel")
            .is_some(),
        "the destructive warning is cancellable"
    );

    harness.get_by_label("Cancel").click();
    let actions = run_and_apply(&mut harness, &snapshot);
    assert!(
        actions.is_empty(),
        "cancelling the warning queues nothing: {actions:?}"
    );

    // A confirmation may dismiss the panel; reopen it if necessary before
    // driving the confirm path. If it stayed open, do not toggle it closed.
    if harness
        .query_by_role_and_label(Role::Slider, "Alpha")
        .is_none()
    {
        harness.get_by_label("Layer 2").click();
        harness.run();
    }
    let alpha_rect = harness
        .query_by_role_and_label(Role::Slider, "Alpha")
        .expect("Alpha is available for the confirm path")
        .rect();
    secondary_click(&mut harness, alpha_rect.center());
    harness.run();
    harness.get_by_label("Apply to All").click();
    harness.run();
    harness.run();
    harness.get_by_label("Apply to All Scenes").click();
    let actions = run_and_apply(&mut harness, &snapshot);

    assert_eq!(actions.len(), 1, "confirming queues one edit: {actions:?}");
    assert_eq!(actions[0].action, "scenes/applyGroupKeyToRow");
    assert_eq!(
        actions[0].payload,
        serde_json::json!({
            "rowIndex": 1,
            "key": "alpha",
            "value": 0.5,
        }),
        "the action targets Foreground's horizontal row and current Alpha value"
    );
}

/// A fixture whose Background row inherits, so the gutter panel shows the
/// `Inherit from` selector (it is hidden while inheritance is off, matching
/// the Groups pane).
fn inheriting_snapshot() -> EngineSnapshot {
    let mut snapshot = snapshot();
    let background = snapshot
        .groups
        .iter_mut()
        .find(|group| group.id == "group-background")
        .expect("Background Group");
    background.inherit = true;
    background.inherit_from = InheritTarget::Previous;
    snapshot
}

/// The gutter panel's `Inherit from` combo, found by the label on its row.
fn gutter_inherit_combo<'a>(harness: &'a Harness<'static, UiState>) -> egui_kittest::Node<'a> {
    let label = harness.get_by_label("Inherit from").rect();
    harness
        .get_all_by_role(Role::ComboBox)
        .filter(|node| (node.rect().center().y - label.center().y).abs() < 14.0)
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .expect("the gutter options expose the Inherit from selector")
}

#[test]
fn gutter_inherit_from_selector_edits_the_rows_live_group() {
    let (mut harness, _snapshot) = build_with(inheriting_snapshot());
    harness.get_by_label("Layer 1").click();
    harness.run();

    assert_eq!(
        harness.get_all_by_value("Previous Group").count(),
        1,
        "the gutter selector shows the Group's current target"
    );
    let combo = gutter_inherit_combo(&harness);
    let button = combo.rect();
    combo.click();
    harness.run();
    let choice = harness
        .get_all_by_label("Foreground")
        .filter(|node| {
            let rect = node.rect();
            rect.top() >= button.bottom() - 1.0
                && rect.left() >= button.left()
                && rect.right() <= button.right()
        })
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("no Foreground option under the gutter Inherit from selector");
    choice.click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let updates = find(&actions, "groups/UPDATE_GROUP_BY_KEY");
    assert_eq!(updates.len(), 1, "one inheritFrom update: {actions:?}");
    assert_eq!(
        updates[0].payload,
        serde_json::json!({
            "groupId": "group-background",
            "key": "inheritFrom",
            "value": "group-foreground",
        }),
        "choosing a target edits the name-matched live Group for row 1"
    );
}

#[test]
fn gutter_inherit_from_can_be_applied_to_all_scenes_in_the_row() {
    let mut initial = inheriting_snapshot();
    initial.groups[1].inherit_from = InheritTarget::Group("group-foreground".to_string());
    let (mut harness, snapshot) = build_with(initial);
    harness.get_by_label("Layer 1").click();
    harness.run();

    let combo_center = gutter_inherit_combo(&harness).rect().center();
    secondary_click(&mut harness, combo_center);
    harness.run();
    assert_eq!(
        harness.query_all_by_label("Apply to All").count(),
        1,
        "right-clicking Inherit from opens the Apply to All context-menu item"
    );
    harness.get_by_label("Apply to All").click();
    harness.run();
    harness.run();
    harness.get_by_label("Apply to All Scenes").click();
    let actions = run_and_apply(&mut harness, &snapshot);

    assert_eq!(actions.len(), 1, "confirming queues one edit: {actions:?}");
    assert_eq!(actions[0].action, "scenes/applyGroupKeyToRow");
    assert_eq!(
        actions[0].payload,
        serde_json::json!({
            "rowIndex": 0,
            "key": "inheritFrom",
            "value": "group-foreground",
        }),
        "the action copies the current target to Background in every Scene"
    );
}

#[test]
fn clicking_the_gutter_panel_padding_does_not_apply_the_cell_underneath() {
    let (mut harness, _snapshot) = build();
    let row_rect = harness.get_by_label("Layer 1").rect();
    harness.get_by_label("Layer 1").click();
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::Slider, "Alpha")
            .is_some(),
        "the options panel is open"
    );

    // The panel starts just right of the gutter and hangs 176 px below the
    // row's top, so its bottom padding overlaps the next Scene's cell. A click
    // there must be absorbed by the panel instead of applying that cell.
    let padding = egui::pos2(row_rect.right() + 2.0 + 140.0, row_rect.top() + 145.0);
    let cell = harness.get_by_label("Alpha Group 2").rect();
    assert!(
        cell.contains(padding),
        "the padding point sits over a populated Scene cell: {padding:?} {cell:?}"
    );
    primary_click(&mut harness, padding);
    let actions = harness.state_mut().take_actions();
    assert!(
        actions.is_empty(),
        "the panel padding absorbs the click: {actions:?}"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Slider, "Alpha")
            .is_some(),
        "clicking the padding leaves the panel open"
    );
}

#[test]
fn closing_or_switching_rows_discards_an_uncommitted_group_name_draft() {
    let (mut harness, snapshot) = build();
    harness.get_by_label("Layer 1").click();
    harness.run();
    let name = harness.get_by_role_and_label(Role::TextInput, "Group name");
    name.focus();
    name.set_text_value_accesskit("Uncommitted");
    harness.run();

    // Escape dismisses the panel and retires its half-typed draft.
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.get_by_label("Layer 1").click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::TextInput, "Group name")
            .value(),
        Some("Background".to_string()),
        "reopening the same row restores the Group's saved name"
    );
    harness.key_press(egui::Key::Enter);
    let actions = run_and_apply(&mut harness, &snapshot);
    assert!(
        actions.is_empty(),
        "reopening does not queue a stale rename: {actions:?}"
    );

    // Switching to another row and back also drops the draft.
    let name = harness.get_by_role_and_label(Role::TextInput, "Group name");
    name.focus();
    name.set_text_value_accesskit("Still uncommitted");
    harness.run();
    harness.get_by_label("Layer 2").click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::TextInput, "Group name")
            .value(),
        Some("Foreground".to_string()),
        "switching rows binds the editor to the new row's Group"
    );
    harness.get_by_label("Layer 1").click();
    harness.run();
    assert_eq!(
        harness
            .get_by_role_and_label(Role::TextInput, "Group name")
            .value(),
        Some("Background".to_string()),
        "returning to the first row does not restore the old draft"
    );
}
