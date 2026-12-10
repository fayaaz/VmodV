//! Capture live Group state back into a Scene document.
//!
//! Ported from `src/renderer/src/application/worker/scene-capture.js` (141
//! lines) plus the refusal rule from `scenes.js` `captureLiveStateToScene`
//! (`scenes.js:1956-1990`). WS-8, "Capture live state to Scene":
//!
//! - Only the **applied** Scene's Groups are collected: non-ghost, non-Gallery
//!   and stamped with `sceneId` / `sceneRow`.
//! - The Scene's `groups` array is rebuilt from those Groups keyed by row,
//!   with `null` holes for rows the live stack no longer has. A hole keeps the
//!   remaining rows at their positions.
//! - Capture is refused while performance mode is running ([`CaptureError::PerformanceRunning`])
//!   because rows are changing under the capture.
//! - An empty Scene column instead captures the whole live user layer stack
//!   (`collectSceneGroups`'s `fromLive: true` case), so a newly added column
//!   can be filled from the current setup. A *populated* Scene that is not
//!   applied is never overwritten.
//!
//! ## JS → Rust notes
//!
//! - The JS works on live Group objects held by Vuex. The Rust engine owns
//!   typed [`Group`]s, so capture reads [`EngineState::groups`] and serialises
//!   each Group as a JSON Scene snapshot.
//! - `stripGroup` (`scene-capture.js:10-16`) removes `context`,
//!   `writeToSwap` and `readFromSwap`; the typed [`Group`] keeps unknown keys
//!   in `extra`, so they serialise and are then removed here.
//! - The JS `clone` is a `JSON.parse(JSON.stringify(...))` deep copy;
//!   `serde_json::to_value` produces the same deep copy.
//!

use std::collections::BTreeMap;

use serde_json::Value;

use crate::engine_state::{EngineState, GALLERY_GROUP_NAME, Group};

/// Upper bound on a captured row index.
///
/// Alias of [`crate::scene_rows::MAX_SCENE_ROWS`]: the performance grid and the
/// capture path share one bound, so a `sceneRow` the grid rejects is never
/// materialised by a capture either.
pub use crate::scene_rows::MAX_SCENE_ROWS as MAX_CAPTURED_ROWS;

/// A Scene's layer list: one Group snapshot list per layer. An empty list is
/// a preserved empty layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneLayers {
    /// One Group list per layer, in layer order.
    pub layers: Vec<Vec<Value>>,
}

impl SceneLayers {
    /// The number of captured layers.
    pub fn len(&self) -> usize {
        self.layers.len()
    }

    /// `true` when nothing was captured.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Serialise as the Scene's `layers` value.
    pub fn to_value(&self) -> Value {
        Value::Array(
            self.layers
                .iter()
                .map(|groups| serde_json::json!({ "groups": Value::Array(groups.clone()) }))
                .collect(),
        )
    }
}

/// Result of [`collect_scene_groups`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollectedSceneLayers {
    /// The snapshot to save.
    pub layers: Vec<Vec<Value>>,
    /// `true` when the snapshot came from the live layer stack rather than the
    /// applied Scene's stamped Groups (`scene-capture.js:113-137`).
    pub from_live: bool,
}

/// Why a Scene cannot be captured.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    /// Performance mode is running (`scenes.js:1963-1966`), so rows are in
    /// flux and a capture would mix two Scenes.
    #[error("cannot capture a Scene while performance mode is running")]
    PerformanceRunning,
    /// None of the live Groups are stamped with this Scene id — the Scene is
    /// not applied, so its saved snapshot must not be overwritten
    /// (`scene-capture.js:35-51`).
    #[error("cannot capture a Scene that is not applied")]
    SceneNotApplied,
    /// The live stack has no user Groups to capture
    /// (`scene-capture.js:68-93`).
    #[error("cannot capture a Scene with no live Groups")]
    NoLiveGroups,
}

/// `isGalleryGroup` (`scene-capture.js:3-4`).
fn is_gallery_group(group: &Group) -> bool {
    group.name == GALLERY_GROUP_NAME
}

/// `stripGroup` + `clone` (`scene-capture.js:6-16`): a deep JSON copy without
/// the render-only keys.
fn group_snapshot(group: &Group) -> Value {
    match serde_json::to_value(group) {
        Ok(Value::Object(mut map)) => {
            map.remove("context");
            map.remove("writeToSwap");
            map.remove("readFromSwap");
            Value::Object(map)
        }
        Ok(other) => other,
        Err(_) => Value::Object(serde_json::Map::new()),
    }
}

/// `fillRowHoles` (`scene-capture.js:18-26`): every unset layer becomes an
/// empty list, materialised up to the last layer that was actually captured.
///
/// The JS kept a sparse array; the engine builds the layers sparsely too (a
/// `BTreeMap`) so a corrupt `sceneRow` cannot size an allocation, then
/// materialises only `0..=last_layer`.
fn layers_from_sparse(layers: BTreeMap<usize, Vec<Value>>) -> SceneLayers {
    let Some(last_layer) = layers.keys().next_back().copied() else {
        return SceneLayers::default();
    };

    let mut result = vec![Vec::new(); last_layer + 1];

    for (layer, groups) in layers {
        if let Some(slot) = result.get_mut(layer) {
            *slot = groups;
        }
    }

    SceneLayers { layers: result }
}

/// Record a snapshot at `layer`, ignoring an out-of-range index.
fn insert_layer(layers: &mut BTreeMap<usize, Vec<Value>>, layer: usize, group: Value) {
    if layer < MAX_CAPTURED_ROWS {
        layers.entry(layer).or_default().push(group);
    }
}

/// `buildCapturedGroups` (`scene-capture.js:35-61`).
///
/// Collects the live Groups stamped with `scene_id`, sorted by `sceneRow`, and
/// rebuilds the row-indexed array. Returns `None` when the Scene is not
/// applied, so a stale document is never overwritten with another Scene's
/// Groups.
pub fn build_captured_groups(scene_id: &str, groups: &[Group]) -> Option<SceneLayers> {
    let mut captured: Vec<&Group> = groups
        .iter()
        .filter(|group| {
            group.scene_id.as_deref() == Some(scene_id)
                && group.transition_ghost != Some(true)
                && !is_gallery_group(group)
                && group.scene_row.is_some_and(|row| row < MAX_CAPTURED_ROWS)
        })
        .collect();

    // `sort((a, b) => a.sceneRow - b.sceneRow)` — a stable sort keeps the
    // live order for duplicate rows, and the last one written wins, exactly
    // like the JS assignment loop.
    captured.sort_by_key(|group| group.scene_row);

    if captured.is_empty() {
        return None;
    }

    let mut layers: BTreeMap<usize, Vec<Value>> = BTreeMap::new();

    for group in captured {
        // The filter above guarantees the layer index. The stable sort keeps
        // live order inside a multi-Group layer.
        if let Some(row) = group.scene_row {
            insert_layer(&mut layers, row, group_snapshot(group));
        }
    }

    Some(layers_from_sparse(layers))
}

/// `buildCapturedGroupsFromLive` (`scene-capture.js:68-93`).
///
/// Collects every live user Group (no Gallery, no transition ghosts). Used for
/// an empty Scene column, which has no stamped Groups to match.
pub fn build_captured_groups_from_live(groups: &[Group]) -> Option<SceneLayers> {
    let captured: Vec<&Group> = groups
        .iter()
        .filter(|group| group.transition_ghost != Some(true) && !is_gallery_group(group))
        .collect();

    if captured.is_empty() {
        return None;
    }

    let mut layers: BTreeMap<usize, Vec<Value>> = BTreeMap::new();

    for (index, group) in captured.iter().enumerate() {
        // `Number.isFinite(group.sceneRow) && group.sceneRow >= 0
        //   ? Math.trunc(group.sceneRow) : i`; a `sceneRow` past the bound is
        // treated like a missing one and falls back to the live index.
        let layer = group
            .scene_row
            .filter(|row| *row < MAX_CAPTURED_ROWS)
            .unwrap_or(index);

        insert_layer(&mut layers, layer, group_snapshot(group));
    }

    Some(layers_from_sparse(layers))
}

/// `sceneHasGroups` (`scene-capture.js:100-110`): a Scene with no Groups at
/// all is safe to fill from the live layer stack.
pub fn scene_has_groups(scene: &Value) -> bool {
    if crate::scene_rows::has_nested_layers(scene) {
        return crate::scene_rows::get_scene_layers(scene)
            .iter()
            .any(|layer| {
                layer
                    .get("groups")
                    .and_then(Value::as_array)
                    .is_some_and(|groups| !groups.is_empty())
            });
    }

    match scene.get("groups") {
        Some(Value::Array(groups)) => groups.iter().any(|group| !group.is_null()),
        _ => match scene.get("layers") {
            Some(Value::Array(layers)) => !layers.is_empty(),
            _ => false,
        },
    }
}

/// `collectSceneGroups` (`scene-capture.js:119-137`).
///
/// An applied Scene captures only its own stamped Groups (`from_live: false`).
/// An empty Scene captures the whole live layer stack instead
/// (`from_live: true`). A populated Scene that is not applied yields `None` so
/// the caller refuses to overwrite it.
pub fn collect_scene_groups(scene: &Value, live_groups: &[Group]) -> Option<CollectedSceneLayers> {
    let scene_id = scene.get("id").and_then(Value::as_str).unwrap_or_default();

    if !scene_id.is_empty()
        && let Some(stamped) = build_captured_groups(scene_id, live_groups)
    {
        return Some(CollectedSceneLayers {
            layers: stamped.layers,
            from_live: false,
        });
    }

    if scene_has_groups(scene) {
        return None;
    }

    build_captured_groups_from_live(live_groups).map(|live| CollectedSceneLayers {
        layers: live.layers,
        from_live: true,
    })
}

/// `canCaptureScene` (`scene-capture.js:139-141`).
pub fn can_capture_scene(scene: &Value, live_groups: &[Group]) -> bool {
    collect_scene_groups(scene, live_groups).is_some()
}

/// Capture the applied Scene from the engine state.
///
/// This is the engine-facing entry point: it refuses while performance mode is
/// running, requires at least one live Group stamped with `scene_id`, and
/// returns the row-indexed snapshot.
///
/// `layer_count` is the performance grid height ([`crate::scene_rows::get_row_count`]).
/// It only clamps unstamped Groups' fallback rows; it never pads the
/// result — a capture stops at its deepest occupied layer (interior holes
/// preserved), so a grid taller than the stack cannot invent a trailing
/// empty Layer. Pass `0` for "derive the height from the stamped rows"
/// (the JS behaviour). The height is clamped to [`MAX_CAPTURED_ROWS`] for
/// the same reason the row indexes are: `get_row_count` derives it from a
/// JSON `sceneRow`.
pub fn capture_live_state(
    state: &EngineState,
    scene_id: &str,
    layer_count: usize,
    performance_running: bool,
) -> Result<SceneLayers, CaptureError> {
    if performance_running {
        return Err(CaptureError::PerformanceRunning);
    }

    let applied = state
        .groups
        .iter()
        .any(|group| group.scene_id.as_deref() == Some(scene_id));
    if !applied {
        return Err(CaptureError::SceneNotApplied);
    }

    let layer_count = layer_count.min(MAX_CAPTURED_ROWS);

    // Capture the applied Scene's stamped Groups **and** any hand-built Groups
    // (no `sceneId`) that are part of the live composition. A free Group has
    // no layer of its own; it falls back to its stack position, clamped to the
    // Scene's layer grid so a capture cannot invent a layer.
    let mut entries: Vec<(usize, Value)> = Vec::new();
    let mut user_index = 0usize;
    for group in &state.groups {
        if group.transition_ghost == Some(true) || is_gallery_group(group) {
            continue;
        }
        let belongs = match group.scene_id.as_deref() {
            Some(id) => id == scene_id,
            None => true,
        };
        if belongs {
            let mut row = group.scene_row.unwrap_or(user_index);
            if layer_count > 0 {
                row = row.min(layer_count - 1);
            }
            if row < MAX_CAPTURED_ROWS {
                entries.push((row, group_snapshot(group)));
            }
        }
        user_index += 1;
    }

    entries.sort_by_key(|(row, _)| *row);
    // Stop at the deepest occupied layer. Grid height must not pad a
    // trailing empty Layer into the saved Scene (it would then ratchet:
    // the next capture reads it back as part of the grid height).
    let height = entries
        .last()
        .map_or(0, |(row, _)| row + 1)
        .min(MAX_CAPTURED_ROWS);
    let mut layers = vec![Vec::new(); height];
    for (row, group) in entries {
        if let Some(layer) = layers.get_mut(row) {
            layer.push(group);
        }
    }

    Ok(SceneLayers { layers })
}

#[cfg(test)]
mod tests {
    //! Port of `tests/unit/scene-capture.test.js` (Vitest) plus the typed
    //! [`capture_live_state`] refusal rules from `scenes.js`.
    use super::*;
    use crate::engine_state::{GROUP_ENABLED, InheritFrom};
    use serde_json::{Map, json};

    fn live_group(id: &str, name: &str) -> Group {
        Group {
            id: id.to_string(),
            name: name.to_string(),
            hidden: false,
            modules: Vec::new(),
            enabled: GROUP_ENABLED,
            alpha: 1.0,
            inherit: true,
            inherit_from: InheritFrom::Previous(-1),
            pipeline: false,
            clearing: false,
            composite_operation: "normal".to_string(),
            scene_id: None,
            scene_row: None,
            transition_ghost: None,
            draw_to_canvas_id: None,
            alpha_input_id: None,
            enabled_input_id: None,
            clearing_input_id: None,
            inherit_input_id: None,
            composite_operation_input_id: None,
            pipeline_input_id: None,
            extra: Map::new(),
        }
    }

    fn stamped(id: &str, name: &str, scene_id: &str, scene_row: usize) -> Group {
        let mut group = live_group(id, name);
        group.scene_id = Some(scene_id.to_string());
        group.scene_row = Some(scene_row);
        group.modules.push("m1".to_string());
        group
    }

    fn scene(id: &str, groups: Value) -> Value {
        json!({"id": id, "name": id, "groups": groups})
    }

    fn ids(captured: &SceneLayers) -> Vec<Option<&str>> {
        captured
            .layers
            .iter()
            .map(|groups| groups.first().and_then(|group| group["id"].as_str()))
            .collect()
    }

    fn layer_ids(captured: &SceneLayers) -> Vec<Vec<Option<&str>>> {
        captured
            .layers
            .iter()
            .map(|groups| groups.iter().map(|group| group["id"].as_str()).collect())
            .collect()
    }

    // ————————————————— buildCapturedGroups —————————————————

    #[test]
    fn build_captured_groups_returns_none_when_the_scene_is_not_applied() {
        // scene-capture.test.js:22-29
        let live = [
            stamped("g1", "Other", "s2", 0),
            live_group("g2", "Unassigned"),
        ];
        assert!(build_captured_groups("s1", &live).is_none());
    }

    #[test]
    fn build_captured_groups_captures_only_the_scenes_groups() {
        // scene-capture.test.js:31-46
        let mut own = stamped("g2", "Scene group", "s1", 0);
        own.alpha = 0.5;
        let live = [
            stamped("g1", "Other", "s2", 0),
            own,
            live_group("g3", "Unassigned"),
        ];
        let captured = build_captured_groups("s1", &live).unwrap();

        assert_eq!(captured.layers.len(), 1);
        assert_eq!(captured.layers[0][0]["id"], json!("g2"));
        assert_eq!(captured.layers[0][0]["alpha"], json!(0.5));
    }

    #[test]
    fn build_captured_groups_excludes_transition_ghosts_and_the_gallery() {
        // scene-capture.test.js:48-65
        let mut ghost = stamped("g1", "Ghost", "s1", 0);
        ghost.transition_ghost = Some(true);
        let live = [
            ghost,
            stamped("g2", GALLERY_GROUP_NAME, "s1", 1),
            stamped("g3", "Real", "s1", 2),
        ];
        let captured = build_captured_groups("s1", &live).unwrap();

        assert_eq!(ids(&captured), vec![None, None, Some("g3")]);
    }

    #[test]
    fn build_captured_groups_stops_at_the_last_captured_row() {
        // scene-capture.test.js:67-80 — rows 0 and 2 capture, row 1 is a hole
        // and no row 3+ is invented.
        let live = [
            stamped("g0", "Row 0", "s1", 0),
            stamped("g2", "Row 2", "s1", 2),
        ];
        let captured = build_captured_groups("s1", &live).unwrap();

        assert_eq!(captured.layers.len(), 3);
        assert_eq!(ids(&captured), vec![Some("g0"), None, Some("g2")]);
    }

    #[test]
    fn build_captured_groups_ignores_an_out_of_range_scene_row() {
        // `sceneRow` comes from JSON; a corrupt/hostile value must not size an
        // allocation (`vec![None; row + 1]` used to abort the process).
        let live = [
            stamped("g0", "Row 0", "s1", 0),
            stamped("bad", "Bad", "s1", usize::MAX),
        ];
        let captured = build_captured_groups("s1", &live).unwrap();

        assert_eq!(ids(&captured), vec![Some("g0")]);

        // A Scene whose only stamped Group has a bogus row is not capturable.
        let only_bad = [stamped("bad", "Bad", "s1", usize::MAX)];
        assert!(build_captured_groups("s1", &only_bad).is_none());

        // The 32-bit hostile value from the review is rejected the same way.
        let wide = [stamped("bad", "Bad", "s1", 4_294_967_295)];
        assert!(build_captured_groups("s1", &wide).is_none());
    }

    #[test]
    fn max_captured_rows_bounds_the_array() {
        let live = [stamped("last", "Last", "s1", MAX_CAPTURED_ROWS)];
        assert!(
            build_captured_groups("s1", &live).is_none(),
            "a row index at the bound is out of range"
        );

        let live = [stamped("edge", "Edge", "s1", MAX_CAPTURED_ROWS - 1)];
        let captured = build_captured_groups("s1", &live).unwrap();
        assert_eq!(captured.layers.len(), MAX_CAPTURED_ROWS);
        assert_eq!(
            captured.layers[MAX_CAPTURED_ROWS - 1][0]["id"],
            json!("edge")
        );
    }

    #[test]
    fn build_captured_groups_clones_groups_and_strips_render_fields() {
        // scene-capture.test.js:82-102
        let mut live = stamped("g1", "Real", "s1", 0);
        live.extra
            .insert("context".to_string(), json!({"ctx": true}));
        live.extra.insert("writeToSwap".to_string(), json!(true));
        live.extra.insert("readFromSwap".to_string(), json!(false));

        let captured = build_captured_groups("s1", &[live.clone()]).unwrap();
        let snapshot = &captured.layers[0][0];

        assert!(snapshot.get("context").is_none());
        assert!(snapshot.get("writeToSwap").is_none());
        assert!(snapshot.get("readFromSwap").is_none());
        assert_eq!(snapshot["name"], json!("Real"));

        // The live Group is untouched.
        assert_eq!(live.name, "Real");
    }

    #[test]
    fn build_captured_groups_ignores_groups_without_a_scene_row() {
        // scene-capture.test.js:104-110
        let mut dangling = live_group("g1", "Dangling");
        dangling.scene_id = Some("s1".to_string());
        assert!(build_captured_groups("s1", &[dangling]).is_none());
    }

    // ————————————————— buildCapturedGroupsFromLive —————————————————

    #[test]
    fn build_captured_groups_from_live_returns_none_without_user_groups() {
        // scene-capture.test.js:113-123
        assert!(build_captured_groups_from_live(&[]).is_none());

        let mut ghost = live_group("g2", "Ghost");
        ghost.transition_ghost = Some(true);
        assert!(
            build_captured_groups_from_live(&[live_group("g1", GALLERY_GROUP_NAME), ghost])
                .is_none()
        );
    }

    #[test]
    fn build_captured_groups_from_live_drops_gallery_and_ghosts() {
        // scene-capture.test.js:125-133
        let mut ghost = live_group("g2", "Ghost");
        ghost.transition_ghost = Some(true);
        let captured = build_captured_groups_from_live(&[
            live_group("g1", GALLERY_GROUP_NAME),
            ghost,
            live_group("g3", "Foreground"),
        ])
        .unwrap();

        assert_eq!(ids(&captured), vec![Some("g3")]);
    }

    #[test]
    fn build_captured_groups_from_live_uses_scene_rows_and_keeps_holes() {
        // scene-capture.test.js:135-146
        let mut row2 = live_group("g2", "Row 2");
        row2.scene_row = Some(2);
        let mut row0 = live_group("g0", "Row 0");
        row0.scene_row = Some(0);

        let captured = build_captured_groups_from_live(&[row2, row0]).unwrap();

        assert_eq!(ids(&captured), vec![Some("g0"), None, Some("g2")]);
    }

    #[test]
    fn build_captured_groups_from_live_falls_back_to_live_order() {
        // scene-capture.test.js:148-158
        let captured = build_captured_groups_from_live(&[
            live_group("g0", "First"),
            live_group("g1", "Second"),
        ])
        .unwrap();

        assert_eq!(ids(&captured), vec![Some("g0"), Some("g1")]);
    }

    #[test]
    fn build_captured_groups_from_live_falls_back_for_a_hostile_scene_row() {
        let mut bad = live_group("bad", "Bad");
        bad.scene_row = Some(usize::MAX);
        let captured = build_captured_groups_from_live(&[bad]).unwrap();

        // The layer is still captured, at its live index, instead of sizing a
        // `usize::MAX` array.
        assert_eq!(ids(&captured), vec![Some("bad")]);
    }

    #[test]
    fn build_captured_groups_from_live_clones_and_strips_render_fields() {
        // scene-capture.test.js:160-173
        let mut live = live_group("g1", "Real");
        live.extra
            .insert("context".to_string(), json!({"ctx": true}));
        live.extra.insert("writeToSwap".to_string(), json!(true));
        live.extra.insert("readFromSwap".to_string(), json!(false));

        let captured = build_captured_groups_from_live(&[live.clone()]).unwrap();
        let snapshot = &captured.layers[0][0];

        assert!(snapshot.get("context").is_none());
        assert!(snapshot.get("writeToSwap").is_none());
        assert!(snapshot.get("readFromSwap").is_none());
        assert_eq!(live.name, "Real");
    }

    #[test]
    fn build_captured_groups_keeps_multiple_groups_in_their_layer() {
        let live = [
            stamped("a", "Top", "s1", 0),
            stamped("b", "Also top", "s1", 0),
            stamped("c", "Below", "s1", 2),
        ];
        let captured = build_captured_groups("s1", &live).unwrap();

        assert_eq!(
            layer_ids(&captured),
            vec![vec![Some("a"), Some("b")], vec![], vec![Some("c")]]
        );
    }

    #[test]
    fn build_captured_groups_from_live_buckets_stamped_groups_by_layer() {
        let mut top_a = live_group("a", "Top A");
        top_a.scene_row = Some(0);
        let mut top_b = live_group("b", "Top B");
        top_b.scene_row = Some(0);

        let captured = build_captured_groups_from_live(&[top_a, top_b]).unwrap();

        assert_eq!(layer_ids(&captured), vec![vec![Some("a"), Some("b")]]);
    }

    #[test]
    fn capture_live_state_does_not_invent_a_trailing_empty_layer() {
        // Live regression: capturing the stack
        // [InGlass(row 0), Background(row 0), Circle splash(row 2),
        //  Circular Screen(row 2)] into its Scene added a 4th empty layer.
        // The caller passed the performance-grid height (4, derived from
        // `live_layers.len()` = stamped-group count) as `layer_count`;
        // padding to it invented a trailing row no Group occupies. Interior
        // holes are preserved; only trailing empties beyond the deepest
        // occupied layer are trimmed.
        let state = state_with(vec![
            stamped("in-glass", "InGlass", "s1", 0),
            stamped("background", "Background", "s1", 0),
            stamped("circle-splash", "Circle splash", "s1", 2),
            stamped("circular", "Circular Screen", "s1", 2),
        ]);
        let captured = capture_live_state(&state, "s1", 4, false).unwrap();

        assert_eq!(captured.layers.len(), 3, "no invented trailing layer");
        assert!(captured.layers[1].is_empty(), "interior hole preserved");
        assert_eq!(
            layer_ids(&captured),
            vec![
                vec![Some("in-glass"), Some("background")],
                vec![],
                vec![Some("circle-splash"), Some("circular")],
            ]
        );
    }

    #[test]
    fn capture_live_state_preserves_empty_layers() {
        // Interior holes survive; the document stops at the deepest
        // occupied layer even when the grid is taller (height 4 here).
        let state = state_with(vec![
            stamped("g0", "Top", "s1", 0),
            stamped("g2", "Bottom", "s1", 2),
        ]);
        let captured = capture_live_state(&state, "s1", 4, false).unwrap();

        assert_eq!(captured.layers.len(), 3);
        assert_eq!(captured.layers[0][0]["id"], json!("g0"));
        assert!(captured.layers[1].is_empty());
        assert_eq!(captured.layers[2][0]["id"], json!("g2"));
    }

    #[test]
    fn scene_has_groups_reads_nested_layers() {
        assert!(!scene_has_groups(&json!({
            "id": "s",
            "layers": [{"groups": []}, {"groups": []}]
        })));
        assert!(scene_has_groups(&json!({
            "id": "s",
            "layers": [{"groups": []}, {"groups": [{"id": "g"}]}]
        })));
    }

    // ————————————————— sceneHasGroups —————————————————

    #[test]
    fn scene_has_groups_detects_populated_and_empty_documents() {
        // scene-capture.test.js:176-186
        assert!(!scene_has_groups(&scene("s1", json!([]))));
        assert!(!scene_has_groups(&scene("s1", json!([null, null]))));
        assert!(scene_has_groups(&scene("s1", json!([null, {"id": "g1"}]))));
        assert!(!scene_has_groups(&json!({"id": "legacy", "layers": []})));
        assert!(scene_has_groups(
            &json!({"id": "legacy", "layers": [{"$id": "m1"}]})
        ));
    }

    // ————————————————— collectSceneGroups —————————————————

    #[test]
    fn collect_scene_groups_returns_none_for_an_unapplied_populated_scene() {
        // scene-capture.test.js:188-195
        let live = [stamped("g1", "Other", "s2", 0)];
        assert!(collect_scene_groups(&scene("s1", json!([{"id": "g1"}])), &live).is_none());
    }

    #[test]
    fn collect_scene_groups_captures_an_applied_scenes_stamped_groups() {
        // scene-capture.test.js:197-204
        let live = [stamped("g1", "Own", "s1", 0)];
        let collected = collect_scene_groups(&scene("s1", json!([])), &live).unwrap();

        assert!(!collected.from_live);
        assert_eq!(
            ids(&SceneLayers {
                layers: collected.layers
            }),
            vec![Some("g1")]
        );
    }

    #[test]
    fn collect_scene_groups_captures_the_live_stack_into_an_empty_column() {
        // scene-capture.test.js:206-217
        let live = [
            live_group("g1", "Foreground"),
            live_group("g2", "Background"),
        ];
        let collected = collect_scene_groups(&scene("s1", json!([])), &live).unwrap();

        assert!(collected.from_live);
        assert_eq!(
            ids(&SceneLayers {
                layers: collected.layers
            }),
            vec![Some("g1"), Some("g2")]
        );
    }

    #[test]
    fn collect_scene_groups_returns_none_for_an_empty_scene_with_nothing_live() {
        // scene-capture.test.js:219-223
        let live = [live_group("g1", GALLERY_GROUP_NAME)];
        assert!(collect_scene_groups(&scene("s1", json!([])), &live).is_none());
    }

    // ————————————————— canCaptureScene —————————————————

    #[test]
    fn can_capture_scene_allows_applied_and_empty_scenes_only() {
        // scene-capture.test.js:226-234
        let empty = scene("s1", json!([]));
        let populated = scene("s2", json!([{"id": "g1"}]));
        let live = [stamped("g1", "Own", "s1", 0)];

        assert!(can_capture_scene(&empty, &live));
        assert!(!can_capture_scene(&populated, &live));
    }

    // ————————————————— captureLiveState —————————————————

    fn state_with(groups: Vec<Group>) -> EngineState {
        let mut state = EngineState::new();
        state.groups = groups;
        state
    }

    #[test]
    fn capture_live_state_refuses_while_performance_runs() {
        // scenes.js:1963-1966
        let state = state_with(vec![stamped("g1", "Own", "s1", 0)]);
        assert_eq!(
            capture_live_state(&state, "s1", 3, true).unwrap_err(),
            CaptureError::PerformanceRunning
        );
    }

    #[test]
    fn capture_live_state_refuses_an_unapplied_scene() {
        // scenes.js:1956-1990 — only an applied Scene is captured.
        let state = state_with(vec![stamped("g1", "Other", "s2", 0)]);
        assert_eq!(
            capture_live_state(&state, "s1", 3, false).unwrap_err(),
            CaptureError::SceneNotApplied
        );
    }

    #[test]
    fn capture_live_state_returns_row_indexed_groups() {
        let state = state_with(vec![
            stamped("g0", "Background", "s1", 0),
            stamped("g2", "Effects", "s1", 2),
            stamped("other", "Other", "s2", 1),
        ]);
        let captured = capture_live_state(&state, "s1", 0, false).unwrap();

        assert_eq!(ids(&captured), vec![Some("g0"), None, Some("g2")]);
    }

    #[test]
    fn capture_live_state_does_not_pad_to_the_grid_height() {
        // A taller performance grid must not invent trailing empty Layers
        // in the saved Scene; the capture stops at the deepest Group.
        let state = state_with(vec![stamped("g0", "Background", "s1", 0)]);
        let captured = capture_live_state(&state, "s1", 4, false).unwrap();

        assert_eq!(captured.layers.len(), 1);
        assert_eq!(captured.layers[0][0]["id"], json!("g0"));
    }

    #[test]
    fn capture_live_state_clamps_a_hostile_grid_height() {
        // The hostile grid height only clamps fallback rows now; it must
        // not size the result either.
        let state = state_with(vec![stamped("g0", "Background", "s1", 0)]);
        let captured = capture_live_state(&state, "s1", usize::MAX, false).unwrap();

        assert_eq!(captured.layers.len(), 1);
        assert_eq!(captured.layers[0][0]["id"], json!("g0"));
    }

    #[test]
    fn capture_live_state_ignores_ghosts_and_the_gallery() {
        let mut ghost = stamped("ghost", "Ghost", "s1", 1);
        ghost.transition_ghost = Some(true);
        let state = state_with(vec![
            stamped("g0", "Background", "s1", 0),
            ghost,
            stamped("gallery", GALLERY_GROUP_NAME, "s1", 2),
        ]);
        let captured = capture_live_state(&state, "s1", 0, false).unwrap();

        assert_eq!(ids(&captured), vec![Some("g0")]);
    }

    #[test]
    fn capture_error_messages_are_stable() {
        assert!(
            CaptureError::PerformanceRunning
                .to_string()
                .contains("performance mode")
        );
        assert!(
            CaptureError::SceneNotApplied
                .to_string()
                .contains("applied")
        );
        assert!(
            CaptureError::NoLiveGroups
                .to_string()
                .contains("live Groups")
        );
    }
}
