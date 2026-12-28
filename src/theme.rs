//! Single source of truth for every colour in the editor and the shared
//! selection widgets (tabs and sidebar rows).

use eframe::egui;

// ------------------------------------------------------------------ palette

/// Window / main content background.
pub const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(0x12, 0x0B, 0x06);
/// Panels, group cards and secondary buttons.
pub const SURFACE: egui::Color32 = egui::Color32::from_rgb(0x1B, 0x12, 0x0C);
/// Text fields and other "well" inputs.
pub const INPUT: egui::Color32 = egui::Color32::from_rgb(0x0A, 0x06, 0x04);
/// Borders, separators and card outlines.
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(0x33, 0x24, 0x1A);
/// Main actions (Run button and friends).
pub const PRIMARY: egui::Color32 = egui::Color32::from_rgb(0xD4, 0x62, 0x1A);
/// Text and icons drawn on top of [`PRIMARY`].
pub const ON_PRIMARY: egui::Color32 = BACKGROUND;
/// Selected and focused states.
pub const ACTIVE: egui::Color32 = egui::Color32::from_rgb(0xF4, 0xAE, 0x52);
/// Normal text.
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(0xFE, 0xF3, 0xE2);
/// Helper text and unselected tabs.
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(0xB5, 0xA0, 0x8A);
/// Destructive text/icons; always pair with an icon or a label.
pub const DESTRUCTIVE: egui::Color32 = egui::Color32::from_rgb(0xFF, 0x6B, 0x6B);
/// Successful run status text.
pub const SUCCESS: egui::Color32 = egui::Color32::from_rgb(0x8F, 0xBF, 0x6A);

// Hover / pressed variants, all derived from the palette above.
const HOVER_SURFACE: egui::Color32 = egui::Color32::from_rgb(0x29, 0x20, 0x19); // SURFACE + 6% TEXT
const PRESSED_SURFACE: egui::Color32 = egui::Color32::from_rgb(0x36, 0x2D, 0x26); // SURFACE + 12% TEXT
const HOVER_INPUT: egui::Color32 = egui::Color32::from_rgb(0x19, 0x14, 0x11); // INPUT + 6% TEXT
pub const PRIMARY_HOVER: egui::Color32 = egui::Color32::from_rgb(0xD8, 0x70, 0x2E); // PRIMARY + 10% TEXT
pub const PRIMARY_PRESSED: egui::Color32 = egui::Color32::from_rgb(0xB7, 0x55, 0x17); // PRIMARY + 15% BG
pub const DIMMED_TEXT: egui::Color32 = egui::Color32::from_rgb(0x7C, 0x6C, 0x5C); // MUTED faded toward BACKGROUND
pub const DIMMED_NUM: egui::Color32 = egui::Color32::from_rgb(0x64, 0x56, 0x48); // MUTED faded further
/// Hovered sidebar row / tab: TEXT at 6% over BACKGROUND (pre-blended so the
/// visible result matches the requested opacity on egui's sRGB pipeline).
pub const HOVER_FILL: egui::Color32 = egui::Color32::from_rgb(0x20, 0x19, 0x13);
/// Selected sidebar row: ACTIVE at 15% over BACKGROUND.
pub const SELECTED_FILL: egui::Color32 = egui::Color32::from_rgb(0x34, 0x23, 0x11);
/// Text selection highlight: ACTIVE mixed into INPUT so light text stays readable.
const SELECTION_BG: egui::Color32 = egui::Color32::from_rgb(0x5C, 0x41, 0x1F);

// ------------------------------------------------------------------ visuals

/// Install the palette on the egui context: every colour reaches widgets
/// through `Visuals` (plus the shared selection widgets below).
pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = visuals();
    // Helper text uses TextStyle::Small; bump it from the 9 px default so it is
    // easier to read without competing with body text.
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::proportional(11.0),
    );
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    ctx.set_style(style);
}

fn visuals() -> egui::Visuals {
    use egui::style::{Selection, TextCursorStyle, WidgetVisuals};

    let mut v = egui::Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = None;

    v.panel_fill = BACKGROUND;
    v.window_fill = SURFACE;
    v.window_stroke = egui::Stroke::new(1.0, BORDER);
    v.window_rounding = egui::Rounding::same(6.0);
    v.menu_rounding = egui::Rounding::same(4.0);
    let shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 2.0),
        blur: 12.0,
        spread: 0.0,
        color: egui::Color32::from_black_alpha(120),
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;

    v.faint_bg_color = SURFACE;
    v.extreme_bg_color = INPUT;
    v.code_bg_color = INPUT;
    v.warn_fg_color = ACTIVE;
    v.error_fg_color = DESTRUCTIVE;
    v.hyperlink_color = ACTIVE;

    // Text selection / focused text fields use the active accent.
    v.selection = Selection {
        bg_fill: SELECTION_BG,
        stroke: egui::Stroke::new(1.0, ACTIVE),
    };
    v.text_cursor = TextCursorStyle {
        stroke: egui::Stroke::new(2.0, ACTIVE),
        ..Default::default()
    };

    // No expansion between states: buttons and their frames never shift.
    v.widgets.noninteractive = WidgetVisuals {
        bg_fill: SURFACE,
        weak_bg_fill: SURFACE,
        bg_stroke: egui::Stroke::new(1.0, BORDER),
        fg_stroke: egui::Stroke::new(1.0, TEXT),
        rounding: egui::Rounding::same(4.0),
        expansion: 0.0,
    };
    v.widgets.inactive = WidgetVisuals {
        bg_fill: INPUT,
        weak_bg_fill: SURFACE,
        bg_stroke: egui::Stroke::new(1.0, BORDER),
        fg_stroke: egui::Stroke::new(1.0, TEXT),
        rounding: egui::Rounding::same(4.0),
        expansion: 0.0,
    };
    v.widgets.hovered = WidgetVisuals {
        bg_fill: HOVER_INPUT,
        weak_bg_fill: HOVER_SURFACE,
        bg_stroke: egui::Stroke::new(1.0, MUTED),
        fg_stroke: egui::Stroke::new(1.0, TEXT),
        rounding: egui::Rounding::same(4.0),
        expansion: 0.0,
    };
    v.widgets.active = WidgetVisuals {
        bg_fill: INPUT,
        weak_bg_fill: PRESSED_SURFACE,
        bg_stroke: egui::Stroke::new(1.0, ACTIVE),
        fg_stroke: egui::Stroke::new(1.0, TEXT),
        rounding: egui::Rounding::same(4.0),
        expansion: 0.0,
    };
    v.widgets.open = WidgetVisuals {
        bg_fill: INPUT,
        weak_bg_fill: HOVER_SURFACE,
        bg_stroke: egui::Stroke::new(1.0, ACTIVE),
        fg_stroke: egui::Stroke::new(1.0, TEXT),
        rounding: egui::Rounding::same(4.0),
        expansion: 0.0,
    };
    v
}

/// Sidebar / header / bottom bar frame filled with the main background.
pub fn background_panel(style: &egui::Style) -> egui::Frame {
    egui::Frame::side_top_panel(style).fill(BACKGROUND)
}

/// Framed card used for groups and SSH blocks.
pub fn card(style: &egui::Style) -> egui::Frame {
    egui::Frame::group(style)
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, BORDER))
}

// ------------------------------------------------------- selection painting

/// Paint the shared selection state for a row or tab inside `rect`.
/// `left_bar` adds the 3 px ACTIVE bar on the left edge (sidebar rows).
pub fn paint_selection(
    painter: &egui::Painter,
    rect: egui::Rect,
    selected: bool,
    hovered: bool,
    left_bar: bool,
) {
    let rounding = egui::Rounding::same(4.0);
    if selected {
        painter.rect_filled(rect, rounding, SELECTED_FILL);
        if left_bar {
            let bar = egui::Rect::from_min_max(
                rect.min,
                egui::pos2((rect.min.x + 3.0).min(rect.max.x), rect.max.y),
            );
            painter.rect_filled(bar, egui::Rounding::same(1.5), ACTIVE);
        }
    } else if hovered {
        painter.rect_filled(rect, rounding, HOVER_FILL);
    }
}

fn paint_focus_ring(ui: &egui::Ui, rect: egui::Rect) {
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        egui::Rounding::same(4.0),
        egui::Stroke::new(1.0, ACTIVE),
    );
}

// ------------------------------------------------------------ shared widgets

/// Top-bar tab: no filled background when selected, just TEXT plus a 2 px
/// ACTIVE underline; unselected tabs are MUTED. Geometry is identical in every
/// state so the label never moves.
pub struct Tab<'a> {
    label: &'a str,
    selected: bool,
}

impl<'a> Tab<'a> {
    pub fn new(label: &'a str, selected: bool) -> Self {
        Self { label, selected }
    }
}

impl egui::Widget for Tab<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let font_id = egui::TextStyle::Button.resolve(ui.style());
        let text_color = if self.selected { TEXT } else { MUTED };
        let galley = ui
            .painter()
            .layout_no_wrap(self.label.to_owned(), font_id, text_color);
        let padding = egui::vec2(12.0, 7.0);
        let desired = galley.size() + 2.0 * padding;
        let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                self.selected,
                self.label,
            )
        });
        if ui.is_rect_visible(rect) {
            let hovered = response.hovered() || ui.rect_contains_pointer(rect);
            if !self.selected && hovered {
                paint_selection(ui.painter(), rect, false, true, false);
            }
            if self.selected {
                let label_w = galley.size().x;
                let underline = egui::Rect::from_min_size(
                    egui::pos2(rect.center().x - label_w / 2.0, rect.bottom() - 2.0),
                    egui::vec2(label_w, 2.0),
                );
                ui.painter().rect_filled(underline, 0.0, ACTIVE);
            }
            if response.has_focus() {
                paint_focus_ring(ui, rect);
            }
            let pos = egui::Align2::CENTER_CENTER
                .align_size_within_rect(galley.size(), rect)
                .min;
            ui.painter().galley(pos, galley, text_color);
        }
        response
    }
}

/// Full-width selectable sidebar row. The row rect is allocated once and the
/// hover/selected background and focus ring are painted behind the content, so
/// text and buttons keep their positions in every state.
pub fn selectable_row<R>(
    ui: &mut egui::Ui,
    selected: bool,
    add_contents: impl FnOnce(&mut egui::Ui, egui::Color32, bool) -> R,
) -> (egui::Response, R) {
    let width = ui.available_width();
    let height = ui.spacing().interact_size.y.max(24.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let hovered = response.hovered() || ui.rect_contains_pointer(rect);
    if ui.is_rect_visible(rect) {
        paint_selection(
            ui.painter(),
            rect,
            selected,
            !selected && hovered,
            true,
        );
        if response.has_focus() {
            paint_focus_ring(ui, rect);
        }
    }
    let text_color = if selected { TEXT } else { MUTED };
    let inner = rect.shrink2(egui::vec2(8.0, 0.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let out = add_contents(&mut child, text_color, hovered);
    (response, out)
}
