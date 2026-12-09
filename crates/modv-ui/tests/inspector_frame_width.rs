//! Regression tests: Inspector content must not size the Inspector frame.
//!
//! The Inspector panel is bounded by `state.layout.inspector_width` (default
//! 340, minimum 250) and the dock column by `state.layout.dock_width` (default
//! 320). Once a prop carries an input link, its inline link row is longer than
//! the `+ link` button, so the panel's content can demand more width than the
//! frame was allocated. A numeric value wide enough to overflow its slot (e.g.
//! Skrrt's `uRes` at 1080 formatted as `1080.000`) does the same. Because the
//! slider is sized from the panel's available width, such an overflow repeats
//! every frame and the panel grows until it hits its maximum.
//!
//! The shell must keep the frame at its configured size instead of recording
//! the content-expanded rect back into the layout (which would make the panel
//! swallow the freed space), and prop sliders must keep a stable width while
//! the value changes.

use std::cell::RefCell;
use std::rc::Rc;

use accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::layout::TabPlacement;
use modv_ui::model::{GROUP_ENABLED, InheritTarget};
use modv_ui::state::SidePanelTab;
use modv_ui::{EngineSnapshot, GroupView, InputLinkView, ModuleView, PropView, UiState};

fn snapshot_without_link() -> EngineSnapshot {
    let group = GroupView {
        layer: 0,
        id: "group-1".to_string(),
        name: "Effects".to_string(),
        enabled: GROUP_ENABLED,
        hidden: false,
        alpha: 1.0,
        alpha_input_id: None,
        composite_operation: "normal".to_string(),
        composite_operation_input_id: None,
        inherit: true,
        inherit_from: InheritTarget::Previous,
        clearing: false,
        pipeline: false,
        module_ids: vec!["ball-5678".to_string()],
    };
    let module = ModuleView {
        id: "ball-5678".to_string(),
        module_name: "Ball".to_string(),
        group_id: "group-1".to_string(),
        enabled: true,
        alpha: 1.0,
        alpha_input_id: None,
        composite_operation: "normal".to_string(),
        composite_operation_input_id: None,
        module_type: "shader".to_string(),
        props: vec![PropView {
            name: "Amount".to_string(),
            prop_type: "float".to_string(),
            value: serde_json::json!(1.0),
            min: Some(0.0),
            max: Some(10.0),
            step: Some(0.001),
            default: None,
            input_id: Some("in-amount".to_string()),
            components: Vec::new(),
            tween: None,
            enum_members: Vec::new(),
        }],
    };
    EngineSnapshot {
        groups: vec![group],
        modules: vec![module],
        ..Default::default()
    }
}

/// The link an audio link editor creates for the prop's input.
fn amount_link() -> InputLinkView {
    InputLinkView {
        input_id: "in-amount".to_string(),
        kind: "getter".to_string(),
        location: Some("meyda/getFeature".to_string()),
        args: Some(serde_json::json!(["bass"])),
        source: Some("meyda".to_string()),
        min: Some(0.0),
        max: Some(1.0),
        matcher: None,
    }
}

/// The INFO tab with the long, unbreakable PipeWire device id from a real
/// session plus a long adapter name: grid values wider than the frame.
fn snapshot_info_with_long_values() -> EngineSnapshot {
    let mut snapshot = EngineSnapshot::default();
    snapshot.health.adapter = "AMD Radeon RX 9070 XT (RADV12001) (DiscreteGpu)".to_string();
    snapshot.audio_selection.source = "input".to_string();
    snapshot.audio_selection.device =
        Some("pw:alsa_input.usb-Burr-Brown_from_TI_USB_Audio_CODEC-00.analog-stereo".to_string());
    snapshot.health.audio_active = true;
    snapshot.audio.sample_rate = Some(48000);
    snapshot
}

fn info_harness(docked: bool) -> Harness<'static, UiState> {
    let snapshot = snapshot_info_with_long_values();
    let mut state = UiState::new();
    state.side_panel_tab = SidePanelTab::Info;
    state.layout.inspector_width = 340.0;
    state.layout.dock_width = 320.0;
    if docked {
        state
            .layout
            .tabs
            .set_placement(SidePanelTab::Info, TabPlacement::Docked);
    }
    let mut harness = Harness::builder()
        .with_size([1440.0, 900.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    modv_ui::theme::apply(&harness.ctx);
    for _ in 0..5 {
        harness.run();
    }
    harness
}

#[test]
fn long_info_values_do_not_expand_the_right_frame() {
    for docked in [false, true] {
        let harness = info_harness(docked);
        let width = if docked {
            harness.state().layout.dock_width
        } else {
            harness.state().layout.inspector_width
        };
        let configured = if docked { 320.0 } else { 340.0 };
        assert!(
            (width - configured).abs() <= 0.5,
            "long INFO values must not expand the {} frame: {width} (configured {configured})",
            if docked { "docked" } else { "tab-strip" }
        );

        // The long audio line wraps inside the frame instead of running away
        // past its right edge (the frame is flush with the window's right
        // side, less the strip width when docked).
        let audio = harness
            .query_all_by_label_contains("pw:alsa_input.usb-Burr-Brown")
            .next()
            .expect("the audio value is drawn")
            .rect();
        let frame_right = if docked {
            1440.0 - harness.state().layout.inspector_width
        } else {
            1440.0
        };
        assert!(
            audio.right() <= frame_right - 6.0 + 0.5,
            "the audio value fits inside the frame: {audio:?} ends at {}, frame right is {frame_right}",
            audio.right()
        );
    }
}

/// Skrrt's `uRes` prop, whose maximum (1080) is the widest value in the app.
fn snapshot_with_ures(value: f64) -> EngineSnapshot {
    let mut snapshot = snapshot_without_link();
    snapshot.modules[0].props = vec![PropView {
        name: "uRes".to_string(),
        prop_type: "float".to_string(),
        value: serde_json::json!(value),
        min: Some(96.0),
        max: Some(1080.0),
        step: Some(0.001),
        default: Some(serde_json::json!(320.0)),
        input_id: Some("in-ures".to_string()),
        components: Vec::new(),
        tween: None,
        enum_members: Vec::new(),
    }];
    snapshot
}

/// Skrrt's full Inspector: enough numeric rows to make the vertical scroll
/// area appear, which narrows the content the rows are laid out in.
fn snapshot_with_many_props() -> EngineSnapshot {
    let mut snapshot = snapshot_without_link();
    let names = [
        "uFace", "uPopUp", "uSpoller", "uPaintR", "uPaintG", "uPaintB", "uPanda", "uGloss",
        "uWheel", "uTyre", "uSpeed", "uDrift", "uBumps", "uLean", "uCurve", "uGrade", "uCamBack",
        "uCamH", "uCamSide", "uCut", "uLens", "uBeam", "uSpread", "uHaze", "uSmoke", "uSpark",
        "uBlur", "uMoon", "uStars", "uTown", "uRes", "uBits", "uDither", "uGrain",
    ];
    snapshot.modules[0].props = names
        .iter()
        .map(|name| PropView {
            name: name.to_string(),
            prop_type: "float".to_string(),
            value: serde_json::json!(if *name == "uRes" { 1038.272 } else { 1.0 }),
            min: Some(0.0),
            max: Some(1080.0),
            step: Some(0.001),
            default: Some(serde_json::json!(1.0)),
            input_id: Some(format!("in-{name}")),
            components: Vec::new(),
            tween: None,
            enum_members: Vec::new(),
        })
        .collect();
    snapshot
}

/// Build the shell, select the module (which focuses the Inspector) and run a
/// few frames so the panel records its settled width.
fn inspector_harness(
    snapshot: EngineSnapshot,
    width: f32,
    docked: bool,
) -> Harness<'static, UiState> {
    inspector_harness_sized(snapshot, width, docked, [1440.0, 900.0])
}

fn inspector_harness_sized(
    snapshot: EngineSnapshot,
    width: f32,
    docked: bool,
    size: [f32; 2],
) -> Harness<'static, UiState> {
    let snapshot = Rc::new(RefCell::new(snapshot));
    let ui_snapshot = snapshot.clone();
    let mut state = UiState::new();
    state.selected_module = Some("ball-5678".to_string());
    state.layout.inspector_width = width;
    state.layout.dock_width = width;
    if docked {
        state
            .layout
            .tabs
            .set_placement(SidePanelTab::Inspector, TabPlacement::Docked);
    }

    let mut harness = Harness::builder()
        .with_size(size)
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                let snapshot = ui_snapshot.borrow();
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    modv_ui::theme::apply(&harness.ctx);
    harness.run();
    harness.get_by_label("Ball  (ball-567)").click();
    for _ in 0..3 {
        harness.run();
    }
    harness
}

/// Every visible slider's width, in tree order.
fn slider_widths(harness: &Harness<'_, UiState>) -> Vec<f32> {
    let mut widths: Vec<f32> = harness
        .get_all_by_role(Role::Slider)
        .map(|node| node.rect().width())
        .collect();
    widths.sort_by(f32::total_cmp);
    widths
}

fn assert_wide_value_keeps_width(docked: bool) {
    let mut harness = inspector_harness(snapshot_with_ures(1080.0), 340.0, docked);
    let width = if docked {
        harness.state().layout.dock_width
    } else {
        harness.state().layout.inspector_width
    };
    assert!(
        (width - 340.0).abs() <= 0.5,
        "a prop at its maximum must not push the {} frame: {width}",
        if docked {
            "docked Inspector"
        } else {
            "Inspector"
        }
    );

    let widths_before = slider_widths(&harness);
    for _ in 0..20 {
        harness.run();
    }
    let after = if docked {
        harness.state().layout.dock_width
    } else {
        harness.state().layout.inspector_width
    };
    assert!(
        (after - width).abs() <= 0.5,
        "the {} frame must stay put while the value is displayed: {width} -> {after}",
        if docked {
            "docked Inspector"
        } else {
            "Inspector"
        }
    );
    assert_eq!(
        widths_before,
        slider_widths(&harness),
        "a wide prop value must not resize any Inspector slider"
    );
}

#[test]
fn a_wide_numeric_value_keeps_the_inspector_frame_and_sliders_stable() {
    assert_wide_value_keeps_width(false);
}

#[test]
fn a_wide_numeric_value_keeps_the_docked_inspector_frame_and_sliders_stable() {
    assert_wide_value_keeps_width(true);
}

#[test]
fn many_numeric_props_keep_the_docked_inspector_frame_stable_at_4k() {
    let mut harness =
        inspector_harness_sized(snapshot_with_many_props(), 1740.0, true, [2560.0, 1440.0]);
    let width = harness.state().layout.dock_width;
    for _ in 0..20 {
        harness.run();
    }
    let after = harness.state().layout.dock_width;
    assert!(
        (after - width).abs() <= 0.5,
        "a long, scrolling prop list must not push the docked Inspector: {width} -> {after}"
    );
}

#[test]
fn many_numeric_props_keep_the_docked_inspector_frame_stable() {
    let mut harness = inspector_harness(snapshot_with_many_props(), 320.0, true);
    let width = harness.state().layout.dock_width;
    assert!(
        (width - 320.0).abs() <= 0.5,
        "a long, scrolling prop list must not push the docked Inspector: {width}"
    );
    for _ in 0..20 {
        harness.run();
    }
    let after = harness.state().layout.dock_width;
    assert!(
        (after - width).abs() <= 0.5,
        "the docked Inspector must stay put while the scrolling list is shown: {width} -> {after}"
    );
}

#[test]
fn the_default_dock_width_still_shows_the_whole_link_control() {
    // The dock defaults to 320; the Inspector row must fit there without
    // pushing the dock wider (or clipping the trailing `+ link` control).
    let harness = inspector_harness(snapshot_with_ures(1080.0), 320.0, true);
    let width = harness.state().layout.dock_width;
    assert!(
        (width - 320.0).abs() <= 0.5,
        "the docked Inspector stays at its configured width: {width}"
    );
    let link = harness.get_by_label("+ link").rect();
    let dock_right = 1440.0 - harness.state().layout.inspector_width;
    assert!(
        link.right() <= dock_right + 0.5,
        "the + link control fits inside the dock: link {link:?} ends at {}, dock right is {dock_right}",
        link.right()
    );
}

#[test]
fn shrinking_the_docked_inspector_by_hand_keeps_it_shrunk() {
    let mut harness =
        inspector_harness_sized(snapshot_with_many_props(), 1740.0, true, [2560.0, 1440.0]);
    let before = harness.state().layout.dock_width;
    let start = egui::pos2(
        2560.0 - harness.state().layout.inspector_width - before - 4.0,
        300.0,
    );
    let end = egui::pos2(
        2560.0 - harness.state().layout.inspector_width - 340.0,
        300.0,
    );
    harness.hover_at(start);
    harness.run();
    harness.drag_at(start);
    harness.run();
    harness.hover_at(end);
    harness.run();
    harness.drop_at(end);
    harness.run();
    for _ in 0..10 {
        harness.run();
    }
    let after = harness.state().layout.dock_width;
    assert!(
        (after - 340.0).abs() <= 10.0,
        "shrinking the docked Inspector by hand must keep it at the dragged width: {before} -> {after}"
    );
}

#[test]
fn dragging_the_docked_inspector_splitter_still_resizes_the_dock() {
    let mut harness = inspector_harness(snapshot_with_ures(1080.0), 340.0, true);
    let before = harness.state().layout.dock_width;
    // The dock sits between the centre column and the 250pt right strip, so its
    // left edge is the window width minus those two panels.
    let edge = egui::pos2(
        1440.0 - harness.state().layout.inspector_width - before - 4.0,
        300.0,
    );
    harness.hover_at(edge);
    harness.run();
    harness.drag_at(edge);
    harness.run();
    harness.hover_at(egui::pos2(edge.x - 60.0, edge.y));
    harness.run();
    harness.drop_at(egui::pos2(edge.x - 60.0, edge.y));
    harness.run();

    let after = harness.state().layout.dock_width;
    assert!(
        after > before + 20.0,
        "the docked Inspector must remain resizable: {before} -> {after}"
    );
}

#[test]
fn adding_a_link_keeps_the_inspector_frame_bounded() {
    let snapshot = Rc::new(RefCell::new(snapshot_without_link()));
    let ui_snapshot = snapshot.clone();
    let mut state = UiState::new();
    state.selected_module = Some("ball-5678".to_string());

    let mut harness = Harness::builder()
        .with_size([1440.0, 900.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                let snapshot = ui_snapshot.borrow();
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    modv_ui::theme::apply(&harness.ctx);
    harness.run();

    // Select the module through the Groups pane, which also focuses the
    // Inspector tab (as in `inspector_link_alignment.rs`).
    harness.get_by_label("Ball  (ball-567)").click();
    harness.run();

    // The unlinked prop's Inspector row fits the configured frame, and the
    // `+ link` control is present before the add-link flow starts.
    harness.get_by_label("+ link");
    let before = harness.state().layout.inspector_width;
    assert!(
        (250.0..=400.0).contains(&before),
        "the Inspector starts at its configured, bounded width: {before}"
    );

    // Simulate the engine echoing back the link created by the editor: the
    // prop now carries an input link and its inline row shows LINK/summary/Edit.
    snapshot
        .borrow_mut()
        .input_links
        .insert("in-amount".to_string(), amount_link());
    harness.run();

    harness.get_by_label("LINKED");
    let after = harness.state().layout.inspector_width;
    assert!(
        (after - before).abs() <= 2.0,
        "adding a link must not change the Inspector frame width: {before} -> {after} (configured 340.0, minimum 250.0)"
    );
    assert!(
        after <= 400.0,
        "the Inspector frame keeps its bounded width after adding a link: {after}"
    );
}
