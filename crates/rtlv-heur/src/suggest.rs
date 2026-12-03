//! Grouping suggestions from shared prefixes / suffixes (contract 04, ADR-0008).
//! Suggestions are data only; nothing changes until the user saves the rule.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashSet};

use regex::Regex;
use rtlv_db::{ModuleDb, PortDir, PortId};

use crate::globals::{GlobalOptions, find_global_nets};
use crate::infer::{RuleForm, RuleSpec, exact_pattern, make_rule};
use crate::names::{Analysis, Shape, analyse, is_number, split_index, split_name};
use crate::view::{BundledView, PortItem};

/// Deepest prefix/suffix (in `_` tokens) considered.
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SuggestionKind {
    Prefix,
    /// `base0 .. baseN` / `base_0 .. base_N`.
    Indexed,
    Suffix,
}

/// A proposed group of unbundled ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Shared affix, for display (`instr`, `valid`).
    pub name: String,
    pub kind: SuggestionKind,
    /// Ascending; no port appears in two suggestions.
    pub members: Vec<PortId>,
    /// Saving this rule (see [`crate::append_rule`]) groups exactly `members`.
    pub rule: RuleSpec,
    /// 64 hex chars over (module definition name, kind, affix); persist to
    /// remember a dismissal. Stable while the group keeps the same kind and affix.
    pub fingerprint: String,
    /// Member count times affix depth; used for ranking.
    pub score: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestOptions {
    /// Smallest group proposed (contract: 3).
    pub min_members: usize,
    /// Ports whose name matches, or whose net is global, are never suggested.
    pub global: GlobalOptions,
}

/// [`GlobalOptions`] defaults plus compact clock/reset spellings
/// (`rstn`, `aresetn`, `pclk`, ...).
pub fn suggest_global_options() -> GlobalOptions {
    let mut g = GlobalOptions::default();
    g.name_regexes
        .push(r"(?i)^(.*_)?([aph]?clk|[aph]?rst_?n?[io]?|[aph]?reset_?n?)(_.*)?$".into());
    g
}

impl Default for SuggestOptions {
    fn default() -> Self {
        SuggestOptions {
            min_members: 3,
            global: suggest_global_options(),
        }
    }
}

struct Candidate<'a> {
    kind: SuggestionKind,
    key: &'a str,
    depth: usize,
    members: Vec<u32>,
}

/// Ranked, deterministic grouping suggestions for the ports of `db` that are
/// `Single` in `view` (pass the view being displayed, so bundled and typed
/// ports are left alone). Prefix and indexed groups come first by descending
/// score, then suffix groups over the remaining ports.
pub fn suggest(db: &ModuleDb, view: &BundledView, opts: &SuggestOptions) -> Vec<Suggestion> {
    let names: Vec<&str> = db.ports.iter().map(|p| db.string(p.name)).collect();
    let globals: HashSet<_> = find_global_nets(db, &opts.global).into_iter().collect();
    let patterns: Vec<Regex> = opts
        .global
        .name_regexes
        .iter()
        .filter_map(|r| Regex::new(r).ok())
        .collect();
    let eligible: Vec<u32> = view
        .items
        .iter()
        .filter_map(|i| match i {
            PortItem::Single(p) => Some(p.0),
            PortItem::Bundle(_) => None,
        })
        .filter(|&i| {
            let p = &db.ports[i as usize];
            !globals.contains(&p.net) && !patterns.iter().any(|r| r.is_match(names[i as usize]))
        })
        .collect();

    let mut cands: BTreeMap<(SuggestionKind, &str), (usize, Vec<u32>)> = BTreeMap::new();
    for &i in &eligible {
        let stem = split_name(names[i as usize], true).stem;
        let mut add = |kind, key, depth| {
            cands
                .entry((kind, key))
                .or_insert_with(|| (depth, Vec::new()))
                .1
                .push(i);
        };
        for (d, (at, _)) in stem.match_indices('_').take(MAX_DEPTH).enumerate() {
            if at > 0 && at + 1 < stem.len() {
                add(SuggestionKind::Prefix, &stem[..at], d + 1);
            }
        }
        for (d, (at, _)) in stem.rmatch_indices('_').take(MAX_DEPTH).enumerate() {
            let sfx = &stem[at + 1..];
            if at > 0 && !sfx.is_empty() && !is_number(sfx) && !matches!(sfx, "n" | "q" | "d") {
                add(SuggestionKind::Suffix, sfx, d + 1);
            }
        }
        if let Some((base, _)) = split_index(stem) {
            let trimmed = base.trim_end_matches('_');
            if !trimmed.is_empty() {
                add(
                    SuggestionKind::Indexed,
                    base,
                    trimmed.split('_').count() + 1,
                );
            }
        }
    }
    let min = opts.min_members.max(2);
    let (suffixes, primary): (Vec<_>, Vec<_>) = cands
        .into_iter()
        .filter(|(_, (_, m))| m.len() >= min)
        .map(|((kind, key), (depth, members))| Candidate {
            kind,
            key,
            depth,
            members,
        })
        .partition(|c| c.kind == SuggestionKind::Suffix);

    let all: HashSet<&str> = names.iter().copied().collect();
    let mut claimed = vec![false; names.len()];
    let mut out = Vec::new();
    for mut phase in [primary, suffixes] {
        // Lazy greedy: scores only fall as members get claimed.
        let entry = |c: &Candidate<'_>, i: usize| (c.members.len() * c.depth, c.depth, Reverse(i));
        let mut heap: BinaryHeap<_> = phase.iter().enumerate().map(|(i, c)| entry(c, i)).collect();
        while let Some((score, _, Reverse(i))) = heap.pop() {
            let c = &mut phase[i];
            c.members.retain(|&m| !claimed[m as usize]);
            if c.members.len() < min {
                continue;
            }
            if c.members.len() * c.depth < score {
                let e = entry(c, i);
                heap.push(e);
                continue;
            }
            if c.kind == SuggestionKind::Indexed && !several_indices(&names, &c.members) {
                continue;
            }
            for &m in &c.members {
                claimed[m as usize] = true;
            }
            out.push(finish(db, &names, &all, c, score));
        }
    }
    out
}

fn several_indices(names: &[&str], members: &[u32]) -> bool {
    let mut it = members
        .iter()
        .filter_map(|&m| split_index(split_name(names[m as usize], true).stem));
    let first = it.next().map(|x| x.1);
    it.any(|x| Some(x.1) != first)
}

/// Whether the narrow pattern of `a` can only match `members` among `all`.
/// The pattern is a product of literal alternations, so it is enumerated.
fn narrow_is_exact(a: &Analysis<'_>, all: &HashSet<&str>, members: &HashSet<&str>) -> bool {
    let sigs = match &a.shape {
        Shape::Prefix { sigs, .. } | Shape::Suffix { sigs, .. } => sigs,
        Shape::Exact => return false,
    };
    let core = |s: &str| match &a.shape {
        Shape::Prefix { prefix, .. } => format!("{prefix}{s}"),
        Shape::Suffix { suffix, .. } => format!("{s}_{suffix}"),
        Shape::Exact => s.to_string(),
    };
    let (leads, tails) = (a.leads(), a.tails());
    sigs.iter().all(|s| {
        let core = core(s);
        leads.iter().all(|l| {
            tails.iter().all(|t| {
                let n = format!("{l}{core}{t}");
                !all.contains(n.as_str()) || members.contains(n.as_str())
            })
        })
    })
}

fn finish(
    db: &ModuleDb,
    names: &[&str],
    all: &HashSet<&str>,
    c: &Candidate<'_>,
    score: usize,
) -> Suggestion {
    let mut ids = c.members.clone();
    ids.sort_unstable();
    let sel: Vec<&str> = ids.iter().map(|&i| names[i as usize]).collect();
    let dirs: Vec<PortDir> = ids.iter().map(|&i| db.ports[i as usize].dir).collect();
    let a = analyse(&sel);
    let rule = if narrow_is_exact(&a, all, &sel.iter().copied().collect()) {
        make_rule(&a, &dirs, RuleForm::Narrow, a.narrow_pattern())
    } else {
        make_rule(&a, &dirs, RuleForm::Exact, exact_pattern(&sel))
    };
    let mut h = blake3::Hasher::new();
    let kind = match c.kind {
        SuggestionKind::Prefix => "prefix",
        SuggestionKind::Indexed => "indexed",
        SuggestionKind::Suffix => "suffix",
    };
    for part in [db.def_name(), kind, c.key] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    Suggestion {
        name: c.key.trim_end_matches('_').to_string(),
        kind: c.kind,
        members: ids.into_iter().map(PortId).collect(),
        rule,
        fingerprint: h.finalize().to_hex().to_string(),
        score,
    }
}
