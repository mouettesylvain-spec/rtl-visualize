//! Instance groups (contract 04 "Instance groups", ADR-0015): collapsible groups of
//! sibling instances, automatic (same child definition) or user-defined.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rtlv_db::{ChildRef, InstId, ModuleDb, StrId};
use serde::{Deserialize, Serialize};

use crate::conventions::ConventionSet;

/// Contract name of the conventions input.
pub type Conventions = ConventionSet;

/// One user group as stored in the project file (`groups: [{name, members}]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserGroup {
    pub name: String,
    /// Instance display names ([`instance_display_name`]); stale names are ignored.
    #[serde(default)]
    pub members: Vec<String>,
}

/// Per-module-definition group preferences (project file `rtlv-layout.json`, ADR-0008/0015).
/// Fields serialize as `groups` and `dismissed_groups` (both omitted when empty), so the
/// type can be `#[serde(flatten)]`ed into a per-module entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupPrefs {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<UserGroup>,
    /// Ids of dismissed auto groups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed_groups: Vec<String>,
}

impl GroupPrefs {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.dismissed_groups.is_empty()
    }

    /// "Reset layout": drop user groups and dismissals.
    pub fn clear(&mut self) {
        self.groups.clear();
        self.dismissed_groups.clear();
    }

    /// Create (or replace) user group `name`; its members are removed from other user
    /// groups (an instance is in at most one group). Returns the group id.
    pub fn add_user_group(&mut self, name: &str, members: &[String]) -> String {
        let set: HashSet<&str> = members.iter().map(String::as_str).collect();
        self.groups.retain(|g| g.name != name);
        for g in &mut self.groups {
            g.members.retain(|m| !set.contains(m.as_str()));
        }
        self.groups.retain(|g| !g.members.is_empty());
        let mut seen = HashSet::new();
        let members = members
            .iter()
            .filter(|m| seen.insert(m.as_str()))
            .cloned()
            .collect();
        self.groups.push(UserGroup {
            name: name.to_string(),
            members,
        });
        user_group_id(name)
    }

    /// "Ungroup": deletes a user group, or records the dismissal of an auto group.
    pub fn ungroup(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix(USER_PREFIX) {
            self.groups.retain(|g| g.name != name);
        } else if !self.dismissed_groups.iter().any(|d| d == id) {
            self.dismissed_groups.push(id.to_string());
        }
    }

    /// First of `base`, `base 2`, `base 3`, ... not used by a user group.
    pub fn unused_name(&self, base: &str) -> String {
        let used = |n: &str| self.groups.iter().any(|g| g.name == n);
        if !used(base) {
            return base.to_string();
        }
        (2..)
            .map(|i| format!("{base} {i}"))
            .find(|n| !used(n))
            .expect("unbounded")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupSource {
    Auto,
    User,
}

/// One group of sibling instances.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceGroup {
    /// Stable id: `auto:<16 hex of blake3(def, pattern)>` or `user:<name>`.
    pub id: String,
    /// Title: the name pattern, `<def> ×N` without a common part, the user group name.
    pub label: String,
    /// Name pattern of the members (`*` = variable part; `*` when nothing is common).
    pub pattern: String,
    /// Child definition name; empty for a user group mixing definitions.
    pub def: String,
    /// Natural order of display names (ties by id); never empty.
    pub members: Vec<InstId>,
    pub source: GroupSource,
}

const USER_PREFIX: &str = "user:";
const AUTO_PREFIX: &str = "auto:";

/// Id of the user group called `name`.
pub fn user_group_id(name: &str) -> String {
    format!("{USER_PREFIX}{name}")
}

/// Id of an auto group of definition `def` whose members match `pattern`.
pub fn auto_group_id(def: &str, pattern: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(def.as_bytes());
    h.update(b"\0");
    h.update(pattern.as_bytes());
    let hex: String = h.finalize().as_bytes()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{AUTO_PREFIX}{hex}")
}

/// Name used for instances in groups and prefs: `gen_path` when set (unique, e.g.
/// `g[1].u`), else `name`.
pub fn instance_display_name(db: &ModuleDb, inst: InstId) -> &str {
    let i = &db.instances[inst.idx()];
    if i.gen_path != StrId(0) {
        db.string(i.gen_path)
    } else {
        db.string(i.name)
    }
}

/// Child definition name as far as `db` knows it: the name of an unresolved child, else
/// `key:<16 hex>` of the resolved specialization (callers that can load children should
/// use [`instance_groups_with_defs`] with real names).
pub fn child_def_fallback(db: &ModuleDb, inst: InstId) -> String {
    match db.instances[inst.idx()].child {
        ChildRef::Unresolved { def_name } => db.string(def_name).to_string(),
        ChildRef::Resolved { key, .. } => format!("key:{}", &key.to_hex()[..16]),
    }
}

/// Instance groups of `db` with child definition names from [`child_def_fallback`].
pub fn instance_groups(
    db: &ModuleDb,
    conv: &Conventions,
    prefs: &GroupPrefs,
) -> Vec<InstanceGroup> {
    let defs: Vec<String> = (0..db.instances.len())
        .map(|i| child_def_fallback(db, InstId(i as u32)))
        .collect();
    instance_groups_with_defs(db, conv, prefs, &defs)
}

/// Instance groups of `db`; `child_defs[i]` is the definition name of instance `i`
/// (missing entries use [`child_def_fallback`]).
///
/// User groups come first (prefs order, members claimed first-come; stale names ignored;
/// groups without a live member dropped), then auto groups sorted by definition name:
/// the remaining instances of one definition, if at least
/// [`ConventionSet::instance_group_min_members`] (0 disables) and not dismissed (the id
/// of the remaining set or of all instances of the definition is in `dismissed_groups`).
/// Every instance is in at most one group.
pub fn instance_groups_with_defs<S: AsRef<str>>(
    db: &ModuleDb,
    conv: &Conventions,
    prefs: &GroupPrefs,
    child_defs: &[S],
) -> Vec<InstanceGroup> {
    let n = db.instances.len();
    let names: Vec<&str> = (0..n)
        .map(|i| instance_display_name(db, InstId(i as u32)))
        .collect();
    let defs: Vec<String> = (0..n)
        .map(|i| match child_defs.get(i) {
            Some(d) => d.as_ref().to_string(),
            None => child_def_fallback(db, InstId(i as u32)),
        })
        .collect();
    let by_name: HashMap<&str, usize> = names.iter().enumerate().map(|(i, &s)| (s, i)).collect();
    let sort = |v: &mut Vec<usize>| {
        v.sort_by(|&a, &b| natural_cmp(names[a], names[b]).then(a.cmp(&b)));
    };

    let mut claimed = vec![false; n];
    let mut out = Vec::new();
    let mut seen_names = HashSet::new();
    for g in &prefs.groups {
        if !seen_names.insert(g.name.as_str()) {
            continue;
        }
        let mut members: Vec<usize> = Vec::new();
        for m in &g.members {
            if let Some(&i) = by_name.get(m.as_str())
                && !claimed[i]
            {
                claimed[i] = true;
                members.push(i);
            }
        }
        if members.is_empty() {
            continue;
        }
        sort(&mut members);
        let d = &defs[members[0]];
        let def = if members.iter().all(|&i| &defs[i] == d) {
            d.clone()
        } else {
            String::new()
        };
        let member_names: Vec<&str> = members.iter().map(|&i| names[i]).collect();
        out.push(InstanceGroup {
            id: user_group_id(&g.name),
            label: g.name.clone(),
            pattern: name_pattern(&member_names).unwrap_or_else(|| "*".into()),
            def,
            members: members.into_iter().map(|i| InstId(i as u32)).collect(),
            source: GroupSource::User,
        });
    }

    let min = conv.instance_group_min_members();
    if min == 0 {
        return out;
    }
    let dismissed: HashSet<&str> = prefs.dismissed_groups.iter().map(String::as_str).collect();
    let mut by_def: HashMap<&str, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, d) in defs.iter().enumerate() {
        let e = by_def.entry(d.as_str()).or_default();
        e.0.push(i);
        if !claimed[i] {
            e.1.push(i);
        }
    }
    let mut def_list: Vec<&str> = by_def.keys().copied().collect();
    def_list.sort_unstable();
    for def in def_list {
        let (all, mut rest) = by_def.remove(def).expect("key");
        if rest.len() < min {
            continue;
        }
        sort(&mut rest);
        let rest_names: Vec<&str> = rest.iter().map(|&i| names[i]).collect();
        let pattern = name_pattern(&rest_names);
        let pat = pattern.as_deref().unwrap_or("*");
        let id = auto_group_id(def, pat);
        if dismissed.contains(id.as_str()) {
            continue;
        }
        if all.len() != rest.len() {
            let mut all = all;
            sort(&mut all);
            let all_names: Vec<&str> = all.iter().map(|&i| names[i]).collect();
            let all_pat = name_pattern(&all_names).unwrap_or_else(|| "*".into());
            if dismissed.contains(auto_group_id(def, &all_pat).as_str()) {
                continue;
            }
        }
        let label = match &pattern {
            Some(p) => p.clone(),
            None => format!("{def} ×{}", rest.len()),
        };
        out.push(InstanceGroup {
            id,
            label,
            pattern: pat.to_string(),
            def: def.to_string(),
            members: rest.into_iter().map(|i| InstId(i as u32)).collect(),
            source: GroupSource::Auto,
        });
    }
    out
}

/// `result[i]` = index into `groups` of the group containing instance `i`.
pub fn group_index(groups: &[InstanceGroup], n_instances: usize) -> Vec<Option<usize>> {
    let mut v = vec![None; n_instances];
    for (gi, g) in groups.iter().enumerate() {
        for m in &g.members {
            if let Some(slot) = v.get_mut(m.idx()) {
                *slot = Some(gi);
            }
        }
    }
    v
}

/// Natural order: digit runs compare numerically, other characters bytewise.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let x = trim_zeros(&a[si..i]);
            let y = trim_zeros(&b[sj..j]);
            let o = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if o != Ordering::Equal {
                return o;
            }
        } else {
            if a[i] != b[j] {
                return a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let k = d.iter().take_while(|&&c| c == b'0').count();
    &d[k.min(d.len().saturating_sub(1))..]
}

/// Split trailing `[..]` index groups: `x_if[3][1]` -> (`x_if`, [`3`, `1`]).
fn split_indices(name: &str) -> (&str, Vec<&str>) {
    let mut stem = name;
    let mut idx = Vec::new();
    while let Some(body) = stem.strip_suffix(']') {
        let Some(open) = body.rfind('[') else { break };
        let inner = &body[open + 1..];
        if inner.contains(']') || open == 0 {
            break;
        }
        idx.push(inner);
        stem = &body[..open];
    }
    idx.reverse();
    (stem, idx)
}

/// Tokens: letter runs, digit runs, single other characters.
fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let class = |c: char| {
        if c.is_ascii_digit() {
            1
        } else if c.is_alphabetic() {
            2
        } else {
            0
        }
    };
    let mut prev: Option<(usize, i32)> = None;
    for (p, c) in s.char_indices() {
        let k = class(c);
        if let Some((_, pk)) = prev
            && (k == 0 || pk == 0 || k != pk)
        {
            out.push(&s[start..p]);
            start = p;
        }
        prev = Some((p, k));
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Name pattern of a group (rule documented in docs/handoffs/T51a.md):
/// 1. Trailing index groups are split off when all names have the same number of them;
///    each dimension renders `[v]` if equal in all names, else `[*]`.
/// 2. The stems are tokenized (letter runs, digit runs, single other chars); the pattern
///    is the longest common token prefix + `*` + longest common token suffix (non
///    overlapping), or the stem itself when all stems are equal.
/// 3. `None` (no common part) when the literal stem part has no alphanumeric char.
pub fn name_pattern(names: &[&str]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let split: Vec<(&str, Vec<&str>)> = names.iter().map(|n| split_indices(n)).collect();
    let k = split[0].1.len();
    let (stems, index): (Vec<&str>, String) = if k > 0 && split.iter().all(|s| s.1.len() == k) {
        let idx = (0..k)
            .map(|d| {
                let v = split[0].1[d];
                if split.iter().all(|s| s.1[d] == v) {
                    format!("[{v}]")
                } else {
                    "[*]".to_string()
                }
            })
            .collect();
        (split.iter().map(|s| s.0).collect(), idx)
    } else {
        (names.to_vec(), String::new())
    };
    let stem0 = stems[0];
    if stems.iter().all(|s| *s == stem0) {
        return stem0
            .chars()
            .any(char::is_alphanumeric)
            .then(|| format!("{stem0}{index}"));
    }
    let toks: Vec<Vec<&str>> = stems.iter().map(|s| tokens(s)).collect();
    let min_len = toks.iter().map(Vec::len).min().unwrap_or(0);
    let pre = (0..min_len)
        .take_while(|&p| toks.iter().all(|t| t[p] == toks[0][p]))
        .count();
    let suf = (0..min_len - pre)
        .take_while(|&q| {
            let last = toks[0][toks[0].len() - 1 - q];
            toks.iter().all(|t| t[t.len() - 1 - q] == last)
        })
        .count();
    let prefix: String = toks[0][..pre].concat();
    let suffix: String = toks[0][toks[0].len() - suf..].concat();
    if !prefix
        .chars()
        .chain(suffix.chars())
        .any(char::is_alphanumeric)
    {
        return None;
    }
    Some(format!("{prefix}*{suffix}{index}"))
}
