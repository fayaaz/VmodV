//! "Auto Mode" is the user-facing name of the former performance mode.
//!
//! The header button reads "Start Auto mode" when stopped and "Stop Auto
//! mode" while running, and the running chip reads "AUTO MODE". The legacy
//! performance labels must not appear anywhere in the shell.
use modv_ui::{SceneCellGroupView, SceneLayerView};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::{EngineSnapshot, SceneView, UiState};

fn snapshot(enabled: bool) -> EngineSnapshot {
    let mut snapshot = EngineSnapshot::default();
    snapshot.performance.enabled = enabled;
    snapshot.scenes.push(SceneView {
        id: "scene-a".to_string(),
        name: "Lone Chrome".to_string(),
        enabled: true,
        standalone: false,
        timing: Some((8.0, 16.0)),
        layers: vec![SceneLayerView {
            row: 0,
            groups: vec![SceneCellGroupView {
                name: "Background".to_string(),
                module_names: vec!["Bands".to_string()],
            }],
            disabled: false,
        }],
    });
    snapshot.scene_rows = vec!["Background".to_string()];
    snapshot
}

fn build(snapshot: EngineSnapshot) -> Harness<'static, UiState> {
    Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            UiState::new(),
        )
}

#[test]
fn stopped_button_reads_start_auto_mode() {
    let mut harness = build(snapshot(false));
    harness.run();

    harness.get_by_label("Start Auto mode");
    assert!(
        harness.query_by_label("Start performance").is_none(),
        "the old stopped label must be gone"
    );
}

#[test]
fn running_button_and_chip_read_auto_mode() {
    let mut harness = build(snapshot(true));
    harness.run();

    harness.get_by_label("Stop Auto mode");
    harness.get_by_label("AUTO MODE");
}

#[test]
fn legacy_performance_labels_are_gone() {
    let mut stopped = build(snapshot(false));
    stopped.run();
    assert!(
        stopped.query_by_label("Start performance").is_none(),
        "the stopped button no longer says \"Start performance\""
    );

    let mut running = build(snapshot(true));
    running.run();
    assert!(
        running.query_by_label("Stop performance").is_none(),
        "the running button no longer says \"Stop performance\""
    );
    assert!(
        running.query_by_label("PERFORMANCE").is_none(),
        "the chip no longer says \"PERFORMANCE\""
    );
}
