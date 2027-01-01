//! Which model each creature is drawn with, and where its parts are this frame.
use super::{Frame, Scene, gait, main_layer, posed_part};
use crate::math::{Pose, V3, mul};
use crate::mesh::{Skin, skin_near, skin_of};
use crate::model::{SPECIES, Species};
use crate::rig::{Fit, Model, Placed, files};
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
            out.insert(0, Rig { model: own, fit: None });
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
            // One creature keeps its model, until the packs change.
            Some(l) => (l.rig, l.strange),
            None => match rigs.iter().position(|r| r.model.is(&mut rests())) {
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
        let new = old.is_none();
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
        let part = |(i, def): (usize, &crate::model::PartDef)| {
            let slot = rig.fit.as_ref().and_then(|f| f.slots[i].as_ref());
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
                            out.push(Rig { model, fit });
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
