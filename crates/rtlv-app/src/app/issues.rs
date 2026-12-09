//! The Issues list (ADR-0011): unconnected items of the module on screen or of the whole
//! design, and going to one of them. The markers toggle controls it together with the markers.

use std::collections::HashSet;
use std::sync::Arc;

use egui::{
    Align2, CornerRadius, FontId, Pos2, RichText, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use rtlv_render::{Id, Theme};
use rtlv_scene::{DesignIssues, Issue, ModuleIssues, ModuleScene, Severity};

use super::{App, Cmd, Out};
use crate::canvas::{CanvasBackend, Target};
use crate::state::{Action, NodePath};
use crate::theme::color;
use crate::widgets::{clipped_text, dim, row};

const ROW_H: f32 = 40.0;

/// The issue the user went to.
struct Focus {
    root: usize,
    path: NodePath,
    issue: Issue,
    /// Found, expanded to and framed; from then on it is only kept lit.
    done: bool,
}

#[derive(Default)]
pub(super) struct IssueView {
    /// The right panel shows the list.
    pub open: bool,
    /// The list covers the whole design.
    pub design: bool,
    focus: Option<Focus>,
}

impl IssueView {
    /// Drop the highlighted issue (another design, another top, markers off).
    pub fn forget(&mut self) {
        self.focus = None;
    }
}

/// `2 warnings, 5 notes`.
pub fn counts(issues: &[Issue]) -> String {
    let w = issues
        .iter()
        .filter(|i| i.severity == Severity::Warning)
        .count();
    let n = issues.len() - w;
    let s = |n: usize| if n == 1 { "" } else { "s" };
    format!("{w} warning{}, {n} note{}", s(w), s(n))
}

fn severity_word(s: Severity) -> &'static str {
    match s {
        Severity::Warning => "warning",
        Severity::Info => "note",
    }
}

/// Accessible text of one row of the list.
pub fn issue_label(i: &Issue) -> String {
    format!(
        "issue {}: {} {} in {}",
        severity_word(i.severity),
        i.what(),
        i.label(),
        i.path
    )
}

/// Triangle for a warning, diamond for a note: the shapes the canvas uses.
fn shape(ui: &Ui, t: &Theme, at: Pos2, s: Severity) {
    let r = 5.0;
    let (points, c) = match s {
        Severity::Warning => (
            vec![
                at + vec2(0.0, -r),
                at + vec2(r, r * 0.8),
                at + vec2(-r, r * 0.8),
            ],
            t.warn_marker(),
        ),
        Severity::Info => (
            vec![
                at + vec2(0.0, -r),
                at + vec2(r, 0.0),
                at + vec2(0.0, r),
                at + vec2(-r, 0.0),
            ],
            t.dim_marker(),
        ),
    };
    ui.painter()
        .add(Shape::convex_polygon(points, color(c), Stroke::NONE));
}

impl App {
    /// Show the Issues list in the right panel (or the info again).
    pub fn show_issues(&mut self, open: bool) {
        self.issues.open = open;
    }

    pub fn issues_shown(&self) -> bool {
        self.issues.open && self.state.session.markers
    }

    /// Cover the whole design (`true`) or the module on screen.
    pub fn set_issue_scope(&mut self, design: bool) {
        self.issues.design = design;
    }

    /// Unconnected items of the module on screen, once computed.
    pub fn module_issues(&self) -> Option<&ModuleIssues> {
        self.cache.issues.get(self.state.focus())?.as_deref().ok()
    }

    /// Unconnected items of the whole design, once asked for (the list is open) and computed.
    pub fn design_issues(&self) -> Option<&DesignIssues> {
        self.cache.design_issues.as_ref()?.as_deref().ok()
    }

    /// The issue the view was last taken to, while it is highlighted.
    pub fn issue_focus(&self) -> Option<&Issue> {
        self.issues.focus.as_ref().map(|f| &f.issue)
    }

    /// Go to `issue`: show its module, expand what hides it, highlight and frame it.
    pub fn focus_issue(&mut self, issue: Issue) {
        let Some(design) = self.design() else {
            return;
        };
        let Some(root) = design.roots().iter().position(|r| r.1 == issue.hier.root) else {
            return;
        };
        let path: NodePath = issue.hier.insts.iter().map(|i| i.0).collect();
        self.touched();
        self.close_trace();
        self.clear_signal_selection();
        if self.state.selection().is_some() {
            self.dispatch(Action::Select(None));
        }
        self.go_to(root, path.clone());
        self.issues.focus = Some(Focus {
            root,
            path,
            issue,
            done: false,
        });
        self.try_issue();
    }

    /// Stop highlighting the issue.
    pub(super) fn clear_issue(&mut self) {
        if self.issues.focus.take().is_some() && self.trace.is_none() {
            self.canvas.set_highlight(HashSet::new());
            self.sync_canvas_selection();
        }
    }

    pub(super) fn has_issue_focus(&self) -> bool {
        self.issues.focus.is_some()
    }

    /// Finish going to an issue once its module is on screen.
    pub(super) fn try_issue(&mut self) {
        let Some(f) = self.issues.focus.as_ref().filter(|f| !f.done) else {
            return;
        };
        if f.root != self.state.session.root || f.path != *self.state.focus() {
            self.issues.focus = None;
            return;
        }
        let Some((p, sc)) = &self.cache.scene else {
            return;
        };
        if *p != f.path {
            return;
        }
        let sc = sc.clone();
        let Some(found) = sc.locate(&f.issue) else {
            return;
        };
        let new: Vec<(String, String)> = found
            .expand
            .iter()
            .map(|k| (k.module.to_hex(), k.bundle.clone()))
            .filter(|k| !self.state.session.bundle_expanded.contains(k))
            .collect();
        if !new.is_empty() {
            self.dispatch(Action::ExpandBundles(new));
            return;
        }
        let busy = self.service.as_ref().is_some_and(|s| !s.is_idle());
        if !found.expand.is_empty() && busy {
            return;
        }
        let label = f.issue.label();
        if let Some(f) = &mut self.issues.focus {
            f.done = true;
        }
        if found.ids.is_empty() {
            self.notice = Some(format!("{label} is not drawn in this view"));
            return;
        }
        self.canvas
            .set_highlight(found.ids.iter().copied().collect());
        self.sync_canvas_selection();
        self.canvas.frame(&Target {
            items: found.ids,
            around: None,
        });
    }

    /// What of the highlighted issue to light in the new scene `sc` of module `p`.
    pub(super) fn issue_lit(&mut self, p: &NodePath, sc: &ModuleScene) -> HashSet<Id> {
        let Some(f) = self.issues.focus.as_ref().filter(|f| f.done) else {
            return HashSet::new();
        };
        match sc.locate(&f.issue).filter(|_| f.path == *p) {
            Some(found) => found.ids.into_iter().collect(),
            None => {
                self.issues.focus = None;
                HashSet::new()
            }
        }
    }

    /// Scene item the highlighted issue selects.
    pub(super) fn issue_item(&self) -> Option<Id> {
        let f = self.issues.focus.as_ref().filter(|f| f.done)?;
        let (p, sc) = self.cache.scene.as_ref()?;
        (self.trace.is_none() && *p == f.path)
            .then(|| sc.locate(&f.issue)?.ids.first().copied())
            .flatten()
    }

    /// The list, in the right panel.
    pub(super) fn issues_panel(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        let here = self.cache.issues.get(self.state.focus());
        let all = self.cache.design_issues.as_ref();
        ui.horizontal(|ui| {
            for (design, name) in [(false, "This module"), (true, "Whole design")] {
                let n = match (design, here, all) {
                    (false, Some(Ok(m)), _) => format!(" ({})", m.issues.len()),
                    (true, _, Some(Ok(d))) => format!(" ({})", d.issues.len()),
                    _ => String::new(),
                };
                if ui
                    .selectable_label(self.issues.design == design, format!("{name}{n}"))
                    .clicked()
                {
                    out.cmds.push(Cmd::IssueScope(design));
                }
            }
        });
        let note = |ui: &mut Ui, s: &str| {
            ui.add(egui::Label::new(RichText::new(s).size(12.0).color(dim(t))).wrap())
        };
        let list: Result<(&[Issue], Option<String>), Option<&String>> = if self.issues.design {
            match all {
                Some(Ok(d)) => {
                    let unknown = (!d.unknown.is_empty()).then(|| {
                        format!(
                            "{} of {} modules could not be analysed and are not listed",
                            d.unknown.len(),
                            d.modules
                        )
                    });
                    Ok((&d.issues, unknown))
                }
                Some(Err(e)) => Err(Some(e)),
                None => Err(None),
            }
        } else {
            match here {
                Some(Ok(m)) => {
                    let unknown = (!m.known).then(|| {
                        "The connectivity of this module is not known (its sources were not \
                         completely analysed): nothing is claimed about it."
                            .to_owned()
                    });
                    Ok((&m.issues, unknown))
                }
                Some(Err(e)) => Err(Some(e)),
                None => Err(None),
            }
        };
        let (issues, unknown) = match list {
            Ok(l) => l,
            Err(e) => {
                note(ui, e.map_or("loading…", String::as_str));
                return;
            }
        };
        ui.label(
            RichText::new(counts(issues))
                .size(12.5)
                .color(color(t.text)),
        );
        if let Some(u) = &unknown {
            let r = note(ui, u);
            if let Some(Ok(d)) = all.filter(|_| self.issues.design) {
                let list: Vec<String> = d
                    .unknown
                    .iter()
                    .take(30)
                    .map(|(def, path)| format!("{def} ({path})"))
                    .collect();
                r.on_hover_text(list.join("\n"));
            }
        }
        if issues.is_empty() {
            if unknown.is_none() {
                note(ui, "Nothing is left unconnected.");
            }
            return;
        }
        note(
            ui,
            "Warnings: a value is taken that nothing provides. Notes: a value is provided \
             that nothing takes.",
        );
        let design = self.issues.design;
        let selected = self.issue_focus();
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical()
            .id_salt(("issues", design))
            .auto_shrink(false)
            .show_rows(ui, ROW_H, issues.len(), |ui, range| {
                for i in &issues[range] {
                    issue_row(ui, t, i, design, selected == Some(i), out);
                }
            });
    }
}

fn issue_row(ui: &mut Ui, t: &Theme, i: &Issue, design: bool, selected: bool, out: &mut Out) {
    let (rect, resp) = row(ui, t, ROW_H, selected, issue_label(i));
    if selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.5, color(t.select)),
            StrokeKind::Inside,
        );
    }
    shape(
        ui,
        t,
        pos2(rect.left() + 11.0, rect.top() + 13.0),
        i.severity,
    );
    let open = !i.file.is_empty();
    let w = rect.width() - 28.0 - if open { 42.0 } else { 0.0 };
    clipped_text(
        ui,
        pos2(rect.left() + 22.0, rect.top() + 13.0),
        Align2::LEFT_CENTER,
        &format!("{}  {}", i.label(), i.what()),
        FontId::proportional(12.5),
        color(t.text),
        w,
    );
    let file = i.file.rsplit('/').next().unwrap_or(&i.file);
    let font = FontId::proportional(11.0);
    let mut place = format!("{file}:{}", i.line);
    if design {
        // the end of a hierarchical path says the most: drop leading scopes until it fits
        let width = |s: &str| {
            ui.fonts(|f| f.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE))
                .size()
                .x
        };
        let mut rest = i.path.as_str();
        let mut shown = format!("{rest}  ·  {place}");
        while width(&shown) > w {
            let Some((_, tail)) = rest.split_once('.') else {
                break;
            };
            rest = tail;
            shown = format!("\u{2026}{rest}  ·  {place}");
        }
        place = shown;
    }
    clipped_text(
        ui,
        pos2(rect.left() + 22.0, rect.top() + 29.0),
        Align2::LEFT_CENTER,
        &place,
        font,
        dim(t),
        w,
    );
    let mut opened = false;
    if open {
        let at = egui::Rect::from_min_size(
            pos2(rect.right() - 44.0, rect.center().y - 10.0),
            vec2(38.0, 20.0),
        );
        let b = ui.interact(at, resp.id.with("open"), Sense::click());
        ui.painter().rect_stroke(
            at,
            CornerRadius::same(6),
            Stroke::new(1.0, color(if b.hovered() { t.select } else { t.border })),
            StrokeKind::Inside,
        );
        ui.painter().text(
            at.center(),
            Align2::CENTER_CENTER,
            "open",
            FontId::proportional(11.0),
            color(t.text),
        );
        let name = format!("open issue {} at {}:{}", i.label(), i.file, i.line);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone()));
        if b.on_hover_text("Open in editor").clicked() {
            opened = true;
            out.cmds
                .push(Cmd::OpenSource(i.file.clone(), i.line, i.col));
        }
    }
    if resp.clicked() && !opened {
        out.cmds.push(Cmd::Issue(Arc::new(i.clone())));
    }
    resp.on_hover_text(format!("{}\n{}:{}", issue_label(i), i.file, i.line));
}
