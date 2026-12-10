//! Manual arrangement (ADR-0008): moved boxes and boundary tags, undo, reset, and the project
//! file `rtlv-layout.json`.

use std::path::{Path, PathBuf};

use egui::{Align2, Rect, RichText, Ui, vec2};
use rtlv_scene::{Arrangement, LAYOUT_FILE};

use super::{App, Cmd, Out};
use crate::pipeline::Req;
use crate::widgets::{dim, floating};

/// Layout changes that can be undone.
const UNDO_DEPTH: usize = 100;

#[derive(Default)]
pub(super) struct Layouts {
    /// `--project DIR`.
    pub project_override: Option<PathBuf>,
    pub project_dir: Option<PathBuf>,
    pub arrangement: Arrangement,
    undo: Vec<Arrangement>,
    /// The project file could not be read: it is left alone.
    pub error: Option<String>,
}

impl App {
    /// `--project DIR`: used instead of the directory derived from the design.
    pub fn set_project_override(&mut self, dir: Option<PathBuf>) {
        self.layout.project_override = dir;
    }

    pub fn project_dir(&self) -> Option<&Path> {
        self.layout.project_dir.as_deref()
    }

    /// Use `dir` as the project directory: its layout file is read and applied.
    pub fn set_project_dir(&mut self, dir: Option<PathBuf>) {
        let l = &mut self.layout;
        l.undo.clear();
        l.error = None;
        l.arrangement = match dir.as_deref().map(Arrangement::load) {
            Some(Ok(a)) => a,
            Some(Err(e)) => {
                eprintln!("rtlv: {e}");
                l.error = Some(format!("{LAYOUT_FILE} left untouched (not loaded): {e}"));
                Arrangement::default()
            }
            None => Arrangement::default(),
        };
        l.project_dir = dir;
        self.push_arrangement();
    }

    /// User positions currently applied.
    pub fn arrangement(&self) -> &Arrangement {
        &self.layout.arrangement
    }

    pub fn can_undo_layout(&self) -> bool {
        !self.layout.undo.is_empty()
    }

    /// Key of the arrangement of what is on screen: the module's definition name, or the
    /// focus component's path in the testbench view.
    fn arranged_key(&self) -> Option<String> {
        if self.testbench_shown() {
            return self.tb_scene().map(|s| s.path.clone());
        }
        self.current_scene().map(|(_, sc)| sc.def_name().to_owned())
    }

    /// Would undo change what is on screen?
    fn undo_shows_here(&self) -> bool {
        self.arranged_key().is_some_and(|k| {
            let now = &self.layout.arrangement;
            self.layout.undo.last().is_some_and(|a| {
                a.positions(&k) != now.positions(&k) || a.group_prefs(&k) != now.group_prefs(&k)
            })
        })
    }

    /// Does the module on screen have moved items, user groups or dismissed groups?
    pub fn is_arranged(&self) -> bool {
        self.arranged_key().is_some_and(|k| {
            let a = &self.layout.arrangement;
            a.positions(&k).is_some_and(|p| !p.is_empty())
                || a.group_prefs(&k).is_some_and(|g| !g.is_empty())
        })
    }

    /// An item was dropped at `pos`.
    pub(super) fn item_moved(&mut self, def_name: &str, key: &str, pos: [f32; 2]) {
        let before = self.layout.arrangement.clone();
        self.layout.arrangement.set(def_name, key, pos);
        self.remember(before);
        self.commit_layout();
    }

    pub fn undo_layout(&mut self) {
        if let Some(a) = self.layout.undo.pop() {
            self.layout.arrangement = a;
            self.commit_layout();
        }
    }

    /// Back to the automatic layout for the module on screen.
    pub fn reset_layout(&mut self) {
        let Some(def) = self.arranged_key() else {
            return;
        };
        let hinted = if self.testbench_shown() {
            self.tb_forget_order()
        } else {
            self.service.as_ref().is_some_and(|s| s.has_hint(&def))
        };
        if hinted && let Some(s) = self.service.as_mut() {
            s.forget_hint(&def);
        }
        let before = self.layout.arrangement.clone();
        if self.layout.arrangement.reset(&def) {
            self.remember(before);
            self.commit_layout();
        } else if hinted {
            self.push_arrangement();
        }
    }

    /// Is there anything "Reset layout" would undo on the module on screen: moved items, or an
    /// order kept from an earlier drawing?
    pub fn can_reset_layout(&self) -> bool {
        self.is_arranged()
            || (!self.testbench_shown()
                && self.current_scene().is_some_and(|(_, sc)| {
                    self.service
                        .as_ref()
                        .is_some_and(|s| s.has_hint(sc.def_name()))
                }))
    }

    pub(super) fn remember(&mut self, before: Arrangement) {
        if self.layout.undo.len() == UNDO_DEPTH {
            self.layout.undo.remove(0);
        }
        self.layout.undo.push(before);
    }

    /// Save the project file and rebuild the view.
    pub(super) fn commit_layout(&mut self) {
        if let (Some(dir), None) = (&self.layout.project_dir, &self.layout.error) {
            let saved = if self.layout.arrangement.is_empty() {
                self.layout.arrangement.save(dir)
            } else {
                std::fs::create_dir_all(dir).and_then(|()| self.layout.arrangement.save(dir))
            };
            if let Err(e) = saved {
                let m = format!("cannot save {}: {e}", dir.join(LAYOUT_FILE).display());
                eprintln!("rtlv: {m}");
                self.notice = Some(m);
            }
        }
        self.push_arrangement();
    }

    pub(super) fn push_arrangement(&mut self) {
        self.view_epoch += 1;
        self.tb_arrangement();
        if self.service.is_none() {
            return;
        }
        let a = self.layout.arrangement.clone();
        self.send(Req::Arrangement(a));
        // the tree shows the groups (user groups and dismissals live in the arrangement)
        self.refresh_children();
        if self.cache.scene.is_some() {
            let f = self.state.focus().clone();
            self.send(Req::Scene(f));
        }
    }

    /// Floating "undo / reset layout" buttons, shown once something has been moved.
    pub(super) fn layout_controls(&self, ui: &Ui, area: Rect, out: &mut Out) {
        let arranged = self.can_reset_layout();
        if !arranged && !self.undo_shows_here() {
            return;
        }
        let t = &self.theme;
        let at = area.left_top() + vec2(12.0, 12.0);
        floating(ui.ctx(), t, "layout_controls", at, Align2::LEFT_TOP, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Layout").size(12.0).color(dim(t)));
                if ui
                    .add_enabled(self.can_undo_layout(), egui::Button::new("Undo"))
                    .on_hover_text("Undo the last layout change (Ctrl+Z)")
                    .clicked()
                {
                    out.cmds.push(Cmd::UndoLayout);
                }
                if ui
                    .add_enabled(arranged, egui::Button::new("Reset layout"))
                    .on_hover_text("Back to the automatic layout for this module")
                    .clicked()
                {
                    out.cmds.push(Cmd::ResetLayout);
                }
            });
        });
    }
}
