//! Format-preserving edits of conventions file text (contract 04, ADR-0012).
//!
//! Edits splice the original text, so every byte outside the edited
//! `[[bundle]]` block survives. A block runs from its header line to the last
//! line holding TOML content (including `[bundle.*]` sub-tables); blank and
//! comment lines around it are not part of it. The caller does the file IO.

use std::ops::Range;

use crate::conventions::{ConventionError, ConventionSet};

const BOM: char = '\u{feff}';
const SCHEMA_LINE: &str = "schema_version = 1";

/// One `[[bundle]]` block of a conventions file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleBlock {
    pub name: String,
    /// 1-based line of the `[[bundle]]` header.
    pub first_line: usize,
    /// 1-based line of the last content line (inclusive).
    pub last_line: usize,
    /// Exact source text of those lines, without the final line terminator.
    pub text: String,
}

fn error(line: Option<usize>, message: impl Into<String>) -> ConventionError {
    ConventionError {
        line,
        message: message.into(),
    }
}

/// Byte offsets of one source line.
struct Line {
    start: usize,
    /// End of the text, before any terminator.
    end: usize,
    /// End including the terminator (`== end` on an unterminated last line).
    next: usize,
    /// Starts outside any string or bracket and its first character is `[`.
    header: bool,
    /// Holds something other than whitespace and comments.
    content: bool,
}

impl Line {
    fn is_blank(&self, src: &str) -> bool {
        !self.content && src[self.start..self.end].trim().is_empty()
    }
}

/// Split valid TOML into lines, tracking multi-line strings and brackets.
fn scan(src: &str) -> Vec<Line> {
    let bytes = src.as_bytes();
    let mut pos = if src.starts_with(BOM) {
        BOM.len_utf8()
    } else {
        0
    };
    let mut depth = 0usize;
    // Open multi-line string delimiter.
    let mut multi: Option<u8> = None;
    let mut lines = Vec::new();
    while pos < src.len() {
        let next = src[pos..].find('\n').map_or(src.len(), |i| pos + i + 1);
        let mut end = next;
        if bytes[pos..end].ends_with(b"\n") {
            end -= 1;
            if bytes[pos..end].ends_with(b"\r") {
                end -= 1;
            }
        }
        let text = &bytes[pos..end];
        let header = multi.is_none() && depth == 0 && src[pos..end].trim_start().starts_with('[');
        let mut content = multi.is_some();
        // Open single-line string delimiter.
        let mut single: Option<u8> = None;
        let mut i = 0;
        while i < text.len() {
            let c = text[i];
            if let Some(q) = multi {
                if c == b'\\' && q == b'"' {
                    i += 2;
                    continue;
                }
                let run = text[i..].iter().take_while(|&&b| b == q).count();
                if run >= 3 {
                    multi = None;
                }
                i += run.max(1);
                continue;
            }
            if let Some(q) = single {
                if c == b'\\' && q == b'"' {
                    i += 2;
                    continue;
                }
                if c == q {
                    single = None;
                }
                i += 1;
                continue;
            }
            match c {
                b'#' => break,
                b' ' | b'\t' => {}
                _ => content = true,
            }
            match c {
                b'"' | b'\'' => {
                    if text[i..].starts_with(&[c, c, c]) {
                        multi = Some(c);
                        i += 3;
                        continue;
                    }
                    single = Some(c);
                }
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        lines.push(Line {
            start: pos,
            end,
            next,
            header,
            content,
        });
        pos = next;
    }
    lines
}

enum Header {
    /// `[[bundle]]`
    Bundle,
    /// `[bundle.x]` or `[[bundle.x]]`
    Sub,
    Other,
}

fn classify(line: &str) -> Header {
    match line.parse::<toml::Table>().ok().and_then(|mut t| {
        let v = t.remove("bundle")?;
        Some(v.is_array())
    }) {
        Some(true) => Header::Bundle,
        Some(false) => Header::Sub,
        None => Header::Other,
    }
}

/// Inclusive line-index ranges of the `[[bundle]]` blocks.
fn segments(src: &str, lines: &[Line]) -> Result<Vec<(usize, usize)>, ConventionError> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut open = false;
    for (i, l) in lines.iter().enumerate() {
        if l.header {
            match classify(&src[l.start..l.end]) {
                Header::Bundle => {
                    out.push((i, i));
                    open = true;
                    continue;
                }
                Header::Sub if !open => {
                    return Err(error(
                        Some(i + 1),
                        "bundle sub-table is separated from its [[bundle]] block; \
                         edit this file by hand",
                    ));
                }
                Header::Sub => {}
                Header::Other => open = false,
            }
        }
        if open
            && l.content
            && let Some(last) = out.last_mut()
        {
            last.1 = i;
        }
    }
    Ok(out)
}

/// A validated file: its lines and blocks.
struct Doc {
    lines: Vec<Line>,
    blocks: Vec<BundleBlock>,
}

impl Doc {
    fn parse(src: &str) -> Result<Self, ConventionError> {
        let lines = scan(src);
        // A file without any TOML content (new or comments only) has no blocks.
        let table: toml::Table = if lines.iter().any(|l| l.content) {
            ConventionSet::from_toml(src)?;
            src.parse()
                .map_err(|e: toml::de::Error| error(None, e.message()))?
        } else {
            src.parse().map_err(|e: toml::de::Error| {
                let line = e
                    .span()
                    .map(|s| src[..s.start.min(src.len())].matches('\n').count() + 1);
                error(line, e.message())
            })?
        };
        let segs = segments(src, &lines)?;
        let bundles = table.get("bundle").and_then(|v| v.as_array());
        // `bundle = [...]` (even empty) cannot be edited or extended as blocks.
        if table.contains_key("bundle")
            && (segs.is_empty() || bundles.map_or(0, Vec::len) != segs.len())
        {
            let line = lines
                .iter()
                .position(|l| src[l.start..l.end].trim_start().starts_with("bundle"))
                .map(|i| i + 1);
            return Err(error(
                line,
                "rules are not written as [[bundle]] blocks; edit this file by hand",
            ));
        }
        let blocks = segs
            .iter()
            .zip(bundles.into_iter().flatten())
            .map(|(&(a, b), v)| BundleBlock {
                name: v
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or_default()
                    .to_string(),
                first_line: a + 1,
                last_line: b + 1,
                text: src[lines[a].start..lines[b].end].to_string(),
            })
            .collect();
        Ok(Doc { lines, blocks })
    }

    /// The only block called `name`.
    fn find(&self, name: &str) -> Result<&BundleBlock, ConventionError> {
        let mut hits = self.blocks.iter().filter(|b| b.name == name);
        let first = hits
            .next()
            .ok_or_else(|| error(None, format!("no [[bundle]] named `{name}`")))?;
        match hits.next() {
            Some(second) => Err(error(
                Some(second.first_line),
                format!(
                    "bundle name `{name}` is duplicated (first at line {})",
                    first.first_line
                ),
            )),
            None => Ok(first),
        }
    }

    fn ensure_free(&self, name: &str, except: Option<usize>) -> Result<(), ConventionError> {
        match self
            .blocks
            .iter()
            .find(|b| b.name == name && Some(b.first_line) != except)
        {
            Some(b) => Err(error(
                Some(b.first_line),
                format!("a bundle named `{name}` already exists"),
            )),
            None => Ok(()),
        }
    }

    fn range(&self, b: &BundleBlock) -> Range<usize> {
        self.lines[b.first_line - 1].start..self.lines[b.last_line - 1].end
    }
}

fn eol_of(src: &str) -> &'static str {
    match src.find('\n') {
        Some(i) if src[..i].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

/// Check that `block` is exactly one valid `[[bundle]]` block (surrounding
/// blank lines allowed). Returns its name and lines. Error lines are relative
/// to `block`.
fn new_block(block: &str) -> Result<(String, Vec<&str>), ConventionError> {
    let in_block = |e: ConventionError, offset: usize| {
        error(
            e.line.map(|l| l.saturating_sub(offset).max(1)),
            format!("new block: {}", e.message),
        )
    };
    let block = block.strip_prefix(BOM).unwrap_or(block);
    ConventionSet::from_toml(&format!("{SCHEMA_LINE}\n{block}")).map_err(|e| in_block(e, 1))?;
    // Valid after a schema line, so it can be scanned and parsed alone.
    let lines = scan(block);
    let segs = segments(block, &lines).map_err(|e| in_block(e, 0))?;
    let filled = |l: &Line| !l.is_blank(block);
    let first = lines.iter().position(filled);
    let last = lines.iter().rposition(filled);
    let (a, b) = match segs[..] {
        [(a, b)] if first == Some(a) && last == Some(b) => (a, b),
        _ => {
            let line = segs.get(1).map(|s| s.0 + 1).or(first.map(|i| i + 1));
            return Err(error(
                line,
                "new block: expected exactly one [[bundle]] block with nothing around it",
            ));
        }
    };
    let table: toml::Table = block
        .parse()
        .map_err(|e: toml::de::Error| error(None, e.message()))?;
    let name = table
        .get("bundle")
        .and_then(|v| v.get(0))
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| error(Some(a + 1), "new block: missing `name`"))?
        .to_string();
    let text = lines[a..=b]
        .iter()
        .map(|l| &block[l.start..l.end])
        .collect();
    Ok((name, text))
}

/// The `[[bundle]]` blocks of a conventions file, in file order. A blank or
/// comments-only file has none. Errors on files that do not load.
pub fn list_blocks(src: &str) -> Result<Vec<BundleBlock>, ConventionError> {
    Ok(Doc::parse(src)?.blocks)
}

/// Append `block` after one blank line. A blank or comments-only `src` also
/// gets `schema_version = 1`. Errors if the name is taken.
pub fn insert_block(src: &str, block: &str) -> Result<String, ConventionError> {
    let doc = Doc::parse(src)?;
    let (name, lines) = new_block(block)?;
    doc.ensure_free(&name, None)?;
    let eol = eol_of(src);
    let mut out = src.to_string();
    if !doc.lines.iter().any(|l| l.content) {
        if !doc.lines.is_empty() {
            if !out.ends_with('\n') {
                out += eol;
            }
            out += eol;
        }
        out += SCHEMA_LINE;
        out += eol;
    }
    let terminated = out.ends_with('\n');
    if !terminated {
        out += eol;
    }
    out += eol;
    out += &lines.join(eol);
    if terminated {
        out += eol;
    }
    ConventionSet::from_toml(&out)?;
    Ok(out)
}

/// Replace the block called `name` with `block` (which may rename it), using
/// the line ending of the replaced block.
pub fn replace_block(src: &str, name: &str, block: &str) -> Result<String, ConventionError> {
    let doc = Doc::parse(src)?;
    let old = doc.find(name)?;
    let (new_name, lines) = new_block(block)?;
    doc.ensure_free(&new_name, Some(old.first_line))?;
    let header = &doc.lines[old.first_line - 1];
    let eol = match &src[header.end..header.next] {
        "\r\n" => "\r\n",
        "\n" => "\n",
        _ => eol_of(src),
    };
    let mut out = src.to_string();
    out.replace_range(doc.range(old), &lines.join(eol));
    ConventionSet::from_toml(&out)?;
    Ok(out)
}

/// Remove the block called `name` with its line terminator. If a blank line
/// precedes it and a blank line or the end of file follows, that preceding
/// separator goes too, so this undoes [`insert_block`].
pub fn remove_block(src: &str, name: &str) -> Result<String, ConventionError> {
    let doc = Doc::parse(src)?;
    let old = doc.find(name)?;
    let (a, b) = (old.first_line - 1, old.last_line - 1);
    let last = &doc.lines[b];
    let mut cut = doc.lines[a].start..last.next;
    let separated = a > 0 && doc.lines[a - 1].is_blank(src);
    if separated && doc.lines.get(b + 1).is_none_or(|l| l.is_blank(src)) {
        cut.start = doc.lines[a - 1].start;
        // Unterminated block at end of file: the file stays unterminated.
        if last.end == last.next && a > 1 {
            cut.start = doc.lines[a - 2].end;
        }
    }
    let mut out = src.to_string();
    out.replace_range(cut, "");
    ConventionSet::from_toml(&out)?;
    Ok(out)
}
