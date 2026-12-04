//! Source text, for what slang's ranges alone cannot say: macro invocations, the end of
//! a declared name, implicit `.*` connections on unknown modules.

/// 1-based lines and byte columns; the end points just past the last byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Range {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

impl Range {
    pub fn new(line: u32, col: u32, end_line: u32, end_col: u32) -> Self {
        Range {
            line,
            col,
            end_line,
            end_col,
        }
    }
}

pub(crate) struct Source {
    pub bytes: Vec<u8>,
    /// Offset of the first byte of each line.
    lines: Vec<usize>,
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

impl Source {
    pub fn new(bytes: Vec<u8>) -> Self {
        let mut lines = vec![0];
        lines.extend(
            bytes
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == b'\n')
                .map(|(i, _)| i + 1),
        );
        Source { bytes, lines }
    }

    fn offset(&self, line: u32, col: u32) -> Option<usize> {
        let start = *self.lines.get(line.checked_sub(1)? as usize)?;
        let o = start + col.checked_sub(1)? as usize;
        (o <= self.bytes.len()).then_some(o)
    }

    fn position(&self, offset: usize) -> (u32, u32) {
        let i = self.lines.partition_point(|&s| s <= offset) - 1;
        (i as u32 + 1, (offset - self.lines[i]) as u32 + 1)
    }

    fn between(&self, from: usize, to: usize) -> Range {
        let (a, b) = (self.position(from), self.position(to));
        Range::new(a.0, a.1, b.0, b.1)
    }

    fn at(&self, i: usize) -> u8 {
        self.bytes.get(i).copied().unwrap_or(0)
    }

    pub fn text(&self, r: &Range) -> Option<&[u8]> {
        let a = self.offset(r.line, r.col)?;
        let b = self.offset(r.end_line, r.end_col)?;
        self.bytes.get(a..b)
    }

    /// End of the identifier (plain or escaped) starting at `i`.
    fn identifier(&self, mut i: usize) -> usize {
        if self.at(i) == b'\\' {
            while i < self.bytes.len() && !self.at(i).is_ascii_whitespace() {
                i += 1;
            }
        } else {
            while is_ident(self.at(i)) {
                i += 1;
            }
        }
        i
    }

    /// Past the comment, string or escaped identifier starting at `i`, if one does.
    fn skip_opaque(&self, i: usize) -> Option<usize> {
        let n = self.bytes.len();
        match (self.at(i), self.at(i + 1)) {
            (b'/', b'/') => Some((i..n).find(|&k| self.at(k) == b'\n').unwrap_or(n)),
            (b'/', b'*') => Some(
                (i + 2..n)
                    .find(|&k| self.at(k) == b'*' && self.at(k + 1) == b'/')
                    .map_or(n, |k| k + 2),
            ),
            (b'"', _) => {
                let mut k = i + 1;
                while k < n && self.at(k) != b'"' && self.at(k) != b'\n' {
                    k += if self.at(k) == b'\\' { 2 } else { 1 };
                }
                Some((k + 1).min(n))
            }
            (b'\\', c) if !c.is_ascii_whitespace() => Some(self.identifier(i)),
            _ => None,
        }
    }

    fn skip_trivia(&self, mut i: usize) -> usize {
        loop {
            if self.at(i).is_ascii_whitespace() {
                i += 1;
            } else if self.at(i) == b'/' && matches!(self.at(i + 1), b'/' | b'*') {
                i = self.skip_opaque(i).unwrap_or(i + 2);
            } else {
                return i;
            }
        }
    }

    /// Past the bracket matching the one at `open`; calls `see` for each offset of code.
    fn balanced(&self, open: usize, mut see: impl FnMut(usize)) -> Option<usize> {
        let mut depth = 0u32;
        let mut i = open;
        while i < self.bytes.len() {
            if let Some(k) = self.skip_opaque(i) {
                i = k;
                continue;
            }
            see(i);
            match self.at(i) {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// End of an optional parenthesised argument list following offset `end`.
    fn arguments_end(&self, end: usize) -> usize {
        let p = self.skip_trivia(end);
        if self.at(p) == b'(' {
            self.balanced(p, |_| {}).unwrap_or(end)
        } else {
            end
        }
    }

    /// `r` extended over a following argument list.
    pub fn with_arguments(&self, r: Range) -> Range {
        match self.offset(r.end_line, r.end_col) {
            Some(end) => {
                let (end_line, end_col) = self.position(self.arguments_end(end));
                Range {
                    end_line,
                    end_col,
                    ..r
                }
            }
            None => r,
        }
    }

    /// The macro invocation starting at the backquote at this position.
    pub fn invocation(&self, line: u32, col: u32) -> Option<Range> {
        let start = self.offset(line, col)?;
        if self.at(start) != b'`' {
            return None;
        }
        let name = self.identifier(start + 1);
        Some(self.between(start, self.arguments_end(name)))
    }

    /// The range of a declared name. Column 0 means a macro produced it: the first
    /// invocation on the line, else the whole line.
    pub fn symbol(&self, line: u32, col: u32) -> Range {
        if col > 0 {
            return match self.offset(line, col) {
                Some(a) => self.between(a, self.identifier(a)),
                None => Range::new(line, col, line, col),
            };
        }
        let Some(start) = self.offset(line, 1) else {
            return Range::new(line, col, line, col);
        };
        let end = (start..self.bytes.len())
            .find(|&k| matches!(self.at(k), b'\n' | b'\r'))
            .unwrap_or(self.bytes.len());
        let tick = (start..end).find(|&k| self.at(k) == b'`');
        match tick {
            Some(t) => {
                let p = self.position(t);
                self.invocation(p.0, p.1)
                    .unwrap_or_else(|| self.between(t, end))
            }
            None => self.between(start, end),
        }
    }

    /// Does the text of `r` contain the identifier `name`?
    pub fn names(&self, r: &Range, name: &str) -> bool {
        let Some(t) = self.text(r) else {
            return false;
        };
        let n = name.as_bytes();
        !n.is_empty()
            && t.windows(n.len()).enumerate().any(|(i, w)| {
                w == n
                    && (i == 0 || !is_ident(t[i - 1]))
                    && t.get(i + n.len()).is_none_or(|&c| !is_ident(c))
            })
    }

    /// The first identifier of a written path such as `bus[0].valid`.
    pub fn head(&self, r: &Range) -> Option<String> {
        let a = self.offset(r.line, r.col)?;
        let (from, to) = if self.at(a) == b'\\' {
            (a + 1, self.identifier(a))
        } else {
            (a, self.identifier(a))
        };
        (to > from).then(|| String::from_utf8_lossy(&self.bytes[from..to]).into_owned())
    }

    /// Whether the connection list of the instance named at this position contains `.*`.
    /// `None` if the list cannot be found.
    pub fn has_wildcard_connection(&self, line: u32, col: u32) -> Option<bool> {
        let name = self.offset(line, col)?;
        let mut p = self.skip_trivia(self.identifier(name));
        while self.at(p) == b'[' {
            p = self.skip_trivia(self.balanced(p, |_| {})?);
        }
        if p == name || self.at(p) != b'(' {
            return None;
        }
        let mut found = false;
        self.balanced(p, |i| {
            if self.at(i) == b'.' && self.at(self.skip_trivia(i + 1)) == b'*' {
                found = true;
            }
        })?;
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Source {
        Source::new(t.as_bytes().to_vec())
    }

    #[test]
    fn invocations_and_names() {
        let src = s("  `ASG(u4, /* ) */\n     `M(x, \")\")) ;\n`NAME;\n");
        let r = src.invocation(1, 3).unwrap();
        assert_eq!(r, Range::new(1, 3, 2, 17));
        assert!(src.names(&r, "u4") && src.names(&r, "x"));
        assert!(!src.names(&r, "u"));
        assert_eq!(src.invocation(3, 1).unwrap(), Range::new(3, 1, 3, 6));
        assert_eq!(src.invocation(1, 4), None);
        assert_eq!(src.symbol(3, 0), Range::new(3, 1, 3, 6));
    }

    #[test]
    fn symbols_and_heads() {
        let src = s("logic \\a+b , c_1;\nassign x = bus[0].v;");
        assert_eq!(src.symbol(1, 7), Range::new(1, 7, 1, 11));
        assert_eq!(src.symbol(1, 14), Range::new(1, 14, 1, 17));
        assert_eq!(src.head(&Range::new(2, 12, 2, 20)).as_deref(), Some("bus"));
    }

    #[test]
    fn wildcard_connections() {
        let w = |t: &str| s(t).has_wildcard_connection(1, 3);
        assert_eq!(w("m u(.a(b), .*);"), Some(true));
        assert_eq!(w("m u [3:0] (\n  . * );"), Some(true));
        assert_eq!(w("m u(.a(\".*\") /* .* */);\n .*"), Some(false));
        assert_eq!(w("m u;"), None);
    }
}
