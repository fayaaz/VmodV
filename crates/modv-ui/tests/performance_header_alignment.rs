//! The performance header is one row of controls under the app theme: the
//! Start button, the Playlist / Scene order / Timing combos, the min/max/fade
//! drag values and the right-pinned Open output button.
//!
//! Every widget — label included — must share the same vertical centre, and
//! every interactive control the same height. The groups used to be drawn as
//! nested `ui.horizontal` rows inside the header row, which placed each
//! nested row a little lower than the last and left each label sitting above
//! its control, so the boxes visibly stair-stepped down the bar.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::{EngineSnapshot, UiState};

/// How far a widget centre may sit from the header's centre line. egui
/// centres direct children of one horizontal row exactly, so anything beyond
/// sub-pixel rounding is a layout bug, not font metrics.
const CENTRE_TOLERANCE: f32 = 1.0;
/// How far interactive-control heights may differ from one another.
const HEIGHT_TOLERANCE: f32 = 0.5;

fn header_snapshot() -> EngineSnapshot {
    let mut snapshot = EngineSnapshot::default();
    snapshot.playlists.active = "DJSET1".to_string();
    snapshot.playlists.names = vec!["DJSET1".to_string()];
    snapshot.performance.order = "random".to_string();
    snapshot.performance.timing_unit = modv_ui::TimingUnit::Bars;
    snapshot.performance.min_value = 8.0;
    snapshot.performance.max_value = 64.0;
    snapshot.performance.transition_seconds = 1.0;
    snapshot.audio.bpm = 128.0;
    snapshot
}

/// Rects of every widget with `role` whose centre is on the header's line
/// (within 20px of the Start button's centre), sorted left to right.
fn header_role_rects(
    harness: &Harness<'_, UiState>,
    role: accesskit::Role,
    header_centre_y: f32,
) -> Vec<egui::Rect> {
    let mut rects: Vec<egui::Rect> = harness
        .get_all_by_role(role)
        .map(|node| node.rect())
        .filter(|rect| (rect.center().y - header_centre_y).abs() < 20.0)
        .collect();
    rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
    rects
}

#[test]
fn performance_header_controls_share_one_centre_line_under_the_app_theme() {
    let snapshot = header_snapshot();
    let state = UiState::new();
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                // The misalignment only shows with the real theme's larger
                // type and widget padding, so apply it like the app does.
                modv_ui::theme::apply(ui.ctx());
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    harness.run();

    let start = harness.get_by_label("Start Auto mode").rect();
    let centre_y = start.center().y;

    // (label, rect) for every named widget on the line.
    let mut labelled: Vec<(&str, egui::Rect)> = [
        "Start Auto mode",
        "Playlist",
        "Scene order",
        "Timing",
        "min",
        "max",
        "fade",
        "Open output",
    ]
    .iter()
    .map(|label| (*label, harness.get_by_label(label).rect()))
    .collect();

    let combos = header_role_rects(&harness, accesskit::Role::ComboBox, centre_y);
    let spins = header_role_rects(&harness, accesskit::Role::SpinButton, centre_y);
    assert_eq!(combos.len(), 3, "Playlist, Scene order and Timing combos");
    assert_eq!(spins.len(), 3, "min, max and fade drag values");

    for rect in &combos {
        labelled.push(("combo", *rect));
    }
    for rect in &spins {
        labelled.push(("spin", *rect));
    }

    for (label, rect) in &labelled {
        let off = (rect.center().y - centre_y).abs();
        assert!(
            off <= CENTRE_TOLERANCE,
            "{label} centre_y {:.2} is {off:.2} off the header centre {centre_y:.2}: {labelled:?}",
            rect.center().y
        );
    }

    // Every interactive control the same height, so their tops and bottoms
    // line up as well as their centres.
    let mut controls: Vec<(&str, egui::Rect)> = vec![("Start Auto mode", start)];
    controls.extend(combos.iter().map(|rect| ("combo", *rect)));
    controls.extend(spins.iter().map(|rect| ("spin", *rect)));
    let height = controls[0].1.height();
    for (label, rect) in &controls {
        assert!(
            (rect.height() - height).abs() <= HEIGHT_TOLERANCE,
            "{label} height {:.2} differs from {height:.2}: {controls:?}",
            rect.height()
        );
    }

    // Each label centred on its own control, not merely somewhere on the line.
    for (label, control) in [
        ("Playlist", combos[0]),
        ("Scene order", combos[1]),
        ("Timing", combos[2]),
        ("min", spins[0]),
        ("max", spins[1]),
        ("fade", spins[2]),
    ] {
        let label_rect = harness.get_by_label(label).rect();
        let off = (label_rect.center().y - control.center().y).abs();
        assert!(
            off <= CENTRE_TOLERANCE,
            "{label} label centre {:.2} is {off:.2} off its control centre {:.2}",
            label_rect.center().y,
            control.center().y
        );
    }
}
