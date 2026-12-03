//! The Group `Inherit from` selector shared by the Groups pane and the
//! Scenes-grid gutter.
//!
//! Both places write the same `groups/UPDATE_GROUP_BY_KEY` payload, but the
//! gutter additionally offers `Apply to All`, so the widget returns its row
//! response alongside the chosen target.

use crate::model::{GroupView, InheritTarget};

/// Draw the `Inherit from` label and dropdown for `group`.
///
/// `id_prefix` keeps the Groups pane's combo and the gutter's combo distinct
/// while both are on screen. Returns the row's response (for a context menu)
/// and the newly chosen target, if the user picked one.
pub(crate) fn inherit_from_selector(
    ui: &mut egui::Ui,
    id_prefix: &str,
    groups: &[GroupView],
    group: &GroupView,
    combo_width: f32,
) -> (egui::Response, Option<InheritTarget>) {
    let mut chosen = None;
    let row = ui.horizontal(|ui| {
        ui.label("Inherit from");
        egui::ComboBox::from_id_salt((id_prefix, &group.id))
            .selected_text(group.inherit_from.label(groups))
            .width(combo_width)
            // The "Composed Output" option is wider than the button; tighten
            // the popup's margins so the menu does not grow past the Group
            // pane's width.
            .popup_style(egui::style::StyleModifier::new(|style| {
                style.spacing.menu_margin = egui::Margin::same(0);
                style.spacing.button_padding.x = 2.0;
            }))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(group.inherit_from.is_previous(), "Previous Group")
                    .clicked()
                {
                    chosen = Some(InheritTarget::Previous);
                }
                if ui
                    .selectable_label(group.inherit_from.is_composition(), "Composed Output")
                    .on_hover_text(
                        "Inherit everything composited above this Group this frame, regardless \
                         of each Group's own Inherit setting",
                    )
                    .clicked()
                {
                    chosen = Some(InheritTarget::Composition);
                }
                for other in groups
                    .iter()
                    .filter(|other| other.id != group.id && !other.is_gallery())
                {
                    let selected = matches!(
                        &group.inherit_from,
                        InheritTarget::Group(id) if id == &other.id
                    );
                    if ui.selectable_label(selected, &other.name).clicked() {
                        chosen = Some(InheritTarget::Group(other.id.clone()));
                    }
                }
            });
    });
    (row.response, chosen)
}
