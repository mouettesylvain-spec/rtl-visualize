//! Short forms of parameter values for cards (a packed-struct parameter can be thousands of
//! bits, a type parameter pages long).

/// Longest value shown as written.
const PLAIN_MAX: usize = 24;

/// `value` if short, otherwise a summary: `21168 bits` for a long sized literal,
/// `struct (12 fields)`, `'{...} (4 items)`, else its head and tail around an ellipsis.
pub fn summarize_param(value: &str) -> String {
    let v = value.trim();
    if v.chars().count() <= PLAIN_MAX {
        return v.to_string();
    }
    if let Some((width, rest)) = v.split_once('\'')
        && !width.is_empty()
        && width.bytes().all(|b| b.is_ascii_digit())
        && rest.starts_with(['b', 'h', 'd', 'o', 's', 'B', 'H', 'D', 'O', 'S'])
    {
        return format!("{width} bits");
    }
    for kind in ["struct", "union", "enum"] {
        if v.starts_with(kind) {
            let (fields, _) = top_level(v, ';');
            return match fields {
                0 => kind.to_string(),
                1 => format!("{kind} (1 field)"),
                n if kind == "enum" => {
                    let (commas, _) = top_level(v, ',');
                    format!("{kind} ({} values)", commas.max(n - 1) + 1)
                }
                n => format!("{kind} ({n} fields)"),
            };
        }
    }
    if v.starts_with("'{") {
        let (commas, closed) = top_level(v, ',');
        return if closed {
            format!("'{{\u{2026}}} ({} items)", commas + 1)
        } else {
            "'{\u{2026}}".to_string()
        };
    }
    let head: String = v.chars().take(14).collect();
    let tail: String = v.chars().skip(v.chars().count() - 7).collect();
    format!("{head}\u{2026}{tail}")
}

/// Occurrences of `sep` directly inside the first brace pair, and whether that pair closes.
fn top_level(v: &str, sep: char) -> (usize, bool) {
    let (mut depth, mut n) = (0usize, 0usize);
    for c in v.chars() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && c == '}' {
                    return (n, true);
                }
            }
            c if c == sep && depth == 1 => n += 1,
            _ => {}
        }
    }
    (n, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_values_are_kept_long_ones_summarized() {
        assert_eq!(summarize_param("32'd4"), "32'd4");
        let bits = format!("21168'b{}", "10".repeat(10_584));
        assert_eq!(summarize_param(&bits), "21168 bits");
        assert_eq!(
            summarize_param(
                "struct packed{logic[1:0] a;logic b;struct packed{logic c;logic d;} e;}t"
            ),
            "struct (3 fields)"
        );
        assert_eq!(
            summarize_param("'{6'b0,6'b0,6'b0,'{1'b0,1'b1},6'b0,6'b0}"),
            "'{\u{2026}} (6 items)"
        );
        for long in [
            "\"a/very/long/path/to/some/memory/image.vmem\"",
            "logic[ibex_pkg::SomethingVeryLong-1:0]$[3:0]",
        ] {
            assert!(summarize_param(long).chars().count() <= 22, "{long}");
        }
    }
}
