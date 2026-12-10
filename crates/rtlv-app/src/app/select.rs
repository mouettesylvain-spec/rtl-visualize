//! Selecting several signals on the canvas and turning them into a bundle rule (ADR-0008):
//! the selection, its bar and the "Create bundle" dialog.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use egui::{Align2, Margin, Rect, RichText, Ui, vec2};
use rtlv_db::{Design, InstId, ModuleKey, PortId};
use rtlv_heur::{RuleCandidate, RuleForm, RuleSpec};
use rtlv_render::Id;
use rtlv_scene::{IdTarget, ModuleScene};

use super::{App, Cmd, Out};
use crate::editor::Layer;
use crate::pipeline::Req;
use crate::remap;
use crate::state::NodePath;
use crate::widgets::{card, chip, dim, elide, floating, primary_button, strong};

/// A module of the current view that owns selected ports.
#[derive(Clone, Debug)]
struct PickModule {
    label: String,
    def_name: String,
    key: ModuleKey,
}

/// The signals selected on the canvas, as ports per module of the focus view.
#[derive(Default)]
pub(super) struct Selection {
    /// Focus module the selection belongs to.
    path: NodePath,
    /// `(instance, port name) -> port`; `None` = the focus module's own ports.
    ports: BTreeMap<(Option<u32>, String), PortId>,
    modules: BTreeMap<Option<u32>, PickModule>,
    /// Selected items as clicked (wires included); valid for `scene` only.
    items: HashSet<Id>,
    scene: usize,
    /// The module chosen by the user when the selection touches several.
    target: Option<Option<u32>>,
    /// Last plain click: the first Ctrl-click extends it.
    pub anchor: Option<Id>,
    /// Selected blocks and group boxes (for "Group", ADR-0015); valid for `scene` only.
    blocks: Vec<Id>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.ports.is_empty()
    }

    pub fn has_blocks(&self) -> bool {
        !self.blocks.is_empty()
    }

    fn count(&self, inst: Option<u32>) -> usize {
        self.ports.keys().filter(|(i, _)| *i == inst).count()
    }

    /// The module a bundle would be made in: the chosen one, else the one with most ports.
    fn target(&self) -> Option<Option<u32>> {
        if let Some(t) = self.target
            && self.count(t) > 0
        {
            return Some(t);
        }
        let mut best: Option<(usize, Option<u32>)> = None;
        for &m in self.modules.keys() {
            let n = self.count(m);
            if n > 0 && best.is_none_or(|b| n > b.0) {
                best = Some((n, m));
            }
        }
        best.map(|b| b.1)
    }

    fn names(&self, inst: Option<u32>) -> Vec<String> {
        let mut v: Vec<(&PortId, &String)> = self
            .ports
            .iter()
            .filter(|((i, _), _)| *i == inst)
            .map(|((_, n), p)| (p, n))
            .collect();
        v.sort_by_key(|(p, _)| p.0);
        v.into_iter().map(|(_, n)| n.clone()).collect()
    }
}

/// The "Create bundle" dialog.
#[derive(Clone, Debug)]
pub struct BundleDialog {
    pub module: ModuleKey,
    pub def_name: String,
    /// The selected port names.
    pub ports: Vec<String>,
    seq: u64,
    /// `None` while the worker is inferring.
    pub candidates: Option<Result<Vec<RuleCandidate>, String>>,
    pub chosen: usize,
    pub name: String,
    name_edited: bool,
    pub error: Option<String>,
}

impl BundleDialog {
    pub fn candidate(&self) -> Option<&RuleCandidate> {
        self.candidates.as_ref()?.as_ref().ok()?.get(self.chosen)
    }

    /// The rule as it would be saved.
    pub fn rule(&self) -> Option<RuleSpec> {
        let mut r = self.candidate()?.rule.clone();
        r.name = self.name.trim().to_owned();
        Some(r)
    }
}

fn form_title(f: RuleForm) -> &'static str {
    match f {
        RuleForm::Narrow => "Narrow: this prefix or suffix, these signals",
        RuleForm::AnySignal => "This prefix, any signal",
        RuleForm::General => "General: any prefix",
        RuleForm::Exact => "Exact: just these names",
    }
}

/// Scene item standing for a port: the pin, or the collapsed bundle holding it.
pub(super) fn pin_item(sc: &ModuleScene, inst: Option<InstId>, port: PortId) -> Option<Id> {
    sc.ids.port_id(inst, port).or_else(|| {
        (1..sc.ids.len() as u32).map(Id).find(|id| {
            matches!(sc.ids.get(*id), Some(IdTarget::Bundle { inst: i, members, .. })
                if *i == inst && members.contains(&port))
        })
    })
}

/// A child block or an instance group's box / frame (not its chevron).
pub(super) fn is_block(sc: &ModuleScene, id: Id) -> bool {
    match sc.ids.get(id) {
        Some(IdTarget::Module { inst: Some(_) }) => true,
        Some(IdTarget::Group { .. }) => sc.group_hit(id).is_some_and(|h| !h.chevron),
        _ => false,
    }
}

/// `(module, port name, port)` of every signal the items stand for (resolved modules only).
type Refs = Vec<(Option<u32>, ModuleKey, String, String, PortId)>;

impl App {
    fn refs_of(&self, sc: &ModuleScene, ids: &[Id]) -> Refs {
        let mut out = Refs::new();
        let Some(design) = self.design() else {
            return out;
        };
        for m in sc.port_refs(ids) {
            let Some(key) = m.module else { continue };
            let Ok(db) = design.module(&key) else {
                continue;
            };
            let by_name: BTreeMap<&str, u32> = db
                .ports
                .iter()
                .enumerate()
                .map(|(i, p)| (db.string(p.name), i as u32))
                .collect();
            for n in m.ports {
                if let Some(&p) = by_name.get(n.as_str()) {
                    out.push((m.inst.map(|i| i.0), key, m.def_name.clone(), n, PortId(p)));
                }
            }
        }
        out
    }

    /// Start over when the selection belongs to another view.
    fn selection_for(&mut self, path: &NodePath, sc: &Arc<ModuleScene>) {
        if self.picked.path != *path {
            self.picked = Selection {
                path: path.clone(),
                ..Selection::default()
            };
        }
        let at = Arc::as_ptr(sc) as usize;
        if self.picked.scene != at {
            self.picked.scene = at;
            self.picked.items.clear();
            self.picked.blocks.clear();
            self.picked.anchor = None;
        }
    }

    fn add_refs(&mut self, path: &NodePath, refs: Refs) {
        for (inst, key, def_name, name, port) in refs {
            let label = match inst {
                None => format!("{def_name} (this module)"),
                Some(i) => {
                    let mut p = path.clone();
                    p.push(i);
                    self.node_name(&p)
                }
            };
            self.picked.modules.insert(
                inst,
                PickModule {
                    label,
                    def_name,
                    key,
                },
            );
            self.picked.ports.insert((inst, name), port);
        }
    }

    /// Ctrl/Shift click.
    pub(super) fn toggle_signals(&mut self, path: &NodePath, sc: &Arc<ModuleScene>, id: Id) {
        self.selection_for(path, sc);
        if is_block(sc, id) {
            return self.toggle_block(sc, id);
        }
        let refs = self.refs_of(sc, &[id]);
        if refs.is_empty() {
            return;
        }
        if self.picked.is_empty()
            && let Some(a) = self.picked.anchor.take()
            && a != id
        {
            let first = self.refs_of(sc, &[a]);
            if !first.is_empty() {
                self.picked.items.insert(a);
                self.add_refs(path, first);
            }
        }
        let all = refs
            .iter()
            .all(|r| self.picked.ports.contains_key(&(r.0, r.3.clone())));
        if all {
            for r in &refs {
                self.picked.ports.remove(&(r.0, r.3.clone()));
            }
            self.picked.items.remove(&id);
        } else {
            self.picked.items.insert(id);
            self.add_refs(path, refs);
        }
    }

    /// Ctrl/Shift click on a block or group box: add it to, or remove it from, the blocks to
    /// group. The first one extends a plainly clicked block.
    fn toggle_block(&mut self, sc: &ModuleScene, id: Id) {
        let p = &mut self.picked;
        if p.blocks.is_empty()
            && let Some(a) = p.anchor.take()
            && a != id
            && is_block(sc, a)
        {
            p.blocks.push(a);
            p.items.insert(a);
        }
        if let Some(i) = p.blocks.iter().position(|b| *b == id) {
            p.blocks.remove(i);
            p.items.remove(&id);
        } else {
            p.blocks.push(id);
            p.items.insert(id);
        }
    }

    /// Selected blocks and group boxes of the scene on screen.
    pub fn picked_blocks(&self) -> Vec<Id> {
        match &self.cache.scene {
            Some((p, sc))
                if *p == self.picked.path && self.picked.scene == Arc::as_ptr(sc) as usize =>
            {
                self.picked.blocks.clone()
            }
            _ => Vec::new(),
        }
    }

    /// Instance names of the selected blocks (a group box stands for its members).
    pub fn picked_block_names(&self) -> Vec<String> {
        let blocks = self.picked_blocks();
        match &self.cache.scene {
            Some((_, sc)) if !blocks.is_empty() => sc.instance_names(&blocks),
            _ => Vec::new(),
        }
    }

    /// Shift-drag box: adds everything it touches. Wires count only when it touches no pin, so
    /// that boxing the pins of one block does not drag in the blocks at the other end.
    pub(super) fn box_select(&mut self, path: &NodePath, sc: &Arc<ModuleScene>, rect: [f32; 4]) {
        self.selection_for(path, sc);
        let all = sc.select_in_rect(rect);
        let wire = |id: &Id| {
            matches!(
                sc.ids.get(*id),
                Some(IdTarget::Net { .. } | IdTarget::Edge { .. })
            )
        };
        let mut ids: Vec<Id> = all.iter().copied().filter(|i| !wire(i)).collect();
        if ids.is_empty() {
            ids = all;
        }
        let refs = self.refs_of(sc, &ids);
        self.picked.items.extend(ids);
        self.add_refs(path, refs);
        // blocks and group boxes it holds whole
        let [x, y, w, h] = rect;
        let inside =
            |r: &[f32; 4]| r[0] >= x && r[1] >= y && r[0] + r[2] <= x + w && r[1] + r[3] <= y + h;
        for (_, id, r) in sc.movable() {
            if is_block(sc, *id) && inside(r) && !self.picked.blocks.contains(id) {
                self.picked.blocks.push(*id);
                self.picked.items.insert(*id);
            }
        }
    }

    /// A plain click replaces the selection; the next Ctrl-click extends from it.
    pub(super) fn anchor_selection(&mut self, path: &NodePath, sc: &Arc<ModuleScene>, id: Id) {
        self.clear_signal_selection();
        self.selection_for(path, sc);
        self.picked.anchor = Some(id);
    }

    pub fn clear_signal_selection(&mut self) {
        self.picked = Selection::default();
        self.dialog = None;
    }

    /// Carry the signal selection over to another version of the design, by names.
    pub(super) fn remap_selection(
        &mut self,
        from: (&Design, ModuleKey),
        to: (&Design, ModuleKey),
        same_root: bool,
    ) {
        let old = std::mem::take(&mut self.picked);
        if old.is_empty() || !same_root {
            return;
        }
        let Some(path) = remap::map_whole(from, to, &old.path) else {
            return;
        };
        let (Some(was), Some(is)) = (
            remap::module_at(from.0, from.1, &old.path),
            remap::module_at(to.0, to.1, &path),
        ) else {
            return;
        };
        let inst = |i: Option<u32>| match i {
            None => Some(None),
            Some(i) => remap::same_instance(&was, &is, i).map(Some),
        };
        let mut new = Selection {
            path: path.clone(),
            ..Selection::default()
        };
        for ((i, name), _) in old.ports {
            let Some(j) = inst(i) else { continue };
            let mut at = path.clone();
            at.extend(j);
            let Some(db) = remap::module_at(to.0, to.1, &at) else {
                continue;
            };
            let Some(port) = remap::port_named(&db, &name) else {
                continue;
            };
            if let Some(m) = old.modules.get(&i) {
                new.modules.insert(
                    j,
                    PickModule {
                        label: m.label.clone(),
                        def_name: db.def_name().to_owned(),
                        key: db.key(),
                    },
                );
                new.ports.insert((j, name), port);
            }
        }
        new.target = old.target.and_then(inst);
        self.picked = new;
    }

    /// Selected signals of the module a bundle would be made in.
    pub fn selected_signals(&self) -> Vec<String> {
        self.picked
            .target()
            .map_or_else(Vec::new, |t| self.picked.names(t))
    }

    /// Choose which module's selected ports are bundled (`None` = the focus module's).
    pub fn set_selection_target(&mut self, inst: Option<u32>) {
        self.picked.target = Some(inst);
    }

    pub(super) fn selection_marks(&self, sc: &Arc<ModuleScene>, out: &mut HashSet<Id>) {
        if self.picked.is_empty() {
            return;
        }
        if self.picked.scene == Arc::as_ptr(sc) as usize {
            out.extend(self.picked.items.iter().copied());
        }
        for ((inst, _), port) in &self.picked.ports {
            out.extend(pin_item(sc, inst.map(InstId), *port));
        }
    }

    pub fn open_bundle_dialog(&mut self) {
        let Some(t) = self.picked.target() else {
            return;
        };
        let ports = self.picked.names(t);
        let Some(m) = self.picked.modules.get(&t) else {
            return;
        };
        if ports.len() < 2 {
            return;
        }
        let (module, def_name) = (m.key, m.def_name.clone());
        self.infer_seq += 1;
        let seq = self.infer_seq;
        self.dialog = Some(BundleDialog {
            module,
            def_name,
            ports: ports.clone(),
            seq,
            candidates: None,
            chosen: 0,
            name: String::new(),
            name_edited: false,
            error: None,
        });
        self.send(Req::Infer { seq, module, ports });
    }

    pub(super) fn inferred(&mut self, seq: u64, res: Result<Vec<RuleCandidate>, String>) {
        let Some(d) = self.dialog.as_mut().filter(|d| d.seq == seq) else {
            return;
        };
        let chosen = res
            .as_ref()
            .ok()
            .and_then(|c| c.iter().position(RuleCandidate::is_exact))
            .unwrap_or(0);
        d.candidates = Some(res);
        self.choose_candidate(chosen);
    }

    pub fn choose_candidate(&mut self, i: usize) {
        let Some(d) = self.dialog.as_mut() else {
            return;
        };
        d.chosen = i;
        d.error = None;
        if !d.name_edited
            && let Some(base) = d.candidate().map(|c| c.rule.name.clone())
        {
            d.name = self.editor.unique_name(&base);
        }
    }

    pub fn set_bundle_name(&mut self, name: &str) {
        if let Some(d) = self.dialog.as_mut() {
            d.name = name.to_owned();
            d.name_edited = true;
            d.error = None;
        }
    }

    /// Save the chosen candidate to the user or workspace conventions and apply it.
    pub fn save_bundle(&mut self, layer: Layer) {
        let Some(rule) = self.dialog.as_ref().and_then(BundleDialog::rule) else {
            return;
        };
        match self.save_rule(layer, &rule) {
            Ok(()) => self.clear_signal_selection(),
            Err(e) => {
                if let Some(d) = self.dialog.as_mut() {
                    d.error = Some(e);
                }
            }
        }
    }

    pub(super) fn save_rule(&mut self, layer: Layer, rule: &RuleSpec) -> Result<(), String> {
        if rule.name.is_empty() {
            return Err("the rule needs a name".into());
        }
        let name = self.editor.add_rule(layer, rule)?;
        let file = match layer {
            Layer::User => &self.editor.user_path,
            _ => &self.editor.workspace_path,
        };
        self.notice = Some(match file {
            Some(p) => format!("saved rule {name} to {}", p.display()),
            None => format!("added rule {name} to the {} layer", layer.label()),
        });
        self.push_conventions();
        Ok(())
    }

    // ------------------------------------------------------------ drawing

    /// Floating bar over the canvas while signals are selected.
    pub(super) fn selection_bar(&self, ui: &Ui, area: Rect, out: &mut Out) {
        let Some(target) = self.picked.target() else {
            return;
        };
        let t = &self.theme;
        let n = self.picked.count(target);
        let at = area.center_bottom() - vec2(0.0, 64.0);
        let max = (area.width() - 40.0).max(240.0);
        floating(
            ui.ctx(),
            t,
            "selection_bar",
            at,
            Align2::CENTER_BOTTOM,
            |ui| {
                ui.set_max_width(max.min(640.0));
                let involved: Vec<(Option<u32>, usize)> = self
                    .picked
                    .modules
                    .keys()
                    .map(|&m| (m, self.picked.count(m)))
                    .filter(|m| m.1 > 0)
                    .collect();
                if involved.len() > 1 {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Bundle ports of").size(12.0).color(dim(t)));
                        for (m, k) in &involved {
                            let label = &self.picked.modules[m].label;
                            if ui
                                .selectable_label(
                                    *m == target,
                                    format!("{} ({k})", elide(label, 28)),
                                )
                                .clicked()
                            {
                                out.cmds.push(Cmd::SelectionTarget(*m));
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    let s = if n == 1 { "signal" } else { "signals" };
                    let label = &self.picked.modules[&target].label;
                    ui.label(strong(ui, format!("{n} {s} selected"), 13.0));
                    ui.label(
                        RichText::new(format!("in {}", elide(label, 30)))
                            .size(12.0)
                            .color(dim(t)),
                    )
                    .on_hover_text(self.picked.names(target).join("\n"));
                    if primary_button(ui, t, "Create bundle", n >= 2)
                        .on_disabled_hover_text("select at least two signals of one module")
                        .clicked()
                    {
                        out.cmds.push(Cmd::OpenBundle);
                    }
                    if ui.button("Clear selection").clicked() {
                        out.cmds.push(Cmd::ClearSelection);
                    }
                });
            },
        );
    }

    pub(super) fn bundle_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.clone() else {
            return;
        };
        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        let width = (screen.width() - 60.0).min(520.0);
        let mut open = true;
        let mut cmds = Vec::new();
        let before = d.name.clone();
        egui::Window::new("Create bundle")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .constrain_to(screen)
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{} signals of module {}",
                            d.ports.len(),
                            elide(&d.def_name, 40)
                        ))
                        .color(dim(&t)),
                    )
                    .wrap(),
                );
                egui::ScrollArea::vertical()
                    .id_salt("bundle_body")
                    .max_height((screen.height() - 230.0).max(160.0))
                    .show(ui, |ui| self.dialog_body(ui, &mut d, &mut cmds));
                if let Some(e) = &d.error {
                    ui.add(
                        egui::Label::new(RichText::new(e).color(ui.visuals().error_fg_color))
                            .wrap(),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let ready = d.candidate().is_some() && !d.name.trim().is_empty();
                    if primary_button(ui, &t, "Save to workspace", ready).clicked() {
                        cmds.push(Cmd::SaveBundle(Layer::Workspace));
                    }
                    if ui
                        .add_enabled(ready, egui::Button::new("Save to user"))
                        .clicked()
                    {
                        cmds.push(Cmd::SaveBundle(Layer::User));
                    }
                    if ui.button("Cancel").clicked() {
                        cmds.push(Cmd::CloseBundle);
                    }
                });
            });
        if d.name != before {
            self.set_bundle_name(&d.name);
        }
        if !open {
            cmds.push(Cmd::CloseBundle);
        }
        for c in cmds {
            self.run(c);
        }
    }

    fn dialog_body(&self, ui: &mut Ui, d: &mut BundleDialog, cmds: &mut Vec<Cmd>) {
        let t = &self.theme;
        let list = match &d.candidates {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("looking for a pattern…");
                });
                return;
            }
            Some(Err(e)) => {
                ui.add(
                    egui::Label::new(RichText::new(e).color(ui.visuals().error_fg_color)).wrap(),
                );
                return;
            }
            Some(Ok(c)) => c,
        };
        card(ui, t, |ui| {
            for (i, c) in list.iter().enumerate() {
                let verdict = if c.is_exact() {
                    "exact".to_owned()
                } else {
                    format!(
                        "{} extra, {} missed, {} bundles",
                        c.extras.len(),
                        c.misses.len(),
                        c.groups.len()
                    )
                };
                let text = format!("{}  ({verdict})", form_title(c.form));
                if ui.radio(d.chosen == i, text).clicked() {
                    cmds.push(Cmd::Candidate(i));
                }
            }
        });
        let Some(c) = list.get(d.chosen) else { return };
        ui.horizontal(|ui| {
            ui.label("Name");
            let r = ui.add(
                egui::TextEdit::singleline(&mut d.name)
                    .id_salt("bundle_name")
                    .margin(Margin::symmetric(8, 5))
                    .desired_width(260.0),
            );
            r.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Bundle name")
            });
        });
        let warn = ui.visuals().warn_fg_color;
        for layer in [Layer::Workspace, Layer::User] {
            for w in self.editor.name_warnings(d.name.trim(), layer) {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("warning: {w}"))
                            .size(12.0)
                            .color(warn),
                    )
                    .wrap(),
                );
            }
        }
        if self.state.session.raw {
            ui.label(
                RichText::new("Raw view is on: bundles show once it is switched off.")
                    .size(12.0)
                    .color(warn),
            );
        }
        card(ui, t, |ui| {
            for (title, names, accent) in [
                ("matches", &c.matches, t.accent[3]),
                ("extras", &c.extras, t.accent[4]),
                ("misses", &c.misses, t.accent[4]),
            ] {
                ui.horizontal(|ui| {
                    let quiet = names.is_empty();
                    chip(
                        ui,
                        t,
                        &format!("{title} {}", names.len()),
                        if quiet { t.text_dim } else { accent },
                    );
                });
                if !names.is_empty() {
                    egui::ScrollArea::vertical()
                        .id_salt(title)
                        .max_height(64.0)
                        .show(ui, |ui| {
                            let shown: Vec<String> = names.iter().map(|n| elide(n, 56)).collect();
                            ui.add(
                                egui::Label::new(
                                    RichText::new(shown.join("  ")).monospace().size(11.5),
                                )
                                .wrap(),
                            );
                        });
                }
            }
            if c.groups.len() > 1 {
                let groups: Vec<String> = c
                    .groups
                    .iter()
                    .map(|g| format!("{} ({})", elide(&g.name, 30), g.members.len()))
                    .collect();
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("bundles made: {}", groups.join(", ")))
                            .size(12.0)
                            .color(dim(t)),
                    )
                    .wrap(),
                );
            }
        });
        if let Some(rule) = d.rule() {
            card(ui, t, |ui| {
                ui.label(RichText::new("TOML").size(12.0).color(dim(t)));
                egui::ScrollArea::vertical()
                    .id_salt("bundle_toml")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(rule.to_toml_block()).monospace().size(11.5),
                            )
                            .wrap(),
                        );
                    });
            });
        }
        for (label, p) in [
            ("workspace file", &self.editor.workspace_path),
            ("user file", &self.editor.user_path),
        ] {
            if let Some(p) = p {
                let full = p.display().to_string();
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{label}: {}", elide(&full, 64)))
                            .size(11.5)
                            .color(dim(t)),
                    )
                    .truncate(),
                )
                .on_hover_text(full);
            }
        }
    }
}
