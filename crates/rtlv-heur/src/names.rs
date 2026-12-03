//! Port-name analysis shared by suggestions and rule inference.

use std::collections::BTreeSet;

/// Direction suffixes, longest first.
const TAILS: [&str; 6] = ["_nio", "_ni", "_no", "_io", "_i", "_o"];
/// Direction prefixes, longest first.
const LEADS: [&str; 3] = ["io_", "i_", "o_"];
const ANY_TAIL: &str = "(?:_(?:nio|ni|no|io|i|o))?";
const ANY_LEAD: &str = "(?:(?:io|i|o)_)?";

/// `name == lead + stem + tail`, with a non-empty `stem`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Parts<'a> {
    pub lead: &'a str,
    pub stem: &'a str,
    pub tail: &'a str,
}

pub(crate) fn split_name(name: &str, strip_lead: bool) -> Parts<'_> {
    let tail_len = TAILS
        .iter()
        .find(|t| name.len() > t.len() && name.ends_with(*t))
        .map_or(0, |t| t.len());
    let (rest, tail) = name.split_at(name.len() - tail_len);
    let lead_len = LEADS
        .iter()
        .filter(|_| strip_lead)
        .find(|l| rest.len() > l.len() && rest.starts_with(*l))
        .map_or(0, |l| l.len());
    let (lead, stem) = rest.split_at(lead_len);
    Parts { lead, stem, tail }
}

/// `data12` -> `("data", "12")`; `None` without both a base and digits.
pub(crate) fn split_index(stem: &str) -> Option<(&str, &str)> {
    let base = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    (!base.is_empty() && base.len() < stem.len()).then(|| stem.split_at(base.len()))
}

pub(crate) fn is_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The common affix structure of a selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    /// `lead prefix sig tail`; `prefix` includes its separator.
    Prefix {
        prefix: String,
        sigs: Vec<String>,
        numeric: bool,
    },
    /// `lead sig _ suffix tail`.
    Suffix { suffix: String, sigs: Vec<String> },
    /// No common affix: full names.
    Exact,
}

#[derive(Debug, Clone)]
pub(crate) struct Analysis<'a> {
    pub shape: Shape,
    /// Per selected name; for `Exact` the stem/lead split is not meaningful.
    pub parts: Vec<Parts<'a>>,
    /// Signal capture value per selected name (same order).
    pub sigs: Vec<String>,
}

/// Byte length of the longest shared `_`-token prefix (including the trailing
/// `_`) that leaves a non-empty remainder in every stem.
fn common_prefix(stems: &[&str]) -> usize {
    let first = stems[0];
    first
        .match_indices('_')
        .map(|(i, _)| i + 1)
        .take_while(|&n| {
            stems
                .iter()
                .all(|s| s.len() > n && s.as_bytes()[..n] == first.as_bytes()[..n])
        })
        .last()
        .unwrap_or(0)
}

/// Byte length of the longest shared `_`-token suffix (excluding the leading
/// `_`) that leaves a non-empty head in every stem.
fn common_suffix(stems: &[&str]) -> usize {
    let first = stems[0];
    first
        .rmatch_indices('_')
        .map(|(i, _)| first.len() - i - 1)
        .take_while(|&n| {
            let want = &first.as_bytes()[first.len() - n - 1..];
            n > 0
                && stems
                    .iter()
                    .all(|s| s.len() > n + 1 && s.as_bytes().ends_with(want))
        })
        .last()
        .unwrap_or(0)
}

fn common_index_base<'a>(stems: &[&'a str]) -> Option<&'a str> {
    let (base, _) = split_index(stems[0])?;
    stems
        .iter()
        .all(|s| split_index(s).is_some_and(|(b, _)| b == base))
        .then_some(base)
}

fn shape_of<'a>(parts: Vec<Parts<'a>>) -> Option<Analysis<'a>> {
    let stems: Vec<&str> = parts.iter().map(|p| p.stem).collect();
    let mut plen = common_prefix(&stems);
    if let Some(base) = common_index_base(&stems) {
        plen = plen.max(base.len());
    }
    if plen > 0 {
        let sigs: Vec<String> = stems.iter().map(|s| s[plen..].to_string()).collect();
        let shape = Shape::Prefix {
            prefix: stems[0][..plen].to_string(),
            numeric: sigs.iter().all(|s| is_number(s)),
            sigs: unique(&sigs),
        };
        return Some(Analysis { shape, parts, sigs });
    }
    let slen = common_suffix(&stems);
    if slen > 0 {
        let sigs: Vec<String> = stems
            .iter()
            .map(|s| s[..s.len() - slen - 1].to_string())
            .collect();
        let shape = Shape::Suffix {
            suffix: stems[0][stems[0].len() - slen..].to_string(),
            sigs: unique(&sigs),
        };
        return Some(Analysis { shape, parts, sigs });
    }
    None
}

fn unique(v: &[String]) -> Vec<String> {
    v.iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Analyse at least one selected name. Direction prefixes are ignored first;
/// if that leaves no common affix they are treated as part of the name.
pub(crate) fn analyse<'a>(names: &[&'a str]) -> Analysis<'a> {
    for strip_lead in [true, false] {
        let parts = names.iter().map(|n| split_name(n, strip_lead)).collect();
        if let Some(a) = shape_of(parts) {
            return a;
        }
    }
    Analysis {
        shape: Shape::Exact,
        parts: names.iter().map(|n| split_name(n, false)).collect(),
        sigs: names.iter().map(|n| n.to_string()).collect(),
    }
}

pub(crate) fn alternation<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let set: BTreeSet<&str> = items.into_iter().collect();
    set.into_iter()
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join("|")
}

/// Regex fragment matching exactly the given affixes (`""` makes it optional).
fn affix_fragment(seen: &BTreeSet<&str>) -> String {
    let some: Vec<&str> = seen.iter().copied().filter(|s| !s.is_empty()).collect();
    if some.is_empty() {
        return String::new();
    }
    let opt = if seen.contains("") { "?" } else { "" };
    format!("(?:{}){opt}", alternation(some))
}

impl Analysis<'_> {
    pub(crate) fn leads(&self) -> BTreeSet<&str> {
        self.parts.iter().map(|p| p.lead).collect()
    }

    pub(crate) fn tails(&self) -> BTreeSet<&str> {
        self.parts.iter().map(|p| p.tail).collect()
    }

    fn any_lead(&self) -> &'static str {
        if self.parts.iter().any(|p| !p.lead.is_empty()) {
            ANY_LEAD
        } else {
            ""
        }
    }

    /// Pattern restricted to the selected affixes and signals.
    pub(crate) fn narrow_pattern(&self) -> String {
        let lead = affix_fragment(&self.leads());
        let tail = affix_fragment(&self.tails());
        match &self.shape {
            Shape::Prefix { prefix, sigs, .. } => format!(
                "^{lead}(?P<pfx>{})(?P<sig>{}){tail}$",
                regex::escape(prefix),
                alternation(sigs.iter().map(String::as_str))
            ),
            Shape::Suffix { suffix, sigs } => format!(
                "^{lead}(?P<sig>{})_(?P<sfx>{}){tail}$",
                alternation(sigs.iter().map(String::as_str)),
                regex::escape(suffix)
            ),
            Shape::Exact => format!("^(?P<sig>{})$", alternation(self.sigs.iter().map(|s| &**s))),
        }
    }

    /// Same prefix, any signal.
    pub(crate) fn any_signal_pattern(&self) -> Option<String> {
        let Shape::Prefix {
            prefix, numeric, ..
        } = &self.shape
        else {
            return None;
        };
        let sig = if *numeric { r"\d+" } else { ".+?" };
        Some(format!(
            "^{}(?P<pfx>{})(?P<sig>{sig}){ANY_TAIL}$",
            self.any_lead(),
            regex::escape(prefix)
        ))
    }

    /// Any prefix with these signals (prefix shape) or any head with this
    /// suffix (suffix shape).
    pub(crate) fn general_pattern(&self) -> Option<String> {
        let lead = self.any_lead();
        match &self.shape {
            Shape::Prefix { numeric: true, .. } => {
                Some(format!(r"^{lead}(?P<pfx>.*?)(?P<sig>\d+){ANY_TAIL}$"))
            }
            Shape::Prefix { sigs, .. } => Some(format!(
                "^{lead}(?P<pfx>(?:.*?_)??)(?P<sig>{}){ANY_TAIL}$",
                alternation(sigs.iter().map(String::as_str))
            )),
            Shape::Suffix { suffix, .. } => Some(format!(
                "^{lead}(?P<sig>.+?)_(?P<sfx>{}){ANY_TAIL}$",
                regex::escape(suffix)
            )),
            Shape::Exact => None,
        }
    }

    pub(crate) fn group_by(&self) -> Option<&'static str> {
        match self.shape {
            Shape::Prefix { .. } => Some("pfx"),
            Shape::Suffix { .. } => Some("sfx"),
            Shape::Exact => None,
        }
    }
}
