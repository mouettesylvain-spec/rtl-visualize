//! Dive stacks: a child scene supplied lazily by a [`SceneProvider`] is composed into the parent
//! scene (scaled into the child's box, one layer deeper) so the previous layer stays visible as
//! translucent context. Because ids of the parent stay unchanged, the renderer's scene-swap morph
//! only fades the new items in.

use crate::camera::Camera;
use crate::scene::{Id, ItemKind, Scene};

/// Supplies the scene behind a module box. The app implements this over its scene builder.
pub trait SceneProvider {
    /// `level` is the stack depth of the scene that owns `id` (0 = base scene) and `id` is local to
    /// that scene (as returned by [`Navigator::locate`]), so it can be resolved against the
    /// app's per-level id maps. Return `None` for boxes that have no deeper scene.
    fn scene_for(&mut self, level: usize, id: Id) -> Option<Scene>;
}

impl<F: FnMut(usize, Id) -> Option<Scene>> SceneProvider for F {
    fn scene_for(&mut self, level: usize, id: Id) -> Option<Scene> {
        self(level, id)
    }
}

/// Fraction of the parent box the child's frame occupies after fitting.
pub const COMPOSE_FILL: f32 = 0.94;

/// Composes `child` into `parent` inside the module box `box_id`. The child focus frame
/// (`child.modules[1]`) is fitted into the box, child layers are shifted so that its frame sits
/// directly above the box, and child ids are offset by the returned `id_offset` (child id `i`
/// becomes `i + id_offset`). Returns `None` if `box_id` is not a module of `parent`.
pub fn compose_child(parent: &Scene, box_id: Id, child: &Scene) -> Option<(Scene, u32)> {
    let item = parent.item(box_id)?;
    if item.kind != ItemKind::Module || child.modules.len() < 2 {
        return None;
    }
    let x = item.module;
    if x == 0 {
        return None;
    }
    let (br, lx) = (parent.modules[x].rect, parent.modules[x].layer);
    let f = child.modules[1].rect;
    let s = (br[2] / f[2].max(1e-6)).min(br[3] / f[3].max(1e-6)) * COMPOSE_FILL;
    let (tx, ty) = (
        br[0] + br[2] * 0.5 - s * (f[0] + f[2] * 0.5),
        br[1] + br[3] * 0.5 - s * (f[1] + f[3] * 0.5),
    );
    let id_off = (parent.items.len() - 1) as u32;
    let mod_base = parent.modules.len();
    // child module index -> composed module index (synthetic top 0 -> the box itself).
    let mmap = |m: usize| -> usize { if m == 0 { x } else { mod_base + m - 1 } };
    let rid = |id: u32| if id == 0 { 0 } else { id + id_off };
    let xf = |r: [f32; 4]| [r[0] * s + tx, r[1] * s + ty, r[2] * s, r[3] * s];

    let mut out = parent.clone();
    for (i, it) in child.items.iter().enumerate().skip(1) {
        let _ = i;
        out.items.push(crate::scene::Item {
            kind: it.kind,
            name: it.name.clone(),
            module: mmap(it.module),
            key: it.key,
        });
    }
    for (mi, m) in child.modules.iter().enumerate().skip(1) {
        let mut n = m.clone();
        n.id = Id(rid(m.id.0));
        n.parent = Some(if mi == 1 {
            x
        } else {
            mmap(m.parent.unwrap_or(0))
        });
        n.layer += lx;
        n.rect = xf(m.rect);
        n.child_w *= s;
        n.children = m.children.iter().map(|c| mmap(*c)).collect();
        n.layer_mask <<= lx.min(63);
        out.modules.push(n);
    }
    out.modules[x].children.push(mod_base);
    for r in &child.rects {
        let mut r = *r;
        r.rect = xf(r.rect);
        r.radius *= s;
        r.layer += lx as f32;
        r.id = rid(r.id);
        r.owner = mmap(r.owner as usize) as u32;
        out.rects.push(r);
    }
    for e in &child.edges {
        let mut e = *e;
        e.p = [
            e.p[0] * s + tx,
            e.p[1] * s + ty,
            e.p[2] * s + tx,
            e.p[3] * s + ty,
        ];
        e.width *= s;
        e.dist *= s;
        e.ctr = [e.ctr[0] * s + tx, e.ctr[1] * s + ty];
        e.layer += lx as f32;
        e.id = rid(e.id);
        e.owner = mmap(e.owner as usize) as u32;
        out.edges.push(e);
    }
    for t in &child.text_runs {
        let mut t = t.clone();
        t.pos = [t.pos[0] * s + tx, t.pos[1] * s + ty];
        t.clip = xf(t.clip);
        t.size *= s;
        t.max_w *= s;
        if let Some(f) = &mut t.far {
            f.pos = [f.pos[0] * s + tx, f.pos[1] * s + ty];
            f.size *= s;
        }
        t.id = rid(t.id);
        t.layer += lx;
        t.owner = mmap(t.owner as usize) as u32;
        out.text_runs.push(t);
    }
    out.finish();
    Some((out, id_off))
}

struct Level {
    scene: Scene,
    /// Composed-space id of the box this level was dived from (None for the base).
    link: Option<Id>,
    id_offset: u32,
    first_module: usize,
}

/// Owns the stack of scenes the user dived through and the composed scene to render.
pub struct Navigator {
    levels: Vec<Level>,
    composed: Scene,
}

impl Navigator {
    pub fn new(base: Scene) -> Navigator {
        Navigator {
            composed: base.clone(),
            levels: vec![Level {
                scene: base,
                link: None,
                id_offset: 0,
                first_module: 0,
            }],
        }
    }

    /// Scene to render (ids are in composed space).
    pub fn scene(&self) -> &Scene {
        &self.composed
    }

    pub fn depth(&self) -> usize {
        self.levels.len()
    }

    /// Splits a composed id into `(level, level-local id)`.
    pub fn locate(&self, id: Id) -> (usize, Id) {
        for (lv, l) in self.levels.iter().enumerate().rev() {
            if id.0 > l.id_offset || (lv == 0 && id.0 > 0) {
                return (lv, Id(id.0 - l.id_offset));
            }
        }
        (0, id)
    }

    /// Composed id for a level-local id.
    pub fn to_composed(&self, level: usize, local: Id) -> Id {
        if local.0 == 0 {
            return local;
        }
        Id(local.0 + self.levels.get(level).map_or(0, |l| l.id_offset))
    }

    fn recompose(&mut self) {
        let mut scene = self.levels[0].scene.clone();
        for i in 1..self.levels.len() {
            let link = self.levels[i].link.expect("link");
            let (s, off) = compose_child(&scene, link, &self.levels[i].scene).expect("compose");
            self.levels[i].id_offset = off;
            self.levels[i].first_module = scene.modules.len();
            scene = s;
        }
        self.composed = scene;
    }

    /// Dives into the module box `id` (composed id): asks `provider` for its scene, composes it
    /// and animates `camera` to the new frame. Returns false if there is nothing deeper.
    pub fn dive(&mut self, provider: &mut dyn SceneProvider, camera: &mut Camera, id: Id) -> bool {
        let Some(item) = self.composed.item(id) else {
            return false;
        };
        if item.kind != ItemKind::Module {
            return false;
        }
        let (level, local) = self.locate(id);
        let Some(child) = provider.scene_for(level, local) else {
            return false;
        };
        let Some((composed, off)) = compose_child(&self.composed, id, &child) else {
            return false;
        };
        let first_module = self.composed.modules.len();
        self.levels.push(Level {
            scene: child,
            link: Some(id),
            id_offset: off,
            first_module,
        });
        self.composed = composed;
        let target = self.composed.modules[first_module].id;
        camera.dive_to(&self.composed, target)
    }

    /// Goes one layer up; the deepest level is dropped once the camera focus has left it.
    pub fn up(&mut self, camera: &mut Camera) -> bool {
        if !camera.up(&self.composed) {
            return false;
        }
        if self.levels.len() > 1 && camera.focus() < self.levels.last().unwrap().first_module {
            self.levels.pop();
            self.recompose();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lod::kind;
    use crate::scene::{EdgeInst, RectInst, TextRun};

    /// T8-shaped scene: module 1 = focus frame (layer 1), `n` child boxes on layer 2.
    pub(crate) fn t8_scene(n: usize, tag: &str) -> Scene {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 1000.0, 600.0]);
        let root = s.add_module(tag, Some(top), 1, [0.0, 0.0, 1000.0, 600.0]);
        s.push_rect(RectInst {
            rect: [0.0, 0.0, 1000.0, 600.0],
            radius: 8.0,
            layer: 1.0,
            kind: kind::BOX as f32,
            id: s.modules[root].id.0,
            owner: top as u32,
            ..Default::default()
        });
        s.push_text(TextRun {
            text: tag.into(),
            pos: [10.0, 20.0],
            size: 28.0,
            layer: 1,
            owner: top as u32,
            ..Default::default()
        });
        for i in 0..n {
            let r = [50.0 + 300.0 * i as f32, 150.0, 200.0, 200.0];
            let m = s.add_module(&format!("{tag}.c{i}"), Some(root), 2, r);
            s.push_rect(RectInst {
                rect: r,
                radius: 6.0,
                layer: 2.0,
                kind: kind::BOX as f32,
                id: s.modules[m].id.0,
                owner: root as u32,
                ..Default::default()
            });
        }
        let eid = s.new_item(ItemKind::Edge, "w", root).0;
        s.push_edge(EdgeInst {
            p: [250.0, 250.0, 350.0, 250.0],
            width: 2.0,
            layer: 2.0,
            kind: kind::SIGNAL_EDGE as f32,
            id: eid,
            owner: root as u32,
            ..Default::default()
        });
        s.finish();
        s
    }

    #[test]
    fn compose_keeps_parent_ids_and_offsets_child_ids() {
        let parent = t8_scene(3, "p");
        let child = t8_scene(2, "k");
        let bx = parent.modules[3].id; // second child box
        let (c, off) = compose_child(&parent, bx, &child).unwrap();
        assert_eq!(off as usize, parent.items.len() - 1);
        assert_eq!(c.items.len(), parent.items.len() + child.items.len() - 1);
        // Parent items untouched (same prefix of instance data modulo sorting by layer).
        for r in parent.rects.iter() {
            assert!(c.rects.iter().any(|q| q == r), "parent rect kept");
        }
        // Child frame sits above the box, inside it, and child ids are offset.
        let cm = parent.modules.len();
        assert_eq!(c.modules[cm].parent, Some(3));
        assert_eq!(c.modules[cm].layer, parent.modules[3].layer + 1);
        let (br, fr) = (parent.modules[3].rect, c.modules[cm].rect);
        assert!(fr[0] >= br[0] && fr[1] >= br[1]);
        assert!(fr[0] + fr[2] <= br[0] + br[2] + 1e-3 && fr[1] + fr[3] <= br[1] + br[3] + 1e-3);
        assert_eq!(c.modules[cm].id.0, child.modules[1].id.0 + off);
        assert!(c.modules[3].children.contains(&cm));
        assert!(
            c.rects
                .iter()
                .all(|r| r.id == 0 || (r.id as usize) < c.items.len())
        );
        assert!(c.rects.iter().all(|r| (r.owner as usize) < c.modules.len()));
        // Layers back-to-front and max_layer covers the child.
        assert_eq!(c.max_layer, parent.modules[3].layer + child.max_layer);
        assert!(c.rects.windows(2).all(|w| w[0].layer <= w[1].layer));
        assert!(c.text_runs.len() > parent.text_runs.len());
        // Non-module ids are rejected.
        let edge = parent
            .items
            .iter()
            .position(|i| i.kind == ItemKind::Edge)
            .unwrap();
        assert!(compose_child(&parent, Id(edge as u32), &child).is_none());
    }

    #[test]
    fn navigator_dive_up_roundtrip_with_lazy_provider() {
        let base = t8_scene(3, "p");
        let mut nav = Navigator::new(base.clone());
        let mut cam = Camera::new(nav.scene(), [1280.0, 720.0]);
        let mut asked = Vec::new();
        let mut provider = |level: usize, id: Id| {
            asked.push((level, id));
            Some(t8_scene(2, "k"))
        };
        let bx = base.modules[3].id;
        assert!(nav.dive(&mut provider, &mut cam, bx));
        assert_eq!(nav.depth(), 2);
        assert_eq!(
            asked,
            vec![(0, bx)],
            "provider is asked lazily with local ids"
        );
        let child_focus = base.modules.len();
        assert_eq!(cam.focus(), child_focus);
        while cam.is_animating() {
            cam.update(0.05);
        }
        assert_eq!(
            cam.front_layer(),
            nav.scene().modules[child_focus].layer as f32 + 1.0
        );
        // Second-level dive: a child box of the composed child frame.
        let inner = nav.scene().modules[nav.scene().modules[child_focus].children[0]].id;
        assert_eq!(nav.locate(inner).0, 1);
        assert_eq!(nav.to_composed(1, nav.locate(inner).1), inner);
        let mut p2 = |level: usize, _id: Id| {
            assert_eq!(level, 1);
            Some(t8_scene(1, "z"))
        };
        assert!(nav.dive(&mut p2, &mut cam, inner));
        assert_eq!(nav.depth(), 3);
        // Each up steps the focus one module back; a level is dropped once focus leaves it.
        for expect_depth in [2, 2, 1, 1] {
            assert!(nav.up(&mut cam));
            while cam.is_animating() {
                cam.update(0.05);
            }
            assert_eq!(nav.depth(), expect_depth);
        }
        assert_eq!(nav.scene().items.len(), base.items.len());
        assert_eq!(nav.scene().rects, base.rects);
        assert!(!nav.up(&mut cam), "at the root");
        // Providers that know nothing deeper are respected.
        let mut none = |_: usize, _: Id| None;
        assert!(!nav.dive(&mut none, &mut cam, bx));
        assert_eq!(nav.depth(), 1);
    }
}
