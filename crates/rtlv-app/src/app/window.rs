//! Own window frame, used where the toolkit would otherwise draw the title bar and shadow as
//! separate surfaces around the window (Wayland on WSLg): the top bar moves the window and
//! carries the window buttons, and the window edges resize it.

use egui::viewport::ResizeDirection;
use egui::{CursorIcon, Pos2, Rect, Sense, Stroke, Ui, ViewportCommand};

use super::App;
use crate::theme::color;
use crate::widgets::{Icon, icon_button};

/// Width of the resize zone along each window edge, in logical pixels.
const EDGE: f32 = 5.0;
/// Corners reach further along the edges.
const CORNER: f32 = 14.0;

/// The resize direction a pointer at `p` inside window `r` stands for.
pub fn resize_zone(p: Pos2, r: Rect) -> Option<ResizeDirection> {
    if !r.contains(p) {
        return None;
    }
    let (l, rt) = (p.x - r.left(), r.right() - p.x);
    let (t, b) = (p.y - r.top(), r.bottom() - p.y);
    if l > EDGE && rt > EDGE && t > EDGE && b > EDGE {
        return None;
    }
    let (w, e, n, s) = (l <= CORNER, rt <= CORNER, t <= CORNER, b <= CORNER);
    Some(match (n, s, w, e) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

fn cursor(d: ResizeDirection) -> CursorIcon {
    match d {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
    }
}

fn maximized(ctx: &egui::Context) -> (bool, bool) {
    ctx.input(|i| {
        (
            i.viewport().maximized.unwrap_or(false),
            i.viewport().fullscreen.unwrap_or(false),
        )
    })
}

fn toggle_maximize(ctx: &egui::Context) {
    let (max, full) = maximized(ctx);
    if full {
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
    } else {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
    }
}

impl App {
    /// Background of the top bar: drag moves the window, double-click maximizes. Call before
    /// the bar's widgets so that they take precedence.
    pub(super) fn title_drag_area(&self, ui: &mut Ui) {
        if !self.custom_frame {
            return;
        }
        let r = ui.max_rect().expand2(egui::vec2(14.0, 8.0));
        let resp = ui.interact(r, ui.id().with("title"), Sense::click_and_drag());
        if resp.double_clicked() {
            toggle_maximize(ui.ctx());
        } else if resp.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    /// Minimize / maximize / close, laid out right to left.
    pub(super) fn window_buttons(&self, ui: &mut Ui) {
        if !self.custom_frame {
            return;
        }
        let t = &self.theme;
        let ctx = ui.ctx().clone();
        let (max, full) = maximized(&ctx);
        if icon_button(ui, t, Icon::Close, "Close window", 28.0, true).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        let label = if max || full {
            "Restore window"
        } else {
            "Maximize window"
        };
        let icon = if max || full {
            Icon::Restore
        } else {
            Icon::Maximize
        };
        if icon_button(ui, t, icon, label, 28.0, true).clicked() {
            toggle_maximize(&ctx);
        }
        if icon_button(ui, t, Icon::Minus, "Minimize window", 28.0, true).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        ui.add_space(6.0);
    }

    /// Resize zones and the hairline border of a floating window.
    pub(super) fn window_edges(&self, ctx: &egui::Context) {
        if !self.custom_frame {
            return;
        }
        let (max, full) = maximized(ctx);
        if max || full {
            return;
        }
        let screen = ctx.screen_rect();
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("window_border"),
        ))
        .rect_stroke(
            screen,
            0.0,
            Stroke::new(1.0, color(self.theme.border)),
            egui::StrokeKind::Inside,
        );
        let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        if let Some(d) = resize_zone(p, screen) {
            ctx.set_cursor_icon(cursor(d));
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn resize_zones() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let z = |x, y| resize_zone(pos2(x, y), r);
        assert_eq!(z(400.0, 300.0), None);
        assert_eq!(z(2.0, 300.0), Some(ResizeDirection::West));
        assert_eq!(z(798.0, 300.0), Some(ResizeDirection::East));
        assert_eq!(z(400.0, 1.0), Some(ResizeDirection::North));
        assert_eq!(z(400.0, 599.0), Some(ResizeDirection::South));
        assert_eq!(z(2.0, 10.0), Some(ResizeDirection::NorthWest));
        assert_eq!(z(790.0, 598.0), Some(ResizeDirection::SouthEast));
        assert_eq!(z(10.0, 10.0), None, "corners only along the edges");
        assert_eq!(z(-1.0, 10.0), None);
    }
}
