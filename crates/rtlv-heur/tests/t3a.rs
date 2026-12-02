use proptest::prelude::*;
use rtlv_db::{Loc, ModuleDb, ModuleDbBuilder, NetKind, PortDir, PortId};
use rtlv_heur::*;
use std::collections::BTreeSet;

fn mk(ports: &[(&str, PortDir)]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("m");
    let t = b.scalar(1, false);
    for (n, d) in ports {
        let net = b.add_net(n, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(n, *d, t, net, Loc::NONE);
    }
    b.build()
}
fn mk_in(names: &[String]) -> ModuleDb {
    let v: Vec<(&str, PortDir)> = names.iter().map(|n| (n.as_str(), PortDir::Input)).collect();
    mk(&v)
}
fn on() -> ViewOptions {
    ViewOptions {
        apply_conventions: true,
        expand_all: false,
    }
}
fn apb() -> ConventionSet {
    builtin_presets()
}
fn names(db: &ModuleDb, ids: &[PortId]) -> Vec<String> {
    ids.iter()
        .map(|p| db.string(db.ports[p.idx()].name).to_string())
        .collect()
}
fn bundle_sets(db: &ModuleDb, v: &BundledView) -> BTreeSet<(String, Vec<String>)> {
    v.bundles()
        .map(|b| {
            let mut m = names(db, &b.members);
            m.sort();
            (b.name.clone(), m)
        })
        .collect()
}
fn one(toml: &str) -> ConventionSet {
    ConventionSet::from_toml(toml).unwrap()
}
const HDR: &str = "schema_version = 1\n";
fn rule(name: &str, pat: &str, extra: &str) -> String {
    format!("{HDR}[[bundle]]\nname = \"{name}\"\nmatch = '{pat}'\n{extra}\n")
}

fn apb_db() -> ModuleDb {
    use PortDir::*;
    mk(&[
        ("clk", Input),
        ("rst_n", Input),
        ("u0_psel", Output),
        ("u0_penable", Output),
        ("u0_pnse", Output),
        ("u0_paddr", Output),
        ("u0_pwdata", Output),
        ("u0_prdata", Input),
        ("u0_pready", Input),
        ("pselect_mode", Input),
        ("u1_psel", Output),
        ("u1_penable", Output),
    ])
}

#[test]
fn apb_example() {
    let db = apb_db();
    let v = build_view(&db, &apb(), &on());
    let bs: Vec<_> = v.bundles().collect();
    assert_eq!(bs.len(), 1);
    let b = bs[0];
    assert_eq!(b.name, "u0");
    assert_eq!(b.kind, "APB");
    assert_eq!(b.members.len(), 7);
    assert!(!b.incomplete);
    assert_eq!(b.role, BundleRole::Master);
    // u1 has 2 members < min 3 -> untouched singles
    let singles = v
        .items
        .iter()
        .filter(|i| matches!(i, PortItem::Single(_)))
        .count();
    assert_eq!(singles, 5);
    assert_eq!(v.expand(), (0..12).map(PortId).collect::<Vec<_>>());
    let ex = build_view(
        &db,
        &apb(),
        &ViewOptions {
            apply_conventions: true,
            expand_all: true,
        },
    );
    assert_eq!(ex.bundles().count(), 0);
    assert_eq!(ex.expand(), v.expand());
    insta::assert_debug_snapshot!(v);
}

#[test]
fn min_members_and_incomplete() {
    let s = one(&rule(
        "X",
        r"^(?P<pfx>.*)_(?P<sig>a|b|c)$",
        "min_members = 2\nrequired = [\"a\"]",
    ));
    let db = mk_in(&[
        "p_b".into(),
        "p_c".into(),
        "q_a".into(),
        "q_b".into(),
        "r_a".into(),
    ]);
    let v = build_view(&db, &s, &on());
    let bs: Vec<_> = v.bundles().collect();
    assert_eq!(bs.len(), 2);
    let p = bs.iter().find(|b| b.name == "p").unwrap();
    assert!(p.incomplete);
    assert_eq!(p.missing, vec!["a"]);
    let q = bs.iter().find(|b| b.name == "q").unwrap();
    assert!(!q.incomplete);
}

#[test]
fn near_miss_names() {
    let db = mk_in(&[
        "u0_psel".into(),
        "u0_penable".into(),
        "u0_paddr".into(),
        "u0_pselx".into(),
        "u0_Paddr".into(),
        "u0_psel_n".into(),
    ]);
    let v = build_view(&db, &apb(), &on());
    let b = v.bundles().next().unwrap();
    assert_eq!(b.members.len(), 3);
}

#[test]
fn group_by_separates_prefixes() {
    let names_: Vec<String> = [
        "a_psel",
        "a_penable",
        "a_paddr",
        "b_psel",
        "b_penable",
        "b_paddr",
    ]
    .map(String::from)
    .to_vec();
    let v = build_view(&mk_in(&names_), &apb(), &on());
    assert_eq!(v.bundles().count(), 2);
    // no pfx: empty key -> rule name
    let v = build_view(
        &mk_in(&["psel".into(), "penable".into(), "paddr".into()]),
        &apb(),
        &on(),
    );
    assert_eq!(v.bundles().next().unwrap().name, "APB");
}

#[test]
fn roles_derivation() {
    use PortDir::*;
    let ports = |a, b| mk(&[("x_psel", a), ("x_penable", a), ("x_prdata", b)]);
    let r = |db: &ModuleDb| build_view(db, &apb(), &on()).bundles().next().unwrap().role;
    assert_eq!(r(&ports(Output, Input)), BundleRole::Master);
    assert_eq!(r(&ports(Input, Output)), BundleRole::Slave);
    assert_eq!(r(&ports(Input, Input)), BundleRole::Mixed);
    assert_eq!(r(&ports(InOut, InOut)), BundleRole::Mixed);
}

#[test]
fn layering_priority_and_ties() {
    // lower layer matches 4 ports, higher layer matches 3 -> higher wins anyway.
    let low = one(&rule(
        "L",
        r"^(?P<pfx>.*)_(?P<sig>a|b|c|d)$",
        "min_members = 2",
    ));
    let high = one(&rule(
        "H",
        r"^(?P<pfx>.*)_(?P<sig>a|b|c)$",
        "min_members = 2",
    ));
    let db = mk_in(&["p_a".into(), "p_b".into(), "p_c".into(), "p_d".into()]);
    let m = ConventionSet::merge(low.clone(), ConventionSet::empty(), high.clone());
    let v = build_view(&db, &m, &on());
    let b: Vec<_> = v.bundles().collect();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].kind, "H");
    assert_eq!(b[0].origin.priority, 2);
    assert_eq!(b[0].members.len(), 3);
    // same layer tie -> larger member set
    let both = ConventionSet::merge(ConventionSet::empty(), ConventionSet::empty(), {
        let src = format!(
            "{HDR}[[bundle]]\nname=\"S\"\nmatch='^(?P<pfx>.*)_(?P<sig>a|b)$'\n[[bundle]]\nname=\"B\"\nmatch='^(?P<pfx>.*)_(?P<sig>a|b|c)$'\n"
        );
        one(&src)
    });
    let v = build_view(&db, &both, &on());
    let b: Vec<_> = v.bundles().collect();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].kind, "B");
    // same-name rule in higher layer overrides
    let over = one(&rule("L", r"^(?P<pfx>.*)_(?P<sig>a)$", ""));
    let m = ConventionSet::merge(low, over, ConventionSet::empty());
    assert_eq!(m.rules().len(), 1);
    assert_eq!(m.rules()[0].priority, 1);
}

#[test]
fn errors() {
    let e = ConventionSet::from_toml(&rule("X", r"^(?P<sig>(a)$", "")).unwrap_err();
    assert_eq!(e.line, Some(4), "{e}");
    assert!(e.message.contains("regex"));
    let e = ConventionSet::from_toml("schema_version = 1\n[[bundle]\n").unwrap_err();
    assert_eq!(e.line, Some(2));
    let e = ConventionSet::from_toml("\n\nschema_version = 2\n").unwrap_err();
    assert_eq!(e.line, Some(3));
    assert!(ConventionSet::from_toml("[[bundle]]\nname='a'\nmatch='(?P<sig>a)'\n").is_err());
    let e = ConventionSet::from_toml(&rule("X", r"^(?P<pfx>.*)a$", "")).unwrap_err();
    assert!(e.message.contains("sig"));
    let e =
        ConventionSet::from_toml(&rule("X", r"^(?P<sig>a)$", "group_by = \"zzz\"")).unwrap_err();
    assert!(e.message.contains("group_by"));
    let e = ConventionSet::from_toml(&rule("X", r"^(?P<sig>a)$", "min_members = 0")).unwrap_err();
    assert_eq!(e.line, Some(5));
}

#[test]
fn unknown_keys_warn() {
    let src = format!(
        "{HDR}bogus = 1\n[[bundle]]\nname=\"X\"\nmatch='(?P<sig>a)'\nweird = true\nroles = {{ master = [], foo = [] }}\n"
    );
    let s = one(&src);
    let w = s.warnings();
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(
        w.iter()
            .any(|w| w.message.contains("bogus") && w.line == Some(2))
    );
    assert!(
        w.iter()
            .any(|w| w.message.contains("weird") && w.line == Some(6))
    );
}

#[test]
fn fingerprint_tracks_rules() {
    let a = one(&rule("X", r"^(?P<sig>a)$", ""));
    let a2 = one(&format!(
        "# comment\n{}\n\n",
        rule("X", r"^(?P<sig>a)$", "")
    ));
    let b = one(&rule("X", r"^(?P<sig>b)$", ""));
    let c = one(&rule("X", r"^(?P<sig>a)$", "min_members = 5"));
    assert_eq!(a.fingerprint(), a2.fingerprint());
    assert_ne!(a.fingerprint(), b.fingerprint());
    assert_ne!(a.fingerprint(), c.fingerprint());
    let m = ConventionSet::merge(ConventionSet::empty(), a.clone(), ConventionSet::empty());
    assert_ne!(a.fingerprint(), m.fingerprint()); // priority differs
}

fn name_strategy() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec!["", "u0_", "u1_", "x_", "apb_"]),
        prop::sample::select(vec!["p", "pp", "q", ""]),
        prop::sample::select(vec![
            "sel", "enable", "addr", "wdata", "rdata", "ready", "nse", "mode", "clk", "write",
        ]),
    )
        .prop_map(|(a, b, c)| format!("{a}{b}{c}"))
}

proptest! {
    #[test]
    fn prop_view(names_ in prop::collection::btree_set(name_strategy(), 0..40), seed in any::<u64>()) {
        let names_: Vec<String> = names_.into_iter().collect();
        let db = mk_in(&names_);
        let set = apb();
        let v = build_view(&db, &set, &on());
        // every port in exactly one item, lossless
        let mut seen = vec![0; names_.len()];
        for it in &v.items {
            match it {
                PortItem::Single(p) => seen[p.idx()] += 1,
                PortItem::Bundle(b) => {
                    prop_assert!(b.members.windows(2).all(|w| w[0] < w[1]));
                    for p in b.expand() { seen[p.idx()] += 1 }
                }
            }
        }
        prop_assert!(seen.iter().all(|&c| c == 1));
        prop_assert_eq!(v.expand(), (0..names_.len() as u32).map(PortId).collect::<Vec<_>>());
        // idempotence
        prop_assert_eq!(&v, &build_view(&db, &set, &on()));
        // determinism under shuffling
        let mut sh = names_.clone();
        let mut s = seed | 1;
        for i in (1..sh.len()).rev() {
            s ^= s << 13; s ^= s >> 7; s ^= s << 17;
            sh.swap(i, (s % (i as u64 + 1)) as usize);
        }
        let db2 = mk_in(&sh);
        let v2 = build_view(&db2, &set, &on());
        prop_assert_eq!(bundle_sets(&db, &v), bundle_sets(&db2, &v2));
    }
}

#[test]
fn perf_10k_ports() {
    let mut n: Vec<String> = Vec::new();
    for i in 0..2500 {
        for s in ["psel", "penable", "paddr", "other"] {
            n.push(format!("blk{i}_{s}"));
        }
    }
    let db = mk_in(&n);
    let set = apb();
    let t = std::time::Instant::now();
    let v = build_view(&db, &set, &on());
    let el = t.elapsed();
    assert_eq!(v.bundles().count(), 2500);
    let limit = if cfg!(debug_assertions) { 1000 } else { 50 };
    assert!(el.as_millis() < limit, "took {el:?}");
}
