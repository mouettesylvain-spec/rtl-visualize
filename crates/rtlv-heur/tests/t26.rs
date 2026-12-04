//! T26: format-preserving convention edits.

use proptest::prelude::*;
use rtlv_heur::{
    BundleBlock, ConventionError, ConventionSet, PRESET_SOURCES, RuleSpec, insert_block,
    list_blocks, remove_block, replace_block,
};

fn block(name: &str) -> String {
    format!("[[bundle]]\nname = \"{name}\"\nmatch = '^(?P<pfx>.*?)_(?P<sig>a|b)$'")
}

const FILE: &str = "# top comment\n\
schema_version = 1 # trailing\n\
mystery = true\n\
\n\
# about one\n\
[[bundle]] # header comment\n\
name = \"one\"\n\
match = '(?P<sig>x)'   # [[bundle]]\n\
future_key = [\n\
  \"[[bundle]]\",\n\
# inside array\n\
[1, 2],\n\
]\n\
\n\
[bundle.roles]\n\
master = [\"x\"]\n\
# after one\n\
\n\
# about two\n\
[[ \"bundle\" ]]\n\
name = 'two'\n\
match = '''(?P<sig>y)'''\n\
note = \"\"\"\n\
[[bundle]]\n\
\n\
[other] \\\"\"\" \"\"\"\"\n\
\n\
[extra]\n\
k = 1\n\
# end\n";

fn names(src: &str) -> Vec<String> {
    list_blocks(src)
        .unwrap()
        .into_iter()
        .map(|b| b.name)
        .collect()
}

fn rule_names(src: &str) -> Vec<String> {
    ConventionSet::from_toml(src)
        .unwrap()
        .rules()
        .iter()
        .map(|r| r.name.clone())
        .collect()
}

/// `out` is `src` with exactly the bytes of `old` swapped for `new`.
fn assert_spliced(src: &str, out: &str, old: &str, new: &str) {
    let at = src.find(old).unwrap();
    assert_eq!(&out[..at], &src[..at]);
    assert_eq!(&out[at..at + new.len()], new);
    assert_eq!(&out[at + new.len()..], &src[at + old.len()..]);
}

#[test]
fn lists_blocks_with_spans() {
    let b = list_blocks(FILE).unwrap();
    assert_eq!(names(FILE), ["one", "two"]);
    assert_eq!((b[0].first_line, b[0].last_line), (6, 16));
    assert_eq!((b[1].first_line, b[1].last_line), (20, 26));
    assert!(b[0].text.starts_with("[[bundle]] # header comment\n"));
    assert!(b[0].text.ends_with("master = [\"x\"]"));
    assert!(b[1].text.ends_with("\"\"\"\""));
}

#[test]
fn replace_keeps_everything_else() {
    for src in [FILE.to_string(), FILE.replace('\n', "\r\n")] {
        let eol = if src.contains('\r') { "\r\n" } else { "\n" };
        for b in list_blocks(&src).unwrap() {
            // Identity.
            assert_eq!(replace_block(&src, &b.name, &b.text).unwrap(), src);
            let out = replace_block(&src, &b.name, &format!("\n{}\n\n", block("new"))).unwrap();
            assert_spliced(&src, &out, &b.text, &block("new").replace('\n', eol));
            assert!(rule_names(&out).contains(&"new".to_string()));
        }
    }
}

#[test]
fn remove_keeps_comments_and_neighbours() {
    let one = remove_block(FILE, "one").unwrap();
    assert!(one.contains("# about one\n# after one\n\n# about two\n"));
    assert_eq!(rule_names(&one), ["two"]);
    let two = remove_block(FILE, "two").unwrap();
    assert!(two.contains("# about two\n\n[extra]\nk = 1\n# end\n"));
    assert_eq!(rule_names(&two), ["one"]);
    let none = remove_block(&two, "one").unwrap();
    assert!(rule_names(&none).is_empty());
}

#[test]
fn remove_tidies_one_separator() {
    let file = |parts: &[&str]| format!("schema_version = 1\n\n{}\n", parts.join("\n\n"));
    let (a, b, c) = (block("a"), block("b"), block("c"));
    let src = file(&[&a, &b, &c]);
    assert_eq!(remove_block(&src, "b").unwrap(), file(&[&a, &c]));
    assert_eq!(remove_block(&src, "c").unwrap(), file(&[&a, &b]));
    assert_eq!(remove_block(&src, "a").unwrap(), file(&[&b, &c]));
}

#[test]
fn insert_then_remove_restores() {
    for base in [
        FILE,
        "schema_version = 1",
        "schema_version = 1\n",
        "schema_version = 1\n\n\n",
        "schema_version = 1\n  ",
        "schema_version = 1\n# c",
        "\u{feff}schema_version = 1\n",
    ] {
        for src in [base.to_string(), base.replace('\n', "\r\n")] {
            let out = insert_block(&src, &block("zzz")).unwrap();
            assert!(out.starts_with(&src), "{src:?}");
            assert_eq!(rule_names(&out).last().unwrap(), "zzz");
            if src.contains("\r\n") {
                assert_eq!(out.matches('\n').count(), out.matches("\r\n").count());
            }
            assert_eq!(remove_block(&out, "zzz").unwrap(), src, "{src:?}");
        }
    }
}

#[test]
fn empty_and_comment_only_files() {
    assert!(list_blocks("").unwrap().is_empty());
    let out = insert_block("", &block("a")).unwrap();
    assert_eq!(out, format!("schema_version = 1\n\n{}\n", block("a")));
    // The added schema line stays.
    assert_eq!(remove_block(&out, "a").unwrap(), "schema_version = 1\n");
    for src in ["# mine\n", "# mine", "# mine\r\n", "\n", "\u{feff}"] {
        assert!(list_blocks(src).unwrap().is_empty(), "{src:?}");
        let out = insert_block(src, &block("a")).unwrap();
        assert!(out.starts_with(src));
        assert_eq!(rule_names(&out), ["a"]);
    }
    assert!(remove_block("", "a").is_err());
    assert!(replace_block("", "a", &block("a")).is_err());
}

#[test]
fn bom_before_header_comment_survives() {
    let src = format!("\u{feff}schema_version = 1\n{}\n", block("a"));
    let out = replace_block(&src, "a", &block("b")).unwrap();
    assert!(out.starts_with('\u{feff}'));
    assert_eq!(names(&out), ["b"]);
}

fn all_ops(src: &str) -> [Result<(), ConventionError>; 4] {
    [
        list_blocks(src).map(drop),
        insert_block(src, &block("zzz")).map(drop),
        replace_block(src, "one", &block("zzz")).map(drop),
        remove_block(src, "one").map(drop),
    ]
}

#[test]
fn unloadable_input_is_refused_with_line() {
    let bad_syntax = "schema_version = 1\n\n[[bundle]\n";
    let bad_regex = "schema_version = 1\n[[bundle]]\nname = \"one\"\nmatch = '('\n";
    let bad_version = "# c\nschema_version = 2\n";
    let no_version = "[[bundle]]\nname = \"one\"\nmatch = '(?P<sig>a)'\n";
    let inline = "schema_version = 1\nbundle = [{ name = \"one\", match = '(?P<sig>a)' }]\n";
    let empty_inline = "schema_version = 1\nbundle = []\n";
    let split = format!(
        "schema_version = 1\n{}\n[extra]\n[bundle.roles]\nmaster = []\n",
        block("one")
    );
    for (src, line) in [
        (bad_syntax, 3),
        (bad_regex, 4),
        (bad_version, 2),
        (no_version, 1),
        (inline, 2),
        (empty_inline, 2),
        (split.as_str(), 6),
    ] {
        for r in all_ops(src) {
            assert_eq!(r.unwrap_err().line, Some(line), "{src}");
        }
    }
}

#[test]
fn bad_targets() {
    let dup = format!("schema_version = 1\n{}\n\n{}\n", block("a"), block("a"));
    assert_eq!(names(&dup), ["a", "a"]);
    assert_eq!(remove_block(&dup, "a").unwrap_err().line, Some(6));
    assert_eq!(
        replace_block(&dup, "a", &block("b")).unwrap_err().line,
        Some(6)
    );
    // Unknown names have no line to point at.
    let e = remove_block(FILE, "nope").unwrap_err();
    assert!(e.message.contains("nope"));
    assert!(replace_block(FILE, "nope", &block("b")).is_err());
    // Taken names.
    assert_eq!(
        insert_block(FILE, &block("two")).unwrap_err().line,
        Some(20)
    );
    assert_eq!(
        replace_block(FILE, "one", &block("two")).unwrap_err().line,
        Some(20)
    );
}

#[test]
fn bad_new_blocks() {
    let two = format!("{}\n{}", block("a"), block("b"));
    for (new, line) in [
        ("".to_string(), None),
        ("# only".to_string(), Some(1)),
        (two, Some(4)),
        (format!("# lead\n{}", block("a")), Some(1)),
        (format!("{}\n# trail", block("a")), Some(1)),
        (format!("{}\n[extra]", block("a")), Some(1)),
        ("[[bundle]]\nname = \"a\"\nmatch = '('".to_string(), Some(3)),
        ("[[bundle]]\nname = ".to_string(), Some(2)),
    ] {
        for r in [insert_block(FILE, &new), replace_block(FILE, "one", &new)] {
            assert_eq!(r.unwrap_err().line, line, "{new:?}");
        }
    }
}

#[test]
fn preset_blocks_copy_into_a_user_file() {
    for (preset, src) in PRESET_SOURCES {
        let blocks = list_blocks(src).unwrap();
        assert_eq!(
            blocks.iter().map(|b| &b.name).collect::<Vec<_>>(),
            rule_names(src).iter().collect::<Vec<_>>(),
            "{preset}"
        );
        let mut user = String::new();
        for b in &blocks {
            user = insert_block(&user, &b.text).unwrap();
        }
        let a = ConventionSet::from_toml(src).unwrap();
        let b = ConventionSet::from_toml(&user).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint(), "{preset}");
    }
}

#[test]
fn generated_rule_blocks_are_accepted() {
    let rule = RuleSpec {
        name: "q\"[x]".into(),
        pattern: "(?P<sig>a'''|\\[)".into(),
        group_by: None,
        min_members: 2,
        required: vec!["#".into()],
        master: vec!["]".into()],
        slave: vec![],
        color: Some("c".into()),
    };
    let out = insert_block(FILE, &rule.to_toml_block()).unwrap();
    assert_eq!(names(&out).last().unwrap(), &rule.name);
    assert_eq!(remove_block(&out, &rule.name).unwrap(), FILE);
}

/// Blank and comment lines.
fn filler() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just(""),
            Just("  "),
            Just("# note"),
            Just("# [[bundle]] \"\"\" [")
        ],
        0..4,
    )
    .prop_map(|v| v.iter().map(|l| format!("{l}\n")).collect())
}

fn extras() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("min_members = 1"),
            Just("# inner"),
            Just(""),
            Just("zz = \"\"\"\n[[bundle]]\n# s\n\"\"\""),
            Just("yy = [\n[1],\n]"),
            Just("[bundle.roles]\nslave = []"),
        ],
        0..4,
    )
    .prop_map(|mut v| {
        // Unique keys; the sub-table goes last.
        v.sort_by_key(|l| (l.starts_with("[bundle"), *l));
        v.dedup_by(|a, b| a == b && !a.starts_with('#') && !a.is_empty());
        v.iter().map(|l| format!("\n{l}")).collect()
    })
}

fn file() -> impl Strategy<Value = String> {
    (
        filler(),
        prop::collection::vec((extras(), filler()), 1..5),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(head, blocks, crlf, newline)| {
            let mut s = format!("{head}schema_version = 1\n{head}");
            for (i, (extra, after)) in blocks.iter().enumerate() {
                s += &format!("{}{extra}\n{after}", block(&format!("r{i}")));
            }
            if !newline {
                s.truncate(s.trim_end_matches('\n').len());
            }
            if crlf { s.replace('\n', "\r\n") } else { s }
        })
}

fn without(blocks: Vec<BundleBlock>, name: &str) -> Vec<(String, String)> {
    blocks
        .into_iter()
        .filter(|b| b.name != name)
        .map(|b| (b.name, b.text))
        .collect()
}

proptest! {
    #[test]
    fn edits_touch_only_the_target(src in file(), pick in any::<prop::sample::Index>()) {
        let blocks = list_blocks(&src).unwrap();
        let t = &blocks[pick.index(blocks.len())];
        let eol = if src.contains('\r') { "\r\n" } else { "\n" };
        let others = without(blocks.clone(), &t.name);

        let out = replace_block(&src, &t.name, &block("new")).unwrap();
        assert_spliced(&src, &out, &t.text, &block("new").replace('\n', eol));
        prop_assert_eq!(without(list_blocks(&out).unwrap(), "new"), others.clone());

        let out = remove_block(&src, &t.name).unwrap();
        // Exactly the block's lines go, plus at most one adjacent blank separator.
        let at = src.find(&t.text).unwrap();
        let (before, after) = (&src[..at], &src[at + t.text.len()..]);
        let after = after.strip_prefix(eol).unwrap_or(after);
        let kept = format!("{before}{after}");
        prop_assert!(out.len() <= kept.len());
        let prefix = out.bytes().zip(kept.bytes()).take_while(|(a, b)| a == b).count();
        let tail = &out[prefix..];
        prop_assert!(kept.ends_with(tail));
        let extra = &kept[prefix..kept.len() - tail.len()];
        prop_assert!(extra.trim().is_empty() && extra.matches('\n').count() <= 2, "{:?}", extra);
        prop_assert_eq!(without(list_blocks(&out).unwrap(), &t.name), others);
        for comment in ["# note", "# [[bundle]]"] {
            let inside = t.text.matches(comment).count();
            prop_assert_eq!(out.matches(comment).count() + inside, src.matches(comment).count());
        }

        let added = insert_block(&src, &block("new")).unwrap();
        prop_assert!(added.starts_with(&src));
        prop_assert_eq!(remove_block(&added, "new").unwrap(), src);
    }
}
