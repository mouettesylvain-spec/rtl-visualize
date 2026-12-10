//! Geometry of the canvas, in world units (1 unit = 1 logical pixel at 100 % zoom). Box sizes are
//! derived from real text metrics here and the same functions place the text in `emit`, so labels
//! fit their boxes by construction; anything longer than a maximum width is ellipsized.

use rtlv_render::text::{Face, measure};

use crate::build::{ItemDef, NodeDef};
use crate::logic::Cue;

// ---- cards
pub const CARD_MIN_W: f32 = 184.0;
pub const CARD_MAX_W: f32 = 460.0;
pub const CARD_RADIUS: f32 = 10.0;
/// Header band: instance name and module name.
pub const HEADER_H: f32 = 48.0;
/// Extra header row for parameter chips.
pub const CHIPS_H: f32 = 24.0;
pub const BODY_TOP: f32 = 6.0;
pub const ROW_H: f32 = 23.0;
pub const BODY_BOTTOM: f32 = 8.0;
pub const EMPTY_BODY: f32 = 14.0;
/// Distance of port labels from the card edge.
pub const INSET: f32 = 13.0;
/// Minimum space between a left and a right label of one row.
pub const COL_GAP: f32 = 26.0;
pub const PORT_D: f32 = 8.0;
pub const SOCKET_W: f32 = 9.0;
pub const SOCKET_H: f32 = 17.0;
pub const SWATCH: f32 = 9.0;
pub const NAME_X: f32 = 28.0;
pub const NAME_Y: f32 = 17.0;
pub const DEF_Y: f32 = 34.0;
pub const RAIL_D: f32 = 7.0;
pub const RAIL_STEP: f32 = 11.0;
// ---- text sizes (em)
pub const NAME_SIZE: f32 = 14.0;
pub const DEF_SIZE: f32 = 11.5;
pub const PORT_SIZE: f32 = 12.0;
pub const WIDTH_SIZE: f32 = 9.5;
pub const WIDTH_GAP: f32 = 5.0;
pub const CHIP_SIZE: f32 = 10.5;
pub const CHIP_H: f32 = 16.0;
pub const CHIP_PAD: f32 = 6.0;
pub const CHIP_GAP: f32 = 6.0;
// ---- boundary tags
pub const TAG_H: f32 = 20.0;
/// Same pitch as card rows, so that parallel connections run straight.
pub const TAG_ROW: f32 = ROW_H;
/// Taller tags of a module whose boundary was grouped (a crowded drawing, read from far out):
/// high enough for a legible name at about 30 % zoom.
pub const FAR_TAG_H: f32 = 34.0;
pub const FAR_TAG_ROW: f32 = 38.0;
/// How much wider than their text at 100 % such tags are.
pub const FAR_TAG_ROOM: f32 = 1.9;

/// On-screen height (logical px) from which a boundary tag shows its name (a line of text at
/// the smallest legible size, with a little margin).
pub const LEGIBLE_TAG_PX: f32 = 8.4;

/// `(row pitch, tag height)` of the boundary columns.
pub fn tag_size(far: bool) -> (f32, f32) {
    if far {
        (FAR_TAG_ROW, FAR_TAG_H)
    } else {
        (TAG_ROW, TAG_H)
    }
}
pub const TAG_MIN_W: f32 = 56.0;
pub const TAG_MAX_W: f32 = 300.0;
// ---- logic stubs (pins connected through assignments / processes)
/// Length of the dashed lead between a pin and its stub tag.
pub const STUB_LEAD: f32 = 15.0;
pub const STUB_H: f32 = 14.0;
pub const STUB_SIZE: f32 = 9.5;
pub const STUB_MAX_TEXT: f32 = 150.0;
/// A module with more wires than this is drawn compactly: shorter stubs and tighter gaps keep
/// it narrow enough to fit on screen with its names readable.
pub const CROWDED_WIRES: usize = 30;
pub const CROWDED_STUB_TEXT: f32 = 76.0;
pub const CROWDED_TRACK: f32 = 7.0;
pub const CROWDED_LAYER_GAP: f32 = 36.0;
pub const CROWDED_LABEL_ROOM: f32 = 12.0;
// ---- unconnected markers and the stubs of unused nets
/// Side of the square a marker is drawn in, on a pin dot / on a bundle socket.
pub const MARK_D: f32 = 11.0;
pub const MARK_SOCKET_D: f32 = 14.0;
/// Room above the first row of net stubs, their row pitch and the space between two.
pub const SHELF_GAP: f32 = 14.0;
pub const SHELF_ROW: f32 = 22.0;
pub const SHELF_SPACE: f32 = 18.0;
/// From the left end of a net stub (its marker) to its tag.
pub const SHELF_LEAD: f32 = 22.0;
// ---- focus frame
pub const FRAME_PAD: f32 = 34.0;
// expanded instance group (ADR-0015): header band, inner margin and gaps of the member grid
pub const GROUP_HEADER: f32 = 52.0;
pub const GROUP_TITLE_SIZE: f32 = 26.0;
/// Smallest size of the large title a card shows when zoomed out.
pub const FAR_TITLE_MIN: f32 = 19.0;
pub const GROUP_PAD: f32 = 22.0;
pub const GROUP_GAP_X: f32 = 28.0;
pub const GROUP_GAP_Y: f32 = 18.0;
/// Header of a compact card (member of an expanded group): the name line only.
pub const COMPACT_HEADER_H: f32 = 30.0;
/// Smallest compact card.
pub const COMPACT_MIN_W: f32 = 120.0;
/// Offset of each of the two cards stacked behind a collapsed group box.
pub const GROUP_STACK: f32 = 4.0;
pub const TITLE_H: f32 = 60.0;
pub const CONTENT_TOP: f32 = 18.0;
pub const FRAME_RADIUS: f32 = 18.0;
pub const TITLE_SIZE: f32 = 20.0;
pub const SUBTITLE_SIZE: f32 = 12.0;
pub const RAIL_PILL_H: f32 = 22.0;
pub const RAIL_PILL_GAP: f32 = 8.0;
pub const RAIL_SIZE: f32 = 11.5;
// ---- wires
pub const WIRE_W: f32 = 1.5;
pub const BUS_W: f32 = 2.3;
pub const BUNDLE_W: f32 = 5.0;
pub const WIRE_RADIUS: f32 = 12.0;
pub const LABEL_SIZE: f32 = 11.0;
/// Floating wire labels are never smaller than this (logical px per em).
pub const LABEL_MIN_PX: f32 = 8.5;

/// Free wire left around a label inside the space reserved for it.
pub const LABEL_ROOM: f32 = 40.0;

/// Width of the pill behind a wire label.
pub fn label_pill_w(text: &str) -> f32 {
    measure(Face::Semibold, LABEL_SIZE, text) + 2.0 * rtlv_render::labels::PILL_PAD_EM * LABEL_SIZE
}

pub fn label_pill_h() -> f32 {
    rtlv_render::labels::PILL_H_EM * LABEL_SIZE
}

pub fn chip_w(text: &str) -> f32 {
    measure(Face::Semibold, CHIP_SIZE, text) + 2.0 * CHIP_PAD
}

/// How much larger than at 100 % a merged wire's label is allowed for when it is placed.
pub const MERGE_LABEL_ROOM: f32 = 2.2;

/// Widest a parameter chip gets; longer ones are ellipsized.
pub const PARAM_CHIP_MAX_W: f32 = 200.0;
/// Widest the chip row may make a card; further chips are cut or dropped.
pub const CHIP_ROW_MAX_W: f32 = 320.0;

pub fn param_chip_w(text: &str) -> f32 {
    chip_w(text).min(PARAM_CHIP_MAX_W)
}

pub fn stub_text(c: &Cue) -> String {
    if c.constant || c.note {
        c.text.clone()
    } else {
        format!("\u{192} {}", c.text)
    }
}

pub fn stub_tag_w(text: &str, max: f32) -> f32 {
    measure(Face::Mono, STUB_SIZE, text).min(max) + 10.0
}

/// Room a stub needs beside its box.
pub fn stub_w(text: &str, max: f32) -> f32 {
    STUB_LEAD + stub_tag_w(text, max) + 5.0
}

/// Natural widths of the parts of a port row: name, then width suffix or count chip (each
/// including its leading gap).
pub fn item_parts(it: &ItemDef) -> (f32, f32) {
    let name = measure(Face::Regular, PORT_SIZE, &it.name);
    let tail = if let Some(c) = &it.chip {
        chip_w(c)
    } else if it.suffix.is_empty() {
        0.0
    } else {
        measure(Face::Mono, WIDTH_SIZE, &it.suffix)
    };
    let gap = if tail > 0.0 && name > 0.0 {
        WIDTH_GAP
    } else {
        0.0
    };
    (name, tail + gap)
}

pub fn item_w(it: &ItemDef) -> f32 {
    let (a, b) = item_parts(it);
    a + b
}

/// Height of the header band of a card.
pub fn header_h(n: &NodeDef) -> f32 {
    if n.compact.is_some() {
        return COMPACT_HEADER_H;
    }
    HEADER_H + if n.chips.is_empty() { 0.0 } else { CHIPS_H }
}

/// "+k" of a compact card: its pins not drawn.
pub fn more_text(n: &NodeDef) -> Option<String> {
    (n.compact.is_some() && n.more > 0).then(|| format!("+{}", n.more))
}

/// Vertical centre of port row `r`, from the card top.
pub fn row_y(n: &NodeDef, r: usize) -> f32 {
    header_h(n) + BODY_TOP + ROW_H * (r as f32 + 0.5)
}

pub fn card_h(n: &NodeDef) -> f32 {
    let body = if n.rows.is_empty() {
        EMPTY_BODY
    } else {
        BODY_TOP + ROW_H * n.rows.len() as f32 + BODY_BOTTOM
    };
    header_h(n) + body
}

/// Width needed by the header of a card (name + rail dots, module name, chips).
pub fn header_w(n: &NodeDef) -> f32 {
    let dots = n.rails.len() as f32 * RAIL_STEP;
    let name = NAME_X + measure(Face::Semibold, NAME_SIZE, n.title()) + dots + 16.0;
    if n.compact.is_some() {
        let more = more_text(n).map_or(0.0, |t| measure(Face::Regular, DEF_SIZE, &t) + 8.0);
        // the far title (centred, at least FAR_TITLE_MIN) fits too: members are read from far
        // (the title run's width limit applies to both sizes)
        let far = measure(Face::Semibold, FAR_TITLE_MIN, n.title()) + NAME_X + INSET + dots + more;
        return (name + more).max(far + 4.0);
    }
    let more = if n.expandable { 18.0 } else { 0.0 };
    let def = INSET + measure(Face::Regular, DEF_SIZE, &n.def_line()) + more + INSET;
    let chips: f32 = n
        .chips
        .iter()
        .map(|c| param_chip_w(c) + CHIP_GAP)
        .sum::<f32>()
        + 2.0 * INSET;
    name.max(def).max(chips.min(CHIP_ROW_MAX_W))
}

pub fn card_w(n: &NodeDef) -> f32 {
    let rows = n
        .rows
        .iter()
        .map(|r| {
            let w = |i: Option<u32>| i.map(|i| item_w(&n.items[i as usize]));
            match (w(r.left), w(r.right)) {
                (Some(a), Some(b)) => a + b + COL_GAP + 2.0 * INSET,
                (Some(a), None) | (None, Some(a)) => {
                    let one = r.left.or(r.right).unwrap_or(0) as usize;
                    // labelled on both sides when it has pins on both
                    let a = if n.dual.get(one) == Some(&true) {
                        2.0 * a
                    } else {
                        a
                    };
                    a + 2.0 * INSET + COL_GAP
                }
                (None, None) => 0.0,
            }
        })
        .fold(0.0, f32::max);
    let min = if n.compact.is_some() {
        COMPACT_MIN_W
    } else {
        CARD_MIN_W
    };
    rows.max(header_w(n)).ceil().clamp(min, CARD_MAX_W)
}

/// Widths granted to the left and right label of a row in a card `w` wide.
pub fn row_split(w: f32, left: f32, right: f32) -> (f32, f32) {
    let avail = w - 2.0 * INSET;
    if left <= 0.0 || right <= 0.0 {
        return (avail, avail);
    }
    let avail = avail - COL_GAP * 0.5;
    if left + right <= avail {
        return (left, right);
    }
    let half = avail * 0.5;
    if left <= half {
        (left, avail - left)
    } else if right <= half {
        (avail - right, right)
    } else {
        (half, half)
    }
}
