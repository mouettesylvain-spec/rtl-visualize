//! Instance groups on screen (ADR-0015): what the app needs to show, toggle, create and reveal
//! them. The state itself lives in the `SceneBuilder` (expanded ids: session; user groups and
//! dismissals: project file).

use std::collections::BTreeSet;

use rtlv_db::InstId;
use rtlv_render::Id;

use crate::ModuleScene;
use crate::model::IdTarget;

/// One instance group of the focus module.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupView {
    /// Stable id (`auto:<hex>` / `user:<name>`): the key of its expanded state, its position
    /// and of "ungroup".
    pub id: String,
    /// `rvfi_csr_*_if`, or `<def> ×N`.
    pub label: String,
    /// Child definition; empty for a user group mixing definitions.
    pub def: String,
    /// Members in natural order: instance ids and display names (`gen_path`, else name).
    pub insts: Vec<InstId>,
    pub members: Vec<String>,
    /// Made by the user (else automatic).
    pub user: bool,
    pub expanded: bool,
    /// The collapsed box, or the frame of the expanded group.
    pub box_id: Option<Id>,
    pub chevron: Option<Id>,
    /// Rectangle of the box or frame as drawn.
    pub rect: Option<[f32; 4]>,
}

/// What a click on a group hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupHit {
    /// Index into [`ModuleScene::groups`].
    pub index: usize,
    pub id: String,
    /// The chevron (toggle) rather than the box / frame body.
    pub chevron: bool,
    pub expanded: bool,
}

impl ModuleScene {
    /// Instance groups of the focus module, in `rtlv_heur::instance_groups` order (user groups,
    /// then auto groups by definition).
    pub fn groups(&self) -> Vec<GroupView> {
        self.layout
            .igroups
            .iter()
            .enumerate()
            .map(|(gi, g)| {
                let find = |chev: bool| {
                    self.ids
                        .group_ids
                        .iter()
                        .find(|(_, v)| **v == (gi, chev))
                        .map(|(id, _)| *id)
                };
                let box_id = find(false);
                GroupView {
                    id: g.id.clone(),
                    label: g.label.clone(),
                    def: g.def.clone(),
                    insts: g.members.clone(),
                    members: g
                        .members
                        .iter()
                        .map(|m| self.layout.nodes[2 + m.idx()].name.clone())
                        .collect(),
                    user: g.user,
                    expanded: g.expanded,
                    box_id,
                    chevron: find(true),
                    rect: self
                        .movable
                        .iter()
                        .find(|m| Some(m.1) == box_id)
                        .map(|m| m.2),
                }
            })
            .collect()
    }

    /// The group a scene id belongs to: its collapsed box, its expanded frame, or the chevron of
    /// either. `None` for everything else (members of an expanded group are ordinary boxes).
    pub fn group_hit(&self, id: Id) -> Option<GroupHit> {
        let &(index, chevron) = self.ids.group_ids.get(&id)?;
        let g = self.layout.igroups.get(index)?;
        Some(GroupHit {
            index,
            id: g.id.clone(),
            chevron,
            expanded: g.expanded,
        })
    }

    /// Id of the group `inst` belongs to, if any.
    pub fn group_of(&self, inst: InstId) -> Option<&str> {
        self.layout
            .igroups
            .iter()
            .find(|g| g.members.contains(&inst))
            .map(|g| g.id.as_str())
    }

    /// "Reveal" (search, issue): the id of the collapsed group hiding `inst`, to expand (with
    /// `SceneBuilder::set_group_expanded`) before showing it; `None` if its box is visible.
    pub fn reveal(&self, inst: InstId) -> Option<String> {
        self.layout
            .igroups
            .iter()
            .find(|g| !g.expanded && g.members.contains(&inst))
            .map(|g| g.id.clone())
    }

    /// Display names of the instances behind selected ids (boxes, and every member of a
    /// selected collapsed group or expanded frame), each once, in instance order: the members
    /// argument of `SceneBuilder::create_group`.
    pub fn instance_names(&self, ids: &[Id]) -> Vec<String> {
        let mut out: BTreeSet<InstId> = BTreeSet::new();
        for id in ids {
            match self.ids.get(*id) {
                Some(IdTarget::Module { inst: Some(i) }) => {
                    out.insert(*i);
                }
                Some(IdTarget::Group { group })
                    if self.ids.group_ids.get(id) == Some(&(*group, false)) =>
                {
                    out.extend(self.layout.igroups[*group].members.iter().copied());
                }
                _ => {}
            }
        }
        out.into_iter()
            .map(|i| self.layout.nodes[2 + i.idx()].name.clone())
            .collect()
    }
}
