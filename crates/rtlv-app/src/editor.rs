//! Convention editor model (pure, no egui): layered rule lists, validation through
//! `ConventionSet::from_toml`, format-preserving edits of the layer files (ADR-0012), undo,
//! TOML import/export and the effective merged set.
//!
//! Layers: presets (read-only, priority 0) < user (1) < workspace (2); a rule with the same name
//! in a higher layer replaces the lower one (see `ConventionSet::merge`). Each editable layer is
//! the text of its file; a change edits only the `[[bundle]]` block concerned (see
//! `rtlv_heur::replace_block` and friends). A change that does not validate is rejected as a
//! whole: nothing is written, the editor keeps its state and records the error.

use std::path::{Path, PathBuf};

use rtlv_heur::{
    BundleBlock, ConventionError, ConventionSet, PRESET_SOURCES, Rule, RuleSpec, all_presets,
    insert_block, list_blocks, remove_block, replace_block,
};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

/// Changes that can be undone.
const UNDO_DEPTH: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    Preset,
    User,
    Workspace,
}

impl Layer {
    pub fn label(self) -> &'static str {
        match self {
            Layer::Preset => "preset",
            Layer::User => "user",
            Layer::Workspace => "workspace",
        }
    }
}

/// Editable form of one bundle rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleDraft {
    pub name: String,
    pub pattern: String,
    pub group_by: String,
    pub min_members: usize,
    pub required: Vec<String>,
    pub master: Vec<String>,
    pub slave: Vec<String>,
    pub color: String,
}

impl Default for RuleDraft {
    fn default() -> Self {
        RuleDraft {
            name: String::new(),
            pattern: String::new(),
            group_by: String::new(),
            min_members: 2,
            required: Vec::new(),
            master: Vec::new(),
            slave: Vec::new(),
            color: String::new(),
        }
    }
}

impl From<&Rule> for RuleDraft {
    fn from(r: &Rule) -> Self {
        RuleDraft {
            name: r.name.clone(),
            pattern: r.pattern.clone(),
            group_by: r.group_by.clone().unwrap_or_default(),
            min_members: r.min_members,
            required: r.required.clone(),
            master: r.master.clone(),
            slave: r.slave.clone(),
            color: r.color.clone().unwrap_or_default(),
        }
    }
}

fn basic_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                o.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn list(v: &[String]) -> String {
    let items: Vec<String> = v.iter().map(|s| basic_str(s)).collect();
    format!("[{}]", items.join(", "))
}

/// Serialize drafts as a `rtlv-conventions.toml` document.
/// `[instance_groups] min_members` of a conventions file that parses (ADR-0015).
fn group_min_of(text: &str) -> Option<usize> {
    let t: toml::Table = text.parse().ok()?;
    let n = t.get("instance_groups")?.get("min_members")?.as_integer()?;
    usize::try_from(n).ok()
}

pub fn to_toml(rules: &[RuleDraft]) -> String {
    let mut s = String::from("schema_version = 1\n");
    for r in rules {
        s.push_str("\n[[bundle]]\n");
        s.push_str(&format!("name = {}\n", basic_str(&r.name)));
        s.push_str(&format!("match = {}\n", basic_str(&r.pattern)));
        if !r.group_by.is_empty() {
            s.push_str(&format!("group_by = {}\n", basic_str(&r.group_by)));
        }
        s.push_str(&format!("min_members = {}\n", r.min_members));
        if !r.required.is_empty() {
            s.push_str(&format!("required = {}\n", list(&r.required)));
        }
        if !r.master.is_empty() || !r.slave.is_empty() {
            s.push_str(&format!(
                "roles = {{ master = {}, slave = {} }}\n",
                list(&r.master),
                list(&r.slave)
            ));
        }
        if !r.color.is_empty() {
            s.push_str(&format!("color = {}\n", basic_str(&r.color)));
        }
    }
    s
}

/// Parse + validate a TOML document into drafts.
pub fn parse_layer(text: &str) -> Result<(Vec<RuleDraft>, Vec<String>), ConventionError> {
    let set = ConventionSet::from_toml(text)?;
    let warns = set
        .warnings()
        .iter()
        .map(|w| match w.line {
            Some(l) => format!("line {l}: {}", w.message),
            None => w.message.clone(),
        })
        .collect();
    Ok((set.rules().iter().map(RuleDraft::from).collect(), warns))
}

/// The `[[bundle]]` block of a new rule.
pub fn block_of(d: &RuleDraft) -> String {
    let text = to_toml(std::slice::from_ref(d));
    let at = text.find("[[bundle]]").unwrap_or(0);
    text[at..].trim_end().to_owned()
}

/// The rule a single block describes.
fn draft_of_block(block: &str) -> Result<RuleDraft, String> {
    let (rules, _) =
        parse_layer(&format!("schema_version = 1\n{block}\n")).map_err(|e| e.message)?;
    rules
        .into_iter()
        .next()
        .ok_or_else(|| "the block holds no rule".to_owned())
}

/// Replace the value of `key` in place (its comments stay), add it, or (`None`) remove it.
fn set_value(table: &mut dyn toml_edit::TableLike, key: &str, new: Option<Value>) {
    let Some(mut new) = new else {
        table.remove(key);
        return;
    };
    match table.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *new.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(new);
        }
        None => {
            table.insert(key, Item::Value(new));
        }
    }
}

fn string_value(s: &str) -> Option<Value> {
    (!s.is_empty()).then(|| {
        // regexes read best as literal strings
        let literal = (s.contains('\\') && !s.contains('\'') && !s.contains(char::is_control))
            .then(|| format!("'{s}'").parse::<Value>().ok())
            .flatten();
        literal.unwrap_or_else(|| Value::from(s))
    })
}

fn array_value(v: &[String]) -> Option<Value> {
    (!v.is_empty()).then(|| Value::Array(v.iter().map(String::as_str).collect::<Array>()))
}

/// `block` rewritten to describe `new`: only the values that differ are touched, so comments,
/// unknown keys and the layout of everything else stay.
pub fn patch_block(block: &str, new: &RuleDraft) -> Result<String, String> {
    let old = draft_of_block(block)?;
    if old == *new {
        return Ok(block.to_owned());
    }
    let mut doc: DocumentMut = block
        .parse()
        .map_err(|e| format!("cannot edit block: {e}"))?;
    let table: &mut Table = doc
        .get_mut("bundle")
        .and_then(Item::as_array_of_tables_mut)
        .and_then(|a| a.get_mut(0))
        .ok_or("cannot edit block: not a [[bundle]] block")?;
    if old.name != new.name {
        set_value(table, "name", Some(Value::from(new.name.as_str())));
    }
    if old.pattern != new.pattern {
        let v = string_value(&new.pattern).unwrap_or_else(|| Value::from(""));
        set_value(table, "match", Some(v));
    }
    if old.group_by != new.group_by {
        set_value(table, "group_by", string_value(&new.group_by));
    }
    if old.min_members != new.min_members {
        let n = i64::try_from(new.min_members).unwrap_or(i64::MAX);
        set_value(table, "min_members", Some(Value::from(n)));
    }
    if old.required != new.required {
        set_value(table, "required", array_value(&new.required));
    }
    if old.color != new.color {
        set_value(table, "color", string_value(&new.color));
    }
    if old.master != new.master || old.slave != new.slave {
        if new.master.is_empty() && new.slave.is_empty() && !table.contains_key("roles") {
            // nothing to say
        } else if let Some(roles) = table.get_mut("roles").and_then(Item::as_table_like_mut) {
            if old.master != new.master {
                set_value(roles, "master", array_value(&new.master));
            }
            if old.slave != new.slave {
                set_value(roles, "slave", array_value(&new.slave));
            }
            if roles.is_empty() {
                table.remove("roles");
            }
        } else {
            let mut roles = InlineTable::new();
            for (k, v) in [("master", &new.master), ("slave", &new.slave)] {
                if let Some(v) = array_value(v) {
                    roles.insert(k, v);
                }
            }
            set_value(table, "roles", Some(Value::InlineTable(roles)));
        }
    }
    let mut out = doc.to_string().trim_end().to_owned();
    // an implied `group_by = "pfx"` may stop being implied when the regex changes
    let got = draft_of_block(&out)?;
    if got.group_by != new.group_by && !new.group_by.is_empty() {
        let mut doc: DocumentMut = out.parse().map_err(|e| format!("cannot edit block: {e}"))?;
        if let Some(t) = doc
            .get_mut("bundle")
            .and_then(Item::as_array_of_tables_mut)
            .and_then(|a| a.get_mut(0))
        {
            set_value(t, "group_by", string_value(&new.group_by));
        }
        out = doc.to_string().trim_end().to_owned();
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorAction {
    Add(Layer, RuleDraft),
    Edit(Layer, usize, RuleDraft),
    Delete(Layer, usize),
    /// Copy the preset rule of this name into the user layer (overriding the preset).
    CopyToUser(String),
    /// Copy the block of a rule to another layer as written (`replace`: over a rule of the same
    /// name there).
    Copy {
        from: Layer,
        name: String,
        to: Layer,
        replace: bool,
    },
    /// [`EditorAction::Copy`], then remove the original (user and workspace only).
    Move {
        from: Layer,
        name: String,
        to: Layer,
        replace: bool,
    },
    /// Add to `to` a copy of a rule, changed to `draft` (the original stays).
    CopyEdited {
        from: Layer,
        name: String,
        to: Layer,
        draft: RuleDraft,
    },
    /// Merge the rules of a TOML document into a layer: rules of the same name are replaced,
    /// others added; the rest of the file stays. An empty layer takes the document as written.
    Import(Layer, String),
}

/// What one change did to one layer file, to take it back.
#[derive(Clone, Debug)]
struct FileChange {
    layer: Layer,
    path: Option<PathBuf>,
    /// Content before (`None`: there was no file).
    before: Option<String>,
    after: String,
}

#[derive(Clone, Debug)]
struct Change {
    label: String,
    files: Vec<FileChange>,
}

/// Why a layer file cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileProblem {
    /// The file, when it is one.
    pub path: Option<PathBuf>,
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for FileProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(p) = &self.path {
            write!(f, "{}", p.display())?;
            if let Some(l) = self.line {
                write!(f, ":{l}")?;
            }
            write!(f, ": ")?;
        } else if let Some(l) = self.line {
            write!(f, "line {l}: ")?;
        }
        write!(f, "{}", self.message)
    }
}

/// Where a rule is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSource {
    /// `None`: a built-in preset, or a layer without a file.
    pub path: Option<PathBuf>,
    /// File name of a built-in preset.
    pub preset: Option<&'static str>,
    /// First line of the `[[bundle]]` block (`None`: the file is not written in blocks).
    pub line: Option<usize>,
}

impl RuleSource {
    pub fn describe(&self) -> String {
        let at = self.line.map(|l| format!(":{l}")).unwrap_or_default();
        match (self.preset, &self.path) {
            (Some(p), _) => format!("built-in preset {p}.toml{at}"),
            (None, Some(p)) => format!("{}{at}", p.display()),
            (None, None) => format!("not saved to a file{at}"),
        }
    }
}

struct PresetBlock {
    file: &'static str,
    block: BundleBlock,
}

/// One row of the rule list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleRow {
    pub layer: Layer,
    pub index: usize,
    pub rule: RuleDraft,
    /// A higher layer defines a rule of the same name (this one is not effective).
    pub overridden_by: Option<Layer>,
}

pub struct Editor {
    pub user: Vec<RuleDraft>,
    pub workspace: Vec<RuleDraft>,
    presets: Vec<RuleDraft>,
    preset_blocks: Vec<PresetBlock>,
    pub user_path: Option<PathBuf>,
    pub workspace_path: Option<PathBuf>,
    /// Where the workspace conventions used to live; read while `workspace_path` does not exist.
    pub workspace_fallback: Option<PathBuf>,
    /// Last rejected change (message includes the line when known).
    pub error: Option<String>,
    /// Warnings of the user and workspace files.
    pub warnings: Vec<String>,
    /// User and workspace file as last read or written (`None`: no file). Of a layer without a
    /// path this is the layer itself.
    seen: [Option<String>; 2],
    /// Why the user / workspace file could not be read: such a file is never written.
    broken: [Option<FileProblem>; 2],
    /// The `[[bundle]]` blocks of each file, or why it cannot be edited block by block.
    blocks: [Result<Vec<BundleBlock>, String>; 2],
    warns: [Vec<FileProblem>; 2],
    /// `[instance_groups] min_members` of the user / workspace file, when it sets it
    /// (ADR-0015; not a rule, so kept beside them).
    group_min: [Option<usize>; 2],
    undo: Vec<Change>,
}

/// Outcome of [`Editor::reload_changed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reloaded {
    /// Nothing on disk differs.
    Same,
    /// New rules are in effect; the message of the problem this fixed, if any.
    Applied(Option<String>),
    /// A file cannot be read (any more).
    Broken(String),
}

/// Index of an editable layer in per-file state.
fn slot(l: Layer) -> usize {
    (l == Layer::Workspace) as usize
}

impl Default for Editor {
    fn default() -> Self {
        Editor::new(None, None)
    }
}

/// `$XDG_CONFIG_HOME/rtlv/rtlv-conventions.toml` or `~/.config/rtlv/rtlv-conventions.toml`.
pub fn default_user_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rtlv").join("rtlv-conventions.toml"))
}

pub const FILE_NAME: &str = "rtlv-conventions.toml";

impl Editor {
    pub fn new(user_path: Option<PathBuf>, workspace_path: Option<PathBuf>) -> Editor {
        let preset_blocks = PRESET_SOURCES
            .iter()
            .flat_map(|(file, text)| {
                list_blocks(text)
                    .expect("built-in presets are valid")
                    .into_iter()
                    .map(|block| PresetBlock { file, block })
            })
            .collect();
        let mut e = Editor {
            user: Vec::new(),
            workspace: Vec::new(),
            presets: all_presets().rules().iter().map(RuleDraft::from).collect(),
            preset_blocks,
            user_path,
            workspace_path,
            workspace_fallback: None,
            error: None,
            warnings: Vec::new(),
            seen: [None, None],
            broken: [None, None],
            blocks: [Ok(Vec::new()), Ok(Vec::new())],
            warns: [Vec::new(), Vec::new()],
            group_min: [None, None],
            undo: Vec::new(),
        };
        e.reload();
        e
    }

    /// The file a layer is read from: its own, or the old workspace location while the new one
    /// does not exist.
    pub fn read_path(&self, layer: Layer) -> Option<PathBuf> {
        match layer {
            Layer::Preset => None,
            Layer::User => self.user_path.clone(),
            Layer::Workspace => match (&self.workspace_path, &self.workspace_fallback) {
                (Some(p), Some(old)) if !p.exists() && old.exists() => Some(old.clone()),
                (p, _) => p.clone(),
            },
        }
    }

    /// The file a layer is written to.
    fn write_path(&self, layer: Layer) -> Option<PathBuf> {
        match layer {
            Layer::Preset => None,
            Layer::User => self.user_path.clone(),
            Layer::Workspace => self.workspace_path.clone(),
        }
    }

    /// Re-read both layer files (missing file = empty layer; a bad file is reported in
    /// `error`, its layer stays empty and read-only).
    pub fn reload(&mut self) {
        self.error = None;
        for layer in [Layer::User, Layer::Workspace] {
            self.reload_layer(layer);
        }
    }

    /// Load again whichever layer file differs from what was last read or written.
    pub fn reload_changed(&mut self) -> Reloaded {
        let mut out = Reloaded::Same;
        for layer in [Layer::User, Layer::Workspace] {
            let Some(path) = self.read_path(layer) else {
                continue;
            };
            if read_text(&path) == Ok(self.seen[slot(layer)].clone())
                && self.broken[slot(layer)].is_none()
            {
                continue;
            }
            let was = self.read_only(layer);
            if self.error_is_load() {
                self.error = None;
            }
            self.reload_layer(layer);
            if let Some(why) = self.read_only(layer) {
                if was.as_ref() != Some(&why) {
                    return Reloaded::Broken(why);
                }
            } else {
                let fixed = match &out {
                    Reloaded::Applied(w) => w.clone().or(was),
                    _ => was,
                };
                out = Reloaded::Applied(fixed);
            }
        }
        out
    }

    fn reload_layer(&mut self, layer: Layer) {
        let path = self.read_path(layer);
        let text = match &path {
            Some(p) => read_text(p),
            None => Ok(self.seen[slot(layer)].clone()),
        };
        self.load(layer, path, text);
    }

    /// Take `text` as the content of a layer.
    fn load(&mut self, layer: Layer, path: Option<PathBuf>, text: Result<Option<String>, String>) {
        let i = slot(layer);
        let problem = |line, message| FileProblem {
            path: path.clone(),
            line,
            message,
        };
        let parsed = match &text {
            Ok(Some(t)) => ConventionSet::from_toml(t).map(Some).or_else(|e| {
                // a file of comments only holds no rules
                match list_blocks(t) {
                    Ok(b) if b.is_empty() => Ok(None),
                    _ => Err(problem(e.line, e.message)),
                }
            }),
            Ok(None) => Ok(None),
            Err(e) => Err(problem(None, e.clone())),
        };
        let (rules, broken, warns) = match parsed {
            Ok(Some(set)) => {
                let warns = set
                    .warnings()
                    .iter()
                    .map(|w| problem(w.line, w.message.clone()))
                    .collect();
                (
                    set.rules().iter().map(RuleDraft::from).collect(),
                    None,
                    warns,
                )
            }
            Ok(None) => (Vec::new(), None, Vec::new()),
            Err(e) => {
                self.error = Some(format!("{}: {e}", layer.label()));
                (Vec::new(), Some(e), Vec::new())
            }
        };
        self.blocks[i] = match &text {
            Ok(Some(t)) if broken.is_none() => list_blocks(t).map_err(|e| e.to_string()),
            _ => Ok(Vec::new()),
        };
        self.group_min[i] = match (&text, &broken) {
            (Ok(Some(t)), None) => group_min_of(t),
            _ => None,
        };
        self.seen[i] = text.ok().flatten();
        self.broken[i] = broken;
        self.warns[i] = warns;
        self.warnings = self
            .warns
            .iter()
            .flatten()
            .map(ToString::to_string)
            .collect();
        *self.layer_mut(layer).expect("editable") = rules;
    }

    /// Content of a layer file as last read or written, parsable or not.
    pub fn text(&self, layer: Layer) -> Option<&str> {
        match layer {
            Layer::Preset => None,
            l => self.seen[slot(l)].as_deref(),
        }
    }

    /// Why a layer file cannot be read, with its place.
    pub fn problem(&self, layer: Layer) -> Option<&FileProblem> {
        match layer {
            Layer::Preset => None,
            l => self.broken[slot(l)].as_ref(),
        }
    }

    /// Warnings of a layer file.
    pub fn file_warnings(&self, layer: Layer) -> &[FileProblem] {
        match layer {
            Layer::Preset => &[],
            l => &self.warns[slot(l)],
        }
    }

    /// Why nothing may be written to this layer (its file cannot be read), if so.
    pub fn read_only(&self, layer: Layer) -> Option<String> {
        self.problem(layer).map(|why| {
            format!(
                "{} file is read-only until it is fixed and reloaded. {why}",
                layer.label()
            )
        })
    }

    /// Is `error` just the report of a file that cannot be read (see [`Editor::read_only`])?
    pub fn error_is_load(&self) -> bool {
        [Layer::User, Layer::Workspace].into_iter().any(|l| {
            self.broken[slot(l)]
                .as_ref()
                .is_some_and(|why| self.error == Some(format!("{}: {why}", l.label())))
        })
    }

    /// Does the file of a layer differ from what was last read or written?
    fn differs(&self, layer: Layer) -> bool {
        self.read_path(layer)
            .is_some_and(|p| read_text(&p).as_ref() != Ok(&self.seen[slot(layer)]))
    }

    /// Refuse to write a layer when that would lose what is on disk: the file cannot be read,
    /// or it changed since it was loaded (then it is loaded again).
    fn check_unchanged(&mut self, layer: Layer) -> Result<(), String> {
        if let Some(why) = self.read_only(layer) {
            return Err(why);
        }
        if !self.differs(layer) {
            return Ok(());
        }
        self.reload_layer(layer);
        Err(self.read_only(layer).unwrap_or_else(|| {
            format!(
                "the {} file changed on disk: it was reloaded and nothing was written; try again",
                layer.label()
            )
        }))
    }

    /// Write validated text as the content of a layer (to its file if it has one, keeping the
    /// previous content as `.bak`). `None` removes the file.
    fn store(&mut self, layer: Layer, text: Option<&str>) -> Result<(), String> {
        if layer == Layer::Preset {
            return Err("presets are read-only".into());
        }
        let Some(p) = self.write_path(layer) else {
            self.load(layer, None, Ok(text.map(str::to_owned)));
            return Ok(());
        };
        match text {
            Some(t) => write_with_backup(&p, t),
            None => remove_with_backup(&p),
        }
        .map_err(|e| format!("cannot save {}: {e}", p.display()))?;
        self.reload_layer(layer);
        Ok(())
    }

    /// Write new layer contents (all or nothing) and remember how to take them back.
    fn commit(&mut self, label: String, new: Vec<(Layer, String)>) -> Result<(), String> {
        let mut files: Vec<FileChange> = Vec::new();
        for (layer, after) in new {
            if self.text(layer) == Some(after.as_str()) {
                continue;
            }
            // the last line of defence: what does not load is never written
            ConventionSet::from_toml(&after).map_err(|e| e.to_string())?;
            let path = self.write_path(layer);
            let before = match &path {
                Some(p) => read_text(p)?,
                None => self.seen[slot(layer)].clone(),
            };
            if let Err(e) = self.store(layer, Some(&after)) {
                for f in files.iter().rev() {
                    let _ = self.store(f.layer, f.before.as_deref());
                }
                return Err(e);
            }
            files.push(FileChange {
                layer,
                path,
                before,
                after,
            });
        }
        if !files.is_empty() {
            self.undo.push(Change { label, files });
            if self.undo.len() > UNDO_DEPTH {
                self.undo.remove(0);
            }
        }
        Ok(())
    }

    /// What [`Editor::undo`] would take back.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|c| c.label.as_str())
    }

    /// Take back the latest change. Refused (and forgotten) when a file it wrote has changed
    /// since. Returns what was undone.
    pub fn undo(&mut self) -> Result<String, String> {
        let change = self.undo.pop().ok_or("nothing to undo")?;
        for f in &change.files {
            let now = match &f.path {
                Some(p) => read_text(p),
                None => Ok(self.seen[slot(f.layer)].clone()),
            };
            if f.path != self.write_path(f.layer) || now != Ok(Some(f.after.clone())) {
                self.reload_layer(f.layer);
                let why = format!(
                    "cannot undo \"{}\": the {} file has changed since; nothing was written",
                    change.label,
                    f.layer.label()
                );
                self.error = Some(why.clone());
                return Err(why);
            }
        }
        for f in change.files.iter().rev() {
            if let Err(e) = self.store(f.layer, f.before.as_deref()) {
                self.error = Some(e.clone());
                return Err(e);
            }
        }
        self.error = None;
        Ok(change.label)
    }

    /// Position of the rule called `name` in a layer.
    pub fn index_of(&self, layer: Layer, name: &str) -> Option<usize> {
        self.layer(layer).iter().position(|r| r.name == name)
    }

    fn layer_mut(&mut self, l: Layer) -> Option<&mut Vec<RuleDraft>> {
        match l {
            Layer::Preset => None,
            Layer::User => Some(&mut self.user),
            Layer::Workspace => Some(&mut self.workspace),
        }
    }

    pub fn layer(&self, l: Layer) -> &[RuleDraft] {
        match l {
            Layer::Preset => &self.presets,
            Layer::User => &self.user,
            Layer::Workspace => &self.workspace,
        }
    }

    fn block(&self, layer: Layer, index: usize) -> Option<&BundleBlock> {
        match layer {
            Layer::Preset => {
                let name = &self.presets.get(index)?.name;
                self.preset_blocks
                    .iter()
                    .find(|b| b.block.name == *name)
                    .map(|b| &b.block)
            }
            l => self.blocks[slot(l)].as_ref().ok()?.get(index),
        }
    }

    /// The `[[bundle]]` block of a rule as written.
    pub fn block_text(&self, layer: Layer, index: usize) -> Option<&str> {
        self.block(layer, index).map(|b| b.text.as_str())
    }

    /// Where rule `index` of a layer is written.
    pub fn source(&self, layer: Layer, index: usize) -> RuleSource {
        let preset = (layer == Layer::Preset)
            .then(|| {
                let name = &self.presets.get(index)?.name;
                self.preset_blocks
                    .iter()
                    .find(|b| b.block.name == *name)
                    .map(|b| b.file)
            })
            .flatten();
        RuleSource {
            path: self.read_path(layer),
            preset,
            line: self.block(layer, index).map(|b| b.first_line),
        }
    }

    /// Merged conventions (presets < user < workspace). Never fails: layers are validated
    /// before they are stored.
    pub fn effective(&self) -> ConventionSet {
        let parse = |r: &[RuleDraft], i: usize| {
            ConventionSet::from_toml(&self.layer_toml(r, i))
                .unwrap_or_else(|_| ConventionSet::empty())
        };
        ConventionSet::merge(
            all_presets(),
            parse(&self.user, 0),
            parse(&self.workspace, 1),
        )
    }

    /// `[instance_groups] min_members` a layer file sets (ADR-0015).
    pub fn instance_group_min(&self, layer: Layer) -> Option<usize> {
        match layer {
            Layer::Preset => None,
            l => self.group_min[slot(l)],
        }
    }

    /// Rules of layer slot `i` as TOML, with the layer's instance group setting.
    fn layer_toml(&self, rules: &[RuleDraft], i: usize) -> String {
        let mut t = to_toml(rules);
        if let Some(n) = self.group_min[i] {
            t.push_str(&format!("\n[instance_groups]\nmin_members = {n}\n"));
        }
        t
    }

    /// Only rule `index` of `layer` (for its match preview).
    pub fn alone(&self, layer: Layer, index: usize) -> Option<ConventionSet> {
        let rule = self.layer(layer).get(index)?;
        ConventionSet::from_toml(&to_toml(std::slice::from_ref(rule))).ok()
    }

    /// The merged set as if `draft` were added to / replaced rule `index` of `layer`
    /// (live preview of an unsaved form). `Err` = the draft does not validate.
    pub fn effective_with(
        &self,
        layer: Layer,
        index: Option<usize>,
        draft: &RuleDraft,
    ) -> Result<ConventionSet, String> {
        if layer == Layer::Preset {
            return Err("presets are read-only".into());
        }
        let mut layers = [self.user.clone(), self.workspace.clone()];
        let v = &mut layers[slot(layer)];
        match index {
            Some(i) if i < v.len() => v[i] = draft.clone(),
            _ => v.push(draft.clone()),
        }
        let parse = |r: &[RuleDraft], i: usize| {
            ConventionSet::from_toml(&self.layer_toml(r, i)).map_err(|e| e.to_string())
        };
        Ok(ConventionSet::merge(
            all_presets(),
            parse(&layers[0], 0)?,
            parse(&layers[1], 1)?,
        ))
    }

    /// Layers that define a rule called `name`, lowest first.
    pub fn layers_with(&self, name: &str) -> Vec<Layer> {
        [Layer::Preset, Layer::User, Layer::Workspace]
            .into_iter()
            .filter(|l| self.layer(*l).iter().any(|r| r.name == name))
            .collect()
    }

    /// `base`, or `base_2`, `base_3`... : a name no layer uses yet.
    pub fn unique_name(&self, base: &str) -> String {
        let mut name = base.to_owned();
        let mut k = 2;
        while !self.layers_with(&name).is_empty() {
            name = format!("{base}_{k}");
            k += 1;
        }
        name
    }

    /// What saving a rule called `name` to `target` does to rules of the same name.
    pub fn name_warnings(&self, name: &str, target: Layer) -> Vec<String> {
        self.layers_with(name)
            .into_iter()
            .map(|l| match l.cmp(&target) {
                std::cmp::Ordering::Less => format!(
                    "saving to {} replaces the {} rule `{name}`",
                    target.label(),
                    l.label()
                ),
                std::cmp::Ordering::Equal => format!(
                    "the {} file already has `{name}`: it is saved under a new name",
                    l.label()
                ),
                std::cmp::Ordering::Greater => format!(
                    "saved to {}, the {} rule `{name}` would override it (no effect)",
                    target.label(),
                    l.label()
                ),
            })
            .collect()
    }

    /// Append a rule to the user or workspace file (the rest of the file is kept as written).
    /// Returns the name it was saved under. Nothing changes on error.
    pub fn add_rule(&mut self, layer: Layer, rule: &RuleSpec) -> Result<String, String> {
        if layer == Layer::Preset {
            return Err("presets are read-only".into());
        }
        // appending is safe on whatever is on disk now, so outside changes are kept
        if self.read_only(layer).is_none() && self.differs(layer) {
            self.reload_layer(layer);
        }
        if let Some(why) = self.read_only(layer) {
            return Err(why);
        }
        let existing = self.text(layer).unwrap_or_default().to_owned();
        let mut rule = rule.clone();
        let base = rule.name.clone();
        let mut k = 2;
        while self.index_of(layer, &rule.name).is_some() {
            rule.name = format!("{base}_{k}");
            k += 1;
        }
        let in_file = |e: ConventionError| format!("{} conventions file: {e}", layer.label());
        let text = insert_block(&existing, rule.to_toml_block().trim_end()).map_err(in_file)?;
        self.commit(
            format!("add {} to {}", rule.name, layer.label()),
            vec![(layer, text)],
        )?;
        self.error = None;
        Ok(rule.name)
    }

    /// A layer as a TOML document: its file as written, or just the header when empty.
    pub fn export(&self, l: Layer) -> String {
        match self.text(l) {
            Some(t) if !t.trim().is_empty() => t.to_owned(),
            _ => to_toml(self.layer(l)),
        }
    }

    /// All rules, preset first, with override markers.
    pub fn rows(&self) -> Vec<RuleRow> {
        let mut rows = Vec::new();
        for layer in [Layer::Preset, Layer::User, Layer::Workspace] {
            for (index, rule) in self.layer(layer).iter().enumerate() {
                let same = |r: &RuleDraft| r.name == rule.name;
                let overridden_by = [Layer::Workspace, Layer::User]
                    .into_iter()
                    .filter(|h| *h > layer)
                    .find(|h| self.layer(*h).iter().any(same))
                    .or_else(|| {
                        self.layer(layer)[index + 1..]
                            .iter()
                            .any(same)
                            .then_some(layer)
                    });
                rows.push(RuleRow {
                    layer,
                    index,
                    rule: rule.clone(),
                    overridden_by,
                });
            }
        }
        rows
    }

    /// Which rule of this name is in effect, and why.
    pub fn status(&self, row: &RuleRow) -> String {
        let name = &row.rule.name;
        let mine = row.layer.label();
        if let Some(winner) = row.overridden_by {
            let i = self
                .layer(winner)
                .iter()
                .rposition(|r| r.name == *name)
                .unwrap_or(0);
            let at = self.source(winner, i).describe();
            return if winner == row.layer {
                format!("Not in effect: a later rule named `{name}` in the same file wins ({at}).")
            } else {
                format!(
                    "Not in effect: the {w} rule `{name}` wins ({at}), because rules of the same \
                     name replace each other and {w} is above {mine}.",
                    w = winner.label()
                )
            };
        }
        let beaten: Vec<&str> = self
            .layers_with(name)
            .into_iter()
            .filter(|l| *l < row.layer)
            .map(Layer::label)
            .collect();
        if beaten.is_empty() {
            format!("In effect: no other layer has a rule named `{name}`.")
        } else {
            format!(
                "In effect: it replaces the {} rule `{name}`, because {mine} is the higher layer.",
                beaten.join(" and ")
            )
        }
    }

    /// Apply an edit and save the layer file(s). `Ok(true)` = layers changed (re-apply the
    /// conventions); on `Err` nothing changed and `self.error` holds the message.
    pub fn apply(&mut self, a: EditorAction) -> Result<bool, String> {
        let targets = match &a {
            EditorAction::Add(l, _)
            | EditorAction::Edit(l, ..)
            | EditorAction::Delete(l, _)
            | EditorAction::Import(l, _) => vec![*l],
            EditorAction::CopyToUser(_) => vec![Layer::User],
            EditorAction::Copy { to, .. } | EditorAction::CopyEdited { to, .. } => vec![*to],
            EditorAction::Move { from, to, .. } => vec![*to, *from],
        };
        let done = targets
            .into_iter()
            .filter(|l| *l != Layer::Preset)
            .try_for_each(|l| self.check_unchanged(l))
            .and_then(|()| self.try_apply(a));
        match done {
            Ok(()) => {
                self.error = None;
                Ok(true)
            }
            Err(e) => {
                self.error = Some(e.clone());
                Err(e)
            }
        }
    }

    fn writable(l: Layer) -> Result<(), String> {
        if l == Layer::Preset {
            Err("presets are read-only; use \"copy to user\"".to_owned())
        } else {
            Ok(())
        }
    }

    /// Name and block of rule `index`, for an edit in place.
    fn written(&self, l: Layer, index: usize) -> Result<(String, String), String> {
        Self::writable(l)?;
        if index >= self.layer(l).len() {
            return Err(format!("no rule #{index} in {} layer", l.label()));
        }
        if let Err(why) = &self.blocks[slot(l)] {
            return Err(format!("{} conventions file: {why}", l.label()));
        }
        let b = self
            .block(l, index)
            .ok_or_else(|| format!("no [[bundle]] block #{index} in {} layer", l.label()))?;
        Ok((b.name.clone(), b.text.clone()))
    }

    fn block_named(&self, l: Layer, name: &str) -> Result<(usize, String), String> {
        let i = self
            .layer(l)
            .iter()
            .rposition(|r| r.name == name)
            .ok_or_else(|| format!("no {} rule `{name}`", l.label()))?;
        let b = self
            .block(l, i)
            .ok_or_else(|| format!("the {} file is not written in [[bundle]] blocks", l.label()))?;
        Ok((i, b.text.clone()))
    }

    /// The text of layer `to` with `block` (the rule `name`) added or, if allowed, replaced.
    fn placed(&self, to: Layer, name: &str, block: &str, replace: bool) -> Result<String, String> {
        Self::writable(to)?;
        let text = self.text(to).unwrap_or_default();
        let in_file = |e: ConventionError| format!("{} conventions file: {e}", to.label());
        match self.index_of(to, name) {
            Some(_) if replace => replace_block(text, name, block).map_err(in_file),
            Some(_) => Err(format!("the {} file already has `{name}`", to.label())),
            None => insert_block(text, block).map_err(in_file),
        }
    }

    fn duplicate(l: Layer, name: &str) -> String {
        format!("duplicate rule name `{name}` in {} layer", l.label())
    }

    fn try_apply(&mut self, a: EditorAction) -> Result<(), String> {
        let (label, new) = match a {
            EditorAction::Add(l, d) => {
                Self::writable(l)?;
                if self.index_of(l, &d.name).is_some() {
                    return Err(Self::duplicate(l, &d.name));
                }
                let text = self.placed(l, &d.name, &block_of(&d), false)?;
                (format!("add {} to {}", d.name, l.label()), vec![(l, text)])
            }
            EditorAction::Edit(l, i, d) => {
                let (name, block) = self.written(l, i)?;
                if self
                    .layer(l)
                    .iter()
                    .enumerate()
                    .any(|(j, r)| j != i && r.name == d.name && d.name != name)
                {
                    return Err(Self::duplicate(l, &d.name));
                }
                let block = patch_block(&block, &d)?;
                let text = replace_block(self.text(l).unwrap_or_default(), &name, &block)
                    .map_err(|e| format!("{} conventions file: {e}", l.label()))?;
                (format!("edit {name} in {}", l.label()), vec![(l, text)])
            }
            EditorAction::Delete(l, i) => {
                let (name, _) = self.written(l, i)?;
                let text = remove_block(self.text(l).unwrap_or_default(), &name)
                    .map_err(|e| format!("{} conventions file: {e}", l.label()))?;
                (format!("delete {name} from {}", l.label()), vec![(l, text)])
            }
            EditorAction::CopyToUser(name) => {
                return self.try_apply(EditorAction::Copy {
                    from: Layer::Preset,
                    name,
                    to: Layer::User,
                    replace: true,
                });
            }
            EditorAction::Copy {
                from,
                name,
                to,
                replace,
            } => {
                if from == to {
                    return Err("the rule is already in that layer".into());
                }
                let (_, block) = self.block_named(from, &name)?;
                let text = self.placed(to, &name, &block, replace)?;
                (format!("copy {name} to {}", to.label()), vec![(to, text)])
            }
            EditorAction::Move {
                from,
                name,
                to,
                replace,
            } => {
                Self::writable(from)?;
                if from == to {
                    return Err("the rule is already in that layer".into());
                }
                let (_, block) = self.block_named(from, &name)?;
                let target = self.placed(to, &name, &block, replace)?;
                let source = remove_block(self.text(from).unwrap_or_default(), &name)
                    .map_err(|e| format!("{} conventions file: {e}", from.label()))?;
                (
                    format!("move {name} to {}", to.label()),
                    vec![(to, target), (from, source)],
                )
            }
            EditorAction::CopyEdited {
                from,
                name,
                to,
                draft,
            } => {
                if self.index_of(to, &draft.name).is_some() {
                    return Err(Self::duplicate(to, &draft.name));
                }
                let (_, block) = self.block_named(from, &name)?;
                let block = patch_block(&block, &draft)?;
                let text = self.placed(to, &draft.name, &block, false)?;
                (
                    format!("copy {} to {}", draft.name, to.label()),
                    vec![(to, text)],
                )
            }
            EditorAction::Import(l, doc) => {
                Self::writable(l)?;
                let text = self.imported(l, &doc)?;
                (format!("import into {}", l.label()), vec![(l, text)])
            }
        };
        self.commit(label, new)
    }

    /// The text of layer `l` after importing the document `doc`.
    fn imported(&self, l: Layer, doc: &str) -> Result<String, String> {
        ConventionSet::from_toml(doc).map_err(|e| e.to_string())?;
        let blocks = list_blocks(doc).map_err(|e| e.to_string())?;
        for (i, b) in blocks.iter().enumerate() {
            if blocks[..i].iter().any(|o| o.name == b.name) {
                return Err(format!(
                    "line {}: the rule name `{}` appears twice",
                    b.first_line, b.name
                ));
            }
        }
        let mut text = self.text(l).unwrap_or_default().to_owned();
        if text.trim().is_empty() {
            return Ok(doc.to_owned());
        }
        let in_file = |e: ConventionError| format!("{} conventions file: {e}", l.label());
        for b in blocks {
            text = if self.index_of(l, &b.name).is_some() {
                replace_block(&text, &b.name, &b.text).map_err(in_file)?
            } else {
                insert_block(&text, &b.text).map_err(in_file)?
            };
        }
        Ok(text)
    }
}

/// Content of a file; `None` when there is no file.
fn read_text(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
    }
}

/// Write `text` to `p`; an existing file is first copied to `<p>.bak` (no backup, no write).
pub(crate) fn write_with_backup(p: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    if p.exists() {
        let mut bak = p.as_os_str().to_owned();
        bak.push(".bak");
        std::fs::copy(p, bak)?;
    }
    std::fs::write(p, text)
}

/// Remove `p` after copying it to `<p>.bak`.
fn remove_with_backup(p: &Path) -> std::io::Result<()> {
    if !p.exists() {
        return Ok(());
    }
    let mut bak = p.as_os_str().to_owned();
    bak.push(".bak");
    std::fs::copy(p, bak)?;
    std::fs::remove_file(p)
}

/// Split a comma/space separated field.
pub fn split_list(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str) -> RuleDraft {
        RuleDraft {
            name: name.into(),
            pattern: r"^(?P<pfx>.*?)x_(?P<sig>a|b|c)$".into(),
            group_by: "pfx".into(),
            min_members: 2,
            required: vec!["a".into()],
            master: vec!["a".into()],
            slave: vec!["b".into()],
            color: "accent-1".into(),
        }
    }

    #[test]
    fn add_edit_delete_and_effective() {
        let mut e = Editor::default();
        let n0 = e.effective().rules().len();
        assert!(n0 > 5, "presets loaded");
        assert_eq!(
            e.apply(EditorAction::Add(Layer::User, rule("MY"))),
            Ok(true)
        );
        assert_eq!(e.effective().rules().len(), n0 + 1);
        let fp1 = e.effective().fingerprint();
        let mut r2 = rule("MY");
        r2.min_members = 3;
        assert_eq!(
            e.apply(EditorAction::Edit(Layer::User, 0, r2.clone())),
            Ok(true)
        );
        assert_eq!(e.user[0], r2);
        assert_ne!(
            e.effective().fingerprint(),
            fp1,
            "fingerprint follows content"
        );
        assert_eq!(e.apply(EditorAction::Delete(Layer::User, 0)), Ok(true));
        assert_eq!(e.effective().rules().len(), n0);
        assert!(e.apply(EditorAction::Delete(Layer::User, 0)).is_err());
    }

    #[test]
    fn validation_rejects_and_keeps_state() {
        let mut e = Editor::default();
        e.apply(EditorAction::Add(Layer::User, rule("MY"))).unwrap();
        let mut bad = rule("BAD");
        bad.pattern = "(unclosed".into();
        let err = e.apply(EditorAction::Add(Layer::User, bad)).unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(e.error.as_deref(), Some(err.as_str()));
        assert_eq!(e.user.len(), 1, "state unchanged");
        let mut nosig = rule("NOSIG");
        nosig.pattern = "^abc$".into();
        assert!(e.apply(EditorAction::Add(Layer::User, nosig)).is_err());
        let mut gb = rule("GB");
        gb.group_by = "nope".into();
        assert!(e.apply(EditorAction::Add(Layer::User, gb)).is_err());
        assert!(
            e.apply(EditorAction::Add(Layer::User, rule("MY"))).is_err(),
            "duplicate"
        );
        assert!(
            e.apply(EditorAction::Add(Layer::Preset, rule("P")))
                .is_err(),
            "read-only"
        );
        assert!(e.apply(EditorAction::Delete(Layer::Preset, 0)).is_err());
        // a later good change clears the error
        e.apply(EditorAction::Add(Layer::User, rule("OK"))).unwrap();
        assert!(e.error.is_none());
    }

    #[test]
    fn layering_and_priority() {
        let mut e = Editor::default();
        e.apply(EditorAction::CopyToUser("APB".into())).unwrap();
        assert_eq!(e.user.len(), 1);
        let mut mine = e.user[0].clone();
        mine.min_members = 7;
        e.apply(EditorAction::Edit(Layer::User, 0, mine.clone()))
            .unwrap();
        let eff = e.effective();
        let apb: Vec<_> = eff.rules().iter().filter(|r| r.name == "APB").collect();
        assert_eq!(apb.len(), 1, "same name replaced, not duplicated");
        assert_eq!((apb[0].min_members, apb[0].priority), (7, 1));
        // workspace beats user
        mine.min_members = 9;
        e.apply(EditorAction::Add(Layer::Workspace, mine)).unwrap();
        let eff = e.effective();
        let r = eff.rules().iter().find(|r| r.name == "APB").unwrap();
        assert_eq!((r.min_members, r.priority), (9, 2));
        // rows mark the shadowed ones
        let rows = e.rows();
        let preset_apb = rows
            .iter()
            .find(|r| r.layer == Layer::Preset && r.rule.name == "APB")
            .unwrap();
        assert_eq!(preset_apb.overridden_by, Some(Layer::Workspace));
        let user_apb = rows.iter().find(|r| r.layer == Layer::User).unwrap();
        assert_eq!(user_apb.overridden_by, Some(Layer::Workspace));
        let ws = rows.iter().find(|r| r.layer == Layer::Workspace).unwrap();
        assert_eq!(ws.overridden_by, None);
        assert!(e.apply(EditorAction::CopyToUser("nope".into())).is_err());
    }

    #[test]
    fn import_export_round_trip() {
        let mut e = Editor::default();
        let mut r = rule("RT");
        r.pattern = r#"^a"b\(?P<sig>x|y)$"#.into(); // quotes and backslashes survive escaping
        r.pattern = r"^(?P<pfx>.*?)q(?P<sig>x|y)$".into();
        e.apply(EditorAction::Add(Layer::User, r.clone())).unwrap();
        e.apply(EditorAction::Add(Layer::User, rule("R2"))).unwrap();
        let text = e.export(Layer::User);
        let mut e2 = Editor::default();
        e2.apply(EditorAction::Import(Layer::Workspace, text.clone()))
            .unwrap();
        assert_eq!(e2.workspace, e.user);
        assert_eq!(e2.export(Layer::Workspace), text);
        // user-visible TOML is stable and validates
        assert!(ConventionSet::from_toml(&text).is_ok());
        // a draft with special characters round-trips
        let mut sp = rule("SP");
        sp.pattern = "^(?P<pfx>.*?)\\\"?(?P<sig>x|y)$".into();
        let t = to_toml(std::slice::from_ref(&sp));
        let (back, _) = parse_layer(&t).unwrap();
        assert_eq!(back[0].pattern, sp.pattern);
    }

    #[test]
    fn bad_toml_import_reports_line_and_keeps_layer() {
        let mut e = Editor::default();
        e.apply(EditorAction::Add(Layer::User, rule("KEEP")))
            .unwrap();
        let err = e
            .apply(EditorAction::Import(
                Layer::User,
                "schema_version = 1\n\n[[bundle]]\nname = \"x\"\nmatch = \"(\"\n".into(),
            ))
            .unwrap_err();
        assert!(err.contains("line"), "{err}");
        let err = e
            .apply(EditorAction::Import(
                Layer::User,
                "this is = = not toml".into(),
            ))
            .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(e.user.len(), 1);
        assert_eq!(e.user[0].name, "KEEP");
        // unknown keys are warnings, not errors
        e.apply(EditorAction::Import(
            Layer::User,
            "schema_version = 1\n[[bundle]]\nname=\"w\"\nmatch='^(?P<sig>a|b)$'\nbogus=1\n".into(),
        ))
        .unwrap();
        assert!(!e.warnings.is_empty());
    }

    #[test]
    fn files_load_save_and_bad_file() {
        let d = tempfile::tempdir().unwrap();
        let up = d.path().join("cfg/rtlv-conventions.toml");
        let wp = d.path().join("ws/rtlv-conventions.toml");
        let mut e = Editor::new(Some(up.clone()), Some(wp.clone()));
        assert!(e.error.is_none() && e.user.is_empty());
        e.apply(EditorAction::Add(Layer::User, rule("U"))).unwrap();
        e.apply(EditorAction::Add(Layer::Workspace, rule("W")))
            .unwrap();
        assert!(up.exists() && wp.exists());
        let e2 = Editor::new(Some(up.clone()), Some(wp.clone()));
        assert_eq!(e2.user, e.user);
        assert_eq!(e2.workspace, e.workspace);
        std::fs::write(
            &up,
            "schema_version = 1\n[[bundle]]\nname=\"x\"\nmatch=\"(\"\n",
        )
        .unwrap();
        let e3 = Editor::new(Some(up), Some(wp));
        assert!(e3.error.as_deref().unwrap().contains("user"));
        assert!(e3.user.is_empty());
        assert_eq!(e3.workspace.len(), 1);
    }

    fn spec(name: &str) -> RuleSpec {
        RuleSpec {
            name: name.into(),
            pattern: r"^x_(?P<sig>a|b|c)$".into(),
            group_by: None,
            min_members: 2,
            required: Vec::new(),
            master: Vec::new(),
            slave: Vec::new(),
            color: None,
        }
    }

    #[test]
    fn add_rule_keeps_the_file_reports_clashes_and_reads_the_old_location() {
        let d = tempfile::tempdir().unwrap();
        let new = d.path().join("proj/rtlv-conventions.toml");
        let old = d.path().join("cache/rtlv-conventions.toml");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(
            &old,
            "# my comment\nschema_version = 1\n[[bundle]]\nname = \"OLD\"\nmatch = '^(?P<sig>q|r)$'\n",
        )
        .unwrap();
        let mut e = Editor::new(None, Some(new.clone()));
        e.workspace_fallback = Some(old.clone());
        e.reload();
        assert_eq!(e.workspace.len(), 1, "old cache-dir file is read");
        assert_eq!(e.add_rule(Layer::Workspace, &spec("x")).unwrap(), "x");
        let text = std::fs::read_to_string(&new).unwrap();
        assert!(
            text.contains("# my comment") && text.contains("OLD"),
            "{text}"
        );
        assert_eq!(e.add_rule(Layer::Workspace, &spec("x")).unwrap(), "x_2");
        // once the new file exists the old one is ignored
        std::fs::write(&new, "schema_version = 1\n").unwrap();
        e.reload();
        assert!(e.workspace.is_empty());
        // names across layers
        assert!(e.name_warnings("APB", Layer::User)[0].contains("replaces the preset rule"));
        e.add_rule(Layer::Workspace, &spec("mine")).unwrap();
        assert!(e.name_warnings("mine", Layer::User)[0].contains("override it"));
        assert_eq!(e.unique_name("mine"), "mine_2");
        // an unreadable file is never overwritten
        std::fs::write(&new, "not toml = =").unwrap();
        assert!(e.add_rule(Layer::Workspace, &spec("y")).is_err());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "not toml = =");
    }

    #[test]
    fn split_list_handles_separators() {
        assert_eq!(split_list("a, b  c,,"), vec!["a", "b", "c"]);
        assert!(split_list("").is_empty());
    }
}
