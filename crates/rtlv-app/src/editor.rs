//! Convention editor model (pure, no egui): layered rule lists, validation through
//! `ConventionSet::from_toml`, TOML import/export and the effective merged set.
//!
//! Layers: presets (read-only, priority 0) < user (1) < workspace (2); a rule with the same name
//! in a higher layer replaces the lower one (see `ConventionSet::merge`). A change that does not
//! validate is rejected as a whole: the editor keeps its previous state and records the error.

use std::path::{Path, PathBuf};

use rtlv_heur::{ConventionError, ConventionSet, Rule, RuleSpec, all_presets, append_rule};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorAction {
    Add(Layer, RuleDraft),
    Edit(Layer, usize, RuleDraft),
    Delete(Layer, usize),
    /// Copy the preset rule of this name into the user layer (overriding the preset).
    CopyToUser(String),
    /// Replace a whole layer by a TOML document.
    Import(Layer, String),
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
    pub user_path: Option<PathBuf>,
    pub workspace_path: Option<PathBuf>,
    /// Where the workspace conventions used to live; read while `workspace_path` does not exist.
    pub workspace_fallback: Option<PathBuf>,
    /// Last rejected change (message includes the line when known).
    pub error: Option<String>,
    pub warnings: Vec<String>,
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
        let mut e = Editor {
            user: Vec::new(),
            workspace: Vec::new(),
            presets: all_presets().rules().iter().map(RuleDraft::from).collect(),
            user_path,
            workspace_path,
            workspace_fallback: None,
            error: None,
            warnings: Vec::new(),
        };
        e.reload();
        e
    }

    /// The file a layer is read from: its own, or the old workspace location while the new one
    /// does not exist.
    fn read_path(&self, layer: Layer) -> Option<PathBuf> {
        match layer {
            Layer::Preset => None,
            Layer::User => self.user_path.clone(),
            Layer::Workspace => match (&self.workspace_path, &self.workspace_fallback) {
                (Some(p), Some(old)) if !p.exists() && old.exists() => Some(old.clone()),
                (p, _) => p.clone(),
            },
        }
    }

    /// Re-read both layer files (missing file = empty layer; a bad file is reported in
    /// `error` and the layer stays empty).
    pub fn reload(&mut self) {
        self.error = None;
        self.warnings.clear();
        for layer in [Layer::User, Layer::Workspace] {
            let path = self.read_path(layer);
            let rules = match path.as_deref().map(load_file) {
                None | Some(Ok(None)) => Vec::new(),
                Some(Ok(Some((r, w)))) => {
                    self.warnings.extend(w);
                    r
                }
                Some(Err(e)) => {
                    self.error = Some(format!("{}: {e}", layer.label()));
                    Vec::new()
                }
            };
            *self.layer_mut(layer).expect("editable") = rules;
        }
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

    /// Merged conventions (presets < user < workspace). Never fails: layers are validated
    /// before they are stored.
    pub fn effective(&self) -> ConventionSet {
        let parse = |r: &[RuleDraft]| {
            ConventionSet::from_toml(&to_toml(r)).unwrap_or_else(|_| ConventionSet::empty())
        };
        ConventionSet::merge(all_presets(), parse(&self.user), parse(&self.workspace))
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
        let v = &mut layers[(layer == Layer::Workspace) as usize];
        match index {
            Some(i) if i < v.len() => v[i] = draft.clone(),
            _ => v.push(draft.clone()),
        }
        let parse =
            |r: &[RuleDraft]| ConventionSet::from_toml(&to_toml(r)).map_err(|e| e.to_string());
        Ok(ConventionSet::merge(
            all_presets(),
            parse(&layers[0])?,
            parse(&layers[1])?,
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
        let existing = match self.read_path(layer) {
            Some(p) => match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
            },
            None if self.layer(layer).is_empty() => String::new(),
            None => self.export(layer),
        };
        let (text, name) = append_rule(&existing, rule)
            .map_err(|e| format!("{} conventions file: {e}", layer.label()))?;
        let (rules, warnings) = parse_layer(&text).map_err(|e| e.to_string())?;
        let target = match layer {
            Layer::User => &self.user_path,
            _ => &self.workspace_path,
        };
        if let Some(p) = target {
            write_file(p, &text).map_err(|e| format!("cannot save {}: {e}", p.display()))?;
        }
        *self.layer_mut(layer).expect("editable") = rules;
        self.warnings = warnings;
        self.error = None;
        Ok(name)
    }

    pub fn export(&self, l: Layer) -> String {
        to_toml(self.layer(l))
    }

    /// All rules, preset first, with override markers.
    pub fn rows(&self) -> Vec<RuleRow> {
        let mut rows = Vec::new();
        for layer in [Layer::Preset, Layer::User, Layer::Workspace] {
            for (index, rule) in self.layer(layer).iter().enumerate() {
                let overridden_by = [Layer::Workspace, Layer::User]
                    .into_iter()
                    .filter(|h| *h > layer)
                    .find(|h| self.layer(*h).iter().any(|r| r.name == rule.name));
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

    /// Apply an edit. `Ok(true)` = layers changed (re-apply the conventions); on `Err` nothing
    /// changed and `self.error` holds the message.
    pub fn apply(&mut self, a: EditorAction) -> Result<bool, String> {
        match self.try_apply(a) {
            Ok(layer) => {
                self.error = None;
                if let Some(l) = layer {
                    self.save(l);
                }
                Ok(layer.is_some())
            }
            Err(e) => {
                self.error = Some(e.clone());
                Err(e)
            }
        }
    }

    fn try_apply(&mut self, a: EditorAction) -> Result<Option<Layer>, String> {
        let ro = |l: Layer| {
            if l == Layer::Preset {
                Err("presets are read-only; use \"copy to user\"".to_owned())
            } else {
                Ok(())
            }
        };
        let (layer, new_rules) = match a {
            EditorAction::Add(l, d) => {
                ro(l)?;
                let mut v = self.layer(l).to_vec();
                if v.iter().any(|r| r.name == d.name) {
                    return Err(format!(
                        "duplicate rule name `{}` in {} layer",
                        d.name,
                        l.label()
                    ));
                }
                v.push(d);
                (l, v)
            }
            EditorAction::Edit(l, i, d) => {
                ro(l)?;
                let mut v = self.layer(l).to_vec();
                if i >= v.len() {
                    return Err(format!("no rule #{i} in {} layer", l.label()));
                }
                if v.iter()
                    .enumerate()
                    .any(|(j, r)| j != i && r.name == d.name)
                {
                    return Err(format!(
                        "duplicate rule name `{}` in {} layer",
                        d.name,
                        l.label()
                    ));
                }
                v[i] = d;
                (l, v)
            }
            EditorAction::Delete(l, i) => {
                ro(l)?;
                let mut v = self.layer(l).to_vec();
                if i >= v.len() {
                    return Err(format!("no rule #{i} in {} layer", l.label()));
                }
                v.remove(i);
                (l, v)
            }
            EditorAction::CopyToUser(name) => {
                let src = self
                    .presets
                    .iter()
                    .find(|r| r.name == name)
                    .ok_or_else(|| format!("no preset rule `{name}`"))?
                    .clone();
                let mut v = self.user.clone();
                match v.iter().position(|r| r.name == name) {
                    Some(i) => v[i] = src,
                    None => v.push(src),
                }
                (Layer::User, v)
            }
            EditorAction::Import(l, text) => {
                ro(l)?;
                let (rules, warns) = parse_layer(&text).map_err(|e| e.to_string())?;
                self.warnings = warns;
                (l, rules)
            }
        };
        // validate the candidate layer as a whole (regex, captures, min_members, ...)
        let text = to_toml(&new_rules);
        ConventionSet::from_toml(&text).map_err(|e| e.to_string())?;
        *self.layer_mut(layer).expect("editable") = new_rules;
        Ok(Some(layer))
    }

    fn save(&mut self, l: Layer) {
        let path = match l {
            Layer::User => self.user_path.clone(),
            Layer::Workspace => self.workspace_path.clone(),
            Layer::Preset => None,
        };
        if let Some(p) = path
            && let Err(e) = write_file(&p, &to_toml(self.layer(l)))
        {
            self.error = Some(format!("cannot save {}: {e}", p.display()));
        }
    }
}

type Loaded = (Vec<RuleDraft>, Vec<String>);

fn load_file(p: &Path) -> Result<Option<Loaded>, String> {
    match std::fs::read_to_string(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
        Ok(t) => parse_layer(&t)
            .map(Some)
            .map_err(|e| format!("{}: {e}", p.display())),
    }
}

fn write_file(p: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(p, text)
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
