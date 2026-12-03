//! Rule inference (contract 04, ADR-0008): from selected port names, propose
//! `[[bundle]]` rules and report what each one would actually group.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use rtlv_db::{ModuleDb, PortDir, PortId};

use crate::conventions::{ConventionError, ConventionSet};
use crate::names::{Analysis, Shape, analyse};
use crate::presets::all_presets;
use crate::view::{ViewOptions, build_view_ports};

/// A `[[bundle]]` rule as data; see contract 04 for the key meanings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSpec {
    pub name: String,
    pub pattern: String,
    pub group_by: Option<String>,
    pub min_members: usize,
    pub required: Vec<String>,
    pub master: Vec<String>,
    pub slave: Vec<String>,
    pub color: Option<String>,
}

fn quote(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn list(v: &[String]) -> String {
    let items: Vec<String> = v.iter().map(|s| quote(s)).collect();
    format!("[{}]", items.join(", "))
}

impl RuleSpec {
    /// One `[[bundle]]` block (without `schema_version`).
    pub fn to_toml_block(&self) -> String {
        let mut s = format!(
            "[[bundle]]\nname = {}\nmatch = {}\n",
            quote(&self.name),
            quote(&self.pattern)
        );
        if let Some(g) = &self.group_by {
            s += &format!("group_by = {}\n", quote(g));
        }
        s += &format!("min_members = {}\n", self.min_members);
        if !self.required.is_empty() {
            s += &format!("required = {}\n", list(&self.required));
        }
        if !self.master.is_empty() || !self.slave.is_empty() {
            s += &format!(
                "roles = {{ master = {}, slave = {} }}\n",
                list(&self.master),
                list(&self.slave)
            );
        }
        if let Some(c) = &self.color {
            s += &format!("color = {}\n", quote(c));
        }
        s
    }

    /// A complete conventions file holding only this rule.
    pub fn to_toml(&self) -> String {
        format!("schema_version = 1\n\n{}", self.to_toml_block())
    }

    /// Load [`Self::to_toml`].
    pub fn to_conventions(&self) -> Result<ConventionSet, ConventionError> {
        ConventionSet::from_toml(&self.to_toml())
    }
}

/// Append `rule` to the text of a user or workspace conventions file (which may
/// be empty or missing, i.e. `""`). A taken rule name gets a `_2`, `_3`...
/// suffix so nothing is replaced. Returns `(new file text, final rule name)`;
/// the caller does the file IO. Errors if the existing or resulting text is invalid.
pub fn append_rule(existing: &str, rule: &RuleSpec) -> Result<(String, String), ConventionError> {
    let blank = existing.trim().is_empty();
    let taken: BTreeSet<String> = if blank {
        BTreeSet::new()
    } else {
        ConventionSet::from_toml(existing)?
            .rules()
            .iter()
            .map(|r| r.name.clone())
            .collect()
    };
    let mut rule = rule.clone();
    let base = rule.name.clone();
    let mut k = 2;
    while taken.contains(&rule.name) {
        rule.name = format!("{base}_{k}");
        k += 1;
    }
    let text = if blank {
        rule.to_toml()
    } else {
        format!("{}\n\n{}", existing.trim_end(), rule.to_toml_block())
    };
    ConventionSet::from_toml(&text)?;
    Ok((text, rule.name))
}

/// Which generalisation a candidate represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleForm {
    /// This prefix (or suffix) and only the selected signals.
    Narrow,
    /// This prefix, any signal (only offered if it groups something else).
    AnySignal,
    /// Any prefix with the selected signals; for a suffix selection, any head.
    General,
    /// Literal alternation of the selected names.
    Exact,
}

/// One bundle the rule would create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewGroup {
    pub name: String,
    pub members: Vec<String>,
}

/// A proposed rule plus its effect on the module (this rule applied alone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleCandidate {
    pub form: RuleForm,
    pub rule: RuleSpec,
    /// Selected names the rule bundles (module port order).
    pub matches: Vec<String>,
    /// Unselected names the rule also bundles.
    pub extras: Vec<String>,
    /// Selected names the rule leaves unbundled.
    pub misses: Vec<String>,
    pub groups: Vec<PreviewGroup>,
}

impl RuleCandidate {
    /// Bundles exactly the selection, as a single bundle.
    pub fn is_exact(&self) -> bool {
        self.extras.is_empty() && self.misses.is_empty() && self.groups.len() == 1
    }

    /// The `[[bundle]]` block to show or save.
    pub fn toml(&self) -> String {
        self.rule.to_toml_block()
    }
}

/// Why no rule could be proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferError {
    /// Fewer than two distinct signals selected.
    TooFewSignals,
    /// A selected name (or port id) is not a port of the module.
    UnknownSignal(String),
    /// `all_names` and `directions` differ in length.
    LengthMismatch,
    /// The generated rule failed to load (e.g. regex size limit).
    Rule(ConventionError),
}

impl std::fmt::Display for InferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InferError::TooFewSignals => write!(f, "select at least two signals"),
            InferError::UnknownSignal(s) => write!(f, "unknown signal `{s}`"),
            InferError::LengthMismatch => write!(f, "names and directions differ in length"),
            InferError::Rule(e) => write!(f, "generated rule is invalid: {e}"),
        }
    }
}
impl std::error::Error for InferError {}

/// Stem endings that are normally driven by the initiating side.
const INITIATOR: [&str; 13] = [
    "req", "valid", "sel", "cyc", "stb", "addr", "we", "write", "wdata", "enable", "en", "awvalid",
    "arvalid",
];

/// `(master, slave)` signal lists. Outputs are the master side unless the
/// request-like signals are inputs, or nothing is an output.
fn roles(a: &Analysis<'_>, dirs: &[PortDir]) -> (Vec<String>, Vec<String>) {
    let mut hint = 0i64;
    // sig -> (seen as output, seen as input)
    let mut seen: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
    for ((p, sig), dir) in a.parts.iter().zip(&a.sigs).zip(dirs) {
        let sign = match dir {
            PortDir::Output => 1,
            PortDir::Input => -1,
            _ => continue,
        };
        let last = p.stem.rsplit('_').next().unwrap_or(p.stem);
        if INITIATOR.contains(&last) {
            hint += sign;
        }
        let e = seen.entry(sig).or_default();
        e.0 |= sign > 0;
        e.1 |= sign < 0;
    }
    let flip = hint < 0 || (hint == 0 && !seen.values().any(|v| v.0));
    let (mut master, mut slave) = (Vec::new(), Vec::new());
    for (sig, (out, inp)) in seen {
        if out == inp {
            continue; // both directions: no single role
        }
        if out != flip {
            master.push(sig.to_string());
        } else {
            slave.push(sig.to_string());
        }
    }
    (master, slave)
}

fn preset_names() -> &'static BTreeSet<String> {
    static NAMES: OnceLock<BTreeSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        all_presets()
            .rules()
            .iter()
            .map(|r| r.name.to_ascii_lowercase())
            .collect()
    })
}

/// A rule name that never silently replaces a preset.
fn rule_name(a: &Analysis<'_>, form: RuleForm) -> String {
    let raw = match (&a.shape, form) {
        (_, RuleForm::Exact) | (Shape::Exact, _) => a.parts[0].stem,
        (Shape::Prefix { prefix, .. }, _) => prefix,
        (Shape::Suffix { suffix, .. }, _) => suffix,
    };
    let trimmed = raw.trim_matches(['_', '.', '-']);
    let base = if trimmed.is_empty() { "group" } else { trimmed };
    let mut name = match form {
        RuleForm::Narrow => base.to_string(),
        RuleForm::AnySignal => format!("{base}_all"),
        RuleForm::General => format!("{base}_any"),
        RuleForm::Exact => format!("{base}_group"),
    };
    if preset_names().contains(&name.to_ascii_lowercase()) {
        name.push_str("_user");
    }
    name
}

/// Build the rule for one form of an analysed selection.
pub(crate) fn make_rule(
    a: &Analysis<'_>,
    dirs: &[PortDir],
    form: RuleForm,
    pattern: String,
) -> RuleSpec {
    let exact;
    let (a, group_by) = if form == RuleForm::Exact {
        // Roles and captures of the literal form are keyed by full name.
        exact = Analysis {
            shape: Shape::Exact,
            parts: a.parts.clone(),
            sigs: a
                .parts
                .iter()
                .map(|p| format!("{}{}{}", p.lead, p.stem, p.tail))
                .collect(),
        };
        (&exact, None)
    } else {
        (a, a.group_by())
    };
    let (master, slave) = roles(a, dirs);
    RuleSpec {
        name: rule_name(a, form),
        pattern,
        group_by: group_by.map(str::to_string),
        min_members: 2,
        required: Vec::new(),
        master,
        slave,
        color: None,
    }
}

pub(crate) fn exact_pattern(names: &[&str]) -> String {
    format!(
        "^(?P<sig>{})$",
        crate::names::alternation(names.iter().copied())
    )
}

fn evaluate(
    form: RuleForm,
    rule: RuleSpec,
    ports: &[(&str, PortDir)],
    selected: &[bool],
) -> Result<RuleCandidate, ConventionError> {
    let set = rule.to_conventions()?;
    let view = build_view_ports(
        ports,
        &set,
        &ViewOptions {
            apply_conventions: true,
            expand_all: false,
        },
    );
    let name = |p: &PortId| ports[p.idx()].0.to_string();
    let mut grouped = vec![false; ports.len()];
    let groups = view
        .bundles()
        .map(|b| {
            b.members.iter().for_each(|p| grouped[p.idx()] = true);
            PreviewGroup {
                name: b.name.clone(),
                members: b.members.iter().map(name).collect(),
            }
        })
        .collect();
    let pick = |sel: bool, grp: bool| -> Vec<String> {
        (0..ports.len())
            .filter(|&i| selected[i] == sel && grouped[i] == grp)
            .map(|i| ports[i].0.to_string())
            .collect()
    };
    Ok(RuleCandidate {
        form,
        rule,
        matches: pick(true, true),
        extras: pick(false, true),
        misses: pick(true, false),
        groups,
    })
}

/// Propose rules for the `selected` ports of a module whose ports are
/// `all_names` with parallel `directions`.
///
/// Order: `Narrow`, `AnySignal`, `General` (those that apply), then `Exact` if
/// none of the others is exact. Without any common affix only `Exact` is
/// returned. Each report is what [`crate::build_view`] groups with that rule alone.
pub fn infer_rule(
    selected: &[&str],
    all_names: &[&str],
    directions: &[PortDir],
) -> Result<Vec<RuleCandidate>, InferError> {
    if all_names.len() != directions.len() {
        return Err(InferError::LengthMismatch);
    }
    let index: HashMap<&str, usize> = all_names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let mut ids = BTreeSet::new();
    for s in selected {
        let i = index
            .get(s)
            .ok_or_else(|| InferError::UnknownSignal(s.to_string()))?;
        ids.insert(*i);
    }
    if ids.len() < 2 {
        return Err(InferError::TooFewSignals);
    }
    let mut is_sel = vec![false; all_names.len()];
    ids.iter().for_each(|&i| is_sel[i] = true);
    let names: Vec<&str> = ids.iter().map(|&i| all_names[i]).collect();
    let dirs: Vec<PortDir> = ids.iter().map(|&i| directions[i]).collect();
    let ports: Vec<(&str, PortDir)> = all_names
        .iter()
        .copied()
        .zip(directions.iter().copied())
        .collect();

    let a = analyse(&names);
    let mut forms = Vec::new();
    if a.shape != Shape::Exact {
        forms.push((RuleForm::Narrow, a.narrow_pattern()));
        forms.extend(a.any_signal_pattern().map(|p| (RuleForm::AnySignal, p)));
        forms.extend(a.general_pattern().map(|p| (RuleForm::General, p)));
    }
    let mut out: Vec<RuleCandidate> = Vec::new();
    for (form, pattern) in forms {
        let rule = make_rule(&a, &dirs, form, pattern);
        // A broad or oversized form that does not load is simply not offered.
        let Ok(c) = evaluate(form, rule, &ports, &is_sel) else {
            continue;
        };
        let redundant = form == RuleForm::AnySignal
            && out
                .first()
                .is_some_and(|n| n.groups == c.groups && n.form == RuleForm::Narrow);
        if !redundant {
            out.push(c);
        }
    }
    if !out.iter().any(RuleCandidate::is_exact) {
        let rule = make_rule(&a, &dirs, RuleForm::Exact, exact_pattern(&names));
        out.push(evaluate(RuleForm::Exact, rule, &ports, &is_sel).map_err(InferError::Rule)?);
    }
    Ok(out)
}

/// [`infer_rule`] for ports selected by id.
pub fn infer_rule_for_ports(
    db: &ModuleDb,
    selected: &[PortId],
) -> Result<Vec<RuleCandidate>, InferError> {
    let names: Vec<&str> = db.ports.iter().map(|p| db.string(p.name)).collect();
    let dirs: Vec<PortDir> = db.ports.iter().map(|p| p.dir).collect();
    let sel = selected
        .iter()
        .map(|p| {
            names
                .get(p.idx())
                .copied()
                .ok_or_else(|| InferError::UnknownSignal(format!("port #{}", p.0)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    infer_rule(&sel, &names, &dirs)
}
