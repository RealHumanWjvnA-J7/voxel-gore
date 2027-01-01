//! Which model each creature is drawn with, and where its parts are this frame.
use super::{Frame, Scene, gait, main_layer, posed_part};
use crate::math::{Pose, V3, mul};
use crate::mesh::{Skin, skin_near, skin_of};
use crate::model::{SPECIES, Species};
use crate::rig::{Fit, Model, Placed, Slot, files};
use crate::voxel::{Bits, Layout};
use mod_api::{ClientHost, FrameModelPoseEdit, Holder, Identifier, PackType, PosedParts};
use std::sync::Arc;

/// The most models of chance one creature has beside its first.
const CHANCES: u32 = 12;

/// A model a creature can be drawn with. The first of a species is the game's own.
pub struct Rig {
    pub model: Model,
    /// Where a body's parts are in a pack's.
    pub fit: Option<Fit>,
    /// What the parts hang on of a body that is only near this model.
    pub near: Vec<Option<Slot>>,
}
/// How a creature was drawn last.
pub struct Live {
    pub species: usize,
    pub rig: usize,
    /// A pack's model that could not be read.
    pub strange: bool,
    now: Vec<Placed>,
}

/// The species whose body a model layer draws.
pub fn drawn_by(layer: &str) -> Option<usize> {
    let name = layer.strip_prefix("minecraft:")?.strip_suffix("#main")?;
    let name = ["cold_", "warm_"].iter().find_map(|c| name.strip_prefix(c)).unwrap_or(name);
    if name == "player_slim" {
        return Some(0);
    }
    SPECIES.iter().position(|s| s.layer.strip_prefix("minecraft:").and_then(|l| l.strip_suffix("#main")) == Some(name))
}

impl Scene {
    /// The models of a species, read once.
    pub fn rigs_of(&mut self, host: &dyn ClientHost, species: usize) -> Arc<Vec<Rig>> {
        if let Some(r) = self.rigs.get(&species) {
            return r.clone();
        }
        let s: &Species = &SPECIES[species];
        let mut out = Vec::new();
        if let Some(tree) = host.bake_layer(main_layer(species, false)) {
            let plain = if s.loose { Some(skin_near(&tree, s.body)) } else { skin_of(&tree, s.body) };
            let own = Model::vanilla(&tree);
            let read = |path: &str| {
                let id = Identifier::parse(&format!("minecraft:{path}")).ok()?;
                String::from_utf8(host.resource(PackType::ClientResources, &id)?).ok()
            };
            out.extend(packed(&own, s, plain.as_ref(), &read));
            out.insert(0, Rig { model: own, fit: None, near: Vec::new() });
        }
        if s.loose {
            for r in &mut out {
                r.near = r.model.near(s.body.parts);
            }
        }
        let out = Arc::new(out);
        self.rigs.insert(species, out.clone());
        out
    }

    /// The game posed a creature. Keeps where its bones are, when anything has to be drawn on it.
    pub fn posed(&mut self, id: u32, dying: bool, layer: &str, model: &FrameModelPoseEdit) {
        let wanted = self.xray.on || dying || self.wounds.contains_key(&id) || self.soiled.contains_key(&id);
        if !wanted {
            return;
        }
        let Some(species) = drawn_by(layer) else { return };
        let Some(rigs) = self.rigs.get(&species).cloned() else {
            if !self.wish.contains(&species) {
                self.wish.push(species);
            }
            return;
        };
        if rigs.is_empty() {
            return;
        }
        let rests = || (0..model.len()).filter_map(|i| Some((model.name(i)?, model.initial_pose(i)?)));
        let old = self.live.get(&id).filter(|l| l.species == species);
        let (rig, strange) = match old {
            // A pack may give one creature another model as its state changes.
            Some(l) if !l.strange && rigs.get(l.rig).is_some_and(|r| r.model.is(&mut rests())) => (l.rig, false),
            _ => match rigs.iter().position(|r| r.model.is(&mut rests())) {
                Some(rig) => (rig, false),
                None => {
                    if self.told.insert(species) {
                        let kind = SPECIES[species].kind;
                        crate::note(&format!("{kind}: this resource pack's model could not be read; its wounds are drawn on the game's own"));
                    }
                    (0, true)
                }
            },
        };
        let new = old.is_none_or(|l| (l.rig, l.strange) != (rig, strange));
        let live = self.live.entry(id).or_insert_with(|| Live { species, rig, strange, now: Vec::new() });
        (live.species, live.rig, live.strange) = (species, rig, strange);
        rigs[rig].model.take(&mut model.iter(), &mut live.now);
        if new && self.wounds.get(&id).is_some_and(|w| (w.rig, w.strange) != (rig, strange)) {
            // Its wounds were made for another model.
            let player = self.players.iter().find(|p| *p.1 == id).map(|p| *p.0);
            self.dirty.push(player.map_or(Holder::Entity(id), Holder::Player));
        }
    }
    /// The model a creature has, or most likely has.
    pub fn rig_of(&self, id: u32, species: usize) -> (usize, bool) {
        match self.live.get(&id) {
            Some(l) if l.species == species => (l.rig, l.strange),
            _ => (self.rigs.get(&species).map_or(0, |r| usize::from(r.len() > 1)), false),
        }
    }

    /// Where each part of a body is in the model's frame. None for one that isn't in the model.
    pub fn places(&self, e: &Frame, species: usize, posed: Option<&PosedParts>) -> Vec<Option<Placed>> {
        let body = SPECIES[species].body;
        let live = self.live.get(&e.id).filter(|l| l.species == species);
        let rig = live.and_then(|l| Some((l, self.rigs.get(&species)?.get(l.rig)?)));
        let Some((live, rig)) = rig else {
            let by_hand = |def| posed.and_then(|p| posed_part(p, def)).unwrap_or_else(|| gait(body.gait, def, e));
            return body.parts.iter().map(|d| Some(Placed::rigid(by_hand(d)))).collect();
        };
        if live.strange {
            return vec![None; body.parts.len()];
        }
        let part = |(i, def): (usize, &crate::model::PartDef)| {
            let slot = match rig.near.get(i) {
                Some(near) => Some(near.as_ref()?),
                None => rig.fit.as_ref().and_then(|f| f.slots[i].as_ref()),
            };
            match slot {
                Some(s) => Some(rig.model.place(s.bone, &live.now).then(&Placed::rigid(s.to))),
                None => Some(rig.model.place(rig.model.find(def.name)?, &live.now)),
            }
        };
        body.parts.iter().enumerate().map(part).collect()
    }
    /// Where bone `i` of its model is.
    pub fn bone(&self, id: u32, i: usize) -> Option<Placed> {
        let live = self.live.get(&id)?;
        Some(self.rigs.get(&live.species)?.get(live.rig)?.model.place(i, &live.now))
    }
    /// How its bones were as it was last drawn.
    pub fn last_pose(&self, id: u32, species: usize, rig: usize) -> Option<&[Placed]> {
        self.live.get(&id).filter(|l| l.species == species && l.rig == rig).map(|l| l.now.as_slice())
    }
}

/// The models the resource packs have for a species, best first.
fn packed(own: &Model, s: &Species, plain: Option<&Skin>, read: &dyn Fn(&str) -> Option<String>) -> Vec<Rig> {
    let mut out = Vec::new();
    for name in files(s.kind) {
        for base in ["emf/cem", "optifine/cem"] {
            for folder in [base.to_owned(), format!("{base}/{name}")] {
                let mut missing = 0;
                for n in 1..=CHANCES {
                    let number = if n == 1 { String::new() } else { n.to_string() };
                    // A number after a number is set apart.
                    let Some(text) = read(&format!("{folder}/{name}{number}.jem")) else {
                        missing += 1;
                        if n == 1 || missing > 2 {
                            break;
                        }
                        continue;
                    };
                    match own.packed(s.kind, &folder, &text, &mut |p| read(p)) {
                        Some(model) => {
                            let fit = Some(model.fit(s.body.parts, plain));
                            out.push(Rig { model, fit, near: Vec::new() });
                        }
                        None => crate::note(&format!("{folder}/{name}{number}.jem could not be read")),
                    }
                }
            }
        }
    }
    let found = out.first().and_then(|r| r.fit.as_ref());
    if let Some(fit) = found {
        let parts = fit.slots.iter().flatten().count();
        crate::note(&format!("{}: a resource pack's model, {parts} of {} parts found in it", s.kind, fit.slots.len()));
    }
    out
}

/// Whether the voxel of part `part` nearest to `at`, in the part's frame, is there.
pub fn there(layout: &Layout, part: usize, at: V3, has: impl Fn(usize) -> bool) -> bool {
    let g = &layout.parts[part].grids[0];
    let c = std::array::from_fn(|a| {
        let share = (at[a] - f64::from(g.def.min[a])) / f64::from(g.def.size[a]);
        ((share * g.n[a] as f64).max(0.0) as usize).min(g.n[a] - 1)
    });
    has(g.index(c))
}
/// The bits that aren't in `gone`.
pub fn kept(gone: &Bits) -> impl Fn(usize) -> bool + '_ {
    |i| !gone.get(i)
}
/// From the frame of a bone placed at `here` into that of a part which is at `to` in one placed
/// at `host`.
pub fn into_part(host: &Placed, to: &Pose, here: &Placed, v: V3) -> V3 {
    let at = host.pose.unapply(here.apply(v));
    let s = host.scale.map(|s| if s.abs() < 1e-3 { 1.0 } else { 1.0 / s });
    to.unapply([at[0] * s[0], at[1] * s[1], at[2] * s[2]])
}
/// The middle of some faces.
pub fn middle(sides: &[crate::rig::Side]) -> V3 {
    let all = sides.iter().flat_map(|s| s.at);
    let sum = all.fold([0.0; 3], crate::math::add);
    mul(sum, 0.25 / sides.len().max(1) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{len, sub};
    use crate::model::species_index;
    use mod_api::{CubeListBuilder, LayerDefinition, MeshDefinition, PartPose};

    /// A guardian as the game has it: one part for all of its body, scaled at its root.
    fn guardian(scale: f32) -> Model {
        let mut mesh = MeshDefinition::new();
        let root = mesh.root();
        let cubes = CubeListBuilder::create().tex_offs(0, 0).add_box([-6.0, 10.0, -8.0], [12.0, 12.0, 16.0]).add_box([-8.0, 10.0, -6.0], [2.0, 12.0, 12.0]);
        let head = mesh.add_or_replace_child(root, "head", cubes, PartPose::ZERO);
        let tail = CubeListBuilder::create().tex_offs(0, 0).add_box([-2.0, 14.0, 7.0], [4.0, 4.0, 8.0]);
        mesh.add_or_replace_child(head, "tail0", tail, PartPose::ZERO);
        let mut tree = LayerDefinition::create(mesh, 64, 64).bake_root();
        let mut pose = PartPose::offset_and_rotation(0.0, 24.016 * (1.0 - scale), 0.0, 0.0, 0.0, 0.0);
        (pose.x_scale, pose.y_scale, pose.z_scale) = (scale, scale, scale);
        tree = mod_api::ModelPart::new(tree.polygons.clone(), tree.children().map(|(n, c)| (n.to_owned(), c.clone())).collect(), pose);
        Model::vanilla(&tree)
    }
    #[test]
    fn a_body_of_other_parts_finds_what_it_hangs_on() {
        let s = &SPECIES[species_index("minecraft:elder_guardian").unwrap()];
        let model = guardian(2.35);
        let near = model.near(s.body.parts);
        let name = |i: usize| near[i].as_ref().map(|n| model.bones[n.bone].name.as_str());
        let at = |n: &str| s.body.parts.iter().position(|p| p.name == n).unwrap();
        // The trunk this mod made of its back half is the game's one part too.
        assert_eq!((name(at("body")), name(at("head")), name(at("tail0"))), (Some("head"), Some("head"), Some("tail0")));
        // At rest every place of a part is where its own boxes say, as large as the model is.
        let rest = model.resting();
        for (def, slot) in s.body.parts.iter().zip(&near) {
            let slot = slot.as_ref().unwrap();
            let v = [1.0, -2.0, 3.0];
            let there = model.place(slot.bone, &rest).then(&Placed::rigid(slot.to)).apply(v);
            let own = def.rest().apply(v);
            let want = [own[0] * 2.35, own[1] * 2.35 + 24.016 * (1.0 - 2.35), own[2] * 2.35];
            assert!(len(sub(there, want)) < 1e-4, "{}: {there:?} {want:?}", def.name);
        }
    }
    #[test]
    fn wounds_lie_on_the_model_s_own_surface() {
        let i = species_index("minecraft:guardian").unwrap();
        let model = guardian(1.0);
        let parts = SPECIES[i].body.parts;
        let near = model.near(parts);
        let layout = Layout::of(i, 1);
        let head = parts.iter().position(|p| p.name == "head").unwrap();
        let slot = near[head].as_ref().unwrap();
        let (mut quads, mut gone) = (Vec::new(), Bits::new(layout.parts[head].len()));
        // All of its skin.
        (0..layout.parts[head].len()).for_each(|i| gone.set(i, layout.parts[head].mats[i] == crate::voxel::Mat::Skin));
        crate::mesh::painted_near(layout, head, &gone, |at, way| model.surface(slot, at, way, 3.0), &mut quads);
        assert!(!quads.is_empty());
        let rest = parts[head].rest();
        let (mut front, mut side) = (f64::INFINITY, f64::INFINITY);
        for q in &quads {
            for c in q.corners.map(|c| rest.apply(c)) {
                (front, side) = (front.min(c[2]), side.min(c[0]));
            }
        }
        // Its face is at z -8 and its right side at x -8, where this mod's box ends at -8 and -7.
        assert!((front + 8.15).abs() < 0.06 && (side + 8.15).abs() < 0.06, "{front} {side}");
        // Nothing is painted where the model has nothing.
        quads.clear();
        crate::mesh::painted_near(layout, head, &gone, |_, _| None, &mut quads);
        assert!(quads.is_empty());
    }
}
