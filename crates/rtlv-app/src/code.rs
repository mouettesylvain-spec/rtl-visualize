//! The data of the code panel (ADR-0011): every textual use of a signal, grouped by instance
//! and kind of use, each with its source line. Computed on the scene worker (it reads source
//! files), never on the UI thread, and always from the design on screen: nothing here is kept
//! across versions of a design except the text of files, which is checked before reuse.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rtlv_db::{Design, HierPath, InstId, ModuleDb, PortId, RefOwner, RefRole, Reference};
use rtlv_scene::RefSeed;

use crate::launch::resolve;
use crate::pipeline::{RowTarget, hier_label};
use crate::state::NodePath;

/// Longest snippet handed to the panel (characters).
const SNIPPET_MAX: usize = 160;
/// Text kept in front of a highlight that is far to the right.
const LEAD: usize = 40;

/// Content hash of a source file, as compared between a build and now.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// How to find the sources of the design on screen and tell whether they changed.
#[derive(Clone, Debug, Default)]
pub struct SourceContext {
    /// Directories relative source paths are looked for.
    pub bases: Vec<PathBuf>,
    /// Content hashes, by canonical path, of the files a live build read.
    pub hashes: Arc<HashMap<PathBuf, u64>>,
    /// When the design was written; decides for files without a hash.
    pub built: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FileState {
    #[default]
    Current,
    /// The file changed since the build: the line shown may not be the one meant.
    Changed,
    Missing,
}

/// One source line with the part a reference spans.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Snippet {
    /// The line without its indentation, possibly cut (`…`). Empty if it cannot be shown.
    pub text: String,
    /// Byte range of the use in `text`.
    pub highlight: Option<(usize, usize)>,
    /// Further lines the use spans.
    pub more_lines: u32,
    pub state: FileState,
}

impl Snippet {
    /// The highlighted part of the line.
    pub fn marked(&self) -> &str {
        self.highlight
            .and_then(|(a, b)| self.text.get(a..b))
            .unwrap_or("")
    }
}

/// The line `line` (1-based) of `text` with the byte columns `col..end_col` (1-based, end
/// exclusive; `end_line` may be a later line) marked.
pub fn snippet(text: &str, line: u32, col: u32, end_line: u32, end_col: u32) -> Snippet {
    let Some(full) = (line > 0)
        .then(|| text.lines().nth(line as usize - 1))
        .flatten()
    else {
        return Snippet::default();
    };
    let floor = |mut i: usize| {
        i = i.min(full.len());
        while !full.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let indent = full.len() - full.trim_start().len();
    let end = full.trim_end().len().max(indent);
    let from = floor((col.max(1) - 1) as usize).clamp(indent, end);
    let to = if end_line > line {
        end
    } else {
        floor((end_col.max(1) - 1) as usize).clamp(from, end)
    };
    // a long line is cut around the use
    let mut start = indent;
    if full[indent..from].chars().count() > LEAD * 2 {
        start = full[..from]
            .char_indices()
            .rev()
            .nth(LEAD - 1)
            .map_or(indent, |c| c.0);
    }
    let stop = full[start..end]
        .char_indices()
        .nth(SNIPPET_MAX)
        .map_or(end, |c| start + c.0);
    let head = if start > indent { "\u{2026}" } else { "" };
    let tail = if stop < end { "\u{2026}" } else { "" };
    let at = |i: usize| head.len() + i.clamp(start, stop) - start;
    Snippet {
        text: format!("{head}{}{tail}", &full[start..stop]),
        highlight: (col > 0 && to > from && from < stop).then(|| (at(from), at(to))),
        more_lines: end_line.saturating_sub(line),
        state: FileState::Current,
    }
}

struct FileText {
    modified: Option<SystemTime>,
    len: u64,
    text: String,
    hash: u64,
}

/// Source files read so far; an entry is used only while the file's time and size agree.
#[derive(Default)]
pub struct SourceCache {
    files: HashMap<PathBuf, FileText>,
}

impl SourceCache {
    fn get(&mut self, path: &Path) -> Option<&FileText> {
        let meta = std::fs::metadata(path).ok()?;
        let (modified, len) = (meta.modified().ok(), meta.len());
        let fresh = self
            .files
            .get(path)
            .is_some_and(|f| f.modified == modified && f.len == len);
        if !fresh {
            let bytes = std::fs::read(path).ok()?;
            self.files.insert(
                path.to_owned(),
                FileText {
                    modified,
                    len,
                    hash: content_hash(&bytes),
                    text: String::from_utf8_lossy(&bytes).into_owned(),
                },
            );
        }
        self.files.get(path)
    }

    /// The snippet of a span of `file` (as the database stores it).
    pub fn read(
        &mut self,
        ctx: &SourceContext,
        file: &str,
        (line, col, end_line, end_col): (u32, u32, u32, u32),
    ) -> Snippet {
        let missing = Snippet {
            state: FileState::Missing,
            ..Default::default()
        };
        let Ok(path) = resolve(file, &ctx.bases) else {
            return missing;
        };
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let Some(f) = self.get(&path) else {
            return missing;
        };
        let changed = match (ctx.hashes.get(&path), ctx.built, f.modified) {
            (Some(h), _, _) => *h != f.hash,
            (None, Some(built), Some(now)) => now > built,
            _ => false,
        };
        let mut s = snippet(&f.text, line, col, end_line, end_col);
        if changed || s.text.is_empty() {
            s.state = FileState::Changed;
        }
        s
    }
}

/// The kinds of use, in the order the panel lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Declaration,
    Drivers,
    Readers,
    Pins,
    Other,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Declaration => "Declaration",
            Section::Drivers => "Drivers",
            Section::Readers => "Readers",
            Section::Pins => "Pin connections",
            Section::Other => "Other uses",
        }
    }

    fn of(role: RefRole) -> Section {
        match role {
            RefRole::Decl => Section::Declaration,
            RefRole::Write => Section::Drivers,
            RefRole::Read | RefRole::Control | RefRole::Sensitivity => Section::Readers,
            RefRole::PinIn | RefRole::PinOut | RefRole::PinInout => Section::Pins,
            RefRole::Opaque => Section::Other,
        }
    }
}

/// Where "show on canvas" of an entry leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump {
    /// The instance to select (`select`) or the module to show.
    pub node: NodePath,
    pub select: bool,
    pub target: RowTarget,
}

/// One use of the signal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeEntry {
    /// File as the database stores it.
    pub file: String,
    pub line: u32,
    pub col: u32,
    /// `write in always block`, `into .a of u0`, `other use`, ...
    pub what: String,
    /// Net of the module the use is of.
    pub net: String,
    /// `[3:0]`, if the use does not cover the whole net.
    pub bits: Option<String>,
    pub snippet: Snippet,
    pub jump: Jump,
}

/// The uses of the signal inside one instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeGroup {
    /// Dotted path of the instance.
    pub path: String,
    pub def: String,
    pub node: NodePath,
    /// False: this module has no complete reference capture.
    pub complete: bool,
    /// Names of the nets carrying the signal here.
    pub nets: Vec<String>,
    /// Non-empty sections, in listing order.
    pub sections: Vec<(Section, Vec<CodeEntry>)>,
}

/// Everything the code panel shows about one signal.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CodeData {
    /// Instances from the top downwards.
    pub groups: Vec<CodeGroup>,
    pub error: Option<String>,
}

impl CodeData {
    pub fn entries(&self) -> impl Iterator<Item = &CodeEntry> {
        self.groups
            .iter()
            .flat_map(|g| g.sections.iter())
            .flat_map(|s| s.1.iter())
    }

    /// Entry `i` in listing order.
    pub fn entry(&self, i: usize) -> Option<&CodeEntry> {
        self.entries().nth(i)
    }
}

/// What a reference is, and where it leads on the canvas.
fn describe(design: &Design, db: &ModuleDb, hier: &HierPath, r: &Reference) -> (String, Jump) {
    let node: NodePath = hier.insts.iter().map(|i| i.0).collect();
    let here = |target| Jump {
        node: node.clone(),
        select: false,
        target,
    };
    let verb = match r.role {
        RefRole::Decl => "declaration",
        RefRole::Write => "write",
        RefRole::Read => "read",
        RefRole::Control => "condition",
        RefRole::Sensitivity => "sensitivity",
        RefRole::PinIn => "into",
        RefRole::PinOut => "driven by",
        RefRole::PinInout => "inout",
        RefRole::Opaque => "other use",
    };
    if let RefOwner::Pin { inst, port } = r.owner {
        let name = db.string(port);
        let Some(i) = db.instances.get(inst.idx()) else {
            return (verb.to_owned(), here(RowTarget::Net(r.net)));
        };
        let own = match db.string(i.gen_path) {
            "" => db.string(i.name),
            g => g,
        };
        let mut child = hier.clone();
        child.insts.push(InstId(inst.0));
        let id = design
            .module_chain(&child)
            .ok()
            .and_then(|c| c.last().copied().flatten())
            .and_then(|k| design.module(&k).ok())
            .and_then(|c| c.ports.iter().position(|p| c.string(p.name) == name));
        let jump = Jump {
            node: child.insts.iter().map(|i| i.0).collect(),
            select: true,
            target: id.map_or(RowTarget::None, |p| {
                RowTarget::Pin(Some(inst), PortId(p as u32))
            }),
        };
        let what = match r.role {
            RefRole::PinIn | RefRole::PinOut | RefRole::PinInout => {
                format!("{verb} .{name} of {own}")
            }
            _ => format!("{verb} in .{name} of {own}"),
        };
        return (what, jump);
    }
    let place = match r.owner {
        RefOwner::Assign(_) => " in assign",
        RefOwner::Process(_) => " in always block",
        RefOwner::Initial => " in initial/final block",
        _ => "",
    };
    (format!("{verb}{place}"), here(RowTarget::Net(r.net)))
}

/// Every use of the signal `seed` names, with its source line.
pub fn collect(
    design: &Design,
    seed: &RefSeed,
    ctx: &SourceContext,
    cache: &mut SourceCache,
) -> CodeData {
    let fail = |e: String| CodeData {
        groups: Vec::new(),
        error: Some(e),
    };
    let refs = match design.references(&seed.hier, seed.net, seed.bits) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let mut out = CodeData::default();
    for g in refs.groups {
        let db = match design.module(&g.module) {
            Ok(db) => db,
            Err(e) => return fail(e.to_string()),
        };
        let net_name = |n: rtlv_db::NetId| {
            db.nets
                .get(n.idx())
                .map_or_else(String::new, |x| db.string(x.name).to_owned())
        };
        let mut sections: Vec<(Section, Vec<CodeEntry>)> = Vec::new();
        for r in &g.refs {
            let s = r.span;
            let file = match db.string(s.file) {
                "" => db.string(db.meta.source_file),
                f => f,
            };
            let (what, jump) = describe(design, &db, &g.hier, r);
            let width = db.nets.get(r.net.idx()).map_or(0, |n| n.width);
            let (lo, hi) = (r.lsb.min(r.msb), r.lsb.max(r.msb));
            let bits = (lo > 0 || hi + 1 < width).then(|| {
                if lo == hi {
                    format!("[{lo}]")
                } else {
                    format!("[{hi}:{lo}]")
                }
            });
            let entry = CodeEntry {
                file: file.to_owned(),
                line: s.line,
                col: s.col,
                what,
                net: net_name(r.net),
                bits,
                snippet: cache.read(ctx, file, (s.line, s.col, s.end_line, s.end_col)),
                jump,
            };
            let section = Section::of(r.role);
            match sections.iter_mut().find(|x| x.0 == section) {
                Some(x) => x.1.push(entry),
                None => sections.push((section, vec![entry])),
            }
        }
        sections.sort_by_key(|s| s.0);
        out.groups.push(CodeGroup {
            path: hier_label(design, &g.hier),
            def: db.def_name().to_owned(),
            node: g.hier.insts.iter().map(|i| i.0).collect(),
            complete: g.complete,
            nets: g.nets.iter().map(|n| net_name(n.net)).collect(),
            sections,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_marks_byte_columns_and_trims_indentation() {
        let s = snippet("module m;\n    assign y = abc;  \n", 2, 16, 2, 19);
        assert_eq!((s.text.as_str(), s.marked()), ("assign y = abc;", "abc"));
        // multi-byte characters before the use: columns are bytes
        let s = snippet("  /* é */ x = y;", 1, 12, 1, 13);
        assert_eq!(s.marked(), "x");
        // a column inside a character does not panic
        assert_eq!(snippet("éé", 1, 2, 1, 4).marked(), "é");
    }

    #[test]
    fn snippet_cuts_long_lines_around_the_use_and_counts_further_lines() {
        let line = format!("{}needle{}", "a".repeat(300), "b".repeat(300));
        let s = snippet(&line, 1, 301, 1, 307);
        assert_eq!(s.marked(), "needle");
        assert!(s.text.starts_with('\u{2026}') && s.text.ends_with('\u{2026}'));
        assert!(s.text.chars().count() <= SNIPPET_MAX + 2);
        let s = snippet("`M(a,\n b)", 1, 1, 2, 4);
        assert_eq!((s.marked(), s.more_lines), ("`M(a,", 1));
        assert_eq!(snippet("x", 5, 1, 5, 2), Snippet::default());
    }

    #[test]
    fn a_file_is_changed_by_content_when_hashed_else_by_time() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().canonicalize().unwrap().join("a.sv");
        std::fs::write(&f, "logic x;\n").unwrap();
        let mut ctx = SourceContext {
            bases: vec![f.parent().unwrap().to_owned()],
            hashes: Arc::new(HashMap::from([(f.clone(), content_hash(b"logic x;\n"))])),
            built: Some(SystemTime::UNIX_EPOCH),
        };
        let mut cache = SourceCache::default();
        let at = (1, 7, 1, 8);
        assert_eq!(cache.read(&ctx, "a.sv", at).state, FileState::Current);
        std::fs::write(&f, "logic yy;\n").unwrap();
        let s = cache.read(&ctx, "a.sv", at);
        assert_eq!((s.state, s.marked()), (FileState::Changed, "y"));
        ctx.hashes = Arc::default();
        assert_eq!(cache.read(&ctx, "a.sv", at).state, FileState::Changed);
        ctx.built = Some(SystemTime::now() + std::time::Duration::from_secs(60));
        assert_eq!(cache.read(&ctx, "a.sv", at).state, FileState::Current);
        assert_eq!(cache.read(&ctx, "b.sv", at).state, FileState::Missing);
    }
}
