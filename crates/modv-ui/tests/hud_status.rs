//! The menu bar and the status bar must not show the same numbers twice.
//!
//! The tempo used to be in both bars (the menu bar's button and the status
//! bar's plain label) and so was the frame rate. The menu bar now carries the
//! chrome (the menus, the tempo shortcut, the engine error) and the status bar
//! carries the live numbers (FPS, frame time, output size, audio state).

use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;
use modv_ui::{EngineSnapshot, UiState};

fn harness() -> Harness<'static, UiState> {
    let snapshot = EngineSnapshot::default();
    let mut harness = Harness::builder()
        .with_size([1440.0, 900.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            UiState::new(),
        );
    modv_ui::theme::apply(&harness.ctx);
    harness.run();
    harness
}

/// Every piece of text in the shell's accessibility tree.
///
/// A widget contributes one entry: a `Label` node carries the same string in
/// both its label and its value, and it also gets a child `TextRun` node with
/// the same text, so counting all of them would report one widget twice.
fn texts(harness: &Harness<'_, UiState>) -> Vec<String> {
    let mut texts = Vec::new();
    for node in harness.root().children_recursive() {
        if node.accesskit_node().role() == accesskit::Role::TextRun {
            continue;
        }
        let mut seen = false;
        if let Some(label) = node.accesskit_node().label() {
            seen = true;
            texts.push(label.to_string());
        }
        if let Some(value) = node.value()
            && !seen
        {
            texts.push(value);
        }
    }
    texts
}

fn count_matching(harness: &Harness<'_, UiState>, needle: &str) -> usize {
    texts(harness)
        .iter()
        .filter(|text| text.contains(needle))
        .count()
}

#[test]
fn the_tempo_is_only_shown_once() {
    let harness = harness();
    assert_eq!(
        count_matching(&harness, "BPM"),
        1,
        "the tempo is shown once, in the menu bar: {:?}",
        texts(&harness)
            .into_iter()
            .filter(|text| text.contains("BPM"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_frame_rate_is_only_shown_once() {
    let harness = harness();
    assert_eq!(
        count_matching(&harness, "FPS"),
        1,
        "the frame rate is shown once, in the status bar: {:?}",
        texts(&harness)
            .into_iter()
            .filter(|text| text.contains("FPS"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_status_bar_keeps_the_live_numbers() {
    let harness = harness();
    for needle in ["FPS", "ms", "audio:"] {
        assert!(
            count_matching(&harness, needle) >= 1,
            "the status bar still shows {needle}: {:?}",
            texts(&harness)
        );
    }
}
