use PortDir::{Input as I, Output as O};
use proptest::prelude::*;
use rtlv_db::{Loc, ModuleDb, ModuleDbBuilder, NetKind, PortDir, PortId};
use rtlv_heur::*;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

fn mk_def(def: &str, ports: &[(&str, PortDir)]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new(def);
    let t = b.scalar(1, false);
    for (n, d) in ports {
        let net = b.add_net(n, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(n, *d, t, net, Loc::NONE);
    }
    b.build()
}
fn mk(ports: &[(&str, PortDir)]) -> ModuleDb {
    mk_def("m", ports)
}
fn inputs<'a>(names: &[&'a str]) -> Vec<(&'a str, PortDir)> {
    names.iter().map(|n| (*n, I)).collect()
}
const ON: ViewOptions = ViewOptions {
    apply_conventions: true,
    expand_all: false,
};
fn view(db: &ModuleDb) -> BundledView {
    build_view(db, &all_presets(), &ON)
}
fn run(db: &ModuleDb) -> Vec<Suggestion> {
    suggest(db, &view(db), &SuggestOptions::default())
}
fn nm(db: &ModuleDb, ids: &[PortId]) -> Vec<String> {
    ids.iter()
        .map(|p| db.string(db.ports[p.idx()].name).to_string())
        .collect()
}
fn summary(db: &ModuleDb, s: &[Suggestion]) -> Vec<(String, SuggestionKind, Vec<String>)> {
    s.iter()
        .map(|s| (s.name.clone(), s.kind, nm(db, &s.members)))
        .collect()
}
/// Bundles built by loading `rule` from TOML and applying it alone.
fn grouped(db: &ModuleDb, rule: &RuleSpec) -> Vec<(String, Vec<String>)> {
    let set = ConventionSet::from_toml(&rule.to_toml()).unwrap();
    assert!(set.warnings().is_empty(), "{:?}", set.warnings());
    build_view(db, &set, &ON)
        .bundles()
        .map(|b| (b.name.clone(), nm(db, &b.members)))
        .collect()
}
fn check_report(db: &ModuleDb, selected: &[&str], c: &RuleCandidate) {
    let groups = grouped(db, &c.rule);
    let got: BTreeSet<String> = groups.iter().flat_map(|g| g.1.clone()).collect();
    let sel: BTreeSet<String> = selected.iter().map(|s| s.to_string()).collect();
    let set = |v: &[String]| v.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(set(&c.matches), &got & &sel, "{}", c.toml());
    assert_eq!(set(&c.extras), &got - &sel, "{}", c.toml());
    assert_eq!(set(&c.misses), &sel - &got, "{}", c.toml());
    let preview: Vec<_> = c
        .groups
        .iter()
        .map(|g| (g.name.clone(), g.members.clone()))
        .collect();
    assert_eq!(preview, groups);
}
fn infer(db: &ModuleDb, selected: &[&str]) -> Vec<RuleCandidate> {
    let ids: Vec<PortId> = selected
        .iter()
        .map(|s| {
            PortId(
                db.ports
                    .iter()
                    .position(|p| db.string(p.name) == *s)
                    .unwrap() as u32,
            )
        })
        .collect();
    let c = infer_rule_for_ports(db, &ids).unwrap();
    c.iter().for_each(|c| check_report(db, selected, c));
    assert!(c.iter().any(RuleCandidate::is_exact));
    c
}
fn form(c: &[RuleCandidate], f: RuleForm) -> &RuleCandidate {
    c.iter().find(|c| c.form == f).unwrap()
}

fn ibex() -> ModuleDb {
    mk_def(
        "ibex_core",
        &[
            ("clk_i", I),
            ("rst_ni", I),
            ("test_en_i", I),
            ("instr_req_o", O),
            ("instr_gnt_i", I),
            ("instr_rvalid_i", I),
            ("instr_addr_o", O),
            ("instr_rdata_i", I),
            ("instr_err_i", I),
            ("data_req_o", O),
            ("data_gnt_i", I),
            ("data_we_o", O),
            ("data_addr_o", O),
            ("data_wdata_o", O),
            ("data_rdata_i", I),
            ("irq_software_i", I),
            ("irq_timer_i", I),
            ("irq_external_i", I),
            ("debug_req_i", I),
        ],
    )
}

#[test]
fn lowrisc_prefixes() {
    let db = ibex();
    let s = run(&db);
    let got: Vec<(&str, usize)> = s.iter().map(|s| (&*s.name, s.members.len())).collect();
    assert_eq!(got, [("data", 6), ("instr", 6), ("irq", 3)]);
    for s in &s {
        assert_eq!(s.kind, SuggestionKind::Prefix);
        assert_eq!(
            grouped(&db, &s.rule),
            [(s.name.clone(), nm(&db, &s.members))]
        );
    }
    let instr = &s[1].rule;
    assert_eq!(instr.name, "instr");
    assert!(instr.master.contains(&"req".to_string()));
    assert!(instr.slave.contains(&"gnt".to_string()));
    let set = instr.to_conventions().unwrap();
    assert_eq!(
        build_view(&db, &set, &ON).bundles().next().unwrap().role,
        BundleRole::Master
    );
}

#[test]
fn slave_side_roles_flip() {
    let db = mk(&[("s_req_i", I), ("s_gnt_o", O), ("s_rdata_o", O)]);
    let s = run(&db);
    let set = s[0].rule.to_conventions().unwrap();
    assert_eq!(
        build_view(&db, &set, &ON).bundles().next().unwrap().role,
        BundleRole::Slave
    );
    // Inputs only, no request-like name: this module is the slave side.
    let db = mk(&inputs(&["x_a", "x_b", "x_c"]));
    let set = run(&db)[0].rule.to_conventions().unwrap();
    assert_eq!(
        build_view(&db, &set, &ON).bundles().next().unwrap().role,
        BundleRole::Slave
    );
}

#[test]
fn cva6_style_and_nested_prefixes() {
    let db = mk(&inputs(&[
        "fetch_entry_i",
        "fetch_entry_valid_i",
        "fetch_entry_ready_o",
        "core_instr_req",
        "core_instr_gnt",
        "core_instr_addr",
        "core_data_req",
        "core_data_gnt",
        "core_data_addr",
        "core_data_we",
        "core_id",
    ]));
    let got: Vec<(String, usize)> = run(&db)
        .iter()
        .map(|s| (s.name.clone(), s.members.len()))
        .collect();
    assert_eq!(
        got,
        [
            ("core_data".into(), 4),
            ("core_instr".into(), 3),
            ("fetch".into(), 3)
        ]
    );
}

#[test]
fn unprefixed_protocol_like_names_and_direction_prefixes() {
    // No `p` prefix, so no APB preset applies.
    let db = mk(&inputs(&["cfg_sel", "cfg_enable", "cfg_addr", "cfg_wdata"]));
    assert_eq!(run(&db)[0].name, "cfg");
    // `i_`/`o_` are direction affixes, not groups.
    let db = mk(&[
        ("i_alpha", I),
        ("i_beta", I),
        ("i_gamma", I),
        ("o_delta", O),
    ]);
    assert!(run(&db).is_empty());
    let db = mk(&[("i_cfg_a", I), ("i_cfg_b", I), ("o_cfg_c", O)]);
    let s = run(&db);
    assert_eq!(s[0].name, "cfg");
    assert_eq!(
        grouped(&db, &s[0].rule),
        [("cfg".into(), nm(&db, &s[0].members))]
    );
}

#[test]
fn indexed_and_suffix_groups() {
    let db = mk(&inputs(&[
        "a_0",
        "a_1",
        "a_2",
        "a_3",
        "rs1_i",
        "rs2_i",
        "rs3_i",
        "lsu_valid_o",
        "mul_valid_o",
        "div_valid_o",
        "lonely",
    ]));
    let s = run(&db);
    let got: Vec<_> = s
        .iter()
        .map(|s| (&*s.name, s.kind, s.members.len()))
        .collect();
    assert_eq!(
        got,
        [
            ("a", SuggestionKind::Indexed, 4),
            ("rs", SuggestionKind::Indexed, 3),
            ("valid", SuggestionKind::Suffix, 3)
        ]
    );
    for s in &s {
        assert_eq!(
            grouped(&db, &s.rule),
            [(s.name.clone(), nm(&db, &s.members))]
        );
    }
    // One index in several directions is not a vector.
    let db = mk(&inputs(&["q7", "q7_i", "q7_o"]));
    assert!(run(&db).is_empty());
}

#[test]
fn no_globals_or_bundled_ports() {
    let db = mk(&inputs(&[
        "core_clk_i",
        "core_rst_ni",
        "core_rstn",
        "scan_mode",
        "scan_en",
        "scan_in",
        "aclk",
        "aresetn",
        "u0_psel",
        "u0_penable",
        "u0_paddr",
        "u0_pwdata",
        "core_a",
        "core_b",
    ]));
    assert!(run(&db).is_empty(), "{:?}", summary(&db, &run(&db)));
}

#[test]
fn global_net_excluded() {
    // The port is innocuous; only the net it sits on is global by name.
    let mut b = ModuleDbBuilder::new("m");
    let t = b.scalar(1, false);
    for (port, net) in [("x_a", "sys_clk"), ("x_b", "b"), ("x_c", "c"), ("x_d", "d")] {
        let net = b.add_net(net, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(port, I, t, net, Loc::NONE);
    }
    let db = b.build();
    assert_eq!(nm(&db, &run(&db)[0].members), ["x_b", "x_c", "x_d"]);
}

#[test]
fn suggestion_rule_stays_exact_next_to_excluded_ports() {
    // `scan_` is global; a bundled/global sibling must not be swept in.
    let db = mk(&[
        ("x_a_i", I),
        ("x_b_i", I),
        ("x_c_i", I),
        ("x_a_o", O),
        ("x_b_o", O),
    ]);
    let mut v = view(&db);
    // Mark x_a_o as already bundled.
    v.items[3] = PortItem::Bundle(Bundle {
        name: "t".into(),
        kind: "t".into(),
        role: BundleRole::Mixed,
        members: vec![PortId(3)],
        incomplete: false,
        missing: vec![],
        origin: BundleOrigin {
            rule: "t".into(),
            priority: 0,
        },
        color: None,
    });
    let s = suggest(&db, &v, &SuggestOptions::default());
    assert_eq!(s.len(), 1);
    assert!(!s[0].members.contains(&PortId(3)));
    assert_eq!(grouped(&db, &s[0].rule)[0].1, nm(&db, &s[0].members));
}

#[test]
fn deterministic_and_stable_fingerprints() {
    let db = ibex();
    let a = run(&db);
    assert_eq!(a, run(&db));
    let fp: BTreeSet<_> = a.iter().map(|s| s.fingerprint.clone()).collect();
    assert_eq!(fp.len(), a.len());
    assert!(fp.iter().all(|f| f.len() == 64));
    // Same module, one more member, other port order: same fingerprint.
    let db2 = mk_def(
        "ibex_core",
        &inputs(&["irq_x_i", "irq_timer_i", "irq_external_i", "irq_software_i"]),
    );
    assert!(fp.contains(&run(&db2)[0].fingerprint));
    // Other module: different.
    let db3 = mk_def("other", &inputs(&["irq_x", "irq_y", "irq_z"]));
    assert!(!fp.contains(&run(&db3)[0].fingerprint));
}

#[test]
fn accepted_suggestion_saved_and_not_repeated() {
    let db = ibex();
    let first = run(&db);
    let mut text = String::new();
    for s in &first {
        text = append_rule(&text, &s.rule).unwrap().0;
    }
    let user = ConventionSet::from_toml(&text).unwrap();
    let set = ConventionSet::merge(all_presets(), user, ConventionSet::empty());
    let v = build_view(&db, &set, &ON);
    assert_eq!(v.bundles().count(), first.len());
    assert!(suggest(&db, &v, &SuggestOptions::default()).is_empty());
}

#[test]
fn append_rule_renames_and_rejects() {
    let rule = run(&ibex())[0].rule.clone();
    let (one, n1) = append_rule("", &rule).unwrap();
    let (two, n2) = append_rule(&one, &rule).unwrap();
    assert_eq!((&*n1, &*n2), ("data", "data_2"));
    assert_eq!(ConventionSet::from_toml(&two).unwrap().rules().len(), 2);
    let commented = "# mine\nschema_version = 1\n";
    assert!(
        append_rule(commented, &rule)
            .unwrap()
            .0
            .starts_with("# mine")
    );
    assert!(append_rule("garbage = [", &rule).is_err());
    assert!(append_rule("schema_version = 1\nbundle = []\n", &rule).is_err());
}

#[test]
fn infer_narrow_and_general() {
    let db = ibex();
    let sel = ["instr_req_o", "instr_gnt_i"];
    let c = infer(&db, &sel);
    let n = form(&c, RuleForm::Narrow);
    assert!(n.is_exact());
    assert_eq!(n.rule.group_by.as_deref(), Some("pfx"));
    assert_eq!(n.groups[0].name, "instr");
    let any = form(&c, RuleForm::AnySignal);
    assert_eq!(any.extras.len(), 4);
    let g = form(&c, RuleForm::General);
    assert_eq!(g.extras, ["data_req_o", "data_gnt_i"]);
    assert_eq!(g.groups.len(), 2);
    assert!(c.iter().all(|c| c.form != RuleForm::Exact));
}

#[test]
fn infer_suffix_indexed_and_exact() {
    let db = mk(&inputs(&[
        "lsu_valid",
        "mul_valid",
        "div_valid",
        "data0",
        "data1",
        "data2",
        "foo",
        "bar",
        "i_x",
        "i_y",
    ]));
    let c = infer(&db, &["lsu_valid", "mul_valid"]);
    assert!(form(&c, RuleForm::Narrow).is_exact());
    assert_eq!(form(&c, RuleForm::General).extras, ["div_valid"]);

    let c = infer(&db, &["data0", "data1"]);
    assert!(form(&c, RuleForm::Narrow).is_exact());
    assert_eq!(form(&c, RuleForm::AnySignal).extras, ["data2"]);

    let c = infer(&db, &["foo", "bar"]);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].form, RuleForm::Exact);
    assert_eq!(c[0].rule.pattern, "^(?P<sig>bar|foo)$");

    // A direction prefix is kept when it is the only thing in common.
    let c = infer(&db, &["i_x", "i_y"]);
    assert!(form(&c, RuleForm::Narrow).is_exact());
}

#[test]
fn infer_falls_back_when_narrow_overreaches() {
    let db = mk(&[("x_a_i", I), ("x_a_o", O), ("x_b_i", I), ("x_b_o", O)]);
    let c = infer(&db, &["x_a_i", "x_b_o"]);
    assert_eq!(form(&c, RuleForm::Narrow).extras, ["x_a_o", "x_b_i"]);
    let e = form(&c, RuleForm::Exact);
    assert!(e.is_exact());
    assert_eq!(e.rule.master.len() + e.rule.slave.len(), 2);
}

#[test]
fn infer_escapes_metacharacters() {
    let names = ["a.b$_x+", "a.b$_y(1)", "aXb$_x+", "q\"'\\z", "w|[0]"];
    let db = mk(&inputs(&names));
    let c = infer(&db, &names[..2]);
    assert!(form(&c, RuleForm::Narrow).is_exact());
    assert!(infer(&db, &names[3..]).iter().any(RuleCandidate::is_exact));
}

#[test]
fn infer_does_not_replace_a_preset() {
    let db = mk(&inputs(&["APB_foo", "APB_bar"]));
    let c = infer(&db, &["APB_foo", "APB_bar"]);
    assert_eq!(c[0].rule.name, "APB_user");
}

#[test]
fn infer_errors() {
    let names = ["a_x", "a_y"];
    let d = [I, I];
    assert_eq!(
        infer_rule(&["a_x"], &names, &d),
        Err(InferError::TooFewSignals)
    );
    assert_eq!(
        infer_rule(&["a_x", "a_x"], &names, &d),
        Err(InferError::TooFewSignals)
    );
    assert_eq!(
        infer_rule(&["a_x", "nope"], &names, &d),
        Err(InferError::UnknownSignal("nope".into()))
    );
    assert_eq!(
        infer_rule(&names, &names, &d[..1]),
        Err(InferError::LengthMismatch)
    );
    assert!(infer_rule_for_ports(&mk(&inputs(&names)), &[PortId(0), PortId(9)]).is_err());
}

#[test]
fn infer_large_exact_selection_loads() {
    let names: Vec<String> = (0..10_000).map(|i| format!("n{i}x{}", i * 7)).collect();
    let r: Vec<&str> = names.iter().map(String::as_str).collect();
    let d = vec![O; r.len()];
    let c = infer_rule(&r, &r, &d).unwrap();
    assert!(c.last().unwrap().is_exact());
    let user = c.last().unwrap().rule.to_conventions().unwrap();
    ConventionSet::merge(all_presets(), user, ConventionSet::empty());
}

#[test]
fn perf_suggest_10k() {
    let limit = Duration::from_millis(if cfg!(debug_assertions) { 2000 } else { 100 });
    let shapes: [&dyn Fn(usize) -> String; 4] = [
        &|i| format!("blk{}_sig{}_o", i / 8, i % 8),
        &|i| format!("bus_s{i}_valid_i"),
        &|i| format!("v{i}"),
        &|i| format!("a_b_c_d_e_f_g_h_{}_{}", i % 100, i),
    ];
    for (k, f) in shapes.iter().enumerate() {
        let names: Vec<String> = (0..10_000).map(f).collect();
        let ports: Vec<(&str, PortDir)> = names.iter().map(|n| (n.as_str(), I)).collect();
        let db = mk(&ports);
        let v = view(&db);
        suggest(&mk(&[]), &view(&mk(&[])), &SuggestOptions::default());
        let t = Instant::now();
        let s = suggest(&db, &v, &SuggestOptions::default());
        let dt = t.elapsed();
        println!("shape {k}: {} suggestions in {dt:?}", s.len());
        assert!(!s.is_empty());
        assert!(dt < limit, "shape {k}: {dt:?}");
    }
}

fn name_strategy() -> impl Strategy<Value = String> {
    let tok = prop::sample::select(vec![
        "a", "b", "req", "gnt", "data", "data0", "data1", "0", "1", "i", "o", "ni", "clk", "psel",
        "a.b", "x+", "(", "",
    ]);
    prop::collection::vec(tok, 1..5)
        .prop_map(|v| v.join("_"))
        .prop_filter("non-empty", |s| !s.is_empty())
}

fn module_strategy() -> impl Strategy<Value = Vec<(String, PortDir, bool)>> {
    prop::collection::btree_map(
        name_strategy(),
        (
            prop::sample::select(vec![I, O, PortDir::InOut]),
            any::<bool>(),
        ),
        2..30,
    )
    .prop_map(|m| {
        m.into_iter()
            .map(|(n, (d, s))| (n, d, s))
            .collect::<Vec<_>>()
    })
    .prop_shuffle()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn prop_candidates_load_and_report_truthfully(m in module_strategy()) {
        let ports: Vec<(&str, PortDir)> = m.iter().map(|p| (p.0.as_str(), p.1)).collect();
        let db = mk(&ports);
        let mut sel: Vec<&str> = m.iter().filter(|p| p.2).map(|p| p.0.as_str()).collect();
        if sel.len() < 2 {
            sel = vec![&m[0].0, &m[1].0];
        }
        let c = infer(&db, &sel);
        prop_assert_eq!(&c, &infer(&db, &sel));
        // The saved file round-trips to the same grouping.
        for c in &c {
            let (text, _) = append_rule("", &c.rule).unwrap();
            let set = ConventionSet::from_toml(&text).unwrap();
            let n: usize = build_view(&db, &set, &ON).bundles().map(|b| b.members.len()).sum();
            prop_assert_eq!(n, c.matches.len() + c.extras.len());
        }
    }

    #[test]
    fn prop_suggestions(m in module_strategy()) {
        let ports: Vec<(&str, PortDir)> = m.iter().map(|p| (p.0.as_str(), p.1)).collect();
        let db = mk(&ports);
        let v = view(&db);
        let s = suggest(&db, &v, &SuggestOptions::default());
        prop_assert_eq!(&s, &suggest(&db, &v, &SuggestOptions::default()));
        let bundled: BTreeSet<PortId> = v.bundles().flat_map(|b| b.members.clone()).collect();
        let global = regex::Regex::new(r"(^|_)clk(_|$)").unwrap();
        let mut seen = BTreeSet::new();
        for s in &s {
            prop_assert!(s.members.len() >= 3);
            for p in &s.members {
                prop_assert!(seen.insert(*p));
                prop_assert!(!bundled.contains(p));
                prop_assert!(!global.is_match(db.string(db.ports[p.idx()].name)));
            }
            let g = grouped(&db, &s.rule);
            prop_assert_eq!(g.len(), 1);
            prop_assert_eq!(&g[0].1, &nm(&db, &s.members));
            // Accepting it on top of the presets groups the same ports.
            let set = ConventionSet::merge(all_presets(), s.rule.to_conventions().unwrap(), ConventionSet::empty());
            let after = build_view(&db, &set, &ON);
            prop_assert!(after.bundles().any(|b| b.members == s.members));
        }
    }
}
