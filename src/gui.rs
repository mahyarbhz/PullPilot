use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_phosphor::regular as ph;

use crate::autostart;
use crate::config::{self, Action, Group, WtWindowMode};
use crate::paths;
use crate::runner;
use crate::util;
use crate::wsl;

const APP_TITLE: &str = "PullPilot";
const ACCENT: egui::Color32 = egui::Color32::from_rgb(99, 102, 241);
const OK_GREEN: egui::Color32 = egui::Color32::from_rgb(74, 222, 128);
const ERR_RED: egui::Color32 = egui::Color32::from_rgb(248, 113, 113);
const MUTED: egui::Color32 = egui::Color32::from_rgb(148, 163, 184);
const DIMMED_TEXT: egui::Color32 = egui::Color32::from_rgb(96, 107, 122);
const DIMMED_NUM: egui::Color32 = egui::Color32::from_rgb(76, 86, 100);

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

/// Small icon-only button with a tooltip, using the Phosphor icon font.
fn icon_button(ui: &mut egui::Ui, icon: &str, tooltip: &str) -> bool {
    ui.add(egui::Button::new(icon).small())
        .on_hover_text(tooltip)
        .clicked()
}

fn command_row(
    ui: &mut egui::Ui,
    cmd: &mut config::Command,
    ci: usize,
    inherited_dim: bool,
    cmd_ops: &mut Vec<(usize, CmdOp)>,
    focused_cmd: &mut Option<usize>,
) -> bool {
    let mut mark_dirty = false;
    let dimmed = inherited_dim || !cmd.enabled;
    ui.horizontal(|ui| {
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
            .color(if dimmed { DIMMED_NUM } else { MUTED });
        ui.add_sized([28.0, 24.0], egui::Label::new(num_label))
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
        let width = (ui.available_width() - 225.0).max(160.0);
        let mut te = egui::TextEdit::multiline(&mut cmd.text)
            .id(egui::Id::new(("pullpilot_cmd_text", ci)))
            .desired_rows(1)
            .desired_width(width)
            .font(egui::TextStyle::Monospace)
            .hint_text("shell command");
        if dimmed {
            te = te.text_color(DIMMED_TEXT);
        }
        let te_resp = ui.add(te);
        if te_resp.has_focus() {
            *focused_cmd = Some(ci);
        }
        if te_resp.changed() {
            mark_dirty = true;
        }
        te_resp.context_menu(|ui| {
            if ui.button("Duplicate command").clicked() {
                cmd_ops.push((ci, CmdOp::Dup));
                ui.close_menu();
            }
            if ui.button("Delete command").clicked() {
                cmd_ops.push((ci, CmdOp::Del));
                ui.close_menu();
            }
        });
        if icon_button(ui, ph::COPY, "Duplicate command (Ctrl+D)") {
            cmd_ops.push((ci, CmdOp::Dup));
        }
        if icon_button(ui, ph::ARROW_UP, "Move command up") {
            cmd_ops.push((ci, CmdOp::Up));
        }
        if icon_button(ui, ph::ARROW_DOWN, "Move command down") {
            cmd_ops.push((ci, CmdOp::Down));
        }
        if icon_button(ui, ph::TRASH, "Delete command") {
            cmd_ops.push((ci, CmdOp::Del));
        }
    });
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
    MoveGroup(String, isize),
    MoveAction(String, String, isize),
    DeleteGroup(String),
    DeleteAction(String, String),
    Run(String, String),
}

#[derive(Clone)]
enum Confirm {
    DeleteGroup(String),
    DeleteAction(String, String),
}

#[derive(Clone, Copy, PartialEq)]
enum CmdOp {
    Del,
    Up,
    Down,
    Dup,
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
}

impl PullPilotApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        ctx.set_visuals(egui::Visuals::dark());
        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        ctx.set_style(style);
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
            Op::MoveGroup(gid, delta) => {
                if let Some(i) = self.config.groups.iter().position(|g| g.id == gid) {
                    let j = i as isize + delta;
                    if j >= 0 && (j as usize) < self.config.groups.len() {
                        self.config.groups.swap(i, j as usize);
                        self.mark_dirty();
                    }
                }
            }
            Op::MoveAction(gid, aid, delta) => {
                if let Some(g) = self.config.groups.iter_mut().find(|g| g.id == gid) {
                    if let Some(i) = g.actions.iter().position(|a| a.id == aid) {
                        let j = i as isize + delta;
                        if j >= 0 && (j as usize) < g.actions.len() {
                            g.actions.swap(i, j as usize);
                            self.mark_dirty();
                        }
                    }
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
                    if ui.button("Delete").clicked() {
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
                    self.config.groups.retain(|g| g.id != gid);
                    if self.selected.as_ref().map(|(g, _)| g == &gid).unwrap_or(false) {
                        self.selected = self.first_action_selection();
                    }
                    self.mark_dirty();
                }
                Confirm::DeleteAction(gid, aid) => {
                    if let Some(g) = self.config.groups.iter_mut().find(|g| g.id == gid) {
                        g.actions.retain(|a| a.id != aid);
                    }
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
                    self.mark_dirty();
                }
            }
        }
    }

    // ------------------------------------------------------------------ projects

    fn projects_panel(&mut self, ui: &mut egui::Ui, ops: &mut Vec<Op>) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Projects").strong().size(16.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(format!("{} Group", ph::PLUS))
                    .on_hover_text("Add a new group (project)")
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
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    "No groups yet. Click \"Add group\" to create one, then add actions and commands.",
                )
                .color(MUTED),
            );
            return;
        }
        let query = self.search.trim().to_lowercase();
        let visible = filter_groups(&self.config.groups, &query);
        let no_matches = !query.is_empty() && visible.iter().all(|v| v.is_none());
        let selected = self.selected.clone();
        let mut mark_dirty = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if no_matches {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(format!("No actions match \"{}\".", self.search.trim()))
                            .color(MUTED),
                    );
                    return;
                }
                for gi in 0..self.config.groups.len() {
                    let Some(action_indices) = visible[gi].clone() else {
                        continue;
                    };
                    let group = &mut self.config.groups[gi];
                    let gid = group.id.clone();
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 140.0).max(80.0);
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut group.name)
                                    .desired_width(w)
                                    .hint_text("Group name"),
                            );
                            if resp.changed() {
                                mark_dirty = true;
                            }
                            if icon_button(ui, ph::ARROW_UP, "Move group up") {
                                ops.push(Op::MoveGroup(gid.clone(), -1));
                            }
                            if icon_button(ui, ph::ARROW_DOWN, "Move group down") {
                                ops.push(Op::MoveGroup(gid.clone(), 1));
                            }
                            if icon_button(ui, ph::TRASH, "Delete group") {
                                ops.push(Op::DeleteGroup(gid.clone()));
                            }
                        });
                        if group.actions.is_empty() {
                            ui.label(
                                egui::RichText::new("No actions in this group yet.").small().color(MUTED),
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
                            let label = truncate_chars(&label, 30);
                            let display = if action.wsl { format!("{label}  ·  WSL") } else { label };
                            ui.horizontal(|ui| {
                                let resp = ui.add(egui::SelectableLabel::new(is_sel, display));
                                let resp = resp.on_hover_text("Right-click to duplicate or run");
                                if resp.clicked() {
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
                                            color: OK_GREEN,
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
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icon_button(ui, ph::ARROW_DOWN, "Move action down") {
                                            ops.push(Op::MoveAction(gid.clone(), aid.clone(), 1));
                                        }
                                        if icon_button(ui, ph::ARROW_UP, "Move action up") {
                                            ops.push(Op::MoveAction(gid.clone(), aid.clone(), -1));
                                        }
                                    },
                                );
                            });
                        }
                        ui.add_space(2.0);
                        if ui.button(format!("{} Add action", ph::PLUS)).clicked() {
                            ops.push(Op::AddAction(gid.clone()));
                        }
                    });
                    ui.add_space(4.0);
                }
            });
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
                    .color(MUTED),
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
        let mut run_clicked = false;
        let mut mark_dirty = false;

        egui::TopBottomPanel::bottom("run_bar")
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
                            color: OK_GREEN,
                            valign: egui::Align::Center,
                            ..Default::default()
                        },
                    );
                    label.append(
                        "  Run action",
                        0.0,
                        egui::TextFormat {
                            font_id,
                            color: egui::Color32::WHITE,
                            valign: egui::Align::Center,
                            ..Default::default()
                        },
                    );
                    let btn = egui::Button::new(label)
                        .fill(ACCENT)
                        .stroke(egui::Stroke::NONE)
                        .min_size(egui::vec2(160.0, 34.0));
                    if ui
                        .add_enabled(count > 0, btn)
                        .on_hover_text("Open Windows Terminal and run the commands in order")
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
                        .color(MUTED),
                    );
                    if let Some((msg, is_err)) = &status {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(msg)
                                    .small()
                                    .color(if *is_err { ERR_RED } else { OK_GREEN }),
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

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Project:").color(MUTED));
                    ui.label(egui::RichText::new(&group_name).strong());
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Action name").color(MUTED));
                    if ui
                        .add(egui::TextEdit::singleline(&mut action.name).desired_width(340.0))
                        .changed()
                    {
                        mark_dirty = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(format!("{} Delete action", ph::TRASH))
                                        .color(ERR_RED),
                                )
                                .small()
                                .min_size(egui::vec2(0.0, ui.spacing().interact_size.y * 1.25)),
                            )
                            .on_hover_text("Delete this action (asks for confirmation)")
                            .clicked()
                        {
                            ops.push(Op::DeleteAction(gid.clone(), aid.clone()));
                        }
                        if ui
                            .add(
                                egui::Button::new(format!("{} Duplicate action", ph::COPY))
                                    .small()
                                    .min_size(egui::vec2(0.0, ui.spacing().interact_size.y * 1.25)),
                            )
                            .on_hover_text(
                                "Copy this action with all its commands and settings (name gets \" (copy)\")",
                            )
                            .clicked()
                        {
                            ops.push(Op::DuplicateAction(gid.clone(), aid.clone()));
                        }
                    });
                });

                ui.add_space(8.0);
                if ui.checkbox(&mut action.wsl, "Run in WSL").changed() {
                    mark_dirty = true;
                }
                if action.wsl {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Distro").color(MUTED));
                        let current = action.wsl_distro.clone().filter(|d| !d.trim().is_empty());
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
                    ui.label(
                        egui::RichText::new(
                            "Commands are written to a bash script and launched through the WSL template (see Settings).",
                        )
                        .small()
                        .color(MUTED),
                    );
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Local directory").color(MUTED));
                    let mut cwd = action.cwd.clone().unwrap_or_default();
                    let hint = if action.wsl {
                        "optional, e.g. ~/projects/my-app"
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

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut action.stop_on_error, "Stop on first error")
                        .changed()
                    {
                        mark_dirty = true;
                    }
                    ui.add_space(16.0);
                    if ui
                        .checkbox(&mut action.keep_open, "Keep terminal tab open when done")
                        .changed()
                    {
                        mark_dirty = true;
                    }
                });

                ui.add_space(12.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Commands").strong().size(15.0));
                    ui.label(
                        egui::RichText::new("run top to bottom; a bare ssh host line runs the lines below it on that host")
                            .small()
                            .color(MUTED),
                    );
                });
                ui.add_space(4.0);
                if action.commands.is_empty() {
                    ui.label(
                        egui::RichText::new("No commands yet — add at least one below.")
                            .color(MUTED),
                    );
                }
                let plan = runner::display_plan(&action.commands);
                let mut cmd_ops: Vec<(usize, CmdOp)> = Vec::new();
                let mut focused_cmd: Option<usize> = None;
                for item in plan {
                    match item {
                        runner::DisplayItem::Local(ci) => {
                            if command_row(
                                ui,
                                &mut action.commands[ci],
                                ci,
                                false,
                                &mut cmd_ops,
                                &mut focused_cmd,
                            ) {
                                mark_dirty = true;
                            }
                        }
                        runner::DisplayItem::SshBlock { ssh, host, commands } => {
                            let ssh_on = action.commands[ssh].enabled;
                            ui.add_space(2.0);
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let header = ui.label(
                                    egui::RichText::new(runner::ssh_block_header(&host))
                                        .strong()
                                        .color(if ssh_on { ACCENT } else { DIMMED_TEXT }),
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
                                    &mut cmd_ops,
                                    &mut focused_cmd,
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
                                            &mut cmd_ops,
                                            &mut focused_cmd,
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
                for (ci, op) in cmd_ops {
                    match op {
                        CmdOp::Del => {
                            if ci < action.commands.len() {
                                action.commands.remove(ci);
                                mark_dirty = true;
                            }
                        }
                        CmdOp::Up => {
                            if ci > 0 && ci < action.commands.len() {
                                action.commands.swap(ci, ci - 1);
                                mark_dirty = true;
                            }
                        }
                        CmdOp::Down => {
                            if ci + 1 < action.commands.len() {
                                action.commands.swap(ci, ci + 1);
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

        egui::Frame::group(ui.style()).show(ui, |ui| {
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
                .color(MUTED),
            );
        });
        ui.add_space(8.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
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
                .color(MUTED),
            );
        });
        ui.add_space(8.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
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
                .color(MUTED),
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

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Files").strong());
            ui.add_space(2.0);
            let cpath = config::config_path();
            let ddir = paths::data_dir();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Config:").color(MUTED));
                ui.label(egui::RichText::new(cpath.display().to_string()).monospace().small());
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Run scripts & log:").color(MUTED));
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
            .color(MUTED),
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

        let mut ops: Vec<Op> = Vec::new();

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("PullPilot")
                        .heading()
                        .strong()
                        .color(ACCENT),
                );
                ui.add_space(14.0);
                ui.selectable_value(&mut self.tab, Tab::Actions, "Actions");
                ui.selectable_value(&mut self.tab, Tab::Settings, "Settings");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.dirty {
                        ui.label(egui::RichText::new("saving…").color(MUTED));
                    } else {
                        ui.label(egui::RichText::new("all changes saved").color(MUTED));
                    }
                });
            });
            ui.add_space(4.0);
        });

        match self.tab {
            Tab::Actions => {
                egui::SidePanel::left("projects")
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

        if let Some(c) = self.confirm.clone() {
            self.confirm_window(ctx, c);
        }

        for op in ops {
            self.apply(op);
        }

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
    fn ctrl_d_duplicates_only_the_focused_command() {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        ctx.set_fonts(fonts);
        ctx.set_visuals(egui::Visuals::dark());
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
}
