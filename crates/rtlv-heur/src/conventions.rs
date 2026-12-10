//! Parsing, validation and layering of `rtlv-conventions.toml`.

use regex::{Regex, RegexBuilder, RegexSet, RegexSetBuilder};
use serde::Deserialize;
use toml::Spanned;

/// Compiled-size limit: saved selection rules can be long literal alternations.
const REGEX_SIZE_LIMIT: usize = 256 << 20;

/// Embedded APB preset.
pub const PRESET_APB: &str = include_str!("../presets/apb.toml");

/// Error with 1-based line info where known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConventionError {
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for ConventionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(l) => write!(f, "line {l}: {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}
impl std::error::Error for ConventionError {}

/// Non-fatal diagnostic (unknown keys).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConventionWarning {
    pub line: Option<usize>,
    pub message: String,
}

/// One validated bundle rule.
#[derive(Debug, Clone)]
pub struct Rule {
    pub name: String,
    pub pattern: String,
    /// Capture name whose values must be equal within a bundle (`None`: one group).
    pub group_by: Option<String>,
    pub min_members: usize,
    pub required: Vec<String>,
    pub master: Vec<String>,
    pub slave: Vec<String>,
    pub color: Option<String>,
    /// Layer priority; higher wins (preset 0 < user 1 < workspace 2).
    pub priority: u8,
    pub(crate) regex: Regex,
}

/// A layered, compiled set of rules.
#[derive(Debug, Clone)]
pub struct ConventionSet {
    rules: Vec<Rule>,
    set: RegexSet,
    warnings: Vec<ConventionWarning>,
    /// `[instance_groups] min_members` of the highest layer that sets it.
    instance_groups_min: Option<usize>,
}

/// Default of `[instance_groups] min_members` (ADR-0015).
pub const DEFAULT_INSTANCE_GROUP_MIN: usize = 8;

#[derive(Deserialize)]
struct RawFile {
    schema_version: Option<Spanned<i64>>,
    #[serde(default)]
    bundle: Vec<RawBundle>,
    instance_groups: Option<RawInstanceGroups>,
}

#[derive(Deserialize)]
struct RawInstanceGroups {
    min_members: Option<Spanned<i64>>,
}

#[derive(Deserialize)]
struct RawBundle {
    name: Spanned<String>,
    #[serde(rename = "match")]
    pattern: Spanned<String>,
    group_by: Option<Spanned<String>>,
    min_members: Option<Spanned<i64>>,
    #[serde(default)]
    required: Vec<String>,
    roles: Option<RawRoles>,
    color: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawRoles {
    #[serde(default)]
    master: Vec<String>,
    #[serde(default)]
    slave: Vec<String>,
}

fn line_of(src: &str, offset: usize) -> usize {
    src.as_bytes()[..offset.min(src.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// Best-effort line of a `key =` or `[key]` occurrence.
fn find_key_line(src: &str, key: &str) -> Option<usize> {
    src.lines()
        .position(|l| {
            let t = l.trim_start().trim_start_matches('[');
            t.strip_prefix(key)
                .is_some_and(|r| r.trim_start().starts_with(['=', ']', '.']))
        })
        .map(|i| i + 1)
}

fn check_unknown(
    src: &str,
    table: &toml::Table,
    known: &[&str],
    ctx: &str,
    out: &mut Vec<ConventionWarning>,
) {
    for k in table.keys() {
        if !known.contains(&k.as_str()) {
            out.push(ConventionWarning {
                line: find_key_line(src, k),
                message: format!("unknown key `{k}` in {ctx}"),
            });
        }
    }
}

impl ConventionSet {
    /// Empty set.
    pub fn empty() -> Self {
        Self::compile(Vec::new(), Vec::new(), None)
    }

    fn compile(
        rules: Vec<Rule>,
        warnings: Vec<ConventionWarning>,
        instance_groups_min: Option<usize>,
    ) -> Self {
        let set: RegexSet = RegexSetBuilder::new(rules.iter().map(|r| r.pattern.as_str()))
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
            .expect("patterns validated individually");
        ConventionSet {
            rules,
            set,
            warnings,
            instance_groups_min,
        }
    }

    /// Parse one conventions file (priority 0).
    pub fn from_toml(src: &str) -> Result<Self, ConventionError> {
        let err = |line, message: String| ConventionError { line, message };
        let table: toml::Table = src.parse().map_err(|e: toml::de::Error| {
            err(
                e.span().map(|s| line_of(src, s.start)),
                e.message().to_string(),
            )
        })?;
        let raw: RawFile = toml::from_str(src).map_err(|e| {
            err(
                e.span().map(|s| line_of(src, s.start)),
                e.message().to_string(),
            )
        })?;

        let mut warnings = Vec::new();
        check_unknown(
            src,
            &table,
            &["schema_version", "bundle", "instance_groups"],
            "top level",
            &mut warnings,
        );
        if let Some(toml::Value::Table(t)) = table.get("instance_groups") {
            check_unknown(src, t, &["min_members"], "[instance_groups]", &mut warnings);
        }
        if let Some(toml::Value::Array(bs)) = table.get("bundle") {
            for b in bs {
                if let toml::Value::Table(t) = b {
                    check_unknown(
                        src,
                        t,
                        &[
                            "name",
                            "match",
                            "group_by",
                            "min_members",
                            "required",
                            "roles",
                            "color",
                        ],
                        "[[bundle]]",
                        &mut warnings,
                    );
                    if let Some(toml::Value::Table(r)) = t.get("roles") {
                        check_unknown(src, r, &["master", "slave"], "roles", &mut warnings);
                    }
                }
            }
        }

        match raw.schema_version {
            None => return Err(err(Some(1), "missing `schema_version`".into())),
            Some(v) if *v.get_ref() != 1 => {
                return Err(err(
                    Some(line_of(src, v.span().start)),
                    format!("unsupported schema_version {} (expected 1)", v.get_ref()),
                ));
            }
            _ => {}
        }

        let instance_groups_min = match raw.instance_groups.and_then(|g| g.min_members) {
            Some(m) if *m.get_ref() < 0 => {
                return Err(err(
                    Some(line_of(src, m.span().start)),
                    "[instance_groups] min_members must be >= 0 (0 disables)".into(),
                ));
            }
            Some(m) => Some(*m.get_ref() as usize),
            None => None,
        };

        let mut rules = Vec::new();
        for b in raw.bundle {
            let pline = Some(line_of(src, b.pattern.span().start));
            let name = b.name.into_inner();
            if name.is_empty() {
                return Err(err(pline, "bundle `name` must not be empty".into()));
            }
            let pattern = b.pattern.into_inner();
            let regex = RegexBuilder::new(&pattern)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()
                .map_err(|e| err(pline, format!("invalid regex in bundle `{name}`: {e}")))?;
            let has = |n: &str| regex.capture_names().flatten().any(|c| c == n);
            if !has("sig") {
                return Err(err(
                    pline,
                    format!("bundle `{name}`: regex needs a `sig` named capture"),
                ));
            }
            let group_by = match b.group_by {
                Some(g) => {
                    let gl = Some(line_of(src, g.span().start));
                    let g = g.into_inner();
                    if !has(&g) {
                        return Err(err(
                            gl,
                            format!("bundle `{name}`: group_by `{g}` is not a capture of `match`"),
                        ));
                    }
                    Some(g)
                }
                None => has("pfx").then(|| "pfx".to_string()),
            };
            let min_members = match b.min_members {
                Some(m) => {
                    if *m.get_ref() < 1 {
                        return Err(err(
                            Some(line_of(src, m.span().start)),
                            format!("bundle `{name}`: min_members must be >= 1"),
                        ));
                    }
                    *m.get_ref() as usize
                }
                None => 2,
            };
            let roles = b.roles.unwrap_or_default();
            rules.push(Rule {
                name,
                pattern,
                group_by,
                min_members,
                required: b.required,
                master: roles.master,
                slave: roles.slave,
                color: b.color,
                priority: 0,
                regex,
            });
        }
        Ok(Self::compile(rules, warnings, instance_groups_min))
    }

    /// Layer sets: `presets` < `user` < `workspace`. A rule with the same
    /// `name` in a higher layer replaces the lower one.
    pub fn merge(presets: ConventionSet, user: ConventionSet, workspace: ConventionSet) -> Self {
        let mut rules: Vec<Rule> = Vec::new();
        let mut warnings = Vec::new();
        let mut instance_groups_min = None;
        for (prio, layer) in [presets, user, workspace].into_iter().enumerate() {
            warnings.extend(layer.warnings);
            instance_groups_min = layer.instance_groups_min.or(instance_groups_min);
            for mut r in layer.rules {
                r.priority = prio as u8;
                rules.retain(|o| o.name != r.name);
                rules.push(r);
            }
        }
        Self::compile(rules, warnings, instance_groups_min)
    }

    /// `[instance_groups] min_members` (ADR-0015): auto groups need at least this many
    /// sibling instances of one definition; 0 disables auto groups. The highest layer
    /// that sets it wins; default [`DEFAULT_INSTANCE_GROUP_MIN`].
    pub fn instance_group_min_members(&self) -> usize {
        self.instance_groups_min
            .unwrap_or(DEFAULT_INSTANCE_GROUP_MIN)
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn warnings(&self) -> &[ConventionWarning] {
        &self.warnings
    }

    pub(crate) fn regex_set(&self) -> &RegexSet {
        &self.set
    }

    /// blake3 over the semantic content of all rules (not warnings); use with
    /// `ModuleKey` as a view-cache key.
    pub fn fingerprint(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        let mut s = |x: &str| {
            h.update(&(x.len() as u64).to_le_bytes());
            h.update(x.as_bytes());
        };
        for r in &self.rules {
            s(&r.name);
            s(&r.pattern);
            s(r.group_by.as_deref().unwrap_or("\0none"));
            s(&r.min_members.to_string());
            for (tag, list) in [
                ("req", &r.required),
                ("master", &r.master),
                ("slave", &r.slave),
            ] {
                s(tag);
                for x in list {
                    s(x);
                }
            }
            s(r.color.as_deref().unwrap_or("\0none"));
            s(&r.priority.to_string());
            s("\0rule");
        }
        // Only when set, so fingerprints of files without the table are unchanged.
        if let Some(m) = self.instance_groups_min {
            s("\0instance_groups");
            s(&m.to_string());
        }
        *h.finalize().as_bytes()
    }
}

/// All built-in presets, parsed (priority 0). Delegates to `presets::all_presets`.
pub fn builtin_presets() -> ConventionSet {
    crate::presets::all_presets()
}
