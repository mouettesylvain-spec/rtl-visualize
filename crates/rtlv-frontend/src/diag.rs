use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Source file as printed by slang; `None` for location-less messages.
    pub file: Option<String>,
    /// 1-based line; 0 when unknown.
    pub line: u32,
    pub col: u32,
    pub msg: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        match &self.file {
            Some(file) => write!(f, "{file}:{}:{}: {sev}: {}", self.line, self.col, self.msg),
            None => write!(f, "{sev}: {}", self.msg),
        }
    }
}

const MARKERS: [(&str, Severity); 4] = [
    ("fatal error", Severity::Error),
    ("error", Severity::Error),
    ("warning", Severity::Warning),
    ("note", Severity::Note),
];

fn parse_line(line: &str) -> Option<Diagnostic> {
    // Earliest "<sev>: " that is either at line start or preceded by ": ".
    let mut best: Option<(usize, usize, Severity)> = None; // (start, msg_start, sev)
    for (name, sev) in MARKERS {
        let tag = format!("{name}: ");
        let pos = if line.starts_with(&tag) {
            Some(0)
        } else {
            line.find(&format!(": {tag}")).map(|p| p + 2)
        };
        if let Some(p) = pos
            && best.is_none_or(|(b, _, _)| p < b)
        {
            best = Some((p, p + tag.len(), sev));
        }
    }
    let (start, msg_start, severity) = best?;
    let msg = line[msg_start..].trim_end().to_string();
    if start == 0 {
        return Some(Diagnostic {
            severity,
            file: None,
            line: 0,
            col: 0,
            msg,
        });
    }
    // prefix is "<file>:<line>:<col>: "
    let prefix = line[..start].strip_suffix(": ")?;
    let mut it = prefix.rsplitn(3, ':');
    let col = it.next()?.parse().ok()?;
    let ln = it.next()?.parse().ok()?;
    let file = it.next()?.to_string();
    Some(Diagnostic {
        severity,
        file: Some(file),
        line: ln,
        col,
        msg,
    })
}

/// Parse slang's text output. Source snippet / caret lines and summary lines are skipped.
pub fn parse_diagnostics(text: &str) -> Vec<Diagnostic> {
    text.lines().filter_map(parse_line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_with_location_and_snippet() {
        let t = "errors/syntax_bad_token.sv:2:14: error: expected expression\n  assign y = ;\n             ^\nTop level design units:\n    e_b\n\nBuild failed: 1 error, 0 warnings\n";
        let d = parse_diagnostics(t);
        assert_eq!(
            d,
            vec![Diagnostic {
                severity: Severity::Error,
                file: Some("errors/syntax_bad_token.sv".into()),
                line: 2,
                col: 14,
                msg: "expected expression".into()
            }]
        );
    }

    #[test]
    fn multiple_severities_and_notes() {
        let t = "a.sv:3:5: warning: unused variable 'x' [-Wunused-variable]\n  logic x;\n        ^\nb.sv:10:1: error: redefinition of 'm'\nmodule m;\n^\na.sv:1:1: note: previous definition here\nmodule m;\n^\n";
        let d = parse_diagnostics(t);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].severity, Severity::Warning);
        assert_eq!(d[0].msg, "unused variable 'x' [-Wunused-variable]");
        assert_eq!(
            (d[1].severity, d[1].line, d[1].col),
            (Severity::Error, 10, 1)
        );
        assert_eq!(d[2].severity, Severity::Note);
        assert_eq!(d[2].file.as_deref(), Some("a.sv"));
    }

    #[test]
    fn locationless_and_windows_path() {
        let d = parse_diagnostics(
            "error: 'x.sv': No such file or directory\nC:\\w\\a.sv:4:2: error: bad\n",
        );
        assert_eq!(d[0].file, None);
        assert_eq!(d[0].msg, "'x.sv': No such file or directory");
        assert_eq!(d[1].file.as_deref(), Some("C:\\w\\a.sv"));
        assert_eq!(d[1].line, 4);
        assert!(parse_diagnostics("Build succeeded: 0 errors, 0 warnings\n").is_empty());
    }
}
