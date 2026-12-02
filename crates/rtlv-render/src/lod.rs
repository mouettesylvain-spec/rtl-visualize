//! Semantic level-of-detail. Pure math, mirrored by the shader's `kind_weight`.
//!
//! Wires of a collapsed bundle (`BUNDLE_EDGE`, with its `BUNDLE` sockets and `BADGE_TEXT`
//! labels) are present at every LOD (ADR-0007). Ordinary wires are a faint aggregate when far;
//! ports and their text appear as the boxes get large enough. Text is additionally culled by
//! its on-screen size (see [`crate::labels`]).

/// Primitive "kind" index shared by rect / edge / text instances.
pub mod kind {
    pub const BOX: u32 = 0;
    pub const PORT: u32 = 1;
    pub const BUNDLE: u32 = 2;
    pub const CHIP: u32 = 3;
    pub const SIGNAL_EDGE: u32 = 4;
    pub const BUNDLE_EDGE: u32 = 5;
    pub const NAME_TEXT: u32 = 6;
    pub const PORT_TEXT: u32 = 7;
    pub const BADGE_TEXT: u32 = 8;
    pub const CHIP_TEXT: u32 = 9;
    pub const COUNT: usize = 10;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lod {
    /// Name + colour-coded box, faint wires.
    Far,
    /// All wires, bundle sockets.
    Mid,
    /// Individual ports, port labels, param chips.
    Near,
}

/// Width of a typical child box (logical px) at which Mid / Near begin (centre of the blend band).
pub const MID_PX: f32 = 70.0;
pub const NEAR_PX: f32 = 120.0;
const BAND: f32 = 0.18;
/// Opacity of ordinary wires in the Far LOD.
pub const FAR_EDGE: f32 = 0.45;

/// Visibility weights for one container, each in 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodWeights {
    /// Individual ports, port labels, param chips.
    pub port: f32,
    /// Collapsed bundle wires, sockets and labels (always 1).
    pub bundle: f32,
    /// Ordinary signal wires.
    pub edge: f32,
}

fn smooth(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Lod {
    pub fn classify(child_px: f32) -> Lod {
        if child_px < MID_PX {
            Lod::Far
        } else if child_px < NEAR_PX {
            Lod::Mid
        } else {
            Lod::Near
        }
    }

    pub fn weights(self) -> LodWeights {
        let (port, edge) = match self {
            Lod::Far => (0.0, FAR_EDGE),
            Lod::Mid => (0.0, 1.0),
            Lod::Near => (1.0, 1.0),
        };
        LodWeights {
            port,
            bundle: 1.0,
            edge,
        }
    }
}

/// Continuous weights for a container whose children are `child_px` logical pixels wide. A forced
/// LOD overrides the automatic choice.
pub fn weights(child_px: f32, forced: Option<Lod>) -> LodWeights {
    if let Some(l) = forced {
        return l.weights();
    }
    let s_mid = smooth(MID_PX * (1.0 - BAND), MID_PX * (1.0 + BAND), child_px);
    let s_near = smooth(NEAR_PX * (1.0 - BAND), NEAR_PX * (1.0 + BAND), child_px);
    LodWeights {
        port: s_near,
        bundle: 1.0,
        edge: FAR_EDGE + (1.0 - FAR_EDGE) * s_mid,
    }
}

/// Weight of an instance of `kind`, given its container's `(layer, port, bundle, edge)` parameters.
/// Mirrors `kind_weight` in `shader.wgsl`.
pub fn kind_weight(kind: u32, p: [f32; 4]) -> f32 {
    use kind::*;
    match kind {
        BOX | NAME_TEXT => p[0],
        PORT | CHIP | PORT_TEXT | CHIP_TEXT => p[0] * p[1],
        BUNDLE | BUNDLE_EDGE | BADGE_TEXT => p[0] * p[2],
        _ => p[0] * p[3],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_thresholds() {
        assert_eq!(Lod::classify(10.0), Lod::Far);
        assert_eq!(Lod::classify(MID_PX - 0.1), Lod::Far);
        assert_eq!(Lod::classify(MID_PX), Lod::Mid);
        assert_eq!(Lod::classify(NEAR_PX - 0.1), Lod::Mid);
        assert_eq!(Lod::classify(NEAR_PX), Lod::Near);
        assert_eq!(Lod::classify(5000.0), Lod::Near);
    }

    #[test]
    fn weights_match_discrete_levels_away_from_band() {
        assert_eq!(weights(5.0, None), Lod::Far.weights());
        assert_eq!(weights(92.0, None), Lod::Mid.weights());
        assert_eq!(weights(900.0, None), Lod::Near.weights());
    }

    #[test]
    fn weights_are_continuous_and_bounded() {
        let mut prev = weights(0.0, None);
        let mut x = 0.0;
        while x < 300.0 {
            x += 0.25;
            let w = weights(x, None);
            for v in [w.port, w.bundle, w.edge] {
                assert!((0.0..=1.0).contains(&v));
            }
            assert!((w.port - prev.port).abs() < 0.05);
            assert!((w.edge - prev.edge).abs() < 0.05);
            prev = w;
        }
    }

    #[test]
    fn bundle_wires_exist_at_every_lod() {
        for x in [1.0, 50.0, 90.0, 130.0, 2000.0] {
            let w = weights(x, None);
            let p = [1.0, w.port, w.bundle, w.edge];
            assert_eq!(kind_weight(kind::BUNDLE_EDGE, p), 1.0);
            assert_eq!(kind_weight(kind::BADGE_TEXT, p), 1.0);
        }
    }

    #[test]
    fn forced_overrides() {
        assert_eq!(weights(1.0, Some(Lod::Near)), Lod::Near.weights());
        assert_eq!(weights(1e4, Some(Lod::Far)), Lod::Far.weights());
    }

    #[test]
    fn kind_weights() {
        let p = [0.5, 0.2, 0.4, 0.8];
        assert_eq!(kind_weight(kind::BOX, p), 0.5);
        assert_eq!(kind_weight(kind::NAME_TEXT, p), 0.5);
        assert!((kind_weight(kind::PORT, p) - 0.1).abs() < 1e-6);
        assert!((kind_weight(kind::BUNDLE_EDGE, p) - 0.2).abs() < 1e-6);
        assert!((kind_weight(kind::SIGNAL_EDGE, p) - 0.4).abs() < 1e-6);
    }
}
