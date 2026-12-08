//! The Group → Scene-cell drag payload.
//!
//! One or more Group headers carry a [`GroupDrag`] while the pointer drags
//! them. A Scene grid cell reads that payload on release and queues a
//! `scenes/setSceneCellGroups` action that copies the whole selection into the
//! cell. Occupied cells ask for confirmation first; the payload is transient
//! pointer state, so it lives in `modv-ui` rather than in the engine read model.

use crate::state::UiAction;

/// One dragged Group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedGroup {
    pub id: String,
    pub name: String,
}

/// The Groups a Scene-grid cell is being pointed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupDrag {
    pub groups: Vec<DraggedGroup>,
}

impl GroupDrag {
    /// A single-Group payload (the historical one-group drag).
    pub fn new(group_id: impl Into<String>, group_name: impl Into<String>) -> Self {
        Self {
            groups: vec![DraggedGroup {
                id: group_id.into(),
                name: group_name.into(),
            }],
        }
    }

    /// A multi-Group payload, preserving the selection's stack order.
    pub fn from_groups(groups: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            groups: groups
                .into_iter()
                .map(|(id, name)| DraggedGroup { id, name })
                .collect(),
        }
    }

    pub fn group_ids(&self) -> Vec<&str> {
        self.groups.iter().map(|group| group.id.as_str()).collect()
    }

    pub fn group_names(&self) -> Vec<&str> {
        self.groups
            .iter()
            .map(|group| group.name.as_str())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// The action queued when this payload is released over `scene_id` layer
    /// `row`.
    pub fn drop_action(&self, scene_id: &str, row: usize) -> UiAction {
        UiAction::new(
            "scenes/setSceneCellGroups",
            serde_json::json!({
                "sceneId": scene_id,
                "rowIndex": row,
                "groupIds": self.group_ids(),
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_group_drag_keeps_the_historical_payload_shape() {
        let drag = GroupDrag::new("g1", "Background");
        let action = drag.drop_action("scene-a", 2);

        assert_eq!(action.action, "scenes/setSceneCellGroups");
        assert_eq!(action.payload["groupIds"], serde_json::json!(["g1"]));
        assert_eq!(action.payload["rowIndex"], serde_json::json!(2));
    }

    #[test]
    fn a_multi_group_drag_copies_the_whole_selection_in_stack_order() {
        let drag = GroupDrag::from_groups([
            ("g1".to_string(), "Top".to_string()),
            ("g2".to_string(), "Also top".to_string()),
        ]);
        let action = drag.drop_action("scene-b", 0);

        assert_eq!(action.payload["groupIds"], serde_json::json!(["g1", "g2"]));
        assert_eq!(drag.group_names(), vec!["Top", "Also top"]);
    }
}
