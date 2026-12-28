use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_phosphor::regular as ph;

use crate::autostart;
use crate::config::{self, Action, Group, WtWindowMode};
use crate::paths;
use crate::runner;
use crate::runs;
use crate::theme;
use crate::util;
use crate::wsl;

const APP_TITLE: &str = "PullPilot";
const UNDO_NOTICE_SECS: u64 = 5;

pub fn run() -> i32 {
    if crate::tray::focus_existing_gui() {
        return 0;
    }
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_inner_size([1040.0, 700.0])
            .with_min_inner_size([840.0, 540.0]),
        ..Default::default()
    };
    if let Some(icon) = gui_icon() {
        options.viewport = options.viewport.with_icon(Arc::new(icon));
    }
    match eframe::run_native(
        APP_TITLE,
        options,
        Box::new(|cc| Ok(Box::new(PullPilotApp::new(cc)))),
    ) {
        Ok(()) => 0,
        Err(e) => {
            util::log_line(&format!("gui error: {e}"));
            1
        }
    }
}

fn gui_icon() -> Option<egui::IconData> {
    let bytes: &[u8] = include_bytes!("../assets/pullpilot.ico");
    let e = util::ico_entry(bytes, 64)?;
    let (w, h, rgba) = util::dib_to_rgba(e.data)?;
    Some(egui::IconData { rgba, width: w, height: h })
}

fn open_in_explorer(p: &Path, select: bool) {
    let mut cmd = std::process::Command::new("explorer.exe");
    if select {
        cmd.arg(format!("/select,{}", p.display()));
    } else {
        cmd.arg(p);
    }
    let _ = cmd.spawn();
}

/// Shorten a label to at most `max` characters (counting the ellipsis).
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Search field + Clear button on one line. The button is laid out first from
/// the right so the field gets the exact remaining width; a fixed subtraction
/// overflows the resizable panel, and egui widens the panel every frame.
fn search_row(ui: &mut egui::Ui, search: &mut String) {
    // Constrain the child to one row: `ui.with_layout` would take the whole
    // remaining panel height here, centre the field vertically and push every
    // widget after it out of view.
    let row_height = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), row_height),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if !search.is_empty()
                && ui
                    .add(egui::Button::new("Clear").small())
                    .on_hover_text("Clear the search")
                    .clicked()
            {
                search.clear();
            }
            ui.add(
                egui::TextEdit::singleline(search)
                    // Stable id: adding the Clear button changes the auto-id
                    // sequence and would otherwise drop focus after the first
                    // typed character.
                    .id(egui::Id::new("pullpilot_sidebar_search"))
                    .desired_width(ui.available_width())
                    .hint_text("Search actions, groups, commands"),
            );
        },
    );
}

/// Which actions of each group are visible for a lowercase search query:
/// `None` hides the group, `Some(indices)` shows the group with those actions.
/// An empty query shows everything; a group-name match shows all its actions;
/// otherwise an action matches on its name or any of its command texts.
fn filter_groups(groups: &[Group], query: &str) -> Vec<Option<Vec<usize>>> {
    groups
        .iter()
        .map(|g| {
            if query.is_empty() || g.name.to_lowercase().contains(query) {
                return Some((0..g.actions.len()).collect());
            }
            let hits: Vec<usize> = g
                .actions
                .iter()
                .enumerate()
                .filter(|(_, a)| {
                    a.name.to_lowercase().contains(query)
                        || a.commands.iter().any(|c| c.text.to_lowercase().contains(query))
                })
                .map(|(i, _)| i)
                .collect();
            if hits.is_empty() {
                None
            } else {
                Some(hits)
            }
        })
        .collect()
}

/// One action in the Ctrl+K palette: its ids plus the text shown in the row.
#[derive(Clone, Debug, PartialEq)]
struct PaletteHit {
    gid: String,
    aid: String,
    group: String,
    action: String,
    wsl: bool,
}

/// Every action matching a palette query, in sidebar order. Uses the same
/// matching rules as the sidebar filter (group name, action name, command text).
fn palette_hits(groups: &[Group], query: &str) -> Vec<PaletteHit> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    for (g, vis) in groups.iter().zip(filter_groups(groups, &q)) {
        let Some(indices) = vis else {
            continue;
        };
        for ai in indices {
            let Some(a) = g.actions.get(ai) else {
                continue;
            };
            out.push(PaletteHit {
                gid: g.id.clone(),
                aid: a.id.clone(),
                group: g.name.clone(),
                action: a.name.clone(),
                wsl: a.wsl,
            });
        }
    }
    out
}

/// Text and colour for an action's last-run status. Returns `None` when the
/// action has never run.
fn run_status_display(rec: &runs::RunRecord, now: u64) -> (String, String, String, egui::Color32) {
    // (compact sidebar text, full run-bar text, tooltip, colour)
    let time = util::format_run_time(rec.finished_at.unwrap_or(rec.started_at), now);
    match rec.status {
        runs::RunStatus::Running => {
            let since = util::format_run_time(rec.started_at, now);
            (
                "running".to_string(),
                format!("Running since {since}…"),
                format!("Running since {since}"),
                theme::ACTIVE,
            )
        }
        runs::RunStatus::Succeeded => {
            let code = rec.exit_code.unwrap_or(0);
            (
                format!("{time} ok"),
                format!("Last run {time} · succeeded"),
                format!("Last run {time} · succeeded (exit {code})"),
                theme::SUCCESS,
            )
        }
        runs::RunStatus::Failed => {
            let detail = rec
                .exit_code
                .map(|c| format!("failed (exit {c})"))
                .unwrap_or_else(|| "failed".to_string());
            (
                format!("{time} failed"),
                format!("Last run {time} · {detail}"),
                format!("Last run {time} · {detail}"),
                theme::DESTRUCTIVE,
            )
        }
    }
}

/// Small icon-only button with a tooltip, using the Phosphor icon font.
fn icon_button(ui: &mut egui::Ui, icon: &str, tooltip: &str) -> bool {
    ui.add(egui::Button::new(icon).small())
        .on_hover_text(tooltip)
        .clicked()
}

/// Render row buttons only when `visible`, but always reserve the same space so
/// showing/hiding them never shifts the row layout.
fn with_row_buttons<R>(
    ui: &mut egui::Ui,
    visible: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    if visible {
        add(ui)
    } else {
        ui.scope_builder(egui::UiBuilder::new().invisible(), add).inner
    }
}

#[derive(Clone)]
struct DragAction {
    from_gid: String,
    aid: String,
}

#[derive(Clone)]
struct DragGroup {
    gid: String,
}

#[derive(Clone)]
struct DragCommand {
    gid: String,
    aid: String,
    index: usize,
}

/// Six-dot grip used as the drag source for a row. Holding the pointer still
/// leaves clicks on the rest of the row untouched.
fn drag_grip<Payload: Send + Sync + 'static>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    payload: Payload,
    enabled: bool,
    color: egui::Color32,
    tooltip: &str,
) -> egui::Response {
    let resp = ui
        .push_id(id_salt, |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(ph::DOTS_SIX_VERTICAL).color(color))
                    .selectable(false)
                    .sense(egui::Sense::drag()),
            )
        })
        .inner;
    if enabled {
        resp.dnd_set_drag_payload(payload);
    } else {
        let _ = payload;
    }
    let resp = resp.on_hover_text(tooltip);
    if enabled {
        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    resp
}

/// Height of one editor row. Rows allocate this height up front so labels,
/// checkboxes, buttons and text fields share one vertical centre line.
const ROW_HEIGHT: f32 = 26.0;
/// Width of the label column in the expanded action options.
const OPTION_LABEL_WIDTH: f32 = 150.0;

/// One editor row of fixed height with everything vertically centred.
fn fixed_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let out = add(ui);
            ui.set_min_height(ROW_HEIGHT);
            out
        },
    )
    .inner
}

/// Left-aligned label for the fixed label column of the expanded action
/// options, vertically centred in its row.
fn option_label(ui: &mut egui::Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(OPTION_LABEL_WIDTH, ui.spacing().interact_size.y),
        egui::Sense::hover(),
    );
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        theme::MUTED,
    );
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, theme::MUTED);
}

/// One-line summary of the collapsed action options.
fn action_options_summary(action: &Action, default_distro: &str) -> String {
    let shell = if action.wsl {
        match action
            .wsl_distro
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            Some(d) => format!("WSL ({d})"),
            None => format!("WSL (default distro: {default_distro})"),
        }
    } else {
        "Local (PowerShell)".to_string()
    };
    let dir = action
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or("default directory");
    format!(
        "{} · {} · {} · {}",
        shell,
        dir,
        if action.stop_on_error {
            "stop on error"
        } else {
            "continue on error"
        },
        if action.keep_open {
            "keep tab open"
        } else {
            "close tab when done"
        },
    )
}

/// Dim every widget of a disabled command row.
fn dim_row(ui: &mut egui::Ui) {
    ui.visuals_mut().override_text_color = Some(theme::DIMMED_TEXT);
    let widgets = &mut ui.style_mut().visuals.widgets;
    for w in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        w.fg_stroke.color = theme::DIMMED_TEXT;
    }
}

/// Index of the command field that currently owns keyboard focus, if any.
fn focused_command_index(ctx: &egui::Context, len: usize) -> Option<usize> {
    let focused = ctx.memory(|m| m.focused())?;
    (0..len).find(|ci| egui::Id::new(("pullpilot_cmd_text", *ci)) == focused)
}

/// Focus a command field and put the caret at `char_index`.
fn focus_command_field(ctx: &egui::Context, ci: usize, char_index: usize) {
    let id = egui::Id::new(("pullpilot_cmd_text", ci));
    let mut state = egui::widgets::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            char_index,
        ))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// Handle Enter and multi-line paste in the focused command field before the
/// `TextEdit` sees them: Enter adds a row below the caret, and pasting text
/// with line breaks creates one row per line. Returns whether the commands
/// changed and the row/caret that should receive focus.
fn handle_command_field_edits(
    ui: &egui::Ui,
    action: &mut Action,
    ci: usize,
) -> (bool, Option<(usize, usize)>) {
    let ctx = ui.ctx().clone();
    let te_id = egui::Id::new(("pullpilot_cmd_text", ci));
    let text_len = action.commands[ci].text.chars().count();
    let (start, end) = match egui::widgets::text_edit::TextEditState::load(&ctx, te_id)
        .and_then(|st| st.cursor.char_range())
    {
        Some(range) => {
            let a = range.primary.index.min(text_len);
            let b = range.secondary.index.min(text_len);
            (a.min(b), a.max(b))
        }
        None => (text_len, text_len),
    };
    let enter = ctx.input(|i| {
        i.events.iter().position(|e| {
            matches!(
                e,
                egui::Event::Key { key: egui::Key::Enter, pressed: true, modifiers, .. }
                    if modifiers.matches_logically(egui::Modifiers::NONE)
            )
        })
    });
    if let Some(idx) = enter {
        ctx.input_mut(|i| {
            i.events.remove(idx);
        });
        if let Some(new_ci) = action.split_command_at(ci, start, end) {
            return (true, Some((new_ci, 0)));
        }
    }
    let paste = ctx.input(|i| {
        i.events
            .iter()
            .position(|e| matches!(e, egui::Event::Paste(text) if text.contains('\n') || text.contains('\r')))
    });
    if let Some(idx) = paste {
        let pasted = ctx.input_mut(|i| match i.events.remove(idx) {
            egui::Event::Paste(text) => text,
            _ => String::new(),
        });
        let pos = action.paste_command_lines(ci, start, end, &pasted);
        return (true, pos);
    }
    (false, None)
}

/// Where dropping a dragged action would insert: target group, action to insert
/// before (`None` = append), the y of the insertion indicator and its x range.
fn action_drop_target(
    pointer: egui::Pos2,
    group_frames: &[(String, egui::Rect)],
    action_rows: &[(String, String, egui::Rect)],
) -> Option<(String, Option<String>, f32, f32, f32)> {
    let (gid, frame) = group_frames
        .iter()
        .find(|(_, r)| r.expand2(egui::vec2(0.0, 4.0)).contains(pointer))?;
    let x0 = frame.left() + 6.0;
    let x1 = frame.right() - 6.0;
    let rows: Vec<&(String, String, egui::Rect)> =
        action_rows.iter().filter(|(g, _, _)| g == gid).collect();
    if rows.is_empty() {
        return Some((gid.clone(), None, frame.top() + 34.0, x0, x1));
    }
    for (_, aid, rect) in &rows {
        if pointer.y < rect.center().y {
            return Some((gid.clone(), Some(aid.clone()), rect.top() - 2.0, x0, x1));
        }
    }
    let last = rows.last().unwrap().2;
    Some((gid.clone(), None, last.bottom() + 2.0, x0, x1))
}

/// Where dropping a dragged group would insert: the group to insert before
/// (`None` = append) and the insertion indicator line.
fn group_drop_target(
    pointer: egui::Pos2,
    group_frames: &[(String, egui::Rect)],
    clip: egui::Rect,
) -> Option<(Option<String>, f32, f32, f32)> {
    if group_frames.is_empty() || !clip.contains(pointer) {
        return None;
    }
    let x0 = group_frames.iter().map(|(_, r)| r.left()).fold(f32::INFINITY, f32::min);
    let x1 = group_frames.iter().map(|(_, r)| r.right()).fold(f32::NEG_INFINITY, f32::max);
    for (gid, rect) in group_frames {
        if pointer.y < rect.center().y {
            return Some((Some(gid.clone()), rect.top() - 3.0, x0, x1));
        }
    }
    let last = group_frames.last().unwrap().1;
    Some((None, last.bottom() + 3.0, x0, x1))
}

/// Where dropping a dragged command would insert: command index to insert
/// before (`None` = append) and the insertion indicator line.
fn command_drop_target(
    pointer: egui::Pos2,
    rows: &[(usize, egui::Rect)],
) -> Option<(Option<usize>, f32, f32, f32)> {
    if rows.is_empty() {
        return None;
    }
    let x0 = rows.iter().map(|(_, r)| r.left()).fold(f32::INFINITY, f32::min);
    let x1 = rows.iter().map(|(_, r)| r.right()).fold(f32::NEG_INFINITY, f32::max);
    for (ci, rect) in rows {
        if pointer.y < rect.center().y {
            return Some((Some(*ci), rect.top() - 2.0, x0, x1));
        }
    }
    let last = rows.last().unwrap().1;
    Some((None, last.bottom() + 2.0, x0, x1))
}

fn paint_drop_line(ctx: &egui::Context, clip: egui::Rect, x0: f32, x1: f32, y: f32) {
    let painter = ctx
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("pullpilot_dnd_indicator"),
        ))
        .with_clip_rect(clip);
    painter.line_segment(
        [egui::pos2(x0, y), egui::pos2(x1, y)],
        egui::Stroke::new(2.0, theme::PRIMARY),
    );
    painter.circle_filled(egui::pos2(x0, y), 3.0, theme::PRIMARY);
}

fn command_row(
    ui: &mut egui::Ui,
    cmd: &mut config::Command,
    ci: usize,
    inherited_dim: bool,
    gid: &str,
    aid: &str,
    cmd_ops: &mut Vec<(usize, CmdOp)>,
    focused_cmd: &mut Option<usize>,
    cmd_rows: &mut Vec<(usize, egui::Rect)>,
) -> bool {
    let mut mark_dirty = false;
    let dimmed = inherited_dim || !cmd.enabled;
    let row_left = ui.cursor().left();
    let row_top = ui.cursor().top();
    let row_width = ui.available_width();
    let row_rect = egui::Rect::from_min_size(
        egui::pos2(row_left, row_top),
        egui::vec2(row_width, ROW_HEIGHT),
    );
    let row_hovered = ui.rect_contains_pointer(row_rect);
    let te_id = egui::Id::new(("pullpilot_cmd_text", ci));
    let row_focused = ui.memory(|m| m.has_focus(te_id));
    let show_buttons = row_hovered || row_focused;
    fixed_row(ui, |ui| {
        ui.scope(|ui| {
            if dimmed {
                dim_row(ui);
            }
            drag_grip(
                ui,
                ("pullpilot_cmd_grip", ci),
                DragCommand { gid: gid.to_string(), aid: aid.to_string(), index: ci },
                true,
                if dimmed { theme::DIMMED_TEXT } else { theme::MUTED },
                "Drag to reorder commands",
            );
            let checkbox = ui
                .add(egui::Checkbox::without_text(&mut cmd.enabled))
                .on_hover_text(if inherited_dim && cmd.enabled {
                    "Skipped because the ssh line above it is disabled"
                } else {
                    "Run this command (unchecked = skipped when the action runs)"
                });
            if checkbox.changed() {
                mark_dirty = true;
            }
            let num_label = egui::RichText::new(format!("{:>2}", ci + 1))
                .monospace()
                .color(if dimmed { theme::DIMMED_NUM } else { theme::MUTED });
            ui.add_sized([28.0, ui.spacing().interact_size.y], egui::Label::new(num_label))
                .context_menu(|ui| {
                    if ui.button("Duplicate command").clicked() {
                        cmd_ops.push((ci, CmdOp::Dup));
                        ui.close_menu();
                    }
                    if ui.button("Delete command").clicked() {
                        cmd_ops.push((ci, CmdOp::Del));
                        ui.close_menu();
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                with_row_buttons(ui, show_buttons, |ui| {
                    if icon_button(ui, ph::TRASH, "Delete command") {
                        cmd_ops.push((ci, CmdOp::Del));
                    }
                    if icon_button(ui, ph::COPY, "Duplicate command (Ctrl+D)") {
                        cmd_ops.push((ci, CmdOp::Dup));
                    }
                });
                let mut te = egui::TextEdit::multiline(&mut cmd.text)
                    .id(te_id)
                    .desired_rows(1)
                    .desired_width(ui.available_width())
                    .font(egui::TextStyle::Monospace)
                    .hint_text("shell command");
                if dimmed {
                    te = te.text_color(theme::DIMMED_TEXT);
                }
                let te_resp = ui.add(te);
                if te_resp.has_focus() {
                    *focused_cmd = Some(ci);
                }
                if te_resp.changed() {
                    mark_dirty = true;
                }
                let _ = te_resp.context_menu(|ui| {
                    if ui.button("Duplicate command").clicked() {
                        cmd_ops.push((ci, CmdOp::Dup));
                        ui.close_menu();
                    }
                    if ui.button("Delete command").clicked() {
                        cmd_ops.push((ci, CmdOp::Del));
                        ui.close_menu();
                    }
                });
            });
        });
    });
    let rect = egui::Rect::from_min_size(
        egui::pos2(row_left, row_top),
        egui::vec2(row_width, ROW_HEIGHT),
    );
    cmd_rows.push((ci, rect));
    mark_dirty
}

#[derive(Clone, PartialEq)]
enum Tab {
    Actions,
    Settings,
}

enum Op {
    SelectAction(String, String),
    AddGroup,
    AddAction(String),
    DuplicateAction(String, String),
    MoveGroupBefore {
        gid: String,
        before_gid: Option<String>,
    },
    MoveActionBefore {
        from_gid: String,
        aid: String,
        to_gid: String,
        before_aid: Option<String>,
    },
    DeleteGroup(String),
    DeleteAction(String, String),
    Run(String, String),
}

#[derive(Clone)]
enum Confirm {
    DeleteGroup(String),
    DeleteAction(String, String),
}

struct RenameState {
    gid: String,
    buf: String,
    focus_pending: bool,
}

enum UndoKind {
    Group {
        index: usize,
        group: Group,
    },
    Action {
        gid: String,
        index: usize,
        action: Action,
    },
    Command {
        gid: String,
        aid: String,
        index: usize,
        command: config::Command,
    },
}

struct UndoNotice {
    message: String,
    kind: UndoKind,
    expires: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum CmdOp {
    Del,
    Up,
    Down,
    Dup,
}

struct PaletteState {
    query: String,
    selected: usize,
    focus_pending: bool,
}

struct PullPilotApp {
    config: config::Config,
    selected: Option<(String, String)>,
    tab: Tab,
    dirty: bool,
    dirty_since: Option<Instant>,
    status: Option<(String, bool)>,
    distros: Vec<String>,
    autostart_on: bool,
    confirm: Option<Confirm>,
    position_checked: bool,
    search: String,
    renaming: Option<RenameState>,
    undo: Option<UndoNotice>,
    palette: Option<PaletteState>,
    last_runs: runs::LastRuns,
    last_runs_poll: Instant,
}

impl PullPilotApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        theme::apply(ctx);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        ctx.set_fonts(fonts);

        let config = config::load_or_seed();
        let selected = config
            .groups
            .first()
            .and_then(|g| g.actions.first().map(|a| (g.id.clone(), a.id.clone())));
        let autostart_on = autostart::is_enabled();
        let distros = wsl::list_distros();
        Self {
            config,
            selected,
            tab: Tab::Actions,
            dirty: false,
            dirty_since: None,
            status: None,
            distros,
            autostart_on,
            confirm: None,
            position_checked: false,
            search: String::new(),
            renaming: None,
            undo: None,
            palette: None,
            last_runs: runs::load_reconciled(util::now_unix()),
            last_runs_poll: Instant::now(),
        }
    }

    /// On displays with scaling, Windows can place the window so its bottom ends up
    /// under the taskbar. Pull it back into the visible work area once, at startup.
    fn clamp_to_screen(&mut self, ctx: &egui::Context) {
        let vp = ctx.input(|i| i.viewport().clone());
        let (Some(outer), Some(mon)) = (vp.outer_rect, vp.monitor_size) else {
            return;
        };
        self.position_checked = true;
        let max_x = (mon.x - outer.width()).max(0.0);
        let max_y = (mon.y - outer.height() - 56.0).max(0.0);
        let x = outer.min.x.clamp(0.0, max_x);
        let y = outer.min.y.clamp(0.0, max_y);
        if (x - outer.min.x).abs() > 1.0 || (y - outer.min.y).abs() > 1.0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_since = Some(Instant::now());
    }

    fn save_now(&mut self) {
        match config::save(&self.config) {
            Ok(()) => {
                self.dirty = false;
                self.dirty_since = None;
            }
            Err(e) => {
                self.dirty = false;
                self.dirty_since = None;
                self.status = Some((format!("Could not save config: {e}"), true));
            }
        }
    }

    fn refresh_distros(&mut self) {
        self.distros = wsl::list_distros();
    }

    fn find_action(&self, gid: &str, aid: &str) -> Option<(&Group, &Action)> {
        let g = self.config.groups.iter().find(|g| g.id == gid)?;
        let a = g.actions.iter().find(|a| a.id == aid)?;
        Some((g, a))
    }

    fn first_action_selection(&self) -> Option<(String, String)> {
        self.config
            .groups
            .first()
            .and_then(|g| g.actions.first().map(|a| (g.id.clone(), a.id.clone())))
    }

    fn run_action(&mut self, gid: &str, aid: &str) {
        let Some((g, a)) = self.find_action(gid, aid) else {
            return;
        };
        let settings = self.config.settings.clone();
        let group = g.clone();
        let action = a.clone();
        match runner::run_action(&settings, &group, &action) {
            Ok(msg) => self.status = Some((msg, false)),
            Err(e) => self.status = Some((e, true)),
        }
        // Pick up the "running" record that run_action just wrote.
        self.last_runs = runs::load_reconciled(util::now_unix());
        self.last_runs_poll = Instant::now();
    }

    /// Global editor shortcuts: Ctrl+K opens (or refocuses) the action palette.
    fn global_shortcuts(&mut self, ctx: &egui::Context) {
        let palette_key =
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K));
        if palette_key && self.renaming.is_none() && self.confirm.is_none() {
            match &mut self.palette {
                Some(p) => p.focus_pending = true,
                None => {
                    self.palette = Some(PaletteState {
                        query: String::new(),
                        selected: 0,
                        focus_pending: true,
                    })
                }
            }
        }
    }

    /// Ctrl+K modal: search every action and run the highlighted one with Enter
    /// (or a click). Escape closes it; Up/Down move the selection.
    fn palette_window(&mut self, ctx: &egui::Context, ops: &mut Vec<Op>) {
        if self.palette.is_none() {
            return;
        }
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if esc {
            self.palette = None;
            return;
        }
        let down = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
        let up = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));

        let mut run: Option<(String, String)> = None;
        let mut moved = false;
        {
            let Some(p) = self.palette.as_mut() else {
                return;
            };
            let hits = palette_hits(&self.config.groups, &p.query);
            if hits.is_empty() {
                p.selected = 0;
            } else {
                if down {
                    p.selected = (p.selected + 1) % hits.len();
                    moved = true;
                }
                if up {
                    p.selected = (p.selected + hits.len() - 1) % hits.len();
                    moved = true;
                }
                if p.selected >= hits.len() {
                    p.selected = hits.len() - 1;
                }
                if enter {
                    if let Some(h) = hits.get(p.selected) {
                        run = Some((h.gid.clone(), h.aid.clone()));
                    }
                }
            }
            egui::Window::new("Run an action")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 90.0])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    ui.set_width(460.0);
                    let search_id = egui::Id::new("pullpilot_palette_search");
                    if p.focus_pending {
                        ui.memory_mut(|m| m.request_focus(search_id));
                        p.focus_pending = false;
                    }
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut p.query)
                            .id(search_id)
                            .desired_width(ui.available_width())
                            .hint_text("Search all actions and run one"),
                    );
                    if resp.changed() {
                        p.selected = 0;
                    }
                    ui.add_space(2.0);
                    ui.separator();
                    let hits = palette_hits(&self.config.groups, &p.query);
                    if p.selected >= hits.len() {
                        p.selected = hits.len().saturating_sub(1);
                    }
                    if hits.is_empty() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("No actions match.").color(theme::MUTED));
                    }
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (i, hit) in hits.iter().enumerate() {
                                let selected = i == p.selected;
                                let (row, _) =
                                    theme::selectable_row(ui, selected, |ui, text_color, _| {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&hit.action).color(text_color),
                                            )
                                            .selectable(false),
                                        );
                                        if hit.wsl {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new("· WSL")
                                                        .small()
                                                        .color(theme::MUTED),
                                                )
                                                .selectable(false),
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(&hit.group)
                                                            .small()
                                                            .color(theme::MUTED),
                                                    )
                                                    .selectable(false),
                                                );
                                            },
                                        );
                                    });
                                let row = row.on_hover_text(format!(
                                    "{} · {} — Enter runs it",
                                    hit.group, hit.action
                                ));
                                if moved && selected {
                                    row.scroll_to_me(Some(egui::Align::Center));
                                }
                                if row.clicked() {
                                    run = Some((hit.gid.clone(), hit.aid.clone()));
                                }
                            }
                        });
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("↑↓ move · Enter run · Esc close")
                            .small()
                            .color(theme::MUTED),
                    );
                });
        }
        if let Some((gid, aid)) = run {
            self.palette = None;
            ops.push(Op::SelectAction(gid.clone(), aid.clone()));
            ops.push(Op::Run(gid, aid));
        }
    }

    fn apply(&mut self, op: Op) {
        match op {
            Op::SelectAction(g, a) => {
                self.selected = Some((g, a));
                self.status = None;
            }
            Op::AddGroup => {
                let g = Group::new(format!("New group {}", self.config.groups.len() + 1));
                let gid = g.id.clone();
                self.config.groups.push(g);
                // select the new group's first action (if any) by starting the group's selection at none
                self.selected = self
                    .config
                    .groups
                    .iter()
                    .find(|x| x.id == gid)
                    .and_then(|x| x.actions.first().map(|a| (gid.clone(), a.id.clone())));
                self.tab = Tab::Actions;
                self.mark_dirty();
            }
            Op::AddAction(gid) => {
                let mut new_sel = None;
                if let Some(g) = self.config.groups.iter_mut().find(|g| g.id == gid) {
                    let a = Action::new(format!("New action {}", g.actions.len() + 1));
                    let aid = a.id.clone();
                    g.actions.push(a);
                    new_sel = Some((gid.clone(), aid));
                }
                if let Some(sel) = new_sel {
                    self.selected = Some(sel);
                    self.tab = Tab::Actions;
                    self.status = None;
                    self.mark_dirty();
                }
            }
            Op::DuplicateAction(gid, aid) => {
                if let Some(sel) = self.config.duplicate_action(&gid, &aid) {
                    self.selected = Some(sel);
                    self.tab = Tab::Actions;
                    self.status = None;
                    self.mark_dirty();
                }
            }
            Op::MoveGroupBefore { gid, before_gid } => {
                if self.config.move_group_before(&gid, before_gid.as_deref()) {
                    self.mark_dirty();
                }
            }
            Op::MoveActionBefore { from_gid, aid, to_gid, before_aid } => {
                let was_selected = self
                    .selected
                    .as_ref()
                    .map(|(g, a)| g == &from_gid && a == &aid)
                    .unwrap_or(false);
                if self
                    .config
                    .move_action_before(&from_gid, &aid, &to_gid, before_aid.as_deref())
                {
                    if was_selected {
                        self.selected = Some((to_gid, aid));
                    }
                    self.status = None;
                    self.mark_dirty();
                }
            }
            Op::DeleteGroup(gid) => self.confirm = Some(Confirm::DeleteGroup(gid)),
            Op::DeleteAction(g, a) => self.confirm = Some(Confirm::DeleteAction(g, a)),
            Op::Run(g, a) => {
                self.status = None;
                self.run_action(&g, &a);
            }
        }
    }

    fn confirm_window(&mut self, ctx: &egui::Context, c: Confirm) {
        let mut do_delete = false;
        let mut cancel = false;
        let text = match &c {
            Confirm::DeleteGroup(gid) => {
                let name = self
                    .config
                    .groups
                    .iter()
                    .find(|g| g.id == *gid)
                    .map(|g| g.name.clone())
                    .unwrap_or_default();
                format!("Delete the group \"{name}\" and all of its actions?")
            }
            Confirm::DeleteAction(gid, aid) => {
                let name = self
                    .find_action(gid, aid)
                    .map(|(_, a)| a.name.clone())
                    .unwrap_or_default();
                format!("Delete the action \"{name}\"?")
            }
        };
        egui::Window::new("Confirm delete")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(text);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!("{} Delete", ph::TRASH))
                                    .color(theme::DESTRUCTIVE),
                            ),
                        )
                        .clicked()
                    {
                        do_delete = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if cancel {
            self.confirm = None;
        }
        if do_delete {
            self.confirm = None;
            match c {
                Confirm::DeleteGroup(gid) => {
                    if self.renaming.as_ref().map(|r| r.gid == gid).unwrap_or(false) {
                        self.renaming = None;
                    }
                    if let Some((index, group)) = self.config.take_group(&gid) {
                        let name = group.name.clone();
                        if self.selected.as_ref().map(|(g, _)| g == &gid).unwrap_or(false) {
                            self.selected = self.first_action_selection();
                        }
                        self.set_undo(
                            format!("Group \"{name}\" deleted"),
                            UndoKind::Group { index, group },
                        );
                        self.mark_dirty();
                    }
                }
                Confirm::DeleteAction(gid, aid) => {
                    if let Some((index, action)) = self.config.take_action(&gid, &aid) {
                        let name = action.name.clone();
                        if self
                            .selected
                            .as_ref()
                            .map(|(g, a)| g == &gid && a == &aid)
                            .unwrap_or(false)
                        {
                            self.selected = self
                                .config
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.actions.first().map(|a| (gid.clone(), a.id.clone())));
                        }
                        self.set_undo(
                            format!("Action \"{name}\" deleted"),
                            UndoKind::Action { gid, index, action },
                        );
                        self.mark_dirty();
                    }
                }
            }
        }
    }

    fn set_undo(&mut self, message: impl Into<String>, kind: UndoKind) {
        self.undo = Some(UndoNotice {
            message: message.into(),
            kind,
            expires: Instant::now() + Duration::from_secs(UNDO_NOTICE_SECS),
        });
    }

    fn apply_undo(&mut self) {
        let Some(notice) = self.undo.take() else {
            return;
        };
        match notice.kind {
            UndoKind::Group { index, group } => {
                let gid = group.id.clone();
                let first = group.actions.first().map(|a| a.id.clone());
                self.config.insert_group(index, group);
                if let Some(aid) = first {
                    self.selected = Some((gid, aid));
                }
                self.tab = Tab::Actions;
                self.mark_dirty();
            }
            UndoKind::Action { gid, index, action } => {
                let aid = action.id.clone();
                if self.config.insert_action(&gid, index, action) {
                    self.selected = Some((gid, aid));
                    self.tab = Tab::Actions;
                    self.status = None;
                    self.mark_dirty();
                }
            }
            UndoKind::Command { gid, aid, index, command } => {
                if let Some(g) = self.config.groups.iter_mut().find(|g| g.id == gid) {
                    if let Some(a) = g.actions.iter_mut().find(|a| a.id == aid) {
                        a.insert_command(index, command);
                        self.selected = Some((gid, aid));
                        self.tab = Tab::Actions;
                        self.status = None;
                        self.mark_dirty();
                    }
                }
            }
        }
    }

    fn undo_notice(&mut self, ctx: &egui::Context) {
        let (message, remaining) = match &self.undo {
            Some(n) if Instant::now() < n.expires => (
                n.message.clone(),
                n.expires.saturating_duration_since(Instant::now()),
            ),
            Some(_) => {
                self.undo = None;
                return;
            }
            None => return,
        };
        // Repaint when the notice expires so it disappears without another input.
        ctx.request_repaint_after(remaining.min(Duration::from_millis(250)));
        let mut undo_clicked = false;
        egui::Area::new(egui::Id::new("pullpilot_undo_notice"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -56.0])
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .stroke(egui::Stroke::new(1.0, theme::PRIMARY))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(message);
                            if ui.button("Undo").clicked() {
                                undo_clicked = true;
                            }
                        });
                    });
            });
        if undo_clicked {
            self.apply_undo();
        }
    }

    // ------------------------------------------------------------------ projects

    fn projects_panel(&mut self, ui: &mut egui::Ui, ops: &mut Vec<Op>) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Groups").strong().size(16.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(format!("{} Group", ph::PLUS))
                    .on_hover_text("Add a new group")
                    .clicked()
                {
                    ops.push(Op::AddGroup);
                }
            });
        });
        ui.add_space(2.0);
        search_row(ui, &mut self.search);
        ui.separator();
        if self.config.groups.is_empty() {
            self.renaming = None;
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    "No groups yet. Click \"Add group\" to create one, then add actions and commands.",
                )
                .color(theme::MUTED),
            );
            return;
        }
        let query = self.search.trim().to_lowercase();
        let search_trim = self.search.trim().to_string();
        let visible = filter_groups(&self.config.groups, &query);
        let no_matches = !query.is_empty() && visible.iter().all(|v| v.is_none());
        let selected = self.selected.clone();
        let dnd_enabled = query.is_empty();
        let mut mark_dirty = false;
        let mut renaming = self.renaming.take();
        let ctx = ui.ctx().clone();
        let last_runs = self.last_runs.actions.clone();
        let runs_now = util::now_unix();

        // Alt+Up/Down reorders the selected action (crossing group boundaries at
        // the edges). Leave the keys alone when a text field owns the keyboard.
        let search_focused = ctx.memory(|m| m.has_focus(egui::Id::new("pullpilot_sidebar_search")));
        let command_focused = selected
            .as_ref()
            .and_then(|(g, a)| self.find_action(g, a))
            .map(|(_, action)| {
                action.commands.iter().enumerate().any(|(ci, _)| {
                    ctx.memory(|m| m.has_focus(egui::Id::new(("pullpilot_cmd_text", ci))))
                })
            })
            .unwrap_or(false);
        let keys_free = renaming.is_none() && !search_focused && !command_focused;
        let alt_up = keys_free
            && ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp));
        let alt_down = keys_free
            && ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown));
        let action_step: Option<isize> = if alt_up {
            Some(-1)
        } else if alt_down {
            Some(1)
        } else {
            None
        };

        let mut group_frames: Vec<(String, egui::Rect)> = Vec::new();
        let mut action_rows: Vec<(String, String, egui::Rect)> = Vec::new();
        let mut scroll_clip = ui.clip_rect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                scroll_clip = ui.clip_rect();
                if no_matches {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(format!("No actions match \"{search_trim}\"."))
                            .color(theme::MUTED),
                    );
                    return;
                }
                for gi in 0..self.config.groups.len() {
                    let Some(action_indices) = visible[gi].clone() else {
                        continue;
                    };
                    let group = &mut self.config.groups[gi];
                    let gid = group.id.clone();
                    let frame = theme::card(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let header_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(
                                ui.available_width(),
                                ui.spacing().interact_size.y.max(24.0) + 4.0,
                            ),
                        );
                        let header_hovered = ui.rect_contains_pointer(header_rect);
                        let is_renaming =
                            renaming.as_ref().map(|r| r.gid == gid).unwrap_or(false);
                        ui.horizontal(|ui| {
                            let _ = drag_grip(
                                ui,
                                ("pullpilot_group_grip", gid.clone()),
                                DragGroup { gid: gid.clone() },
                                dnd_enabled,
                                theme::MUTED,
                                "Drag to reorder groups",
                            );
                            let heading_resp = if is_renaming {
                                let mut commit = false;
                                let mut cancel = false;
                                let heading_resp = {
                                    let st = renaming.as_mut().unwrap();
                                    if st.focus_pending {
                                        ui.memory_mut(|m| {
                                            m.request_focus(egui::Id::new((
                                                "pullpilot_group_rename",
                                                gid.clone(),
                                            )))
                                        });
                                        st.focus_pending = false;
                                    }
                                    let width = (ui.available_width() - 40.0).max(80.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut st.buf)
                                            .id(egui::Id::new(("pullpilot_group_rename", gid.clone())))
                                            .font(egui::FontId::proportional(16.0))
                                            .desired_width(width),
                                    );
                                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                        cancel = true;
                                    } else if ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        || resp.lost_focus()
                                    {
                                        commit = true;
                                    }
                                    resp
                                };
                                if cancel {
                                    renaming = None;
                                } else if commit {
                                    let new_name = renaming
                                        .as_ref()
                                        .map(|r| r.buf.trim().to_string())
                                        .unwrap_or_default();
                                    let new_name = if new_name.is_empty() {
                                        "Untitled group".to_string()
                                    } else {
                                        new_name
                                    };
                                    if new_name != group.name {
                                        group.name = new_name;
                                        mark_dirty = true;
                                    }
                                    renaming = None;
                                }
                                heading_resp
                            } else {
                                let resp = ui
                                    .add(
                                        egui::Label::new(
                                            egui::RichText::new(&group.name).strong().size(16.0),
                                        )
                                        .selectable(false)
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text("Double-click to rename");
                                if resp.double_clicked() {
                                    renaming = Some(RenameState {
                                        gid: gid.clone(),
                                        buf: group.name.clone(),
                                        focus_pending: true,
                                    });
                                }
                                resp
                            };
                            let show_delete =
                                header_hovered || heading_resp.has_focus() || is_renaming;
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                with_row_buttons(ui, show_delete, |ui| {
                                    if icon_button(ui, ph::TRASH, "Delete group") {
                                        ops.push(Op::DeleteGroup(gid.clone()));
                                    }
                                });
                            });
                        });
                        if group.actions.is_empty() {
                            ui.label(
                                egui::RichText::new("No actions in this group yet.").small().color(theme::MUTED),
                            );
                        }
                        for ai in action_indices {
                            let action = &group.actions[ai];
                            let aid = action.id.clone();
                            let is_sel = selected
                                .as_ref()
                                .map(|(g, a)| g == &gid && a == &aid)
                                .unwrap_or(false);
                            let label = if action.name.trim().is_empty() {
                                "Untitled action".to_string()
                            } else {
                                action.name.clone()
                            };
                            let label = truncate_chars(&label, if last_runs.contains_key(&aid) { 14 } else { 30 });
                            let display = if action.wsl { format!("{label}  ·  WSL") } else { label };
                            let run_rec = last_runs.get(&aid).cloned();
                            let (row_resp, run_clicked) =
                                theme::selectable_row(ui, is_sel, |ui, text_color, hovered| {
                                    let _ = drag_grip(
                                        ui,
                                        ("pullpilot_action_grip", gid.clone(), aid.clone()),
                                        DragAction { from_gid: gid.clone(), aid: aid.clone() },
                                        dnd_enabled,
                                        theme::MUTED,
                                        "Drag to reorder or move to another group (Alt+Up/Down)",
                                    );
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(display).color(text_color))
                                            .selectable(false),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let clicked = with_row_buttons(ui, hovered, |ui| {
                                            icon_button(ui, ph::PLAY, "Run action (Ctrl+Enter)")
                                        });
                                        if let Some(rec) = &run_rec {
                                            let (short, _, tip, color) = run_status_display(rec, runs_now);
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(short).small().color(color),
                                                )
                                                .selectable(false),
                                            )
                                            .on_hover_text(tip);
                                        }
                                        clicked
                                    })
                                    .inner
                                });
                            let row_rect = row_resp.rect;
                            let resp = row_resp.on_hover_text("Right-click to duplicate or run");
                            if run_clicked {
                                ops.push(Op::SelectAction(gid.clone(), aid.clone()));
                                ops.push(Op::Run(gid.clone(), aid.clone()));
                            } else if resp.clicked() {
                                ops.push(Op::SelectAction(gid.clone(), aid.clone()));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Duplicate action").clicked() {
                                    ops.push(Op::DuplicateAction(gid.clone(), aid.clone()));
                                    ui.close_menu();
                                }
                                let font_id = egui::TextStyle::Button.resolve(ui.style());
                                let mut run_label = egui::text::LayoutJob::default();
                                run_label.append(
                                    "▶",
                                    0.0,
                                    egui::TextFormat {
                                        font_id: font_id.clone(),
                                        color: theme::PRIMARY,
                                        valign: egui::Align::Center,
                                        ..Default::default()
                                    },
                                );
                                run_label.append(
                                    "  Run action",
                                    0.0,
                                    egui::TextFormat {
                                        font_id,
                                        color: ui.visuals().text_color(),
                                        valign: egui::Align::Center,
                                        ..Default::default()
                                    },
                                );
                                if ui.button(run_label).clicked() {
                                    ops.push(Op::Run(gid.clone(), aid.clone()));
                                    ui.close_menu();
                                }
                            });
                            action_rows.push((gid.clone(), aid.clone(), row_rect));
                        }
                        ui.add_space(2.0);
                        if ui.button(format!("{} Add action", ph::PLUS)).clicked() {
                            ops.push(Op::AddAction(gid.clone()));
                        }
                    });
                    group_frames.push((gid.clone(), frame.response.rect));
                    ui.add_space(4.0);
                }
            });

        // Drag-and-drop reordering: paint where the dragged item will land and
        // commit the move on release.
        if dnd_enabled {
            if let Some(pointer) = ctx.input(|i| i.pointer.latest_pos()) {
                if scroll_clip.contains(pointer) {
                    if let Some(payload) = egui::DragAndDrop::payload::<DragAction>(&ctx) {
                        if let Some((to_gid, before_aid, y, x0, x1)) =
                            action_drop_target(pointer, &group_frames, &action_rows)
                        {
                            paint_drop_line(&ctx, scroll_clip, x0, x1, y);
                            if ctx.input(|i| i.pointer.any_released()) {
                                ops.push(Op::MoveActionBefore {
                                    from_gid: payload.from_gid.clone(),
                                    aid: payload.aid.clone(),
                                    to_gid,
                                    before_aid,
                                });
                            }
                        }
                    } else if let Some(payload) = egui::DragAndDrop::payload::<DragGroup>(&ctx) {
                        if let Some((before_gid, y, x0, x1)) =
                            group_drop_target(pointer, &group_frames, scroll_clip)
                        {
                            paint_drop_line(&ctx, scroll_clip, x0, x1, y);
                            if ctx.input(|i| i.pointer.any_released()) {
                                ops.push(Op::MoveGroupBefore {
                                    gid: payload.gid.clone(),
                                    before_gid,
                                });
                            }
                        }
                    }
                }
            }
        }

        if let Some(delta) = action_step {
            if let Some((gid, aid)) = selected.clone() {
                if let Some(new_sel) = self.config.move_action_step(&gid, &aid, delta) {
                    self.selected = Some(new_sel);
                    mark_dirty = true;
                }
            }
        }
        self.renaming = renaming;
        if mark_dirty {
            self.mark_dirty();
        }
        let _ = ops;
    }

    // ------------------------------------------------------------------ editor

    fn editor_panel(&mut self, ui: &mut egui::Ui, ops: &mut Vec<Op>) {
        let Some((gid, aid)) = self.selected.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(
                        "Select an action on the left, or create one with \"Add group\" and \"Add action\".",
                    )
                    .color(theme::MUTED),
                );
            });
            return;
        };
        let Some(gi) = self.config.groups.iter().position(|g| g.id == gid) else {
            self.selected = None;
            return;
        };
        let Some(ai) = self.config.groups[gi].actions.iter().position(|a| a.id == aid) else {
            self.selected = None;
            return;
        };
        let can_run_selected =
            !runner::clean_commands(&self.config.groups[gi].actions[ai]).is_empty();
        let ctrl_enter = if self.palette.is_none()
            && self.renaming.is_none()
            && self.confirm.is_none()
        {
            ui.ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
        } else {
            false
        };
        if ctrl_enter && can_run_selected {
            ops.push(Op::Run(gid.clone(), aid.clone()));
        }

        let group_name = self.config.groups[gi].name.clone();
        let distros = self.distros.clone();
        let default_distro = self.config.settings.default_wsl_distro.clone();
        let count = self.config.groups[gi].actions[ai]
            .commands
            .iter()
            .filter(|c| c.enabled && !c.text.trim().is_empty())
            .count();
        let wsl_on = self.config.groups[gi].actions[ai].wsl;
        let status = self.status.clone();
        let run_rec = self.last_runs.actions.get(&aid).cloned();
        let runs_now = util::now_unix();
        let mut run_clicked = false;
        let mut mark_dirty = false;

        egui::TopBottomPanel::bottom("run_bar")
            .frame(theme::background_panel(&ui.style()))
            .show_separator_line(true)
            .show_inside(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let font_id = egui::TextStyle::Button.resolve(ui.style());
                    let mut label = egui::text::LayoutJob::default();
                    label.append(
                        "▶",
                        0.0,
                        egui::TextFormat {
                            font_id: font_id.clone(),
                            color: theme::ON_PRIMARY,
                            valign: egui::Align::Center,
                            ..Default::default()
                        },
                    );
                    label.append(
                        "  Run action",
                        0.0,
                        egui::TextFormat {
                            font_id,
                            color: theme::ON_PRIMARY,
                            valign: egui::Align::Center,
                            ..Default::default()
                        },
                    );
                    let btn = egui::Button::new(label).min_size(egui::vec2(160.0, 34.0));
                    let run_resp = ui
                        .scope(|ui| {
                            let v = ui.visuals_mut();
                            v.widgets.inactive.weak_bg_fill = theme::PRIMARY;
                            v.widgets.inactive.bg_stroke = egui::Stroke::NONE;
                            v.widgets.hovered.weak_bg_fill = theme::PRIMARY_HOVER;
                            v.widgets.hovered.bg_stroke = egui::Stroke::NONE;
                            v.widgets.active.weak_bg_fill = theme::PRIMARY_PRESSED;
                            v.widgets.active.bg_stroke = egui::Stroke::new(1.0, theme::ACTIVE);
                            v.widgets.open.weak_bg_fill = theme::PRIMARY;
                            ui.add_enabled(count > 0, btn)
                        })
                        .inner;
                    if run_resp
                        .on_hover_text("Open Windows Terminal and run the commands in order (Ctrl+Enter)")
                        .clicked()
                    {
                        run_clicked = true;
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "{} command{} · {}",
                            count,
                            if count == 1 { "" } else { "s" },
                            if wsl_on { "WSL (bash script)" } else { "local (PowerShell script)" }
                        ))
                        .small()
                        .color(theme::MUTED),
                    );
                    if let Some(rec) = &run_rec {
                        let (_, full, tip, color) = run_status_display(rec, runs_now);
                        ui.add(egui::Label::new(egui::RichText::new(full).small().color(color)))
                            .on_hover_text(tip);
                    }
                    if let Some((msg, is_err)) = &status {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Truncate to the remaining width so the launch
                            // message never overlaps the last-run label.
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(msg)
                                        .small()
                                        .color(if *is_err { theme::DESTRUCTIVE } else { theme::ACTIVE }),
                                )
                                .truncate(),
                            );
                        });
                    }
                });
                ui.add_space(6.0);
            });
        if run_clicked {
            ops.push(Op::Run(gid.clone(), aid.clone()));
            self.status = None;
        }

        let action = &mut self.config.groups[gi].actions[ai];
        let ctrl_d = ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D));
        let alt_up = ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp));
        let alt_down = ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown));
        let mut deleted_cmd: Option<(usize, config::Command)> = None;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let list_clip = ui.clip_rect();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Group:").color(theme::MUTED));
                    ui.label(egui::RichText::new(&group_name).strong());
                });
                ui.add_space(4.0);
                fixed_row(ui, |ui| {
                    ui.label(egui::RichText::new("Action name").color(theme::MUTED));
                    if ui
                        .add(egui::TextEdit::singleline(&mut action.name).desired_width(340.0))
                        .changed()
                    {
                        mark_dirty = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let menu = egui::menu::menu_custom_button(
                            ui,
                            egui::Button::new(ph::DOTS_THREE).small().min_size(egui::vec2(
                                0.0,
                                ui.spacing().interact_size.y * 1.25,
                            )),
                            |ui| {
                                if ui
                                    .button(format!("{} Duplicate action", ph::COPY))
                                    .on_hover_text(
                                        "Copy this action with all its commands and settings (name gets \" (copy)\")",
                                    )
                                    .clicked()
                                {
                                    ops.push(Op::DuplicateAction(gid.clone(), aid.clone()));
                                    ui.close_menu();
                                }
                                if ui
                                    .button(
                                        egui::RichText::new(format!("{} Delete action", ph::TRASH))
                                            .color(theme::DESTRUCTIVE),
                                    )
                                    .on_hover_text("Delete this action (asks for confirmation)")
                                    .clicked()
                                {
                                    ops.push(Op::DeleteAction(gid.clone(), aid.clone()));
                                    ui.close_menu();
                                }
                            },
                        );
                        menu.response.on_hover_text("More actions");
                    });
                });

                ui.add_space(8.0);
                let options_id = egui::Id::new(("pullpilot_action_options_open", aid.as_str()));
                let mut options_open =
                    ui.data_mut(|d| *d.get_temp_mut_or_default::<bool>(options_id));
                fixed_row(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let toggle = if options_open { "Done" } else { "Edit" };
                        if ui
                            .add(
                                egui::Button::new(toggle)
                                    .small()
                                    .min_size(egui::vec2(
                                        0.0,
                                        ui.spacing().interact_size.y * 1.25,
                                    )),
                            )
                            .on_hover_text(if options_open {
                                "Hide the action options"
                            } else {
                                "Edit how this action runs"
                            })
                            .clicked()
                        {
                            options_open = !options_open;
                        }
                        let remaining = ui.available_width();
                        ui.allocate_ui_with_layout(
                            egui::vec2(remaining, ui.available_height()),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(action_options_summary(
                                            action,
                                            &default_distro,
                                        ))
                                        .color(theme::MUTED),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                    });
                });
                ui.data_mut(|d| d.insert_temp(options_id, options_open));
                if options_open {
                    ui.add_space(4.0);
                    fixed_row(ui, |ui| {
                        option_label(ui, "Run in WSL");
                        if ui
                            .add(egui::Checkbox::without_text(&mut action.wsl))
                            .on_hover_text(
                                "Run this action's commands in WSL (bash) instead of Windows PowerShell",
                            )
                            .changed()
                        {
                            mark_dirty = true;
                        }
                    });
                    if action.wsl {
                        fixed_row(ui, |ui| {
                            option_label(ui, "Distro");
                            let current =
                                action.wsl_distro.clone().filter(|d| !d.trim().is_empty());
                            let shown = current
                                .clone()
                                .unwrap_or_else(|| format!("Default ({default_distro})"));
                            egui::ComboBox::from_id_salt(format!("distro_{}", action.id))
                                .selected_text(shown)
                                .width(230.0)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(
                                            current.is_none(),
                                            format!("Default ({default_distro})"),
                                        )
                                        .clicked()
                                    {
                                        action.wsl_distro = None;
                                        mark_dirty = true;
                                    }
                                    let mut listed = distros.clone();
                                    if let Some(c) = &current {
                                        if !listed.contains(c) {
                                            listed.push(c.clone());
                                        }
                                    }
                                    for d in listed {
                                        let sel = current.as_deref() == Some(d.as_str());
                                        if ui.selectable_label(sel, &d).clicked() {
                                            action.wsl_distro = Some(d.clone());
                                            mark_dirty = true;
                                        }
                                    }
                                });
                        });
                        fixed_row(ui, |ui| {
                            option_label(ui, "");
                            ui.label(
                                egui::RichText::new(
                                    "Commands are written to a bash script and launched through the WSL template (see Settings).",
                                )
                                .small()
                                .color(theme::MUTED),
                            );
                        });
                    }
                    fixed_row(ui, |ui| {
                        option_label(ui, "Local directory");
                        let mut cwd = action.cwd.clone().unwrap_or_default();
                        let hint = if action.wsl {
                            "optional, e.g. ~/repos/my-app"
                        } else {
                            "optional, e.g. C:\\repos\\my-app"
                        };
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut cwd)
                                    .desired_width(430.0)
                                    .hint_text(hint),
                            )
                            .changed()
                        {
                            action.cwd = if cwd.trim().is_empty() { None } else { Some(cwd) };
                            mark_dirty = true;
                        }
                    });
                    fixed_row(ui, |ui| {
                        option_label(ui, "Stop on first error");
                        if ui
                            .add(egui::Checkbox::without_text(&mut action.stop_on_error))
                            .on_hover_text(
                                "Stop at the first command that exits with an error instead of running the rest",
                            )
                            .changed()
                        {
                            mark_dirty = true;
                        }
                    });
                    fixed_row(ui, |ui| {
                        option_label(ui, "Keep terminal tab open");
                        if ui
                            .add(egui::Checkbox::without_text(&mut action.keep_open))
                            .on_hover_text("Keep the Windows Terminal tab open when the action finishes")
                            .changed()
                        {
                            mark_dirty = true;
                        }
                    });
                }

                ui.add_space(12.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Commands").strong().size(15.0));
                    ui.label(
                        egui::RichText::new("run top to bottom; a bare ssh host line runs the lines below it on that host")
                            .small()
                            .color(theme::MUTED),
                    );
                });
                ui.add_space(4.0);
                if action.commands.is_empty() {
                    ui.label(
                        egui::RichText::new("No commands yet — add at least one below.")
                            .color(theme::MUTED),
                    );
                }
                // Enter adds a row below the caret and multi-line paste creates
                // one row per line; intercept both before the TextEdit sees them.
                if let Some(ci) = focused_command_index(ui.ctx(), action.commands.len()) {
                    let (dirty, focus) = handle_command_field_edits(ui, action, ci);
                    if dirty {
                        mark_dirty = true;
                    }
                    if let Some((row, col)) = focus {
                        focus_command_field(ui.ctx(), row, col);
                    }
                }
                let plan = runner::display_plan(&action.commands);
                let mut cmd_ops: Vec<(usize, CmdOp)> = Vec::new();
                let mut focused_cmd: Option<usize> = None;
                let mut cmd_rows: Vec<(usize, egui::Rect)> = Vec::new();
                for item in plan {
                    match item {
                        runner::DisplayItem::Local(ci) => {
                            if command_row(
                                ui,
                                &mut action.commands[ci],
                                ci,
                                false,
                                &gid,
                                &aid,
                                &mut cmd_ops,
                                &mut focused_cmd,
                                &mut cmd_rows,
                            ) {
                                mark_dirty = true;
                            }
                        }
                        runner::DisplayItem::SshBlock { ssh, host, commands } => {
                            let ssh_on = action.commands[ssh].enabled;
                            ui.add_space(2.0);
                            theme::card(ui.style()).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let header = ui.label(
                                    egui::RichText::new(runner::ssh_block_header(&host))
                                        .strong()
                                        .color(if ssh_on { theme::PRIMARY } else { theme::DIMMED_TEXT }),
                                );
                                if ssh_on {
                                    header.on_hover_text(
                                        "The lines below run on this host in one SSH session",
                                    );
                                } else {
                                    header.on_hover_text(
                                        "This ssh line is disabled, so its commands are skipped",
                                    );
                                }
                                if command_row(
                                    ui,
                                    &mut action.commands[ssh],
                                    ssh,
                                    false,
                                    &gid,
                                    &aid,
                                    &mut cmd_ops,
                                    &mut focused_cmd,
                                    &mut cmd_rows,
                                ) {
                                    mark_dirty = true;
                                }
                                ui.indent(format!("ssh_block_{ssh}"), |ui| {
                                    for ci in commands {
                                        if command_row(
                                            ui,
                                            &mut action.commands[ci],
                                            ci,
                                            !ssh_on,
                                            &gid,
                                            &aid,
                                            &mut cmd_ops,
                                            &mut focused_cmd,
                                            &mut cmd_rows,
                                        ) {
                                            mark_dirty = true;
                                        }
                                    }
                                });
                            });
                            ui.add_space(2.0);
                        }
                    }
                }
                if ctrl_d {
                    if let Some(ci) = focused_cmd {
                        cmd_ops.push((ci, CmdOp::Dup));
                    }
                }
                if alt_up {
                    if let Some(ci) = focused_cmd {
                        cmd_ops.push((ci, CmdOp::Up));
                    }
                }
                if alt_down {
                    if let Some(ci) = focused_cmd {
                        cmd_ops.push((ci, CmdOp::Down));
                    }
                }
                // Drag-and-drop reorder within the command list.
                let dctx = ui.ctx().clone();
                if let (Some(pointer), Some(payload)) = (
                    dctx.input(|i| i.pointer.latest_pos()),
                    egui::DragAndDrop::payload::<DragCommand>(&dctx),
                ) {
                    if payload.gid == gid && payload.aid == aid && list_clip.contains(pointer) {
                        if let Some((before, y, x0, x1)) =
                            command_drop_target(pointer, &cmd_rows)
                        {
                            paint_drop_line(&dctx, list_clip, x0, x1, y);
                            if dctx.input(|i| i.pointer.any_released()) {
                                if action.move_command_before(payload.index, before) {
                                    mark_dirty = true;
                                }
                            }
                        }
                    }
                }
                for (ci, op) in cmd_ops {
                    match op {
                        CmdOp::Del => {
                            if let Some(cmd) = action.remove_command(ci) {
                                deleted_cmd = Some((ci, cmd));
                                mark_dirty = true;
                            }
                        }
                        CmdOp::Up => {
                            if action.move_command_step(ci, -1) {
                                mark_dirty = true;
                            }
                        }
                        CmdOp::Down => {
                            if action.move_command_step(ci, 1) {
                                mark_dirty = true;
                            }
                        }
                        CmdOp::Dup => {
                            if action.duplicate_command(ci) {
                                mark_dirty = true;
                            }
                        }
                    }
                }
                ui.add_space(2.0);
                if ui.button(format!("{} Add command", ph::PLUS)).clicked() {
                    action.commands.push(config::Command::new(""));
                    mark_dirty = true;
                }
                ui.add_space(12.0);
            });

        if let Some((index, cmd)) = deleted_cmd {
            let label = truncate_chars(cmd.text.trim(), 30);
            let msg = if label.is_empty() {
                "Command deleted".to_string()
            } else {
                format!("Command \"{label}\" deleted")
            };
            self.set_undo(
                msg,
                UndoKind::Command { gid: gid.clone(), aid: aid.clone(), index, command: cmd },
            );
        }
        if mark_dirty {
            self.mark_dirty();
        }
    }

    // ------------------------------------------------------------------ settings

    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        let mut mark_dirty = false;
        ui.add_space(10.0);
        ui.heading("Settings");
        ui.add_space(8.0);

        theme::card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Startup").strong());
            ui.add_space(2.0);
            let mut on = self.autostart_on;
            if ui
                .checkbox(&mut on, "Start PullPilot automatically when I sign in")
                .changed()
            {
                match autostart::set_enabled(on) {
                    Ok(()) => {
                        self.autostart_on = autostart::is_enabled();
                        self.status = Some((
                            if self.autostart_on {
                                "Autostart enabled".to_string()
                            } else {
                                "Autostart disabled".to_string()
                            },
                            false,
                        ));
                    }
                    Err(e) => self.status = Some((e, true)),
                }
            }
            ui.label(
                egui::RichText::new(
                    "Per-user entry under HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run — no admin rights needed.",
                )
                .small()
                .color(theme::MUTED),
            );
        });
        ui.add_space(8.0);

        theme::card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Windows Terminal").strong());
            ui.add_space(2.0);
            let mode = &mut self.config.settings.wt_window_mode;
            if ui
                .radio_value(mode, WtWindowMode::New, "Open a new window for every action   (wt -w new)")
                .changed()
            {
                mark_dirty = true;
            }
            if ui
                .radio_value(
                    mode,
                    WtWindowMode::Reuse,
                    "Reuse the last used window as a new tab   (wt -w 0)",
                )
                .changed()
            {
                mark_dirty = true;
            }
            ui.label(
                egui::RichText::new(
                    "If Windows Terminal (wt.exe) is not installed, actions fall back to a plain console window.",
                )
                .small()
                .color(theme::MUTED),
            );
        });
        ui.add_space(8.0);

        theme::card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("WSL").strong());
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label("Default distro");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.config.settings.default_wsl_distro)
                            .desired_width(160.0),
                    )
                    .changed()
                {
                    mark_dirty = true;
                }
                if ui.button("Refresh list").clicked() {
                    self.refresh_distros();
                }
                let chosen = self.config.settings.default_wsl_distro.clone();
                let distros = self.distros.clone();
                egui::ComboBox::from_id_salt("default_distro_pick")
                    .selected_text(if chosen.trim().is_empty() {
                        "(none)".to_string()
                    } else {
                        chosen.clone()
                    })
                    .show_ui(ui, |ui| {
                        for d in distros {
                            let sel = self.config.settings.default_wsl_distro == d;
                            if ui.selectable_label(sel, &d).clicked() {
                                self.config.settings.default_wsl_distro = d;
                                mark_dirty = true;
                            }
                        }
                    });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("WSL template");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.config.settings.wsl_template)
                            .desired_width(520.0)
                            .font(egui::TextStyle::Monospace),
                    )
                    .changed()
                {
                    mark_dirty = true;
                }
                if ui.button("Reset").clicked() {
                    self.config.settings.wsl_template = config::DEFAULT_WSL_TEMPLATE.to_string();
                    mark_dirty = true;
                }
            });
            ui.label(
                egui::RichText::new(
                    "Used for actions with \"Run in WSL\" enabled. {distro} = distro name, {script} = path of the generated bash script inside WSL (e.g. /mnt/c/.../run-….sh).",
                )
                .small()
                .color(theme::MUTED),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Delete generated run scripts after");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.config.settings.keep_run_scripts_days)
                            .range(1..=90)
                            .suffix(" days"),
                    )
                    .changed()
                {
                    mark_dirty = true;
                }
            });
        });
        ui.add_space(8.0);

        theme::card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Files").strong());
            ui.add_space(2.0);
            let cpath = config::config_path();
            let ddir = paths::data_dir();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Config:").color(theme::MUTED));
                ui.label(egui::RichText::new(cpath.display().to_string()).monospace().small());
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Run scripts & log:").color(theme::MUTED));
                ui.label(egui::RichText::new(ddir.display().to_string()).monospace().small());
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Open config folder").clicked() {
                    open_in_explorer(&cpath, true);
                }
                if ui.button("Open data folder").clicked() {
                    open_in_explorer(&ddir, false);
                }
            });
        });
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(format!(
                "PullPilot v{} — a tiny tray deployer for local, WSL and SSH actions.",
                env!("CARGO_PKG_VERSION")
            ))
            .small()
            .color(theme::MUTED),
        );
        if mark_dirty {
            self.mark_dirty();
        }
    }
}

impl eframe::App for PullPilotApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty {
            self.save_now();
        }
        if !self.position_checked {
            self.clamp_to_screen(ctx);
        }
        // Refresh last-run status: result files are written by the terminal
        // scripts, so poll them a few times a second while the editor is open.
        if self.last_runs_poll.elapsed() >= Duration::from_millis(700) {
            self.last_runs = runs::load_reconciled(util::now_unix());
            self.last_runs_poll = Instant::now();
        }

        let mut ops: Vec<Op> = Vec::new();
        self.global_shortcuts(ctx);

        egui::TopBottomPanel::top("top")
            .frame(theme::background_panel(&ctx.style()))
            .show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(theme::Tab::new("Actions", self.tab == Tab::Actions)).clicked() {
                    self.tab = Tab::Actions;
                }
                if ui.add(theme::Tab::new("Settings", self.tab == Tab::Settings)).clicked() {
                    self.tab = Tab::Settings;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.dirty {
                        ui.label(egui::RichText::new("saving…").color(theme::MUTED));
                    } else {
                        ui.label(egui::RichText::new("all changes saved").color(theme::MUTED));
                    }
                });
            });
            ui.add_space(4.0);
        });

        match self.tab {
            Tab::Actions => {
                egui::SidePanel::left("projects")
                    .frame(theme::background_panel(&ctx.style()))
                    .show_separator_line(true)
                    .resizable(true)
                    .default_width(320.0)
                    .min_width(250.0)
                    .max_width(520.0)
                    .show(ctx, |ui| {
                        self.projects_panel(ui, &mut ops);
                    });
                egui::CentralPanel::default().show(ctx, |ui| {
                    self.editor_panel(ui, &mut ops);
                });
            }
            Tab::Settings => {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.settings_panel(ui));
                });
            }
        }

        if self.palette.is_some() {
            self.palette_window(ctx, &mut ops);
        }

        if let Some(c) = self.confirm.clone() {
            self.confirm_window(ctx, c);
        }

        for op in ops {
            self.apply(op);
        }

        self.undo_notice(ctx);

        if self.dirty {
            let due = self
                .dirty_since
                .map(|t| t.elapsed() >= Duration::from_millis(450))
                .unwrap_or(true);
            if due {
                self.save_now();
            }
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        ctx.request_repaint_after(Duration::from_millis(700));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_filter_matches_group_action_and_command() {
        let groups = config::seed_groups();
        // empty query: everything visible
        let all = filter_groups(&groups, "");
        assert_eq!(all, vec![Some(vec![0, 1]), Some(vec![0])]);
        // action name / command text: "pull" hits Pull in group 1 and the git pull
        // command of Server Update in group 2
        let v = filter_groups(&groups, "pull");
        assert_eq!(v[0], Some(vec![0]));
        assert_eq!(v[1], Some(vec![0]));
        // action name only
        let v = filter_groups(&groups, "server update");
        assert_eq!(v[0], None);
        assert_eq!(v[1], Some(vec![0]));
        // group name: both actions of that group
        let v = filter_groups(&groups, "example server");
        assert_eq!(v[0], None);
        assert_eq!(v[1], Some(vec![0]));
        // command text only
        let v = filter_groups(&groups, "git log");
        assert_eq!(v[0], Some(vec![0]));
        assert_eq!(v[1], None);
        // no match anywhere
        let v = filter_groups(&groups, "zzz-nothing");
        assert!(v.iter().all(|x| x.is_none()));
    }

    #[test]
    fn search_row_keeps_panel_width_stable_while_typing() {
        let ctx = egui::Context::default();
        let mut search = String::new();
        let mut widths = Vec::new();
        let mut heights_used = Vec::new();
        for frame in 0..8 {
            if frame == 3 {
                search.push_str("pull");
            }
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1000.0, 700.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                let resp = egui::SidePanel::left("search-row-test")
                    .resizable(true)
                    .default_width(320.0)
                    .min_width(250.0)
                    .max_width(520.0)
                    .show(ctx, |ui| {
                        let top = ui.cursor().top();
                        search_row(ui, &mut search);
                        let used = ui.cursor().top() - top;
                        heights_used.push(used);
                        // Content after the row must sit right below it, not be
                        // pushed to the bottom of the panel.
                        ui.separator();
                    });
                widths.push(resp.response.rect.width());
            });
        }
        assert!((widths[0] - 320.0).abs() < 2.0, "widths: {widths:?}");
        for w in &widths {
            assert!(
                (w - widths[0]).abs() < 0.5,
                "panel width changed while typing: {widths:?}"
            );
        }
        for h in &heights_used {
            assert!(
                *h > 16.0 && *h < 80.0,
                "search row must be one line high, got {heights_used:?}"
            );
        }
    }

    #[test]
    fn search_box_keeps_focus_when_clear_button_appears() {
        let ctx = egui::Context::default();
        let mut search = String::new();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let draw = |ctx: &egui::Context, search: &mut String| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::SidePanel::left("search-focus-test").show(ctx, |ui| {
                        search_row(ui, search);
                    });
                },
            );
        };
        // First frame creates the widgets; then focus the search box like a click.
        draw(&ctx, &mut search);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("pullpilot_sidebar_search")));
        for ch in ["p", "u", "l", "l"] {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Text(ch.to_owned())],
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::SidePanel::left("search-focus-test").show(ctx, |ui| {
                    search_row(ui, &mut search);
                });
            });
        }
        assert_eq!(search, "pull");
    }

    #[test]
    fn drop_targets_use_row_midpoints() {
        let frame = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(300.0, 200.0));
        let frames = vec![("g1".to_string(), frame)];
        let rows = vec![
            (
                "g1".to_string(),
                "a1".to_string(),
                egui::Rect::from_min_max(egui::pos2(10.0, 30.0), egui::pos2(290.0, 50.0)),
            ),
            (
                "g1".to_string(),
                "a2".to_string(),
                egui::Rect::from_min_max(egui::pos2(10.0, 56.0), egui::pos2(290.0, 76.0)),
            ),
        ];
        // above the first row's centre -> insert before a1
        let (gid, before, y, _, _) =
            action_drop_target(egui::pos2(100.0, 35.0), &frames, &rows).unwrap();
        assert_eq!(gid, "g1");
        assert_eq!(before.as_deref(), Some("a1"));
        assert!(y < 30.0);
        // between the rows -> insert before a2
        let (_, before, ..) = action_drop_target(egui::pos2(100.0, 52.0), &frames, &rows).unwrap();
        assert_eq!(before.as_deref(), Some("a2"));
        // below the last row -> append
        let (_, before, ..) = action_drop_target(egui::pos2(100.0, 90.0), &frames, &rows).unwrap();
        assert_eq!(before, None);
        // outside any group -> no target
        assert!(action_drop_target(egui::pos2(400.0, 40.0), &frames, &rows).is_none());

        // group drop target
        let clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(300.0, 600.0));
        let (before, ..) = group_drop_target(egui::pos2(100.0, 10.0), &frames, clip).unwrap();
        assert_eq!(before.as_deref(), Some("g1"));
        let (before, ..) = group_drop_target(egui::pos2(100.0, 300.0), &frames, clip).unwrap();
        assert_eq!(before, None);
        let small_clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(300.0, 100.0));
        assert!(group_drop_target(egui::pos2(100.0, 300.0), &frames, small_clip).is_none());

        // command drop target
        let cmd_rows = vec![
            (0usize, egui::Rect::from_min_max(egui::pos2(0.0, 10.0), egui::pos2(400.0, 30.0))),
            (1usize, egui::Rect::from_min_max(egui::pos2(0.0, 40.0), egui::pos2(400.0, 60.0))),
        ];
        let (before, ..) = command_drop_target(egui::pos2(50.0, 15.0), &cmd_rows).unwrap();
        assert_eq!(before, Some(0));
        let (before, ..) = command_drop_target(egui::pos2(50.0, 35.0), &cmd_rows).unwrap();
        assert_eq!(before, Some(1));
        let (before, ..) = command_drop_target(egui::pos2(50.0, 70.0), &cmd_rows).unwrap();
        assert_eq!(before, None);
        assert!(command_drop_target(egui::pos2(50.0, 70.0), &[]).is_none());
    }

    #[test]
    fn hidden_row_buttons_do_not_shift_the_row() {
        let mut dims = Vec::new();
        for visible in [true, false] {
            let ctx = egui::Context::default();
            let screen =
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
            let mut dim = None;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let row = ui.horizontal(|ui| {
                            with_row_buttons(ui, visible, |ui| {
                                let _ = ui.add(egui::Button::new(ph::COPY).small());
                                let _ = ui.add(egui::Button::new(ph::TRASH).small());
                            });
                        });
                        dim = Some((row.response.rect.width(), row.response.rect.height()));
                    });
                },
            );
            dims.push(dim.unwrap());
        }
        assert!(dims[0].0 > 0.0);
        assert!((dims[0].0 - dims[1].0).abs() < 0.01, "{dims:?}");
        assert!((dims[0].1 - dims[1].1).abs() < 0.01, "{dims:?}");
    }

    fn test_app() -> PullPilotApp {
        let config = config::Config::default();
        let selected = Some((
            config.groups[0].id.clone(),
            config.groups[0].actions[0].id.clone(),
        ));
        PullPilotApp {
            config,
            selected,
            tab: Tab::Actions,
            dirty: false,
            dirty_since: None,
            status: None,
            distros: Vec::new(),
            autostart_on: false,
            confirm: None,
            position_checked: true,
            search: String::new(),
            renaming: None,
            undo: None,
            palette: None,
            last_runs: runs::LastRuns::default(),
            last_runs_poll: Instant::now(),
        }
    }

    #[test]
    fn run_status_display_covers_running_succeeded_and_failed() {
        let rec = |status, exit_code, started_at, finished_at| runs::RunRecord {
            run_id: "r".into(),
            started_at,
            finished_at,
            status,
            exit_code,
        };
        let now = 1_800_000_000u64;
        let (short, full, tip, color) = run_status_display(
            &rec(runs::RunStatus::Succeeded, Some(0), 1_799_999_000, Some(1_799_999_060)),
            now,
        );
        assert!(short.ends_with(" ok"), "{short}");
        assert!(full.contains("succeeded"), "{full}");
        assert!(tip.contains("exit 0"), "{tip}");
        assert_eq!(color, theme::SUCCESS);

        let (short, full, tip, color) = run_status_display(
            &rec(runs::RunStatus::Failed, Some(3), 1_799_999_000, Some(1_799_999_060)),
            now,
        );
        assert!(short.ends_with(" failed"), "{short}");
        assert!(full.contains("failed (exit 3)"), "{full}");
        assert!(tip.contains("exit 3"), "{tip}");
        assert_eq!(color, theme::DESTRUCTIVE);

        let (short, full, _, color) =
            run_status_display(&rec(runs::RunStatus::Running, None, 1_799_999_000, None), now);
        assert_eq!(short, "running");
        assert!(full.starts_with("Running since "), "{full}");
        assert_eq!(color, theme::ACTIVE);
    }

    #[test]
    fn undo_restores_deleted_group_action_and_command() {
        // group
        let mut app = test_app();
        let gid = app.config.groups[0].id.clone();
        let first_action = app.config.groups[0].actions[0].id.clone();
        let (index, group) = app.config.take_group(&gid).unwrap();
        app.set_undo("Group deleted", UndoKind::Group { index, group });
        assert_eq!(app.config.groups.len(), 1);
        app.apply_undo();
        assert_eq!(app.config.groups.len(), 2);
        assert_eq!(app.config.groups[0].id, gid);
        assert_eq!(app.selected, Some((gid.clone(), first_action)));

        // action
        let mut app = test_app();
        let aid = app.config.groups[0].actions[0].id.clone();
        let (index, action) = app.config.take_action(&gid, &aid).unwrap();
        app.set_undo("Action deleted", UndoKind::Action { gid: gid.clone(), index, action });
        assert_eq!(app.config.groups[0].actions.len(), 1);
        app.apply_undo();
        assert_eq!(app.config.groups[0].actions.len(), 2);
        assert_eq!(app.config.groups[0].actions[0].id, aid);
        assert_eq!(app.selected, Some((gid.clone(), aid.clone())));

        // command
        let cmd = app.config.groups[0].actions[0].remove_command(0).unwrap();
        let text = cmd.text.clone();
        app.set_undo(
            "Command deleted",
            UndoKind::Command { gid: gid.clone(), aid: aid.clone(), index: 0, command: cmd },
        );
        assert_eq!(app.config.groups[0].actions[0].commands.len(), 1);
        app.apply_undo();
        assert_eq!(app.config.groups[0].actions[0].commands.len(), 2);
        assert_eq!(app.config.groups[0].actions[0].commands[0].text, text);
        assert_eq!(app.selected, Some((gid, aid)));
        // a notice without a pending undo is a no-op
        app.apply_undo();
    }

    fn headless_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        ctx.set_fonts(fonts);
        ctx
    }

    fn collect_texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_texts(s, out);
                }
            }
            egui::Shape::Text(t) => out.push((
                t.galley.text().to_string(),
                egui::Rect::from_min_size(t.pos, t.galley.size()),
            )),
            _ => {}
        }
    }

    fn output_texts(out: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        let mut v = Vec::new();
        for cs in &out.shapes {
            collect_texts(&cs.shape, &mut v);
        }
        v
    }

    fn collect_rect_fills(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_rect_fills(s, out);
                }
            }
            egui::Shape::Rect(r) => out.push((r.rect, r.fill)),
            _ => {}
        }
    }

    fn output_rect_fills(out: &egui::FullOutput) -> Vec<(egui::Rect, egui::Color32)> {
        let mut v = Vec::new();
        for cs in &out.shapes {
            collect_rect_fills(&cs.shape, &mut v);
        }
        v
    }

    fn has_fill_at(
        fills: &[(egui::Rect, egui::Color32)],
        color: egui::Color32,
        point: egui::Pos2,
    ) -> bool {
        fills
            .iter()
            .any(|(rect, fill)| *fill == color && rect.contains(point))
    }

    fn find_text(
        out: &egui::FullOutput,
        pred: impl Fn(&str) -> bool,
    ) -> Option<egui::Rect> {
        output_texts(out)
            .into_iter()
            .find(|(t, _)| pred(t))
            .map(|(_, r)| r)
    }

    fn count_icon(out: &egui::FullOutput, icon: &str) -> usize {
        output_texts(out)
            .iter()
            .filter(|(t, _)| t == icon)
            .count()
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn command_row_buttons_show_on_hover_without_moving_the_row() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp, pos: egui::Pos2| -> egui::FullOutput {
            time += 0.05;
            let events = vec![egui::Event::PointerMoved(pos)];
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let mut ops = Vec::new();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.editor_panel(ui, &mut ops);
                    });
                    for op in ops {
                        app.apply(op);
                    }
                },
            )
        };
        // Pointer parked away from every row: the command row's buttons are hidden.
        let hidden = draw(&mut app, egui::pos2(990.0, 690.0));
        let cmd_rect = find_text(&hidden, |t| t == "git pull --rebase").unwrap();
        assert_eq!(count_icon(&hidden, ph::COPY), 0);
        assert_eq!(count_icon(&hidden, ph::TRASH), 0);
        // Hover the command row: its copy/delete buttons appear at the same row
        // geometry (the command text does not move).
        let shown = draw(&mut app, cmd_rect.center());
        assert_eq!(count_icon(&shown, ph::COPY), 1);
        assert_eq!(count_icon(&shown, ph::TRASH), 1);
        let cmd_rect_after = find_text(&shown, |t| t == "git pull --rebase").unwrap();
        assert!((cmd_rect.min - cmd_rect_after.min).length() < 0.01);
        assert!((cmd_rect.max - cmd_rect_after.max).length() < 0.01);
    }

    #[test]
    fn dragging_an_action_moves_it_to_another_group() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp, events: Vec<egui::Event>| -> egui::FullOutput {
            time += 0.05;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let mut ops = Vec::new();
                    egui::SidePanel::left("dnd_test_sidebar")
                        .resizable(true)
                        .default_width(320.0)
                        .max_width(520.0)
                        .show(ctx, |ui| app.projects_panel(ui, &mut ops));
                    for op in ops {
                        app.apply(op);
                    }
                },
            )
        };
        let base = draw(&mut app, Vec::new());
        let texts = output_texts(&base);
        let pull_label = texts
            .iter()
            .find(|(t, _)| t.starts_with("Pull"))
            .map(|(_, r)| *r)
            .unwrap();
        let server_label = texts
            .iter()
            .find(|(t, _)| t.starts_with("Server Update"))
            .map(|(_, r)| *r)
            .unwrap();
        let grip = texts
            .iter()
            .filter(|(t, _)| t == ph::DOTS_SIX_VERTICAL)
            .map(|(_, r)| *r)
            .filter(|r| r.center().x < pull_label.left())
            .min_by(|a, b| {
                let da = (a.center().y - pull_label.center().y).abs();
                let db = (b.center().y - pull_label.center().y).abs();
                da.partial_cmp(&db).unwrap()
            })
            .unwrap();
        let start = grip.center();
        let target = egui::pos2(server_label.center().x, server_label.center().y + 4.0);
        // move to grip, press, drag past the threshold, move to the target, release
        let hover = draw(&mut app, vec![egui::Event::PointerMoved(start)]);
        assert_eq!(hover.platform_output.cursor_icon, egui::CursorIcon::Grab);
        draw(&mut app, vec![pointer_button(start, true)]);
        draw(&mut app, vec![egui::Event::PointerMoved(start + egui::vec2(0.0, 12.0))]);
        let over = draw(&mut app, vec![egui::Event::PointerMoved(target)]);
        assert!(
            matches!(over.platform_output.cursor_icon, egui::CursorIcon::Grabbing),
            "expected a grabbing cursor during the drag"
        );
        draw(
            &mut app,
            vec![egui::Event::PointerMoved(target), pointer_button(target, false)],
        );
        // Pull moved from Example group (leaving Restart) to the end of Example server.
        assert_eq!(app.config.groups[0].actions.len(), 1);
        assert_eq!(app.config.groups[0].actions[0].name, "Restart");
        let server_group = &app.config.groups[1];
        let names: Vec<&str> = server_group.actions.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Server Update", "Pull"]);
        assert_eq!(
            app.selected,
            Some((server_group.id.clone(), "a_example_pull".to_string()))
        );
    }

    #[test]
    fn double_clicking_a_group_heading_renames_it() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp, events: Vec<egui::Event>| -> egui::FullOutput {
            time += 0.05;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let mut ops = Vec::new();
                    egui::SidePanel::left("rename_test_sidebar")
                        .resizable(true)
                        .default_width(320.0)
                        .max_width(520.0)
                        .show(ctx, |ui| app.projects_panel(ui, &mut ops));
                    for op in ops {
                        app.apply(op);
                    }
                },
            )
        };
        let base = draw(&mut app, Vec::new());
        let heading = find_text(&base, |t| t == "Example group").unwrap();
        let pos = heading.center();
        draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
        draw(&mut app, vec![pointer_button(pos, true)]);
        draw(&mut app, vec![pointer_button(pos, false)]);
        draw(&mut app, vec![pointer_button(pos, true)]);
        draw(&mut app, vec![pointer_button(pos, false)]);
        assert!(app.renaming.is_some(), "double-click should start rename");
        draw(&mut app, Vec::new());
        draw(&mut app, vec![key_event(egui::Key::A, egui::Modifiers::COMMAND)]);
        draw(&mut app, vec![egui::Event::Text("Renamed".to_string())]);
        draw(&mut app, vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(app.renaming.is_none());
        assert_eq!(app.config.groups[0].name, "Renamed");
    }

    #[test]
    fn dragging_a_command_reorders_the_list() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp, events: Vec<egui::Event>| -> egui::FullOutput {
            time += 0.05;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let mut ops = Vec::new();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.editor_panel(ui, &mut ops);
                    });
                    for op in ops {
                        app.apply(op);
                    }
                },
            )
        };
        let base = draw(&mut app, Vec::new());
        let texts = output_texts(&base);
        let mut grips: Vec<(egui::Rect, f32)> = texts
            .iter()
            .filter(|(t, _)| t == ph::DOTS_SIX_VERTICAL)
            .map(|(_, r)| (*r, r.center().y))
            .collect();
        grips.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let start = grips[0].0.center();
        let second = texts
            .iter()
            .find(|(t, _)| t == "git log -1 --oneline")
            .map(|(_, r)| *r)
            .unwrap();
        let target = egui::pos2(second.center().x, second.center().y + 4.0);
        draw(&mut app, vec![egui::Event::PointerMoved(start)]);
        draw(&mut app, vec![pointer_button(start, true)]);
        draw(
            &mut app,
            vec![egui::Event::PointerMoved(start + egui::vec2(0.0, 12.0))],
        );
        draw(&mut app, vec![egui::Event::PointerMoved(target)]);
        draw(
            &mut app,
            vec![
                egui::Event::PointerMoved(target),
                pointer_button(target, false),
            ],
        );
        let cmds = &app.config.groups[0].actions[0].commands;
        let texts: Vec<&str> = cmds.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["git log -1 --oneline", "git pull --rebase"]);
    }

    #[test]
    fn alt_arrows_reorder_focused_command_and_selected_action() {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        // Focused command: Alt+Down swaps it with the next command.
        {
            let ctx = headless_ctx();
            let mut app = test_app();
            let draw = |app: &mut PullPilotApp, events: Vec<egui::Event>| {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        let mut ops = Vec::new();
                        egui::CentralPanel::default().show(ctx, |ui| {
                            app.editor_panel(ui, &mut ops);
                        });
                        for op in ops {
                            app.apply(op);
                        }
                    },
                );
            };
            draw(&mut app, Vec::new());
            ctx.memory_mut(|m| {
                m.request_focus(egui::Id::new(("pullpilot_cmd_text", 0usize)));
            });
            draw(&mut app, Vec::new());
            draw(
                &mut app,
                vec![key_event(egui::Key::ArrowDown, egui::Modifiers::ALT)],
            );
            let cmds = &app.config.groups[0].actions[0].commands;
            let texts: Vec<&str> = cmds.iter().map(|c| c.text.as_str()).collect();
            assert_eq!(texts, vec!["git log -1 --oneline", "git pull --rebase"]);
        }
        // No text field focused: Alt+Down moves the selected action in the sidebar.
        {
            let ctx = headless_ctx();
            let mut app = test_app();
            let draw = |app: &mut PullPilotApp, events: Vec<egui::Event>| {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        let mut ops = Vec::new();
                        egui::SidePanel::left("alt_test_sidebar")
                            .resizable(true)
                            .default_width(320.0)
                            .max_width(520.0)
                            .show(ctx, |ui| app.projects_panel(ui, &mut ops));
                        for op in ops {
                            app.apply(op);
                        }
                    },
                );
            };
            draw(&mut app, Vec::new());
            draw(
                &mut app,
                vec![key_event(egui::Key::ArrowDown, egui::Modifiers::ALT)],
            );
            let names: Vec<&str> = app.config.groups[0]
                .actions
                .iter()
                .map(|a| a.name.as_str())
                .collect();
            assert_eq!(names, vec!["Restart", "Pull"]);
            assert_eq!(
                app.selected,
                Some((
                    app.config.groups[0].id.clone(),
                    "a_example_pull".to_string()
                ))
            );
        }
    }

    #[test]
    fn undo_notice_button_restores_the_deleted_action() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let gid = app.config.groups[0].id.clone();
        let aid = app.config.groups[0].actions[0].id.clone();
        let (index, action) = app.config.take_action(&gid, &aid).unwrap();
        let name = action.name.clone();
        app.set_undo(
            format!("Action \"{name}\" deleted"),
            UndoKind::Action { gid, index, action },
        );
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp, events: Vec<egui::Event>| -> egui::FullOutput {
            time += 0.05;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| app.undo_notice(ctx),
            )
        };
        // The first frame of an Area is a sizing pass; the second paints it.
        draw(&mut app, Vec::new());
        let out = draw(&mut app, Vec::new());
        let texts = output_texts(&out);
        let undo_rect = texts
            .iter()
            .find(|(t, _)| t == "Undo")
            .map(|(_, r)| *r)
            .unwrap_or_else(|| {
                panic!(
                    "no Undo text; got {:?}",
                    texts.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>()
                )
            });
        assert!(find_text(&out, |t| t.contains("deleted")).is_some());
        let pos = undo_rect.center();
        draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
        draw(&mut app, vec![pointer_button(pos, true)]);
        draw(&mut app, vec![pointer_button(pos, false)]);
        assert_eq!(app.config.groups[0].actions.len(), 2);
        assert_eq!(app.config.groups[0].actions[0].id, aid);
        assert!(app.undo.is_none());
    }

    #[test]
    fn selection_states_do_not_shift_row_or_tab_text() {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        // Sidebar row: unselected, selected and hovered must keep the label in
        // exactly the same place.
        let draw_row = |pointer: egui::Pos2,
                        select_pull: bool|
         -> (egui::Rect, Vec<(egui::Rect, egui::Color32)>) {
            let ctx = headless_ctx();
            let mut app = test_app();
            let gid = app.config.groups[0].id.clone();
            let pull = app.config.groups[0]
                .actions
                .iter()
                .find(|a| a.name == "Pull")
                .unwrap()
                .id
                .clone();
            let other = app.config.groups[0]
                .actions
                .iter()
                .find(|a| a.name != "Pull")
                .unwrap()
                .id
                .clone();
            app.selected = Some((gid, if select_pull { pull } else { other }));
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ctx| {
                    let mut ops = Vec::new();
                    egui::SidePanel::left("selection_test_sidebar")
                        .resizable(true)
                        .default_width(320.0)
                        .max_width(520.0)
                        .show(ctx, |ui| app.projects_panel(ui, &mut ops));
                },
            );
            (
                find_text(&out, |t| t.starts_with("Pull")).unwrap(),
                output_rect_fills(&out),
            )
        };
        let (rest, rest_fills) = draw_row(egui::pos2(990.0, 690.0), false);
        let (selected, selected_fills) = draw_row(egui::pos2(990.0, 690.0), true);
        let (hovered, hover_fills) = draw_row(rest.center(), false);
        for (name, rect) in [("selected", selected), ("hovered", hovered)] {
            assert!(
                (rest.min - rect.min).length() < 0.01 && (rest.max - rect.max).length() < 0.01,
                "row label moved between states ({name}): {rest:?} vs {rect:?}"
            );
        }
        assert!(!has_fill_at(&rest_fills, theme::SELECTED_FILL, rest.center()));
        assert!(!has_fill_at(&rest_fills, theme::HOVER_FILL, rest.center()));
        assert!(
            has_fill_at(&selected_fills, theme::SELECTED_FILL, selected.center())
                && selected_fills.iter().any(|(r, f)| *f == theme::ACTIVE
                    && r.width() <= 4.0
                    && r.height() >= 10.0
                    && r.center().x < selected.left()),
            "selected row needs its 15% active fill and 3px active bar"
        );
        assert!(
            has_fill_at(&hover_fills, theme::HOVER_FILL, hovered.center())
                && !has_fill_at(&hover_fills, theme::SELECTED_FILL, hovered.center()),
            "hovered row needs the 6% text fill, distinct from selected"
        );

        // Top tabs: same check for selected, unselected and hover.
        let draw_tab =
            |selected: bool, pointer: egui::Pos2| -> (egui::Rect, Vec<(egui::Rect, egui::Color32)>) {
                let ctx = headless_ctx();
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events: vec![egui::Event::PointerMoved(pointer)],
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            ui.add(theme::Tab::new("Actions", selected));
                            ui.add(theme::Tab::new("Settings", !selected));
                        });
                    },
                );
                (
                    find_text(&out, |t| t == "Actions").unwrap(),
                    output_rect_fills(&out),
                )
            };
        let (tab_sel, tab_sel_fills) = draw_tab(true, egui::pos2(990.0, 690.0));
        let (tab_unsel, tab_unsel_fills) = draw_tab(false, egui::pos2(990.0, 690.0));
        let (tab_hover, tab_hover_fills) = draw_tab(false, tab_unsel.center());
        assert!((tab_sel.min - tab_unsel.min).length() < 0.01);
        assert!((tab_sel.min - tab_hover.min).length() < 0.01);
        assert!(has_fill_at(
            &tab_sel_fills,
            theme::HOVER_FILL,
            tab_sel.center()
        ) == false);
        let underline = tab_sel_fills
            .iter()
            .find(|(r, f)| *f == theme::ACTIVE && r.height() <= 3.0 && r.top() >= tab_sel.bottom() - 1.0)
            .expect("selected tab needs its 2px active underline")
            .0;
        assert!(
            (underline.width() - tab_sel.width()).abs() < 0.5,
            "tab underline must match the label width: {:?} vs {:?}",
            underline.width(),
            tab_sel.width()
        );
        assert!(
            (underline.center().x - tab_sel.center().x).abs() < 0.5,
            "tab underline must be centered under the label"
        );
        assert!(!tab_unsel_fills
            .iter()
            .any(|(r, f)| *f == theme::SELECTED_FILL && r.intersects(tab_unsel)));
        assert!(has_fill_at(&tab_hover_fills, theme::HOVER_FILL, tab_hover.center()));
        let hovered_tab = tab_hover_fills
            .iter()
            .find(|(r, f)| *f == theme::HOVER_FILL && r.contains(tab_hover.center()))
            .expect("hovered tab fill")
            .0;
        assert!(
            (hovered_tab.center().x - tab_hover.center().x).abs() < 0.5
                && (hovered_tab.center().y - tab_hover.center().y).abs() < 0.5,
            "tab label must be centered in its button"
        );
        assert!(!has_fill_at(&tab_unsel_fills, theme::HOVER_FILL, tab_unsel.center()));
    }

    #[test]
    fn ctrl_d_duplicates_only_the_focused_command() {
        let ctx = headless_ctx();
        let mut app = PullPilotApp {
            config: config::Config::default(),
            selected: None,
            tab: Tab::Actions,
            dirty: false,
            dirty_since: None,
            status: None,
            distros: Vec::new(),
            autostart_on: false,
            confirm: None,
            position_checked: true,
            search: String::new(),
            renaming: None,
            undo: None,
            palette: None,
            last_runs: runs::LastRuns::default(),
            last_runs_poll: Instant::now(),
        };
        app.selected = Some((
            app.config.groups[0].id.clone(),
            app.config.groups[0].actions[0].id.clone(),
        ));
        let screen =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let draw = |ctx: &egui::Context, app: &mut PullPilotApp, events: Vec<egui::Event>| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let mut ops = Vec::new();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.editor_panel(ui, &mut ops);
                    });
                    for op in ops {
                        app.apply(op);
                    }
                },
            );
        };
        let ctrl_d = || {
            vec![egui::Event::Key {
                key: egui::Key::D,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]
        };
        draw(&ctx, &mut app, Vec::new());
        assert_eq!(app.config.groups[0].actions[0].commands.len(), 2);
        // Nothing focused: Ctrl+D must not touch the commands.
        draw(&ctx, &mut app, ctrl_d());
        assert_eq!(app.config.groups[0].actions[0].commands.len(), 2);
        // Focus the first command's text box, then press Ctrl+D.
        ctx.memory_mut(|m| {
            m.request_focus(egui::Id::new(("pullpilot_cmd_text", 0usize)));
        });
        draw(&ctx, &mut app, Vec::new());
        draw(&ctx, &mut app, ctrl_d());
        let cmds = &app.config.groups[0].actions[0].commands;
        assert_eq!(cmds.len(), 3);
        assert_eq!(cmds[0].text, "git pull --rebase");
        assert_eq!(cmds[1].text, "git pull --rebase");
        assert_eq!(cmds[2].text, "git log -1 --oneline");
    }

    #[test]
    fn palette_hits_match_all_actions_by_group_action_or_command() {
        let groups = config::seed_groups();
        let all = palette_hits(&groups, "");
        let pairs = |hits: &[PaletteHit]| -> Vec<(String, String)> {
            hits.iter().map(|h| (h.gid.clone(), h.aid.clone())).collect()
        };
        assert_eq!(
            pairs(&all),
            vec![
                ("g_example".to_string(), "a_example_pull".to_string()),
                ("g_example".to_string(), "a_example_restart".to_string()),
                ("g_server".to_string(), "a_server_update".to_string()),
            ]
        );
        // "pull" matches the Pull action and Server Update's git pull command
        assert_eq!(
            pairs(&palette_hits(&groups, "pull")),
            vec![
                ("g_example".to_string(), "a_example_pull".to_string()),
                ("g_server".to_string(), "a_server_update".to_string()),
            ]
        );
        let server = palette_hits(&groups, "server update");
        assert_eq!(server.len(), 1);
        assert_eq!(server[0].action, "Server Update");
        assert!(!server[0].wsl);
        // a group name matches every action in that group
        assert_eq!(palette_hits(&groups, "example group").len(), 2);
        assert!(palette_hits(&groups, "zzz-nothing").is_empty());
    }

    #[test]
    fn ctrl_k_opens_palette_and_enter_runs_the_match() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp,
                        events: Vec<egui::Event>|
         -> (egui::FullOutput, Vec<Op>) {
            time += 0.05;
            let mut ops = Vec::new();
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| app.palette_window(ctx, &mut ops),
            );
            (out, ops)
        };
        // Ctrl+K opens the palette (and Ctrl+K again keeps the query while refocusing).
        let ctrl_k = || vec![key_event(egui::Key::K, egui::Modifiers::COMMAND)];
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: ctrl_k(),
                ..Default::default()
            },
            |ctx| app.global_shortcuts(ctx),
        );
        assert!(app.palette.is_some());
        app.palette.as_mut().unwrap().query = "server update".to_string();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: ctrl_k(),
                ..Default::default()
            },
            |ctx| app.global_shortcuts(ctx),
        );
        assert_eq!(app.palette.as_ref().unwrap().query, "server update");
        assert!(app.palette.as_ref().unwrap().focus_pending);
        // Enter runs the filtered action and closes the palette.
        draw(&mut app, Vec::new());
        let (_, ops) = draw(&mut app, vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(app.palette.is_none());
        assert!(
            ops.iter()
                .any(|o| matches!(o, Op::Run(g, a) if g == "g_server" && a == "a_server_update")),
            "expected Server Update to run"
        );
        // ArrowDown selects the second action in the unfiltered list.
        app.palette = Some(PaletteState {
            query: String::new(),
            selected: 0,
            focus_pending: false,
        });
        draw(
            &mut app,
            vec![key_event(egui::Key::ArrowDown, egui::Modifiers::NONE)],
        );
        assert_eq!(app.palette.as_ref().unwrap().selected, 1);
        let (_, ops) = draw(&mut app, vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(
            ops.iter().any(
                |o| matches!(o, Op::Run(g, a) if g == "g_example" && a == "a_example_restart")
            ),
            "expected Restart to run"
        );
        // Escape closes the palette without running anything.
        app.palette = Some(PaletteState {
            query: String::new(),
            selected: 0,
            focus_pending: false,
        });
        let (_, ops) = draw(&mut app, vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(app.palette.is_none());
        assert!(ops.is_empty());
    }

    #[test]
    fn ctrl_enter_runs_the_selected_action_even_from_a_command_field() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let draw = |ctx: &egui::Context,
                    app: &mut PullPilotApp,
                    events: Vec<egui::Event>|
         -> Vec<Op> {
            let mut ops = Vec::new();
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.editor_panel(ui, &mut ops);
                    });
                },
            );
            ops
        };
        draw(&ctx, &mut app, Vec::new());
        let ops = draw(
            &ctx,
            &mut app,
            vec![key_event(egui::Key::Enter, egui::Modifiers::COMMAND)],
        );
        assert!(
            ops.iter()
                .any(|o| matches!(o, Op::Run(g, a) if g == "g_example" && a == "a_example_pull")),
            "Ctrl+Enter should run the selected action"
        );
        // Still works while a command text box owns the keyboard.
        ctx.memory_mut(|m| {
            m.request_focus(egui::Id::new(("pullpilot_cmd_text", 0usize)));
        });
        draw(&ctx, &mut app, Vec::new());
        let ops = draw(
            &ctx,
            &mut app,
            vec![key_event(egui::Key::Enter, egui::Modifiers::COMMAND)],
        );
        assert!(ops
            .iter()
            .any(|o| matches!(o, Op::Run(g, a) if g == "g_example" && a == "a_example_pull")));
    }

    #[test]
    fn action_row_run_button_shows_on_hover_and_runs_without_moving_the_label() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let mut time = 0.0;
        let mut draw = |app: &mut PullPilotApp,
                        events: Vec<egui::Event>|
         -> (egui::FullOutput, Vec<Op>) {
            time += 0.05;
            let mut ops = Vec::new();
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::SidePanel::left("run_button_test_sidebar")
                        .resizable(true)
                        .default_width(320.0)
                        .max_width(520.0)
                        .show(ctx, |ui| app.projects_panel(ui, &mut ops));
                },
            );
            (out, ops)
        };
        let (rest, _) = draw(&mut app, Vec::new());
        let label = find_text(&rest, |t| t.starts_with("Restart")).unwrap();
        assert_eq!(count_icon(&rest, ph::PLAY), 0);
        let (hovered, _) = draw(&mut app, vec![egui::Event::PointerMoved(label.center())]);
        assert_eq!(count_icon(&hovered, ph::PLAY), 1);
        let label_after = find_text(&hovered, |t| t.starts_with("Restart")).unwrap();
        assert!((label.min - label_after.min).length() < 0.01);
        assert!((label.max - label_after.max).length() < 0.01);
        let play = find_text(&hovered, |t| t == ph::PLAY).unwrap();
        draw(&mut app, vec![egui::Event::PointerMoved(play.center())]);
        draw(&mut app, vec![pointer_button(play.center(), true)]);
        let (_, ops) = draw(&mut app, vec![pointer_button(play.center(), false)]);
        assert_eq!(ops.iter().filter(|o| matches!(o, Op::Run(..))).count(), 1);
        assert!(
            ops.iter().any(
                |o| matches!(o, Op::Run(g, a) if g == "g_example" && a == "a_example_restart")
            ),
            "the row's run button should run that row's action"
        );
    }

    #[test]
    fn run_bar_last_run_and_status_do_not_overlap() {
        let ctx = headless_ctx();
        let mut app = test_app();
        let aid = app.config.groups[0].actions[0].id.clone();
        let now = util::now_unix();
        app.last_runs.actions.insert(
            aid,
            runs::RunRecord {
                run_id: "run-test".into(),
                started_at: now.saturating_sub(2),
                finished_at: Some(now),
                status: runs::RunStatus::Succeeded,
                exit_code: Some(0),
            },
        );
        app.status = Some((
            "Started 'Project / Update Bot' in Windows Terminal".into(),
            false,
        ));
        // Narrow central panel like the real editor next to the sidebar.
        let screen =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(700.0, 520.0));
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut ops = Vec::new();
                    app.editor_panel(ui, &mut ops);
                });
            },
        );
        let texts = output_texts(&out);
        let last = texts
            .iter()
            .find(|(t, _)| t.starts_with("Last run"))
            .expect("last-run label should render");
        let status = texts
            .iter()
            .find(|(t, _)| t.starts_with("Started"))
            .expect("launch status should render");
        assert!(
            !last.1.intersects(status.1),
            "last-run label overlaps launch status: {:?} vs {:?}",
            last,
            status
        );
        assert!(
            last.1.right() <= status.1.left() + 0.5,
            "last-run label must stay left of launch status: {:?} vs {:?}",
            last,
            status
        );
    }

    struct EditorHarness {
        ctx: egui::Context,
        time: f64,
        screen: egui::Rect,
    }

    impl EditorHarness {
        fn new() -> Self {
            Self {
                ctx: headless_ctx(),
                time: 0.0,
                screen: egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1100.0, 760.0),
                ),
            }
        }

        fn draw(&mut self, app: &mut PullPilotApp, events: Vec<egui::Event>) -> egui::FullOutput {
            self.time += 0.05;
            let mut ops = Vec::new();
            let out = self.ctx.run(
                egui::RawInput {
                    screen_rect: Some(self.screen),
                    time: Some(self.time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.editor_panel(ui, &mut ops);
                    });
                },
            );
            for op in ops {
                app.apply(op);
            }
            out
        }

        fn click(&mut self, app: &mut PullPilotApp, pos: egui::Pos2) -> egui::FullOutput {
            self.draw(app, vec![egui::Event::PointerMoved(pos)]);
            self.draw(app, vec![pointer_button(pos, true)]);
            self.draw(app, vec![pointer_button(pos, false)])
        }

        fn set_caret(&self, ci: usize, start: usize, end: usize) {
            let id = egui::Id::new(("pullpilot_cmd_text", ci));
            let mut state =
                egui::widgets::text_edit::TextEditState::load(&self.ctx, id).unwrap_or_default();
            let range = if start == end {
                egui::text::CCursorRange::one(egui::text::CCursor::new(start))
            } else {
                egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )
            };
            state.cursor.set_char_range(Some(range));
            state.store(&self.ctx, id);
        }

        fn caret(&self, ci: usize) -> Option<usize> {
            let id = egui::Id::new(("pullpilot_cmd_text", ci));
            let range = egui::widgets::text_edit::TextEditState::load(&self.ctx, id)?
                .cursor
                .char_range()?;
            Some(range.primary.index)
        }

        fn focused(&self) -> Option<egui::Id> {
            self.ctx.memory(|m| m.focused())
        }
    }

    #[test]
    fn enter_in_command_row_adds_a_row_below_the_caret() {
        let mut h = EditorHarness::new();
        let mut app = test_app();
        h.draw(&mut app, Vec::new());
        let id0 = egui::Id::new(("pullpilot_cmd_text", 0usize));
        h.ctx.memory_mut(|m| m.request_focus(id0));
        h.draw(&mut app, Vec::new());
        h.set_caret(0, 4, 4);
        h.draw(&mut app, vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
        let cmds: Vec<String> = app.config.groups[0].actions[0]
            .commands
            .iter()
            .map(|c| c.text.clone())
            .collect();
        assert_eq!(cmds, vec!["git ", "pull --rebase", "git log -1 --oneline"]);
        assert!(cmds.iter().all(|c| !c.contains('\n')));
        assert_eq!(
            h.focused(),
            Some(egui::Id::new(("pullpilot_cmd_text", 1usize)))
        );
        assert_eq!(h.caret(1), Some(0));

        // Enter at the end of a row adds an empty row and focuses it.
        h.ctx.memory_mut(|m| m.request_focus(id0));
        h.draw(&mut app, Vec::new());
        h.set_caret(0, 4, 4);
        h.draw(&mut app, vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
        let cmds: Vec<String> = app.config.groups[0].actions[0]
            .commands
            .iter()
            .map(|c| c.text.clone())
            .collect();
        assert_eq!(cmds, vec!["git ", "", "pull --rebase", "git log -1 --oneline"]);
        assert_eq!(
            h.focused(),
            Some(egui::Id::new(("pullpilot_cmd_text", 1usize)))
        );
    }

    #[test]
    fn pasting_multiple_lines_in_command_row_creates_one_row_per_line() {
        let mut h = EditorHarness::new();
        let mut app = test_app();
        app.config.groups[0].actions[0].commands = vec![config::Command::new("")];
        h.draw(&mut app, Vec::new());
        let id0 = egui::Id::new(("pullpilot_cmd_text", 0usize));
        h.ctx.memory_mut(|m| m.request_focus(id0));
        h.draw(&mut app, Vec::new());
        h.set_caret(0, 0, 0);
        h.draw(
            &mut app,
            vec![egui::Event::Paste(
                "echo one\r\necho two\necho three\n".to_string(),
            )],
        );
        let cmds: Vec<String> = app.config.groups[0].actions[0]
            .commands
            .iter()
            .map(|c| c.text.clone())
            .collect();
        assert_eq!(cmds, vec!["echo one", "echo two", "echo three"]);
        assert_eq!(
            h.focused(),
            Some(egui::Id::new(("pullpilot_cmd_text", 2usize)))
        );
        assert_eq!(h.caret(2), Some(10));

        // A single-line paste is still handled by the text field itself.
        h.ctx
            .memory_mut(|m| m.request_focus(egui::Id::new(("pullpilot_cmd_text", 1usize))));
        h.draw(&mut app, Vec::new());
        h.set_caret(1, 8, 8);
        h.draw(&mut app, vec![egui::Event::Paste(" two".to_string())]);
        assert_eq!(
            app.config.groups[0].actions[0].commands[1].text,
            "echo two two"
        );
    }

    #[test]
    fn action_options_collapse_to_summary_row_and_expand_aligned() {
        let mut h = EditorHarness::new();
        let mut app = test_app();
        let out = h.draw(&mut app, Vec::new());
        let summary = action_options_summary(
            &app.config.groups[0].actions[0],
            &app.config.settings.default_wsl_distro,
        );
        assert!(summary.contains("WSL (default distro: Ubuntu)"), "{summary}");
        assert!(
            find_text(&out, |t| t == summary).is_some(),
            "summary row missing: {summary}"
        );
        assert!(find_text(&out, |t| t == "Edit").is_some());
        for hidden in [
            "Run in WSL",
            "Distro",
            "Local directory",
            "Stop on first error",
            "Keep terminal tab open",
        ] {
            assert!(
                find_text(&out, |t| t == hidden).is_none(),
                "{hidden} should be collapsed"
            );
        }

        let edit = find_text(&out, |t| t == "Edit").unwrap();
        h.click(&mut app, edit.center());
        let out = h.draw(&mut app, Vec::new());
        assert!(find_text(&out, |t| t == "Done").is_some());
        let labels = [
            "Run in WSL",
            "Distro",
            "Local directory",
            "Stop on first error",
            "Keep terminal tab open",
        ];
        let texts = output_texts(&out);
        let label_rect = |label: &str| {
            texts
                .iter()
                .find(|(t, _)| t == label)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("missing expanded option label {label}"))
        };
        let first_left = label_rect(labels[0]).left();
        for label in labels {
            let r = label_rect(label);
            assert!(
                (r.left() - first_left).abs() < 0.01,
                "labels must share one left edge: {label} at {r:?}"
            );
        }

        let fills = output_rect_fills(&out);
        let checkbox_rects: Vec<egui::Rect> = fills
            .iter()
            .filter(|(r, f)| *f == theme::INPUT && r.width() <= 20.0 && r.height() <= 20.0)
            .filter(|(r, _)| {
                let top = label_rect("Run in WSL").center().y - 20.0;
                let bottom = label_rect("Keep terminal tab open").center().y + 20.0;
                r.center().y >= top && r.center().y <= bottom
            })
            .map(|(r, _)| *r)
            .collect();
        assert_eq!(
            checkbox_rects.len(),
            3,
            "three option checkboxes expected: {checkbox_rects:?}"
        );
        for label in ["Run in WSL", "Stop on first error", "Keep terminal tab open"] {
            let ly = label_rect(label).center().y;
            let cb = checkbox_rects
                .iter()
                .min_by(|a, b| {
                    (a.center().y - ly)
                        .abs()
                        .partial_cmp(&(b.center().y - ly).abs())
                        .unwrap()
                })
                .unwrap();
            assert!(
                (cb.center().y - ly).abs() < 1.0,
                "{label} checkbox not vertically centred: {cb:?} vs {ly}"
            );
            assert!(
                (cb.left() - checkbox_rects[0].left()).abs() < 0.01,
                "checkbox columns differ: {cb:?} vs {:?}",
                checkbox_rects[0]
            );
        }
        let dir_y = label_rect("Local directory").center().y;
        let dir_field = fills
            .iter()
            .find(|(r, f)| {
                *f == theme::INPUT && r.width() > 100.0 && (r.center().y - dir_y).abs() < 2.0
            })
            .map(|(r, _)| *r)
            .expect("directory field");
        assert!(
            (dir_field.left() - checkbox_rects[0].left()).abs() < 0.01,
            "fields must start at the same column: {dir_field:?} vs {:?}",
            checkbox_rects[0]
        );
        assert!(
            (dir_field.center().y - dir_y).abs() < 1.0,
            "directory field not vertically centred: {dir_field:?} vs {dir_y}"
        );

        let done = find_text(&out, |t| t == "Done").unwrap();
        let _ = h.click(&mut app, done.center());
        let out = h.draw(&mut app, Vec::new());
        assert!(find_text(&out, |t| t == "Edit").is_some());
        assert!(find_text(&out, |t| t == "Local directory").is_none());
    }

    #[test]
    fn header_more_menu_holds_duplicate_and_delete_action() {
        let mut h = EditorHarness::new();
        let mut app = test_app();
        let out = h.draw(&mut app, Vec::new());
        assert!(find_text(&out, |t| t.contains("Duplicate action")).is_none());
        assert!(find_text(&out, |t| t.contains("Delete action")).is_none());
        let dots = find_text(&out, |t| t == ph::DOTS_THREE).expect("header ... button");
        h.click(&mut app, dots.center());
        h.draw(&mut app, Vec::new());
        let out = h.draw(&mut app, Vec::new());
        let dup = find_text(&out, |t| t.contains("Duplicate action")).expect("duplicate item");
        let del = find_text(&out, |t| t.contains("Delete action")).expect("delete item");
        assert!(del.top() > dup.top(), "menu order: duplicate then delete");

        let original_aid = app.config.groups[0].actions[0].id.clone();
        h.click(&mut app, dup.center());
        assert_eq!(app.config.groups[0].actions.len(), 3);
        assert_eq!(app.config.groups[0].actions[1].name, "Pull (copy)");
        let copy_aid = app.config.groups[0].actions[1].id.clone();
        assert_ne!(copy_aid, original_aid);
        assert_eq!(
            app.selected,
            Some((app.config.groups[0].id.clone(), copy_aid.clone()))
        );

        // Open the menu on the copy and delete it (asks for confirmation).
        let out = h.draw(&mut app, Vec::new());
        let dots = find_text(&out, |t| t == ph::DOTS_THREE).unwrap();
        h.click(&mut app, dots.center());
        h.draw(&mut app, Vec::new());
        let out = h.draw(&mut app, Vec::new());
        let del = find_text(&out, |t| t.contains("Delete action")).unwrap();
        h.click(&mut app, del.center());
        assert!(matches!(
            app.confirm,
            Some(Confirm::DeleteAction(_, ref a)) if *a == copy_aid
        ));
    }

    fn output_text_colors(out: &egui::FullOutput) -> Vec<(String, egui::Color32, egui::Rect)> {
        fn walk(
            shape: &egui::Shape,
            out: &mut Vec<(String, egui::Color32, egui::Rect)>,
        ) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                egui::Shape::Text(t) => {
                    let mut color = t
                        .galley
                        .job
                        .sections
                        .first()
                        .map(|s| s.format.color)
                        .unwrap_or(t.fallback_color);
                    if color == egui::Color32::PLACEHOLDER {
                        color = t.fallback_color;
                    }
                    out.push((
                        t.galley.text().to_string(),
                        color,
                        egui::Rect::from_min_size(t.pos, t.galley.size()),
                    ));
                }
                _ => {}
            }
        }
        let mut v = Vec::new();
        for cs in &out.shapes {
            walk(&cs.shape, &mut v);
        }
        v
    }

    fn output_checkmark_colors(out: &egui::FullOutput) -> Vec<(egui::Rect, egui::Color32)> {
        fn walk(
            shape: &egui::Shape,
            out: &mut Vec<(egui::Rect, egui::Color32)>,
        ) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                egui::Shape::Path(p) if p.points.len() == 3 => {
                    if let egui::epaint::ColorMode::Solid(c) = p.stroke.color {
                        let rect = egui::Rect::from_points(&p.points);
                        out.push((rect, c));
                    }
                }
                _ => {}
            }
        }
        let mut v = Vec::new();
        for cs in &out.shapes {
            walk(&cs.shape, &mut v);
        }
        v
    }

    #[test]
    fn command_rows_centre_checkboxes_and_dim_disabled_rows() {
        let mut h = EditorHarness::new();
        let mut app = test_app();
        app.config.groups[0].actions[0].commands[0].enabled = false;
        let out = h.draw(&mut app, Vec::new());

        // Disabled row: command text, grip, number and checkmark all dimmed.
        let texts = output_text_colors(&out);
        for (t, c, _) in &texts {
            if t.contains("git pull --rebase") {
                assert_eq!(*c, theme::DIMMED_TEXT, "disabled command text must dim");
            }
            if t.contains("git log -1 --oneline") {
                assert_eq!(*c, theme::TEXT, "enabled command text stays bright");
            }
        }
        let grips: Vec<egui::Color32> = texts
            .iter()
            .filter(|(t, _, _)| t == ph::DOTS_SIX_VERTICAL)
            .map(|(_, c, _)| *c)
            .collect();
        assert_eq!(grips, vec![theme::DIMMED_TEXT, theme::MUTED], "grip colours");
        let nums: Vec<(&str, egui::Color32)> = texts
            .iter()
            .filter(|(t, _, _)| t.trim() == "1" || t.trim() == "2")
            .map(|(t, c, _)| (t.as_str(), *c))
            .collect();
        assert!(
            nums.iter().any(|(t, c)| t.trim() == "1" && *c == theme::DIMMED_NUM),
            "disabled number must dim: {nums:?}"
        );
        let marks = output_checkmark_colors(&out);
        assert_eq!(marks.len(), 1, "one checked command box: {marks:?}");
        assert_eq!(marks[0].1, theme::TEXT, "enabled checkmark stays bright");

        // Checkboxes are vertically centred with their command fields.
        let cmd_y = |needle: &str| {
            texts
                .iter()
                .find(|(t, _, _)| t.contains(needle))
                .map(|(_, _, r)| r.center().y)
                .unwrap()
        };
        let fills = output_rect_fills(&out);
        let field_rect = |y: f32| {
            fills
                .iter()
                .filter(|(r, f)| *f == theme::INPUT && r.width() > 200.0)
                .map(|(r, _)| *r)
                .find(|r| (r.center().y - y).abs() < 12.0)
        };
        let checkbox_rects: Vec<egui::Rect> = fills
            .iter()
            .filter(|(r, f)| *f == theme::INPUT && r.width() <= 20.0 && r.height() <= 20.0)
            .map(|(r, _)| *r)
            .collect();
        for needle in ["git pull --rebase", "git log -1 --oneline"] {
            let y = cmd_y(needle);
            let field = field_rect(y).unwrap_or_else(|| panic!("field for {needle}"));
            let cb = checkbox_rects
                .iter()
                .min_by(|a, b| {
                    (a.center().y - field.center().y)
                        .abs()
                        .partial_cmp(&(b.center().y - field.center().y).abs())
                        .unwrap()
                })
                .unwrap();
            assert!(
                (cb.center().y - field.center().y).abs() < 0.5,
                "checkbox {cb:?} not centred in field {field:?} for {needle}"
            );
        }
    }
}
