//! The Help frame below Groups, replacing the legacy Electron "Info View".
//!
//! It shows a short description of the feature the user last clicked: a Group,
//! a Module, a right-panel tab, a Gallery tile or a Scene. Module clicks also
//! surface that module's licence. These are interaction tests, not golden images.
use modv_ui::{SceneCellGroupView, SceneLayerView};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::model::{GROUP_ENABLED, InheritTarget, module_license};
use modv_ui::{
    EngineSnapshot, GroupView, HelpTopic, ModuleMetaView, ModuleView, PerformanceView, PropView,
    SceneView, UiState,
};

fn group(id: &str, name: &str) -> GroupView {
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
        module_ids: Vec::new(),
    }
}

fn module_meta() -> ModuleMetaView {
    ModuleMetaView {
        name: "Bands".to_string(),
        module_type: "shader".to_string(),
        kind: "shader".to_string(),
        category: "effects".to_string(),
        gallery_categories: Vec::new(),
        author: "modV".to_string(),
        version: "1.0".to_string(),
        description: String::new(),
        tags: Vec::new(),
    }
}

fn module_view(id: &str, group_id: &str) -> ModuleView {
    ModuleView {
        id: id.to_string(),
        module_name: "Bands".to_string(),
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

fn harness(groups: Vec<GroupView>) -> Harness<'static, UiState> {
    harness_with_snapshot(EngineSnapshot {
        groups,
        ..Default::default()
    })
}

fn harness_with_snapshot(snapshot: EngineSnapshot) -> Harness<'static, UiState> {
    harness_with_state(snapshot, UiState::new())
}

fn harness_with_state(snapshot: EngineSnapshot, state: UiState) -> Harness<'static, UiState> {
    Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        )
}

#[test]
fn the_help_frame_introduces_itself_before_anything_is_clicked() {
    let mut harness = harness(Vec::new());
    harness.run();

    assert_eq!(harness.state().help_topic, HelpTopic::Welcome);
    harness.get_by_label("Help frame");
}

#[test]
fn the_help_frame_fills_the_remaining_panel_height() {
    let mut harness = harness(Vec::new());
    harness.run();

    let frame = harness.get_by_label("Help frame").rect();
    assert!(
        frame.height() > 200.0,
        "the Help frame should stretch down the left panel, got {frame:?}"
    );
    assert!(
        frame.bottom() > 700.0,
        "the Help frame should reach the bottom of the panel, got {frame:?}"
    );
}

#[test]
fn clicking_a_group_shows_help_about_groups() {
    let mut harness = harness(vec![group("group-help", "Help Target")]);
    harness.run();

    harness
        .get_by_role_and_label(accesskit::Role::Button, "Help Target")
        .click();
    harness.run();

    assert_eq!(harness.state().help_topic, HelpTopic::Groups);
}

#[test]
fn clicking_a_tab_shows_help_about_that_panel() {
    let mut harness = harness(Vec::new());
    harness.run();

    harness.get_by_label("NDI").click();
    harness.run();

    assert_eq!(harness.state().help_topic, HelpTopic::Ndi);
}

#[test]
fn clicking_a_gallery_tile_shows_module_help_and_its_licence() {
    let meta = module_meta();
    let snapshot = EngineSnapshot {
        registered: vec![meta.clone()],
        ..Default::default()
    };
    let mut harness = harness_with_snapshot(snapshot);
    harness.run();

    harness
        .get_by_role_and_label(accesskit::Role::Button, "Bands")
        .click();
    harness.run();

    assert_eq!(harness.state().help_topic, HelpTopic::Modules);
    assert_module_licence(&mut harness, &meta);
}

#[test]
fn clicking_colour_key_shows_its_blend_guidance_next_to_the_licence() {
    let mut meta = module_meta();
    meta.name = "Colour Key".to_string();
    meta.module_type = "isf".to_string();
    meta.kind = "isf".to_string();
    meta.author = "VmodV".to_string();
    meta.description = "Defaults to copy blend so keyed pixels replace the canvas instead of being blended over it.".to_string();
    let snapshot = EngineSnapshot {
        registered: vec![meta.clone()],
        ..Default::default()
    };
    let mut harness = harness_with_snapshot(snapshot);
    harness.run();

    harness
        .get_by_role_and_label(accesskit::Role::Button, "Colour Key")
        .click();
    harness.run();

    assert_module_licence(&mut harness, &meta);
    harness.get_by_label(&format!("Note: {}", meta.description));
}

#[test]
fn clicking_a_module_row_shows_module_help_and_its_licence() {
    let meta = module_meta();
    let mut group = group("group-1", "Foreground");
    group.module_ids = vec!["module-1".to_string()];
    let snapshot = EngineSnapshot {
        groups: vec![group],
        modules: vec![module_view("module-1", "group-1")],
        registered: vec![meta.clone()],
        ..Default::default()
    };
    let mut harness = harness_with_snapshot(snapshot);
    harness.run();

    harness
        .get_all_by_label_contains("Bands  (")
        .next()
        .expect("the module row in the Groups panel")
        .click();
    harness.run();

    assert_eq!(harness.state().help_topic, HelpTopic::Modules);
    assert_module_licence(&mut harness, &meta);
}

fn assert_module_licence(harness: &mut Harness<'_, UiState>, meta: &ModuleMetaView) {
    harness.get_by_label(&format!("Module: {}", meta.name));
    harness.get_by_label(&format!("Author: {}", meta.author));
    harness.get_by_label(&format!("License: {}", module_license(meta)));
}

fn link_editor_harness() -> Harness<'static, UiState> {
    let mut group = group("group-1", "Effects");
    group.module_ids = vec!["module-1".to_string()];
    let mut module = module_view("module-1", "group-1");
    module.props = vec![PropView {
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
    }];
    let snapshot = EngineSnapshot {
        groups: vec![group],
        modules: vec![module],
        ..Default::default()
    };
    let mut state = UiState::new();
    state.selected_group = Some("group-1".to_string());
    state.selected_module = Some("module-1".to_string());
    let mut harness = harness_with_state(snapshot, state);
    harness.run();

    harness
        .get_all_by_label("+ link")
        .next()
        .expect("a link control in the Inspector")
        .click();
    harness.run();
    harness
}

#[test]
fn clicking_a_link_shows_input_link_help() {
    let harness = link_editor_harness();
    assert_eq!(harness.state().help_topic, HelpTopic::InputLinks);
}

#[test]
fn expanding_a_midi_link_shows_midi_link_help() {
    let mut harness = link_editor_harness();

    harness
        .get_by_role_and_label(accesskit::Role::DisclosureTriangle, "MIDI")
        .click();
    harness.run();

    assert_eq!(
        harness.state().help_topic,
        HelpTopic::MidiLink,
        "expanding a link source should switch the Help frame"
    );
}

#[test]
fn every_link_type_section_shows_its_docs() {
    for (header, topic) in [
        ("Audio", HelpTopic::AudioLink),
        ("MIDI", HelpTopic::MidiLink),
        ("Tween", HelpTopic::TweenLink),
        ("Draw", HelpTopic::DrawLink),
        ("OSC", HelpTopic::OscLink),
        ("State", HelpTopic::StateLink),
        ("Expression", HelpTopic::ExpressionLink),
    ] {
        let mut harness = link_editor_harness();
        harness
            .get_all_by_role_and_label(accesskit::Role::DisclosureTriangle, header)
            .next()
            .expect("the link editor section header")
            .click();
        harness.run();

        assert_eq!(harness.state().help_topic, topic, "{header} section");
        assert!(
            harness.get_all_by_label(topic.title()).next().is_some(),
            "the Help frame should show the {header} docs"
        );
    }
}

#[test]
fn starting_auto_mode_shows_help_about_auto_mode() {
    let mut harness = harness(Vec::new());
    harness.run();

    harness.get_by_label("Start Auto mode").click();
    harness.run();

    assert_eq!(
        harness.state().help_topic,
        HelpTopic::AutoMode,
        "pressing Start Auto mode should explain the Auto mode flow in the Help frame"
    );
    harness.get_by_label("Auto mode");
}

#[test]
fn clicking_a_scene_cell_shows_help_about_scenes() {
    let snapshot = EngineSnapshot {
        scenes: vec![SceneView {
            id: "scene-a".to_string(),
            name: "Alpha".to_string(),
            enabled: true,
            standalone: false,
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
        performance: PerformanceView {
            enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut harness = harness_with_snapshot(snapshot);
    harness.run();

    harness
        .get_by_role_and_label(accesskit::Role::Button, "Alpha Group 1")
        .click();
    harness.run();

    assert_eq!(harness.state().help_topic, HelpTopic::Scenes);
}
