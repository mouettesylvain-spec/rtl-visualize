//! "Open in editor" from the info panel and the trace rows: where the sources are, which editor
//! to run and what to say when it does not work.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use super::App;
use crate::cli::project_dir;
use crate::launch::{
    EditorKind, OpenConfig, command_line, launch, load_config, resolve, save_choice,
};
use crate::pipeline::Source;
use crate::state::Action;

#[derive(Default)]
pub(super) struct Opener {
    /// `editor.toml`; `None`: settings live in memory only.
    path: Option<PathBuf>,
    pub config: OpenConfig,
    /// Working directory of the build that wrote the source paths, when this run made it.
    build_dir: Option<PathBuf>,
    /// Further places relative source paths are looked for.
    fallbacks: Vec<PathBuf>,
    /// Why the last launch failed and what was copied (shown until closed).
    failure: Option<(String, String)>,
    /// Neovim server address last sent by an editor (checked; passed as an argument only).
    pub received: Option<String>,
    /// `(location, outcome)` of launches under way.
    running: Vec<(String, Receiver<Result<(), String>>)>,
}

impl Opener {
    pub fn set_source(&mut self, source: &Source) {
        let cwd = std::env::current_dir().ok();
        self.build_dir = match source {
            // slang runs in our working directory
            Source::Sv { .. } => cwd.clone(),
            Source::Design(_) => None,
        };
        // an opened design does not record where it was built: look around it
        let project = project_dir(source);
        let project = std::path::absolute(&project).unwrap_or(project);
        self.fallbacks = cwd
            .into_iter()
            .chain(project.ancestors().map(PathBuf::from))
            .collect();
    }

    pub fn bases(&self) -> Vec<PathBuf> {
        match &self.build_dir {
            Some(d) => vec![d.clone()],
            None if self.fallbacks.is_empty() => std::env::current_dir().into_iter().collect(),
            None => self.fallbacks.clone(),
        }
    }
}

impl App {
    /// Use the editor settings file at `path` (see [`crate::launch`]).
    pub fn set_editor_config(&mut self, path: Option<PathBuf>) {
        self.open.path = path;
        if let Err(e) = self.reload_editor_config() {
            self.notice = Some(e);
        }
    }

    /// The editor "Open in editor" runs.
    pub fn editor_choice(&self) -> EditorKind {
        self.open.config.editor
    }

    fn reload_editor_config(&mut self) -> Result<(), String> {
        if let Some(p) = &self.open.path {
            self.open.config = load_config(p)?;
        }
        Ok(())
    }

    pub(super) fn choose_editor(&mut self, kind: EditorKind) {
        let saved = match &self.open.path {
            Some(p) => save_choice(p, kind).and_then(|()| self.reload_editor_config()),
            None => {
                self.open.config.editor = kind;
                Ok(())
            }
        };
        if let Err(e) = saved {
            self.notice = Some(e);
        }
    }

    /// Open `file` (as the database stores it) at `line`:`col` (0 = unknown) in the editor.
    pub fn open_in_editor(&mut self, file: &str, line: u32, col: u32) {
        let bases = self.open.bases();
        let found = resolve(file, &bases);
        let shown = found
            .as_ref()
            .map_or_else(|_| file.to_owned(), |p| p.display().to_string());
        let location = match col {
            0 => format!("{shown}:{line}"),
            c => format!("{shown}:{line}:{c}"),
        };
        // the file is read every time: edits to it apply at once
        let argv = found.and_then(|path| {
            self.reload_editor_config()?;
            // the editor that last spoke, else the one whose terminal started the viewer
            let nvim = self
                .open
                .received
                .clone()
                .or_else(|| std::env::var("NVIM").ok());
            let path = path.display().to_string();
            command_line(&self.open.config, &path, line, col, nvim.as_deref())
        });
        match argv {
            Err(why) => self.open_failed(&location, &why),
            Ok(argv) => {
                self.open.failure = None;
                self.notice = Some(format!("opening {location}"));
                let ctx = self.ctx.clone();
                let rx = launch(argv, bases.into_iter().next(), move || {
                    if let Some(c) = ctx {
                        c.request_repaint();
                    }
                });
                self.open.running.push((location, rx));
            }
        }
    }

    fn open_failed(&mut self, location: &str, why: &str) {
        self.dispatch(Action::Copy(location.to_owned()));
        self.open.failure = Some((why.to_owned(), location.to_owned()));
        self.notice = Some(format!(
            "location copied; cannot open in editor: {why} ({location})"
        ));
    }

    /// The card saying why the editor did not open; the status line is too short for it.
    pub(super) fn open_failure_card(&mut self, ctx: &egui::Context) {
        let Some((why, location)) = &self.open.failure else {
            return;
        };
        let mut open = true;
        egui::Window::new("Could not open the editor")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 56.0])
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.add(egui::Label::new(why).wrap());
                ui.add_space(4.0);
                ui.label("The location was copied to the clipboard:");
                ui.add(egui::Label::new(egui::RichText::new(location).monospace()).wrap());
            });
        if !open {
            self.open.failure = None;
        }
    }

    pub(super) fn poll_launches(&mut self) {
        let mut done = Vec::new();
        self.open
            .running
            .retain(|(location, rx)| match rx.try_recv() {
                Err(TryRecvError::Empty) => true,
                Ok(r) => {
                    done.push((location.clone(), r));
                    false
                }
                Err(TryRecvError::Disconnected) => false,
            });
        for (location, r) in done {
            match r {
                Ok(()) => self.notice = Some(format!("opened {location} in the editor")),
                Err(why) => self.open_failed(&location, &why),
            }
        }
    }
}
