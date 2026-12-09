//! The Inspector's prop rows must line up.
//!
//! Three things used to drift apart:
//!
//! * the four channel fields of a colour prop stepped *diagonally* down the
//!   panel, because each `DragValue` was drawn in a slot 10pt shorter than the
//!   widget it holds — the overflow pushed the rest of the row down;
//! * every prop type drew its own label width, so a slider, a colour swatch
//!   and a vector lane started in different columns;
//! * the numeric fields were laid out in an unbounded horizontal row, so a
//!   colour prop's last channel ran past the edge of the Inspector.

use accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::model::{GROUP_ENABLED, InheritTarget};
use modv_ui::{EngineSnapshot, GroupView, ModuleView, PropComponentView, PropView, UiState};

fn prop(name: &str, prop_type: &str, value: serde_json::Value) -> PropView {
    PropView {
        name: name.to_string(),
        prop_type: prop_type.to_string(),
        value,
        min: Some(0.0),
        max: Some(1.0),
        step: Some(0.001),
        default: None,
        input_id: Some(format!("in-{name}")),
        components: (0..4)
            .map(|index| PropComponentView {
                key: index.to_string(),
                input_id: format!("in-{name}-{index}"),
            })
            .collect(),
        tween: None,
        enum_members: Vec::new(),
    }
}

fn group(module_id: &str) -> GroupView {
    GroupView {
        layer: 0,
        id: "group-1".to_string(),
        name: "Colours".to_string(),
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
        module_ids: vec![module_id.to_string()],
    }
}

fn module(name: &str, id: &str, props: Vec<PropView>) -> ModuleView {
    ModuleView {
        id: id.to_string(),
        module_name: name.to_string(),
        group_id: "group-1".to_string(),
        enabled: true,
        alpha: 1.0,
        alpha_input_id: None,
        composite_operation: "normal".to_string(),
        composite_operation_input_id: None,
        module_type: "isf".to_string(),
        props,
    }
}

fn harness(module: ModuleView) -> Harness<'static, UiState> {
    let snapshot = EngineSnapshot {
        groups: vec![group(&module.id)],
        modules: vec![module],
        ..Default::default()
    };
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

fn select_module(harness: &mut Harness<'static, UiState>, name: &str, id: &str) {
    let short_id: String = id.chars().take(8).collect();
    harness
        .get_by_label(&format!("{name}  ({short_id})"))
        .click();
    harness.run();
    harness.run();
}

/// The numeric fields of the Inspector, in reading order.
fn field_rects(harness: &Harness<'_, UiState>) -> Vec<egui::Rect> {
    harness
        .get_all_by_role(Role::SpinButton)
        .map(|node| node.rect())
        .filter(|rect| rect.left() > 990.0)
        .collect()
}

/// The numeric fields drawn on the same row as the `prop_label` label.
fn fields_on_row(harness: &Harness<'_, UiState>, prop_label: &str) -> Vec<egui::Rect> {
    let label = harness
        .get_all_by_label(prop_label)
        .next()
        .unwrap_or_else(|| panic!("the Inspector shows the {prop_label} prop label"))
        .rect();
    field_rects(harness)
        .into_iter()
        .filter(|rect| (rect.center().y - label.center().y).abs() <= 12.0)
        .collect()
}

/// The slider drawn on the same row as the `prop_label` label.
fn slider_on_row(harness: &Harness<'_, UiState>, prop_label: &str) -> egui::Rect {
    let label = harness
        .get_all_by_label(prop_label)
        .next()
        .unwrap_or_else(|| panic!("the Inspector shows the {prop_label} prop label"))
        .rect();
    harness
        .get_all_by_role(Role::Slider)
        .map(|node| node.rect())
        .find(|rect| {
            (rect.center().y - label.center().y).abs() <= 12.0 && rect.left() >= label.right()
        })
        .unwrap_or_else(|| panic!("the Inspector shows a slider on the {prop_label} row"))
}

#[test]
fn numeric_fields_fit_inside_their_control_slot() {
    // The numeric fields are drawn in a clipped slot exactly
    // `CONTROL_HEIGHT` tall. A DragValue taller than the slot has its
    // bottom border clipped away (the field reads as an open-bottomed
    // box), so every numeric field must fit the slot it is drawn in.
    let mut harness = harness(module(
        "Mixed",
        "mixed-1",
        vec![
            prop("Amount", "float", serde_json::json!(0.5)),
            prop(
                "fillColor",
                "color",
                serde_json::json!({"r": 1.0, "g": 0.5, "b": 0.25, "a": 1.0}),
            ),
            prop("keyColor", "vec4", serde_json::json!([1.0, 0.5, 0.25, 1.0])),
        ],
    ));
    select_module(&mut harness, "Mixed", "mixed-1");

    let fields = field_rects(&harness);
    assert!(
        !fields.is_empty(),
        "the Inspector shows numeric fields: {fields:?}"
    );
    for field in &fields {
        assert!(
            field.height() <= modv_ui::theme::CONTROL_HEIGHT + 0.5,
            "a numeric field must fit its {}pt slot (its bottom border is \
             clipped otherwise): field height={:.2}, rect={field:?}",
            modv_ui::theme::CONTROL_HEIGHT,
            field.height(),
        );
    }
}

#[test]
fn the_colour_channels_sit_on_one_level() {
    let mut harness = harness(module(
        "Tint",
        "tint-colour-1",
        vec![prop(
            "fillColor",
            "color",
            serde_json::json!({"r": 1.0, "g": 0.5, "b": 0.25, "a": 1.0}),
        )],
    ));
    select_module(&mut harness, "Tint", "tint-colour-1");

    let fields = fields_on_row(&harness, "fillColor");
    assert_eq!(
        fields.len(),
        4,
        "the colour prop shows one field per channel: {fields:?}"
    );
    let top = fields[0].top();
    for field in &fields {
        assert!(
            (field.top() - top).abs() <= 1.0,
            "the channel fields must share one level, not step diagonally: {fields:?}"
        );
    }
}

#[test]
fn the_vec4_colour_channels_sit_on_one_level() {
    let mut harness = harness(module(
        "Tint",
        "tint-colour-1",
        vec![prop(
            "keyColor",
            "vec4",
            serde_json::json!([1.0, 0.5, 0.25, 1.0]),
        )],
    ));
    select_module(&mut harness, "Tint", "tint-colour-1");

    let fields = fields_on_row(&harness, "keyColor");
    assert_eq!(
        fields.len(),
        4,
        "the vec4 colour shows one field per channel: {fields:?}"
    );
    let top = fields[0].top();
    for field in &fields {
        assert!(
            (field.top() - top).abs() <= 1.0,
            "the channel fields must share one level, not step diagonally: {fields:?}"
        );
    }
}

#[test]
fn every_prop_control_starts_in_the_same_column() {
    let mut harness = harness(module(
        "Mixed",
        "mixed-1",
        vec![
            prop("Amount", "float", serde_json::json!(0.5)),
            prop(
                "fillColor",
                "color",
                serde_json::json!({"r": 1.0, "g": 0.5, "b": 0.25, "a": 1.0}),
            ),
            prop("keyColor", "vec4", serde_json::json!([1.0, 0.5, 0.25, 1.0])),
        ],
    ));
    select_module(&mut harness, "Mixed", "mixed-1");

    let slider = slider_on_row(&harness, "Amount");
    let colour = harness.get_by_label("Colour picker for fillColor").rect();
    let vec4 = harness.get_by_label("Colour picker for keyColor").rect();

    assert!(
        (slider.left() - colour.left()).abs() <= 2.0,
        "the slider and the colour swatch must start in the same column: \
         slider left={:.1}, colour left={:.1}",
        slider.left(),
        colour.left()
    );
    assert!(
        (colour.left() - vec4.left()).abs() <= 2.0,
        "the colour and vec4 swatches must start in the same column: \
         colour left={:.1}, vec4 left={:.1}",
        colour.left(),
        vec4.left()
    );
}

#[test]
fn the_colour_row_fits_inside_the_inspector() {
    let mut harness = harness(module(
        "Tint",
        "tint-colour-1",
        vec![prop(
            "fillColor",
            "color",
            serde_json::json!({"r": 1.0, "g": 0.5, "b": 0.25, "a": 1.0}),
        )],
    ));
    select_module(&mut harness, "Tint", "tint-colour-1");

    let fields = fields_on_row(&harness, "fillColor");
    let right = fields.iter().map(|rect| rect.right()).fold(0.0, f32::max);
    // The Inspector's right edge (the window is 1440 wide and the panel keeps
    // its own margin).
    assert!(
        right <= 1430.0,
        "the last channel must stay inside the Inspector, not run off the panel: \
         right={right:.1}, fields={fields:?}"
    );
}
