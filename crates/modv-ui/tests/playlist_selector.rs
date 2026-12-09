//! Kittest coverage for named Scene Playlists.
//!
//! A Playlist is a set of Scenes. The Auto Mode bar shows the active Playlist
//! next to the run button with a dropdown that lists the other Playlists and a
//! `New Playlist` option, and a Scene header's context menu can copy that Scene
//! into another Playlist. These tests assert the widgets and the exact
//! `scenes/*` payloads the next phase must build; they fail today because the
//! dropdown, naming dialog and copy menu do not exist yet.
use modv_ui::{SceneCellGroupView, SceneLayerView};

use accesskit::Role;
use egui::{Modifiers, PointerButton};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use modv_ui::{EngineSnapshot, PlaylistsView, SceneView, UiAction, UiState};

/// Two Playlists (`Default` active, `Chill` inactive) and one Scene so the
/// full shell has a populated Scenes grid and the copy menu has a header to
/// right-click.
fn snapshot() -> EngineSnapshot {
    EngineSnapshot {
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
        playlists: PlaylistsView {
            active: "Default".to_string(),
            names: vec!["Default".to_string(), "Chill".to_string()],
        },
        ..Default::default()
    }
}

/// The whole VmodV shell, where the Auto Mode bar lives.
fn shell_harness(snapshot: EngineSnapshot) -> Harness<'static, UiState> {
    let state = UiState::new();
    let harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .with_accessibility_check(false)
        .build_ui_state(
            move |ui, state| {
                modv_ui::shell::draw(ui, &snapshot, state);
            },
            state,
        );
    modv_ui::theme::apply(&harness.ctx);
    harness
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
fn the_auto_mode_bar_shows_the_active_playlist_and_lists_the_others() {
    let mut harness = shell_harness(snapshot());
    harness.run();

    // The selector's caption, next to the Auto Mode button.
    harness.get_by_label("Playlist");

    // The ComboBox exposes the active Playlist as its value.
    harness.get_by_value("Default").click();
    harness.run();

    assert!(
        harness.query_by_label("Chill").is_some(),
        "the dropdown lists the other Playlists"
    );
    assert!(
        harness.query_by_label("New Playlist").is_some(),
        "the dropdown offers New Playlist"
    );

    harness.get_by_label("Chill").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let selects = find(&actions, "scenes/selectPlaylist");
    assert_eq!(
        selects.len(),
        1,
        "choosing a Playlist dispatches exactly one select: {actions:?}"
    );
    assert_eq!(
        selects[0].payload,
        serde_json::json!({ "name": "Chill" }),
        "the selection names the chosen Playlist"
    );
}

#[test]
fn new_playlist_asks_for_a_name_and_creates_it() {
    let mut harness = shell_harness(snapshot());
    harness.run();

    harness.get_by_value("Default").click();
    harness.run();
    harness.get_by_label("New Playlist").click();
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, "Playlist name")
            .is_some(),
        "New Playlist opens a naming dialog with a Playlist name field"
    );

    harness
        .get_by_role_and_label(Role::TextInput, "Playlist name")
        .focus();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "Playlist name")
        .set_text_value_accesskit("Chill 2");
    harness.run();
    harness.get_by_label("Create").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let creates = find(&actions, "scenes/createPlaylist");
    assert_eq!(
        creates.len(),
        1,
        "Create dispatches exactly one createPlaylist: {actions:?}"
    );
    assert_eq!(
        creates[0].payload,
        serde_json::json!({ "name": "Chill 2" }),
        "the typed name is what the engine receives"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, "Playlist name")
            .is_none(),
        "the naming dialog closes after Create"
    );
}

#[test]
fn the_scene_header_copy_menu_offers_the_other_playlists() {
    let mut harness = grid_harness(snapshot());
    harness.run();

    let header = harness.get_by_label("Alpha").rect();
    secondary_click(&mut harness, header.center());

    harness.get_by_label("Copy to Playlist").click();
    harness.run();

    assert!(
        harness.query_by_label("Chill").is_some(),
        "the copy submenu offers the other Playlist"
    );
    assert!(
        harness.query_by_label("Default").is_none(),
        "the copy submenu does not offer the already-active Playlist"
    );

    harness.get_by_label("Chill").click();
    harness.run();

    let actions = harness.state_mut().take_actions();
    let copies = find(&actions, "scenes/copySceneToPlaylist");
    assert_eq!(
        copies.len(),
        1,
        "copying a Scene dispatches exactly one copySceneToPlaylist: {actions:?}"
    );
    assert_eq!(
        copies[0].payload,
        serde_json::json!({ "sceneId": "scene-a", "playlist": "Chill" }),
        "the copy names the Scene and the destination Playlist"
    );
}
