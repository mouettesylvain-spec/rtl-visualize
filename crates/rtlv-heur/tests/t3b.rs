use PortDir::*;
use proptest::prelude::*;
use rtlv_db::{Loc, ModuleDb, ModuleDbBuilder, NetKind, PortDir, PortId, StructField, TypeDef};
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
fn on() -> ViewOptions {
    ViewOptions {
        apply_conventions: true,
        expand_all: false,
    }
}
fn nm(db: &ModuleDb, ids: &[PortId]) -> Vec<String> {
    ids.iter()
        .map(|p| db.string(db.ports[p.idx()].name).to_string())
        .collect()
}
fn view(db: &ModuleDb) -> BundledView {
    build_view(db, &all_presets(), &on())
}
fn ins(names: &[&str]) -> Vec<(String, PortDir)> {
    names.iter().map(|n| (n.to_string(), Input)).collect()
}
fn mk_s(v: &[(String, PortDir)]) -> ModuleDb {
    let r: Vec<(&str, PortDir)> = v.iter().map(|(n, d)| (n.as_str(), *d)).collect();
    mk(&r)
}
/// (kind, name, members) per bundle.
fn summary(db: &ModuleDb, v: &BundledView) -> Vec<(String, String, Vec<String>)> {
    v.bundles()
        .map(|b| (b.kind.clone(), b.name.clone(), nm(db, &b.members)))
        .collect()
}
fn expect_one(names: &[&str], kind: &str, bname: &str) -> Bundle {
    let db = mk_s(&ins(names));
    let v = view(&db);
    let bs: Vec<&Bundle> = v.bundles().collect();
    assert_eq!(bs.len(), 1, "{names:?} -> {:?}", summary(&db, &v));
    assert_eq!(bs[0].kind, kind, "{names:?}");
    assert_eq!(bs[0].name, bname);
    assert_eq!(bs[0].members.len(), names.len());
    bs[0].clone()
}
fn expect_none(names: &[&str]) {
    let db = mk_s(&ins(names));
    let v = view(&db);
    assert_eq!(
        v.bundles().count(),
        0,
        "{names:?} -> {:?}",
        summary(&db, &v)
    );
}

#[test]
fn presets_load() {
    let s = all_presets();
    assert!(s.warnings().is_empty(), "{:?}", s.warnings());
    for n in [
        "APB",
        "AHB-Lite",
        "AHB",
        "AXI4-Lite",
        "AXI4",
        "ACE-lite",
        "AXI-Stream",
        "TileLink",
        "Wishbone",
        "RVFI",
        "DMI",
        "CSR",
    ] {
        assert!(s.rules().iter().any(|r| r.name == n), "missing {n}");
    }
    assert_eq!(s.fingerprint(), all_presets().fingerprint());
    for (n, src) in PRESET_SOURCES {
        ConventionSet::from_toml(src).unwrap_or_else(|e| panic!("{n}: {e:?}"));
    }
}

#[test]
fn apb_pos_neg() {
    expect_one(&["x_psel", "x_penable", "x_pwrite", "x_paddr"], "APB", "x");
    expect_one(&["psel", "penable", "pnse", "pstrb", "pprot"], "APB", "APB");
    expect_none(&["x_psel", "x_penable"]);
    expect_none(&["pselect", "penable_dbg", "pclk"]);
}

#[test]
fn ahb_pos_neg() {
    let b = expect_one(
        &[
            "ahb_haddr",
            "ahb_htrans",
            "ahb_hwrite",
            "ahb_hrdata",
            "ahb_hready",
        ],
        "AHB-Lite",
        "ahb",
    );
    assert!(!b.incomplete);
    let b = expect_one(&["s_haddr", "s_hsel", "s_hready"], "AHB-Lite", "s");
    assert!(b.incomplete && b.missing == ["htrans"]);
    expect_one(
        &["a_haddr", "a_htrans", "a_hbusreq", "a_hgrant", "a_hsplit"],
        "AHB",
        "a",
    );
    expect_none(&["haddr_lo", "hwrite_x", "my_haddr_cfg"]);
    expect_none(&["haddr", "htrans"]);
}

#[test]
fn axi_family_pos_neg() {
    let full = [
        "awid", "awaddr", "awlen", "awvalid", "awready", "wdata", "wlast", "wvalid", "wready",
        "bid", "bresp", "bvalid", "bready", "arid", "araddr", "arvalid", "arready", "rdata",
        "rlast", "rvalid", "rready",
    ];
    let n: Vec<String> = full.iter().map(|s| format!("m_axi_{s}")).collect();
    let r: Vec<&str> = n.iter().map(|s| s.as_str()).collect();
    let b = expect_one(&r, "AXI4", "m_axi");
    assert!(!b.incomplete);
    let lite = [
        "awaddr", "awvalid", "awready", "wdata", "wstrb", "wvalid", "wready", "bresp", "bvalid",
        "bready", "araddr", "arvalid", "arready", "rdata", "rresp", "rvalid", "rready",
    ];
    let n: Vec<String> = lite.iter().map(|s| format!("m_lite_{s}")).collect();
    let r: Vec<&str> = n.iter().map(|s| s.as_str()).collect();
    expect_one(&r, "AXI4-Lite", "m_lite");
    // ACE-lite: AXI4 plus snoop/domain/bar
    let mut ace: Vec<String> = full.iter().map(|s| format!("c_{s}")).collect();
    ace.extend(["c_awsnoop", "c_awdomain", "c_arsnoop", "c_ardomain"].map(String::from));
    let r: Vec<&str> = ace.iter().map(|s| s.as_str()).collect();
    expect_one(&r, "ACE-lite", "c");
    // stream
    let b = expect_one(
        &[
            "m_axis_tdata",
            "m_axis_tvalid",
            "m_axis_tready",
            "m_axis_tlast",
        ],
        "AXI-Stream",
        "m_axis",
    );
    assert!(!b.incomplete);
    let b = expect_one(&["s_tdata", "s_tready", "s_tkeep"], "AXI-Stream", "s");
    assert!(b.incomplete && b.missing == ["tvalid"]);
    // near misses
    expect_none(&[
        "my_awaddr_cfg",
        "awvalid_only",
        "data_tvalid_n",
        "axi_wdata_like",
        "arvalid_x",
    ]);
    expect_none(&["x_awvalid", "x_awready", "x_wvalid"]); // < 4 members
}

#[test]
fn axi_incomplete_flagged() {
    let b = expect_one(
        &[
            "r_arvalid",
            "r_arready",
            "r_araddr",
            "r_rvalid",
            "r_rdata",
            "r_rready",
        ],
        "AXI4-Lite",
        "r",
    );
    assert!(b.incomplete);
    assert_eq!(b.missing, ["awvalid", "wvalid", "bvalid"]);
}

#[test]
fn tilelink_pos_neg() {
    expect_one(
        &[
            "tl_a_valid",
            "tl_a_ready",
            "tl_a_opcode",
            "tl_d_valid",
            "tl_d_ready",
            "tl_d_data",
        ],
        "TileLink",
        "tl",
    );
    expect_none(&["a_valid", "a_ready", "x_data"]);
    expect_none(&["tl_f_valid", "tl_f_ready", "tl_f_data", "tl_f_opcode"]);
}

#[test]
fn wishbone_pos_neg() {
    let b = expect_one(
        &[
            "wb_adr_o", "wb_dat_o", "wb_we_o", "wb_stb_o", "wb_cyc_o", "wb_ack_i", "wb_dat_i",
        ],
        "Wishbone",
        "wb",
    );
    assert!(b.incomplete); // required names are *_i variants for slave view
    expect_one(
        &["wbs_adr_i", "wbs_cyc_i", "wbs_stb_i", "wbs_ack_o"],
        "Wishbone",
        "wbs",
    );
    expect_none(&["wb_adr", "wb_dat", "wb_we", "wb_stb"]);
    expect_none(&["wb_adr_o", "wb_dat_o", "wb_adr_x"]);
}

#[test]
fn rvfi_pos_neg() {
    let b = expect_one(
        &[
            "rvfi_valid",
            "rvfi_order",
            "rvfi_insn",
            "rvfi_pc_rdata",
            "rvfi_pc_wdata",
        ],
        "RVFI",
        "RVFI",
    );
    assert!(!b.incomplete);
    expect_one(
        &[
            "c0_rvfi_valid",
            "c0_rvfi_order",
            "c0_rvfi_insn",
            "c0_rvfi_trap",
        ],
        "RVFI",
        "c0",
    );
    expect_none(&["rvfi_valid", "rvfi_order", "rvfi_foo", "xrvfi_insn"]);
}

#[test]
fn dmi_pos_neg() {
    expect_one(
        &[
            "dmi_req_valid",
            "dmi_req_ready",
            "dmi_req_bits_addr",
            "dmi_resp_valid",
            "dmi_resp_bits_data",
        ],
        "DMI",
        "DMI",
    );
    expect_one(
        &["x_dmi_addr", "x_dmi_wdata", "x_dmi_rdata", "x_dmi_op"],
        "DMI",
        "x",
    );
    expect_none(&["dmi_addr", "dmi_x", "dmix_op"]);
}

#[test]
fn csr_pos_neg() {
    let b = expect_one(
        &["csr_addr", "csr_wdata", "csr_rdata", "csr_we", "csr_valid"],
        "CSR",
        "CSR",
    );
    assert!(!b.incomplete);
    expect_one(&["c0_csr_addr", "c0_csr_wdata", "c0_csr_ack"], "CSR", "c0");
    expect_none(&["mcsr_addr", "mcsr_wdata", "mcsr_rdata"]);
    expect_none(&["csr_addr_o", "csr_wdata_o", "csr_rdata_o"]);
}

#[test]
fn two_instances_grouped_by_prefix() {
    use PortDir::*;
    let mut p = Vec::new();
    for (pfx, d) in [("m0_", Output), ("m1_", Output)] {
        for s in ["psel", "penable", "pwrite", "paddr"] {
            p.push((format!("{pfx}{s}"), d));
        }
    }
    for pfx in ["a0_", "a1_"] {
        for s in ["tdata", "tvalid", "tready"] {
            p.push((format!("{pfx}{s}"), Output));
        }
    }
    let db = mk_s(&p);
    let v = view(&db);
    let got: BTreeSet<_> = v
        .bundles()
        .map(|b| (b.kind.clone(), b.name.clone()))
        .collect();
    let want: BTreeSet<_> = [
        ("APB", "m0"),
        ("APB", "m1"),
        ("AXI-Stream", "a0"),
        ("AXI-Stream", "a1"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    assert_eq!(got, want);
    assert_eq!(v.expand().len(), p.len());
}

#[test]
fn roles_master_slave() {
    let mut p = Vec::new();
    for (s, d) in [
        ("tdata", Output),
        ("tvalid", Output),
        ("tready", Input),
        ("tlast", Output),
    ] {
        p.push((format!("m_axis_{s}"), d));
    }
    let db = mk_s(&p);
    let v = view(&db);
    assert_eq!(v.bundles().next().unwrap().role, BundleRole::Master);
    let p: Vec<_> = p
        .into_iter()
        .map(|(n, d)| (n, if d == Output { Input } else { Output }))
        .collect();
    let db = mk_s(&p);
    assert_eq!(view(&db).bundles().next().unwrap().role, BundleRole::Slave);
}

#[test]
fn user_overrides_preset() {
    let db = mk_s(&ins(&["x_psel", "x_penable", "x_pwrite", "x_paddr"]));
    let user = ConventionSet::from_toml(
        "schema_version = 1\n[[bundle]]\nname = \"Mine\"\nmatch = '^(?P<pfx>x_)(?P<sig>p\\w+)$'\ngroup_by = \"pfx\"\nmin_members = 2\n",
    )
    .unwrap();
    let set = ConventionSet::merge(all_presets(), user, ConventionSet::empty());
    let v = build_view(&db, &set, &on());
    let bs: Vec<_> = v.bundles().collect();
    assert_eq!(bs.len(), 1);
    assert_eq!(bs[0].kind, "Mine");
    assert_eq!(bs[0].origin.priority, 1);
    // same-name user rule replaces preset
    let user = ConventionSet::from_toml(
        "schema_version = 1\n[[bundle]]\nname = \"APB\"\nmatch = '^(?P<pfx>.*?)p(?P<sig>sel)$'\ngroup_by = \"pfx\"\nmin_members = 1\n",
    )
    .unwrap();
    let set = ConventionSet::merge(all_presets(), user, ConventionSet::empty());
    let v = build_view(&db, &set, &on());
    assert_eq!(v.bundles().next().unwrap().members.len(), 1);
}

// ---- fixtures -------------------------------------------------------------

fn fixture_modules(path: &str) -> Vec<(String, Vec<(String, PortDir)>)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let src = std::fs::read_to_string(root.join(path)).unwrap();
    let mut out = Vec::new();
    let mut rest = src.as_str();
    while let Some(i) = rest
        .find("\nmodule ")
        .or_else(|| rest.strip_prefix("module ").map(|_| 0))
    {
        let s = &rest[i..];
        let s = s.trim_start().strip_prefix("module ").unwrap();
        let Some(end) = s.find(");") else { break };
        let hdr = &s[..end];
        let name: String = hdr
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let body = &hdr[name.len()..];
        let body: String = body
            .lines()
            .map(|l| l.split("//").next().unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        let body = body.trim().trim_start_matches('(');
        let mut ports = Vec::new();
        for seg in body.split(',') {
            let toks: Vec<&str> = seg.split_whitespace().collect();
            let dir = match toks.first() {
                Some(&"input") => Input,
                Some(&"output") => Output,
                Some(&"inout") => InOut,
                _ => continue,
            };
            ports.push((toks.last().unwrap().to_string(), dir));
        }
        out.push((name, ports));
        rest = &s[end..];
    }
    out
}

fn fixture_view(path: &str, module: &str) -> (ModuleDb, BundledView) {
    let mods = fixture_modules(path);
    let (_, p) = mods.iter().find(|(n, _)| n == module).expect("module");
    let db = mk_s(p);
    let v = view(&db);
    (db, v)
}

fn sig_count(
    db: &ModuleDb,
    v: &BundledView,
    kind: &str,
    name: &str,
) -> Option<(usize, BundleRole, bool)> {
    let _ = db;
    v.bundles()
        .find(|b| b.kind == kind && b.name == name)
        .map(|b| (b.members.len(), b.role, b.incomplete))
}

#[test]
fn fixture_apb_prefixed() {
    let f = "apb_prefixed/apb.sv";
    let (db, v) = fixture_view(f, "ap_master");
    assert_eq!(v.bundles().count(), 1, "{:?}", summary(&db, &v));
    assert_eq!(
        sig_count(&db, &v, "APB", "u0"),
        Some((11, BundleRole::Master, false))
    );
    let singles: Vec<_> = v
        .items
        .iter()
        .filter_map(|i| match i {
            PortItem::Single(p) => Some(nm(&db, &[*p])[0].clone()),
            _ => None,
        })
        .collect();
    for s in ["pclk", "presetn"] {
        assert!(singles.contains(&s.to_string()), "{s} bundled");
    }
    let (db, v) = fixture_view(f, "ap_slave");
    assert_eq!(v.bundles().count(), 1);
    assert_eq!(
        sig_count(&db, &v, "APB", "s"),
        Some((8, BundleRole::Slave, false))
    );
    let (db, v) = fixture_view(f, "ap_bridge");
    let got = summary(&db, &v);
    assert_eq!(v.bundles().count(), 2, "{got:?}");
    let m = sig_count(&db, &v, "APB", "m").unwrap();
    let t = sig_count(&db, &v, "APB", "t").unwrap();
    assert_eq!((m.0, t.0), (7, 7));
    assert_ne!(m.1, t.1, "opposite directions");
    assert!(sig_count(&db, &v, "APB", "x").is_none());
    let all: Vec<String> = got.iter().flat_map(|g| g.2.clone()).collect();
    assert!(
        !all.iter()
            .any(|n| n == "penable_dbg" || n.starts_with("x_"))
    );
}

#[test]
fn fixture_axi_ahb() {
    let f = "axi_ahb/axi_ahb.sv";
    let (db, v) = fixture_view(f, "ax_master");
    assert_eq!(v.bundles().count(), 1, "{:?}", summary(&db, &v));
    assert_eq!(
        sig_count(&db, &v, "AXI4", "m_axi"),
        Some((29, BundleRole::Master, false))
    );
    let (db, v) = fixture_view(f, "ax_slave");
    assert_eq!(
        sig_count(&db, &v, "AXI4", "s_axi"),
        Some((29, BundleRole::Slave, false))
    );
    let (db, v) = fixture_view(f, "ax_lite_master");
    assert_eq!(v.bundles().count(), 1, "{:?}", summary(&db, &v));
    assert_eq!(
        sig_count(&db, &v, "AXI4-Lite", "m_lite"),
        Some((17, BundleRole::Master, false))
    );
    let (db, v) = fixture_view(f, "ax_stream_src");
    assert_eq!(
        sig_count(&db, &v, "AXI-Stream", "m_axis"),
        Some((6, BundleRole::Master, false))
    );
    let (db, v) = fixture_view(f, "ax_stream_snk");
    assert_eq!(
        sig_count(&db, &v, "AXI-Stream", "s_axis"),
        Some((6, BundleRole::Slave, false))
    );
    let (db, v) = fixture_view(f, "ah_master");
    assert_eq!(v.bundles().count(), 1, "{:?}", summary(&db, &v));
    assert_eq!(
        sig_count(&db, &v, "AHB-Lite", "ahb"),
        Some((10, BundleRole::Master, false))
    );
    let (db, v) = fixture_view(f, "ax_nearmiss");
    assert_eq!(v.bundles().count(), 0, "{:?}", summary(&db, &v));
}

// ---- typed ports ----------------------------------------------------------

fn typed_db() -> ModuleDb {
    let mut b = ModuleDbBuilder::new("t");
    let sc = b.scalar(4, false);
    let f1 = b.intern("op");
    let f2 = b.intern("valid");
    let st = b.add_type(TypeDef::PackedStruct {
        fields: vec![
            StructField {
                name: f1,
                ty: sc,
                msb: 3,
                lsb: 0,
            },
            StructField {
                name: f2,
                ty: sc,
                msb: 4,
                lsb: 4,
            },
        ],
    });
    let arr = b.add_type(TypeDef::UnpackedArray { elem: st, len: 2 });
    let def = b.intern("bus_if");
    let mp = b.intern("master");
    let ifc = b.add_type(TypeDef::Interface {
        def,
        modport: Some(mp),
    });
    let mut add = |n: &str, d: PortDir, t| {
        let net = b.add_net(n, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(n, d, t, net, Loc::NONE);
    };
    add("clk", Input, sc);
    add("req_i", Input, st);
    add("bus", InOut, ifc);
    add("rsp_o", Output, arr);
    add("u0_psel", Output, sc);
    add("u0_penable", Output, sc);
    add("u0_pwrite", Output, sc);
    b.build()
}

#[test]
fn typed_collapse_lossless() {
    let db = typed_db();
    let base = build_view(&db, &all_presets(), &on());
    let c = collapse_typed_ports(&db, &base);
    assert_eq!(c.expand(), base.expand());
    assert_eq!(c.expand().len(), db.ports.len());
    let k: Vec<(String, String)> = c
        .bundles()
        .map(|b| (b.kind.clone(), b.name.clone()))
        .collect();
    assert_eq!(
        k,
        [
            ("struct", "req_i"),
            ("interface", "bus"),
            ("struct", "rsp_o"),
            ("APB", "u0")
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    assert_eq!(typed_fields(&db, PortId(1)).len(), 2);
    assert_eq!(typed_fields(&db, PortId(1))[0].name, "op");
    assert_eq!(typed_fields(&db, PortId(3)).len(), 2); // array of struct
    assert_eq!(
        typed_kind(&db, PortId(2)),
        Some(TypedKind::Interface {
            def: "bus_if".into(),
            modport: Some("master".into())
        })
    );
    assert_eq!(typed_kind(&db, PortId(0)), None);
    // idempotent
    assert_eq!(collapse_typed_ports(&db, &c), c);
}

#[test]
fn typed_collapse_option_off_and_conventions_win() {
    let db = typed_db();
    let base = build_view(&db, &all_presets(), &on());
    let off = collapse_typed_ports_with(
        &db,
        &base,
        &CollapseOptions {
            collapse_typed_ports: false,
        },
    );
    assert_eq!(off, base);
    assert!(CollapseOptions::default().collapse_typed_ports);
    // a user rule claiming the struct port keeps it inside the convention bundle
    let user = ConventionSet::from_toml(
        "schema_version = 1\n[[bundle]]\nname = \"U\"\nmatch = '^(?P<sig>req_i|rsp_o)$'\nmin_members = 2\n",
    )
    .unwrap();
    let set = ConventionSet::merge(all_presets(), user, ConventionSet::empty());
    let v = collapse_typed_ports(&db, &build_view(&db, &set, &on()));
    assert!(v.bundles().any(|b| b.kind == "U" && b.members.len() == 2));
    assert!(!v.bundles().any(|b| b.kind == "struct" && b.name == "req_i"));
}

proptest! {
    #[test]
    fn prop_lossless_with_typed(
        names in proptest::collection::vec(
            prop_oneof![
                "[a-z]{1,3}_(psel|penable|pwrite|paddr|tdata|tvalid|tready|awvalid|csr_addr|csr_we|csr_wdata)",
                "[a-z_]{1,8}",
                Just("rvfi_valid".to_string()),
            ], 0..40),
        kinds in proptest::collection::vec(0u8..3, 40),
    ) {
        let mut b = ModuleDbBuilder::new("p");
        let sc = b.scalar(1, false);
        let fname = b.intern("f");
        let st = b.add_type(TypeDef::PackedStruct { fields: vec![StructField { name: fname, ty: sc, msb: 0, lsb: 0 }] });
        let def = b.intern("i");
        let ifc = b.add_type(TypeDef::Interface { def, modport: None });
        let mut seen = BTreeSet::new();
        let mut n = 0;
        for (i, name) in names.iter().enumerate() {
            if !seen.insert(name.clone()) { continue; }
            let t = [sc, st, ifc][kinds[i] as usize];
            let net = b.add_net(name, t, 1, NetKind::Port, Loc::NONE);
            b.add_port(name, if i % 2 == 0 { Input } else { Output }, t, net, Loc::NONE);
            n += 1;
        }
        let db = b.build();
        let set = all_presets();
        let v = build_view(&db, &set, &on());
        let c = collapse_typed_ports(&db, &v);
        let want: Vec<PortId> = (0..n as u32).map(PortId).collect();
        prop_assert_eq!(c.expand(), want.clone());
        prop_assert_eq!(v.expand(), want);
        // no signal in two bundles
        let mut all = BTreeSet::new();
        for bd in c.bundles() { for m in &bd.members { prop_assert!(all.insert(*m)); } }
        // deterministic
        prop_assert_eq!(build_view(&db, &set, &on()), v);
    }
}
