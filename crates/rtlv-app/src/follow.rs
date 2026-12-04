//! Following edits (ADR-0009): which definition a save is about, and which instance of it to
//! show. Pure; `app/follow.rs` decides whether the view may actually move there.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use rtlv_db::{ChildRef, Design, ModuleKey};

use crate::state::NodePath;

/// Where a module of a build comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModSource {
    pub def: String,
    pub key: ModuleKey,
    /// Canonical path of its source file.
    pub file: PathBuf,
    /// First and last line (1-based; 0 = unknown).
    pub lines: (u32, u32),
    /// Hash of the text on those lines: an edit elsewhere in the file only moves them.
    pub text: u64,
    /// Its database differs from the displayed version (or is new).
    pub changed: bool,
}

/// What an editor last said (`rtlv notify`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// Canonical path.
    pub file: PathBuf,
    pub line: Option<u32>,
}

/// Module texts of the displayed version, by file and definition.
pub type Texts = BTreeMap<(PathBuf, String), u64>;

pub fn texts(sources: &[ModSource]) -> Texts {
    sources
        .iter()
        .map(|m| ((m.file.clone(), m.def.clone()), m.text))
        .collect()
}

/// The line of the `endmodule` closing the module declared on line `first` (the databases only
/// record that line). Comments and strings are skipped; 0 if there is none.
pub fn module_end(source: &str, first: u32) -> u32 {
    let mut comment = false;
    for (n, line) in source
        .lines()
        .enumerate()
        .skip(first.saturating_sub(1) as usize)
    {
        let mut code = String::new();
        let mut string = false;
        let mut it = line.chars().peekable();
        while let Some(c) = it.next() {
            if comment {
                if c == '*' && it.next_if_eq(&'/').is_some() {
                    comment = false;
                }
            } else if string {
                match c {
                    '\\' => {
                        it.next();
                    }
                    '"' => string = false,
                    _ => {}
                }
            } else if c == '/' && it.peek() == Some(&'/') {
                break;
            } else if c == '/' && it.next_if_eq(&'*').is_some() {
                comment = true;
                code.push(' ');
            } else if c == '"' {
                string = true;
                code.push(' ');
            } else {
                code.push(c);
            }
        }
        let word = |c: char| !(c.is_alphanumeric() || c == '_' || c == '$');
        if code.split(word).any(|w| w == "endmodule") {
            return n as u32 + 1;
        }
    }
    0
}

/// Hash of the lines `first..=last` of `source` (everything from `first` if `last` is unknown).
pub fn text_hash(source: &str, first: u32, last: u32) -> u64 {
    let mut h = DefaultHasher::new();
    let n = if last >= first && first > 0 {
        (last - first + 1) as usize
    } else {
        usize::MAX
    };
    for line in source
        .lines()
        .skip(first.saturating_sub(1) as usize)
        .take(n)
    {
        line.hash(&mut h);
    }
    h.finish()
}

/// The module of `file` that `line` is in (the innermost one).
pub fn definition_at<'a>(
    sources: &'a [ModSource],
    file: &Path,
    line: u32,
) -> Option<&'a ModSource> {
    sources
        .iter()
        .filter(|m| m.file == file && m.lines.0 <= line && line <= m.lines.1.max(m.lines.0))
        .max_by_key(|m| m.lines.0)
}

/// The first module of `file`.
pub fn first_in<'a>(sources: &'a [ModSource], file: &Path) -> Option<&'a ModSource> {
    sources
        .iter()
        .filter(|m| m.file == file)
        .min_by_key(|m| m.lines.0)
}

/// Modules of the saved files that were really edited, in file and line order.
fn edited<'a>(
    sources: &'a [ModSource],
    shown: &Texts,
    saved: &BTreeSet<PathBuf>,
) -> Vec<&'a ModSource> {
    let mut v: Vec<&ModSource> = sources
        .iter()
        .filter(|m| {
            m.changed
                && saved.contains(&m.file)
                && shown.get(&(m.file.clone(), m.def.clone())) != Some(&m.text)
        })
        .collect();
    v.sort_by(|a, b| (&a.file, a.lines.0).cmp(&(&b.file, b.lines.0)));
    v
}

/// The definition the view should go to after these files were saved; `None`: stay.
///
/// A focus that was edited keeps the view. Otherwise it is the module the editor's cursor is
/// in, else the first edited one of that file; without such a hint the first edited one, if
/// only one file has edited modules. Headers and packages define no module, and a save of many
/// files names none in particular: neither moves the view.
pub fn choose(
    sources: &[ModSource],
    shown: &Texts,
    saved: &BTreeSet<PathBuf>,
    hint: Option<&Hint>,
    focus: Option<&str>,
) -> Option<String> {
    let edited = edited(sources, shown, saved);
    if focus.is_some_and(|f| edited.iter().any(|m| m.def == f)) {
        return None;
    }
    let hinted = hint.filter(|h| saved.contains(&h.file));
    if let Some(h) = hinted {
        let at = h.line.and_then(|l| definition_at(sources, &h.file, l));
        let to = at.or_else(|| edited.iter().find(|m| m.file == h.file).copied());
        if let Some(m) = to {
            return (focus != Some(m.def.as_str())).then(|| m.def.clone());
        }
    }
    let first = edited.first()?;
    edited
        .iter()
        .all(|m| m.file == first.file)
        .then(|| first.def.clone())
}

fn key_at(design: &Design, root: ModuleKey, path: &[u32]) -> Option<ModuleKey> {
    let mut key = root;
    for &i in path {
        match design.module(&key).ok()?.instances.get(i as usize)?.child {
            ChildRef::Resolved { key: k, .. } => key = k,
            ChildRef::Unresolved { .. } => return None,
        }
    }
    Some(key)
}

/// The shallowest instance of `def` at or below `start`.
fn search(
    design: &Design,
    start: ModuleKey,
    at: NodePath,
    def: &str,
    seen: &mut HashSet<ModuleKey>,
) -> Option<NodePath> {
    let mut queue = VecDeque::from([(start, at)]);
    while let Some((key, path)) = queue.pop_front() {
        if !seen.insert(key) {
            continue;
        }
        let Ok(db) = design.module(&key) else {
            continue;
        };
        if db.def_name() == def {
            return Some(path);
        }
        for (i, inst) in db.instances.iter().enumerate() {
            if let ChildRef::Resolved { key, .. } = inst.child {
                let mut p = path.clone();
                p.push(i as u32);
                queue.push_back((key, p));
            }
        }
    }
    None
}

/// `(root index, instance path)` of the instance of `def` closest to `focus` below root `root`:
/// the one sharing the longest path with it. Else one under another top, `extras` (the roots
/// that are not configured tops) last, where a root of that very name comes first.
pub fn locate(
    design: &Design,
    root: usize,
    focus: &[u32],
    def: &str,
    extras: &BTreeSet<String>,
) -> Option<(usize, NodePath)> {
    let roots = design.roots();
    if let Some((_, key)) = roots.get(root) {
        // a module without the definition below it stays without: shared between the rounds
        let mut seen = HashSet::new();
        for k in (0..=focus.len()).rev() {
            let Some(at) = key_at(design, *key, &focus[..k]) else {
                continue;
            };
            if let Some(p) = search(design, at, focus[..k].to_vec(), def, &mut seen) {
                return Some((root, p));
            }
        }
    }
    let mut order: Vec<usize> = (0..roots.len()).filter(|i| *i != root).collect();
    order.sort_by_key(|&i| {
        let name = &roots[i].0;
        (
            extras.contains(name),
            extras.contains(name) && name != def,
            i,
        )
    });
    order.into_iter().find_map(|i| {
        search(
            design,
            roots[i].1,
            NodePath::new(),
            def,
            &mut HashSet::new(),
        )
        .map(|p| (i, p))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(def: &str, file: &str, lines: (u32, u32), text: u64, changed: bool) -> ModSource {
        ModSource {
            def: def.into(),
            key: ModuleKey::compute(def, &[], &[0; 32], &[]),
            file: file.into(),
            lines,
            text,
            changed,
        }
    }

    fn go(
        now: &[ModSource],
        shown: &Texts,
        saved: &[&str],
        hint: Option<(&str, Option<u32>)>,
        focus: &str,
    ) -> Option<String> {
        let saved = saved.iter().map(PathBuf::from).collect();
        let hint = hint.map(|(f, line)| Hint {
            file: f.into(),
            line,
        });
        choose(now, shown, &saved, hint.as_ref(), Some(focus))
    }

    #[test]
    fn the_rules_of_following() {
        let old = [
            m("top", "t", (1, 9), 1, false),
            m("a", "ab", (1, 10), 2, false),
            m("b", "ab", (11, 20), 3, false),
            m("c", "ab", (21, 30), 4, false),
            m("d", "d", (1, 5), 5, false),
        ];
        let shown = texts(&old);
        // b was edited; c only moved down (its database changed with the line numbers)
        let now = [
            old[0].clone(),
            old[1].clone(),
            m("b", "ab", (11, 22), 33, true),
            m("c", "ab", (23, 32), 4, true),
            old[4].clone(),
        ];
        let b = Some("b".to_owned());
        assert_eq!(go(&now, &shown, &["ab"], None, "top"), b);
        assert_eq!(go(&now, &shown, &["ab"], None, "b"), None, "edited: stay");
        assert_eq!(go(&now, &shown, &["ab"], None, "c"), b, "only moved");
        let at = |l| Some(("ab", Some(l)));
        assert_eq!(go(&now, &shown, &["ab"], at(25), "top"), Some("c".into()));
        assert_eq!(go(&now, &shown, &["ab"], at(25), "c"), None);
        assert_eq!(go(&now, &shown, &["ab"], at(25), "b"), None, "edited: stay");
        assert_eq!(go(&now, &shown, &["ab"], at(99), "top"), b, "outside");
        assert_eq!(go(&now, &shown, &["ab"], Some(("ab", None)), "top"), b);
        assert_eq!(go(&now, &shown, &["ab"], Some(("d", Some(2))), "top"), b);
        // headers and packages define nothing
        assert_eq!(go(&now, &shown, &["pkg.svh"], None, "top"), None);
        assert_eq!(go(&now, &shown, &[], None, "top"), None);
        // several files at once name none, unless the editor does
        let both = [now[2].clone(), m("d", "d", (1, 6), 55, true)];
        assert_eq!(go(&both, &shown, &["ab", "d"], None, "top"), None);
        assert_eq!(
            go(&both, &shown, &["ab", "d"], Some(("d", Some(1))), "top"),
            Some("d".into())
        );
        // a new module
        let new = [m("e", "ab", (31, 33), 9, true)];
        assert_eq!(go(&new, &shown, &["ab"], None, "top"), Some("e".into()));
    }

    #[test]
    fn modules_end_at_their_endmodule() {
        let s = "module a; // endmodule\n/* endmodule\n*/ string s = \"endmodule\";\nendmodule : a\nmodule b; endmodule\nmodule c;\n";
        assert_eq!(module_end(s, 1), 4);
        assert_eq!(module_end(s, 5), 5);
        assert_eq!(module_end(s, 6), 0);
    }

    #[test]
    fn text_hashes_ignore_position() {
        let a = "module a;\nendmodule\nmodule b;\nendmodule\n";
        let moved = "// new\nmodule a;\nendmodule\nmodule b;\nendmodule\n";
        assert_eq!(text_hash(a, 3, 4), text_hash(moved, 4, 5));
        assert_ne!(text_hash(a, 1, 2), text_hash(a, 3, 4));
        assert_eq!(text_hash(a, 3, 0), text_hash(a, 3, 99));
    }
}
