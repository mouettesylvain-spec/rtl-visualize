//! Grouping suggestions (ADR-0008): computed by the worker for the module in the info panel,
//! proposed in a foldable section there, and applied only when accepted.

use std::collections::HashSet;
use std::sync::Arc;

use egui::{Align, Layout, RichText, Ui};
use rtlv_db::InstId;
use rtlv_heur::SuggestionKind;
use rtlv_render::Id;
use rtlv_scene::ModuleScene;

use super::{App, Cmd, Out, select::pin_item};
use crate::editor::Layer;
use crate::pipeline::SuggestRow;
use crate::state::{Action, Dismissed, NodePath};
use crate::widgets::{Icon, card, chip, dim, elide, icon_button, strong};

/// A suggestion of a module in the current view.
pub type SuggestionRef = (NodePath, String);

#[derive(Default)]
pub(super) struct Previews {
    /// Switched on with the "Preview" button.
    pub pinned: Option<SuggestionRef>,
    /// Under the pointer in the last frame.
    pub hovered: Option<SuggestionRef>,
}

fn kind_name(k: SuggestionKind) -> &'static str {
    match k {
        SuggestionKind::Prefix => "prefix",
        SuggestionKind::Indexed => "indexed",
        SuggestionKind::Suffix => "suffix",
    }
}

impl App {
    /// The module the info panel (and with it the suggestions) is about.
    pub fn info_path(&self) -> NodePath {
        self.state
            .selection()
            .cloned()
            .unwrap_or_else(|| self.state.focus().clone())
    }

    /// Suggestions on offer for the module in the info panel (dismissed ones left out).
    pub fn suggestion_rows(&self) -> Vec<&SuggestRow> {
        if self.state.session.raw {
            return Vec::new();
        }
        self.cache
            .suggestions
            .get(&self.info_path())
            .map_or_else(Vec::new, |d| {
                d.rows
                    .iter()
                    .filter(|r| {
                        !self
                            .state
                            .session
                            .dismissed
                            .contains(&r.suggestion.fingerprint)
                    })
                    .collect()
            })
    }

    fn suggestion(&self, s: &SuggestionRef) -> Option<&SuggestRow> {
        self.cache
            .suggestions
            .get(&s.0)?
            .rows
            .iter()
            .find(|r| r.suggestion.fingerprint == s.1)
    }

    /// Accept a suggestion: its rule is appended to the user or workspace conventions.
    pub fn accept_suggestion(&mut self, s: &SuggestionRef, layer: Layer) {
        let Some(row) = self.suggestion(s) else {
            return;
        };
        let mut rule = row.suggestion.rule.clone();
        // never silently replace a rule of any layer
        rule.name = self.editor.unique_name(&rule.name);
        self.previews = Previews::default();
        match self.save_rule(layer, &rule) {
            // the list stays up while it is recomputed: take the accepted one off at once
            Ok(_) => {
                if let Some(d) = self.cache.suggestions.get_mut(&s.0) {
                    d.rows.retain(|r| r.suggestion.fingerprint != s.1);
                }
            }
            Err(e) => self.notice = Some(e),
        }
    }

    pub fn dismiss_suggestion(&mut self, fingerprint: &str) {
        self.previews = Previews::default();
        let was = self.cache.suggestions.values().find_map(|d| {
            let r = d
                .rows
                .iter()
                .find(|r| r.suggestion.fingerprint == fingerprint)?;
            Some(Dismissed {
                module: d.module.clone(),
                name: r.suggestion.name.clone(),
                signals: r.names.clone(),
            })
        });
        if let Some(was) = was {
            self.state
                .session
                .dismissed_info
                .insert(fingerprint.to_owned(), was);
        }
        self.dispatch(Action::DismissSuggestion(fingerprint.to_owned()));
    }

    /// Switch the canvas preview of a suggestion on or off.
    pub fn preview_suggestion(&mut self, s: SuggestionRef) {
        self.previews.pinned = if self.previews.pinned.as_ref() == Some(&s) {
            None
        } else {
            Some(s)
        };
    }

    /// Items of the members of the previewed suggestion.
    pub(super) fn preview_marks(&self, sc: &Arc<ModuleScene>, out: &mut HashSet<Id>) {
        let focus: NodePath = sc.hier.insts.iter().map(|i| i.0).collect();
        for s in [&self.previews.pinned, &self.previews.hovered]
            .into_iter()
            .flatten()
        {
            let Some(row) = self.suggestion(s) else {
                continue;
            };
            let inst = if s.0 == focus {
                None
            } else if s.0.split_last().is_some_and(|(_, p)| p == &focus[..]) {
                s.0.last().map(|i| InstId(*i))
            } else {
                continue;
            };
            for p in &row.suggestion.members {
                out.extend(pin_item(sc, inst, *p));
            }
        }
    }

    /// The "Suggestions" section of the info panel.
    pub(super) fn suggestions_section(&self, ui: &mut Ui, out: &mut Out) {
        if self.state.session.raw {
            return;
        }
        let path = self.info_path();
        let Some(data) = self.cache.suggestions.get(&path) else {
            return;
        };
        if data.rows.is_empty() {
            return;
        }
        let t = &self.theme;
        let rows = self.suggestion_rows();
        let hidden: Vec<String> = data
            .rows
            .iter()
            .map(|r| r.suggestion.fingerprint.clone())
            .filter(|f| self.state.session.dismissed.contains(f))
            .collect();
        card(ui, t, |ui| {
            let open = self.state.session.suggestions_open;
            ui.horizontal(|ui| {
                let icon = if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                if icon_button(ui, t, icon, "toggle suggestions", 22.0, true).clicked() {
                    out.actions.push(Action::ToggleSuggestions);
                }
                ui.label(strong(ui, format!("Suggestions ({})", rows.len()), 13.5));
            });
            if !open {
                return;
            }
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "Ports of {} with similar names. Nothing changes until you accept.",
                        elide(&data.module, 28)
                    ))
                    .size(11.5)
                    .color(dim(t)),
                )
                .wrap(),
            );
            egui::ScrollArea::vertical()
                .id_salt(("suggestions", &path))
                .max_height(250.0)
                .show(ui, |ui| {
                    for row in &rows {
                        ui.push_id(&row.suggestion.fingerprint, |ui| {
                            self.suggestion_card(ui, &path, row, out)
                        });
                    }
                });
            if !hidden.is_empty()
                && ui
                    .small_button(format!("Restore {} dismissed", hidden.len()))
                    .clicked()
            {
                out.actions.push(Action::RestoreSuggestions(hidden.clone()));
            }
        });
    }

    fn suggestion_card(&self, ui: &mut Ui, path: &NodePath, row: &SuggestRow, out: &mut Out) {
        let t = &self.theme;
        let s = &row.suggestion;
        let id: SuggestionRef = (path.clone(), s.fingerprint.clone());
        let pinned = self.previews.pinned.as_ref() == Some(&id);
        let button = |ui: &mut Ui, text: &str, name: String, on: bool| {
            let r = ui.add(
                egui::Button::new(RichText::new(text).size(11.5))
                    .small()
                    .selected(on),
            );
            r.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone())
            });
            r.clicked()
        };
        let r = ui.scope(|ui| {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(strong(ui, elide(&s.name, 14), 12.5))
                    .on_hover_text(&s.name);
                chip(
                    ui,
                    t,
                    &format!("{} · {}", kind_name(s.kind), row.names.len()),
                    t.accent[0],
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Dismiss", format!("dismiss {}", s.name), false) {
                        out.cmds.push(Cmd::DismissSuggestion(s.fingerprint.clone()));
                    }
                });
            });
            let names: Vec<String> = row.names.iter().map(|n| elide(n, 30)).collect();
            ui.add(
                egui::Label::new(
                    RichText::new(names.join("  "))
                        .monospace()
                        .size(11.0)
                        .color(dim(t)),
                )
                .truncate(),
            )
            .on_hover_text(
                row.names
                    .iter()
                    .take(40)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().button_padding.x = 3.0;
                if button(
                    ui,
                    "Preview",
                    format!("preview suggestion {}", s.name),
                    pinned,
                ) {
                    out.cmds.push(Cmd::PreviewSuggestion(id.clone()));
                }
                ui.add_space(3.0);
                ui.label(RichText::new("Accept:").size(11.5).color(dim(t)));
                for (layer, word) in [(Layer::Workspace, "workspace"), (Layer::User, "user")] {
                    if button(ui, word, format!("accept {} to {word}", s.name), false) {
                        out.cmds.push(Cmd::AcceptSuggestion(id.clone(), layer));
                    }
                }
            });
        });
        let rect = r.response.rect;
        if ui.rect_contains_pointer(rect) {
            out.hovered_suggestion = Some(id);
        }
    }
}
