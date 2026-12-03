//! `RangeControl` — slider + drag/typed value + expression/tween badges.
//!
//! Port of `src/renderer/src/components/Controls/RangeControl.vue` (402 LOC).
//! P0 keeps the complete interaction model (slider, drag value, typed commit,
//! reset, badges) but uses egui's `DragValue` for the numeric field; P3 adds
//! the legacy scrub gesture and the full focus-request queue.

use egui::{Align2, Color32, CornerRadius, FontId, Sense, Stroke, StrokeKind};

use crate::theme;

/// A numeric control bound to one engine property.
#[derive(Clone, Debug, PartialEq)]
pub struct RangeControl {
    pub label: String,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// Drag/typed increment; `0.0` disables quantisation.
    pub step: f64,
    pub unit: String,
    /// Registered default; the reset button is hidden when absent.
    pub default: Option<f64>,
    /// Expression badge (`E`) is visible.
    pub expression: bool,
    /// Tween badge (`T`) is visible.
    pub tween: bool,
    /// Uncommitted typed text while the field is being edited.
    pub text: String,
    pub editing: bool,
    pub error: Option<String>,
}

impl RangeControl {
    pub fn new(label: impl Into<String>, value: f64, min: f64, max: f64, step: f64) -> Self {
        let mut control = Self {
            label: label.into(),
            value,
            min,
            max,
            step,
            unit: String::new(),
            default: None,
            expression: false,
            tween: false,
            text: String::new(),
            editing: false,
            error: None,
        };
        control.set_value(value);
        control
    }

    pub fn with_unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    pub fn with_default(mut self, value: f64) -> Self {
        self.default = Some(value);
        self
    }

    pub fn with_badges(mut self, expression: bool, tween: bool) -> Self {
        self.expression = expression;
        self.tween = tween;
        self
    }

    /// Clamp `value` into the configured range. Returns whether it changed.
    pub fn set_value(&mut self, value: f64) -> bool {
        let value = if value.is_finite() {
            value.clamp(self.min.min(self.max), self.max.max(self.min))
        } else {
            self.value
        };
        if (value - self.value).abs() > f64::EPSILON {
            self.value = value;
            true
        } else {
            false
        }
    }

    /// The value as a 0..1 position.
    pub fn normalized(&self) -> f32 {
        let span = self.max - self.min;
        if span.abs() <= f64::EPSILON {
            0.0
        } else {
            ((self.value - self.min) / span).clamp(0.0, 1.0) as f32
        }
    }

    /// The typed representation, with the unit suffix.
    pub fn display_value(&self) -> String {
        let value = self.format_number(self.value);
        if self.unit.is_empty() {
            value
        } else if self.unit == "%" {
            format!("{value}%")
        } else {
            format!("{value} {}", self.unit)
        }
    }

    fn format_number(&self, value: f64) -> String {
        format_number_with(value, self.decimals())
    }

    /// Decimal places implied by the drag step.
    fn decimals(&self) -> usize {
        if self.step >= 1.0 {
            0
        } else if self.step >= 0.01 {
            2
        } else {
            3
        }
    }

    /// Enter typed-edit mode with the current value selected.
    pub fn begin_edit(&mut self) {
        self.text = self.format_number(self.value);
        self.editing = true;
        self.error = None;
    }

    /// Commit the typed text. Returns whether the value changed.
    pub fn commit_text(&mut self) -> Result<bool, String> {
        let raw = self.text.trim();
        let raw = raw.strip_suffix('%').unwrap_or(raw).trim();
        let raw = if !self.unit.is_empty() && self.unit != "%" {
            raw.strip_suffix(self.unit.as_str()).unwrap_or(raw).trim()
        } else {
            raw
        };
        if raw.is_empty() {
            let message = "enter a number".to_string();
            self.error = Some(message.clone());
            return Err(message);
        }
        let value: f64 = match raw.parse() {
            Ok(value) => value,
            Err(_) => {
                let message = format!("{raw:?} is not a number");
                self.error = Some(message.clone());
                return Err(message);
            }
        };
        if !value.is_finite() {
            let message = "value must be finite".to_string();
            self.error = Some(message.clone());
            return Err(message);
        }
        let changed = self.set_value(value);
        self.editing = false;
        self.error = None;
        Ok(changed)
    }

    pub fn cancel_edit(&mut self) {
        self.editing = false;
        self.error = None;
    }

    /// Draw the control. Returns `true` when the value changed this frame.
    pub fn draw(&mut self, ui: &mut egui::Ui) -> bool {
        self.draw_with_trailing(ui, None)
    }

    /// Draw the control with an optional extra widget at the end of the same
    /// row. The Inspector uses this to keep a prop's input link button on the
    /// same line as its editor; space is reserved up front so the slider is
    /// never squeezed to zero.
    pub fn draw_with_trailing(
        &mut self,
        ui: &mut egui::Ui,
        mut trailing: Option<&mut dyn FnMut(&mut egui::Ui)>,
    ) -> bool {
        let mut changed = false;
        let has_trailing = trailing.is_some();
        let value_width = 74.0;
        let reset_width = if self.default.is_some() { 22.0 } else { 0.0 };
        // Reserve room for the trailing widget (the `+ link` small button)
        // before sizing the slider so adding it cannot starve the control.
        let trailing_width = if has_trailing { 64.0 } else { 0.0 };
        // The label usually gets its full 96pt slot. In a narrow dock the row
        // would otherwise need more width than the panel has, and the trailing
        // link control would be clipped; shave the label just enough to keep
        // the slider at its minimum instead of letting the value push the
        // panel wider.
        let item_spacing = ui.spacing().item_spacing.x;
        let label_width = (ui.available_width()
            - item_spacing
            - 60.0
            - value_width
            - reset_width
            - trailing_width
            - 8.0)
            .clamp(64.0, 96.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                [label_width, 20.0],
                egui::Label::new(egui::RichText::new(&self.label).size(13.0))
                    .truncate()
                    .sense(Sense::click()),
            )
            .on_hover_text(&self.label);

            if self.expression {
                theme::badge(ui, "E", theme::ACCENT).on_hover_text("Expression assigned");
            }
            if self.tween {
                theme::badge(ui, "T", theme::TWEEN).on_hover_text("Tween assigned");
            }

            let slider_width =
                (ui.available_width() - value_width - reset_width - trailing_width - 8.0).max(60.0);
            let slider = egui::Slider::new(&mut self.value, self.min..=self.max)
                .show_value(false)
                .trailing_fill(true);
            let slider_changed = ui
                .scope(|ui| {
                    theme::slider_visuals(ui);
                    // egui 0.37 sizes sliders from `spacing.slider_width` and
                    // ignores `add_sized`, so always set it in this scope to
                    // the width computed for the row. Limiting this override to
                    // the trailing-widget case leaves `draw()` (used once a prop
                    // gains a link) at egui's 140px default, shrinking its
                    // slider below its unlinked siblings.
                    ui.style_mut().spacing.slider_width = slider_width;
                    ui.add_sized([slider_width, 20.0], slider)
                })
                .inner
                .changed();
            if slider_changed {
                changed = true;
            }

            let decimals = self.decimals();
            let speed = if self.step > 0.0 { self.step } else { 0.001 };
            let drag = egui::DragValue::new(&mut self.value)
                .speed(speed)
                .range(self.min..=self.max)
                .max_decimals(decimals)
                .suffix(if self.unit.is_empty() {
                    String::new()
                } else {
                    format!(" {}", self.unit)
                })
                .custom_formatter(move |value, _| format_number_compact(value, decimals));
            // Draw the value in a clipped, fixed-width slot. `add_sized` would
            // let a long number grow the row's minimum width, and because the
            // slider is sized from the panel width that made the Inspector
            // wider every frame. Reserving the slot and drawing the field in
            // a child UI clips the text instead of growing the parent.
            let (value_rect, _) =
                ui.allocate_exact_size(egui::vec2(value_width, 20.0), Sense::hover());
            let mut value_ui = ui.new_child(egui::UiBuilder::new().max_rect(value_rect).layout(
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
            ));
            value_ui.shrink_clip_rect(value_rect);
            if value_ui
                .add(drag)
                .on_hover_text("Drag to scrub; click to type")
                .changed()
            {
                changed = true;
            }

            if let Some(default) = self.default
                && ui
                    .add(egui::Button::new("R").small().frame(false))
                    .on_hover_text("Reset to the registered default")
                    .clicked()
            {
                changed |= self.set_value(default);
            }

            if let Some(trailing) = trailing.as_mut() {
                trailing(ui);
            }
        });

        if let Some(error) = &self.error {
            ui.colored_label(theme::DANGER, error);
        }
        changed
    }
}

/// Format `value` with `decimals` places, dropping trailing zeros so a value
/// like 1080 reads `1080` instead of `1080.000` and stays inside its slot.
fn format_number_with(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// The widest value the drag field shows before dropping a decimal place.
/// The slot itself clips as a last resort, but keeping the text short means a
/// value such as `1038.272` reads `1038.27` rather than being cut off.
const MAX_VALUE_CHARS: usize = 7;

/// Like [`format_number_with`], but reduce the decimals until the text fits the
/// drag field's character budget. The underlying value keeps full precision.
fn format_number_compact(value: f64, decimals: usize) -> String {
    let mut decimals = decimals;
    loop {
        let text = format_number_with(value, decimals);
        if text.chars().count() <= MAX_VALUE_CHARS || decimals == 0 {
            return text;
        }
        decimals -= 1;
    }
}

/// Draw a single small status chip.
pub fn chip(ui: &mut egui::Ui, text: &str, colour: Color32) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::monospace(11.0), colour);
    let size = galley.size() + egui::vec2(8.0, 3.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(0), colour.gamma_multiply(0.18));
    painter.rect_stroke(
        rect,
        CornerRadius::same(0),
        Stroke::new(1.0, colour.gamma_multiply(0.5)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::monospace(11.0),
        colour,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_into_the_configured_range() {
        let mut control = RangeControl::new("gain", 10.0, 0.0, 2.0, 0.001);
        assert_eq!(control.value, 2.0);
        assert!(control.set_value(-1.0));
        assert_eq!(control.value, 0.0);
        assert!(!control.set_value(f64::NAN));
        assert_eq!(control.value, 0.0);
    }

    #[test]
    fn typed_commit_parses_units_and_clamps() {
        let mut control = RangeControl::new("gain", 0.5, 0.0, 2.0, 0.001).with_unit("dB");
        control.begin_edit();
        control.text = "1.25 dB".to_string();
        assert_eq!(control.commit_text(), Ok(true));
        assert_eq!(control.value, 1.25);

        control.begin_edit();
        control.text = "99".to_string();
        assert_eq!(control.commit_text(), Ok(true));
        assert_eq!(control.value, 2.0);

        control.begin_edit();
        control.text = "nope".to_string();
        assert!(control.commit_text().is_err());
        assert!(control.error.is_some());
        // Invalid text keeps the field open so the user can fix it.
        assert!(control.editing);
        assert_eq!(control.value, 2.0);
    }

    #[test]
    fn percentage_suffix_is_accepted() {
        let mut control = RangeControl::new("mix", 0.0, 0.0, 100.0, 0.01).with_unit("%");
        control.begin_edit();
        control.text = "42%".to_string();
        assert_eq!(control.commit_text(), Ok(true));
        assert!((control.value - 42.0).abs() < 1e-9);
    }

    #[test]
    fn display_value_trims_trailing_zeros() {
        let control = RangeControl::new("gain", 1.5, 0.0, 2.0, 0.001).with_unit("");
        assert_eq!(control.display_value(), "1.5");
        let control = RangeControl::new("gain", 1.0, 0.0, 2.0, 1.0);
        assert_eq!(control.display_value(), "1");
    }

    #[test]
    fn normalized_position_is_clamped() {
        let mut control = RangeControl::new("gain", 0.5, 0.0, 2.0, 0.001);
        assert!((control.normalized() - 0.25).abs() < 1e-6);
        control.set_value(2.0);
        assert!((control.normalized() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn normalized_handles_a_zero_or_reversed_span() {
        let control = RangeControl::new("gain", 1.0, 1.0, 1.0, 0.001);
        assert_eq!(control.normalized(), 0.0, "a zero span has no position");

        // min > max still maps monotonically between the endpoints.
        let mut control = RangeControl::new("gain", 1.0, 2.0, 0.0, 0.001);
        assert!((control.normalized() - 0.5).abs() < 1e-6);
        control.set_value(0.0);
        assert!((control.normalized() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn set_value_ignores_non_finite_values() {
        let mut control = RangeControl::new("gain", 0.5, 0.0, 2.0, 0.001);
        assert!(!control.set_value(f64::INFINITY));
        assert!(!control.set_value(f64::NEG_INFINITY));
        assert!(!control.set_value(f64::NAN));
        assert_eq!(control.value, 0.5);
    }

    #[test]
    fn commit_text_reports_empty_unit_only_and_non_finite_input() {
        let mut control = RangeControl::new("gain", 0.5, 0.0, 2.0, 0.001).with_unit("dB");

        control.begin_edit();
        control.text = "   ".to_string();
        assert_eq!(control.commit_text(), Err("enter a number".to_string()));
        assert!(control.editing, "empty input keeps the field open");

        control.text = "dB".to_string();
        assert_eq!(control.commit_text(), Err("enter a number".to_string()));

        control.text = "inf".to_string();
        assert_eq!(
            control.commit_text(),
            Err("value must be finite".to_string())
        );

        control.text = "NaN".to_string();
        assert_eq!(
            control.commit_text(),
            Err("value must be finite".to_string())
        );
        assert_eq!(control.value, 0.5);
    }

    #[test]
    fn commit_text_can_report_an_unchanged_value() {
        let mut control = RangeControl::new("gain", 0.5, 0.0, 2.0, 0.001);
        control.begin_edit();
        control.text = "0.5".to_string();
        assert_eq!(control.commit_text(), Ok(false));
        assert!(!control.editing);
        assert!(control.error.is_none());
    }

    #[test]
    fn begin_edit_prefills_the_trimmed_value_and_cancel_clears_the_error() {
        let mut control = RangeControl::new("gain", 1.5, 0.0, 2.0, 0.001).with_unit("dB");
        control.begin_edit();
        assert_eq!(control.text, "1.5");
        assert!(control.editing);

        control.text = "nope".to_string();
        assert!(control.commit_text().is_err());
        assert!(control.error.is_some());
        control.cancel_edit();
        assert!(!control.editing);
        assert!(control.error.is_none());
    }

    #[test]
    fn display_value_uses_the_step_precision_and_unit_forms() {
        // Step >= 1 rounds to whole numbers; 0.01 keeps two decimals; 0.001
        // keeps three. Trailing zeros are trimmed either way.
        let whole = RangeControl::new("gain", 1.6, 0.0, 2.0, 1.0);
        assert_eq!(whole.display_value(), "2");

        let hundredths = RangeControl::new("gain", 1.25, 0.0, 2.0, 0.01);
        assert_eq!(hundredths.display_value(), "1.25");

        let thousandths = RangeControl::new("gain", 1.5, 0.0, 2.0, 0.001);
        assert_eq!(thousandths.display_value(), "1.5");

        let percent = RangeControl::new("mix", 42.0, 0.0, 100.0, 0.01).with_unit("%");
        assert_eq!(percent.display_value(), "42%");

        let unit = RangeControl::new("gain", 1.5, 0.0, 2.0, 0.01).with_unit("dB");
        assert_eq!(unit.display_value(), "1.5 dB");
    }

    #[test]
    fn the_drag_field_formats_without_padding_the_value_to_its_decimals() {
        // The numeric field shares a narrow row with the slider. Keeping the
        // trimmed representation (`1080`, not `1080.000`) means a large value
        // still fits its slot instead of widening the Inspector frame.
        assert_eq!(format_number_with(1080.0, 3), "1080");
        assert_eq!(format_number_with(1.25, 3), "1.25");
        assert_eq!(format_number_with(0.065, 3), "0.065");
        assert_eq!(format_number_with(2.0, 0), "2");
    }
}
