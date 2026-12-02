//! Built-in protocol presets (priority 0): APB, AHB, AXI family, TileLink,
//! Wishbone, RVFI, DMI and CSR bus.

use crate::conventions::{ConventionSet, PRESET_APB};

pub const PRESET_AXI: &str = include_str!("../presets/axi.toml");
pub const PRESET_AHB: &str = include_str!("../presets/ahb.toml");
pub const PRESET_TILELINK: &str = include_str!("../presets/tilelink.toml");
pub const PRESET_WISHBONE: &str = include_str!("../presets/wishbone.toml");
pub const PRESET_RVFI: &str = include_str!("../presets/rvfi.toml");
pub const PRESET_DMI: &str = include_str!("../presets/dmi.toml");
pub const PRESET_CSR: &str = include_str!("../presets/csr.toml");

/// Every shipped preset TOML source, in rule-order (ties resolve by this order).
pub const PRESET_SOURCES: &[(&str, &str)] = &[
    ("apb", PRESET_APB),
    ("ahb", PRESET_AHB),
    ("axi", PRESET_AXI),
    ("tilelink", PRESET_TILELINK),
    ("wishbone", PRESET_WISHBONE),
    ("rvfi", PRESET_RVFI),
    ("dmi", PRESET_DMI),
    ("csr", PRESET_CSR),
];

/// All shipped presets as one `ConventionSet` (use as the preset layer).
pub fn all_presets() -> ConventionSet {
    let mut text = String::from("schema_version = 1\n");
    for (_, src) in PRESET_SOURCES {
        for line in src.lines() {
            if line.trim_start().starts_with("schema_version") {
                continue;
            }
            text.push_str(line);
            text.push('\n');
        }
    }
    ConventionSet::from_toml(&text).expect("built-in presets are valid")
}
