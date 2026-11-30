//! The Gallery → Group drag payload.
//!
//! A Gallery tile carries a [`GalleryDrag`] while the pointer drags it. Every
//! Group block reads that payload to highlight itself as a drop target and,
//! on release, queues the same `ui/addModuleToGroup` action as the tile's
//! double-click and context menu. The payload is transient pointer state, so
//! it lives in `modv-ui` rather than in the engine read model.

use crate::state::UiAction;

/// The registered module a Gallery tile is dragging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryDrag {
    /// The module registry name, e.g. `Bands`.
    pub module_name: String,
}

impl GalleryDrag {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
        }
    }

    /// The action queued when this payload is released over `group_id`.
    ///
    /// It is the same action as the double-click/context-menu path, so the
    /// engine's `ui/addModuleToGroup` handler decides what a duplicate means.
    pub fn drop_action(&self, group_id: &str) -> UiAction {
        UiAction::add_module_to_group(&self.module_name, group_id)
    }

    /// The action queued when this payload is released over `group_id` at
    /// `position`: the slot among the Group's rows the pointer resolved to.
    /// The engine clamps the index, and the drop still creates a new Module.
    pub fn drop_action_at(&self, group_id: &str, position: usize) -> UiAction {
        UiAction::new(
            "ui/addModuleToGroup",
            serde_json::json!({
                "moduleName": self.module_name,
                "groupId": group_id,
                "position": position,
            }),
        )
    }
}

/// Resolve a released Gallery payload against the Group block under the
/// pointer. `None` cancels the drag: released over empty space, or no payload.
pub fn gallery_drop_action(
    payload: Option<&GalleryDrag>,
    hovered_group: Option<&str>,
) -> Option<UiAction> {
    let payload = payload?;
    let group_id = hovered_group?;
    Some(payload.drop_action(group_id))
}

/// Resolve a released Gallery payload against a row gap inside the hovered
/// Group's module strip. `position` is the insertion slot (`0..=rows`).
pub fn gallery_drop_action_at(
    payload: Option<&GalleryDrag>,
    hovered_group: Option<&str>,
    position: usize,
) -> Option<UiAction> {
    let payload = payload?;
    let group_id = hovered_group?;
    Some(payload.drop_action_at(group_id, position))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag() -> GalleryDrag {
        GalleryDrag::new("Bands")
    }

    #[test]
    fn a_positioned_drop_carries_the_resolved_gap() {
        let action = drag().drop_action_at("group-a", 2);
        assert_eq!(action.action, "ui/addModuleToGroup");
        assert_eq!(
            action.payload,
            serde_json::json!({
                "moduleName": "Bands",
                "groupId": "group-a",
                "position": 2,
            })
        );
        // The header/empty-Group path stays position-free so the shell appends.
        assert_eq!(
            drag().drop_action("group-a"),
            UiAction::add_module_to_group("Bands", "group-a")
        );
    }

    #[test]
    fn a_missing_payload_or_group_cancels_the_positioned_drop() {
        assert_eq!(gallery_drop_action_at(None, Some("group-a"), 1), None);
        assert_eq!(gallery_drop_action_at(Some(&drag()), None, 1), None);
    }

    #[test]
    fn drop_action_resolves_the_payload_like_the_pure_resolver() {
        let drag = drag();
        assert_eq!(
            gallery_drop_action_at(Some(&drag), Some("group-a"), 3),
            Some(drag.drop_action_at("group-a", 3))
        );
    }
}
