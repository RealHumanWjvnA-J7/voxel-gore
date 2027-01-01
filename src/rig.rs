//! The model a creature is really drawn with: the game's own, or the one a resource pack puts in
//! its place (`.jem` files, as Fresh Animations has them), whose bones move by the pack's own
//! animation.
//!
//! The game tells every bone's name and pose as it draws a creature, but not what hangs on it. So
//! the pack's file is read here too. The bones found must be the ones the game names, resting
//! where it says: a file read wrongly is never used. Each part of a body is then matched to the
//! bone that has a box of its shape, and goes wherever that bone goes.
use crate::dress::json::{Value, parse};
use crate::math::{Pose, Quat, V3, add, len, mul, sub};
use crate::mesh::{BoxSkin, Skin};
use crate::model::{PartDef, Role};
use mod_api::{ModelPart, ModelPolygon, ModelVertex, PartPose};
use std::collections::HashMap;

/// Where something is: turned, then moved, with its own axes drawn out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub pose: Pose,
    pub scale: V3,
}
impl Placed {
    pub fn of(p: &PartPose) -> Self {
        Self {
            pose: Pose {
                p: [p.x, p.y, p.z].map(f64::from),
                q: Quat::euler_zyx(p.x_rot.into(), p.y_rot.into(), p.z_rot.into()),
            },
            scale: [p.x_scale, p.y_scale, p.z_scale].map(f64::from),
        }
    }
    pub fn rigid(pose: Pose) -> Self {
        Self { pose, scale: [1.0; 3] }
    }
    pub fn apply(&self, v: V3) -> V3 {
        self.pose.apply(each(self.scale, v))
    }
    /// What is at `o` in this one's frame.
    pub fn then(&self, o: &Self) -> Self {
        Self {
            pose: Pose { p: self.apply(o.pose.p), q: self.pose.q.then_local(o.pose.q) },
            scale: each(self.scale, o.scale),
        }
    }
    /// Shrunk to nothing, by which packs hide a bone.
    pub fn gone(&self) -> bool {
        self.scale.iter().any(|s| s.abs() < 1e-3)
    }
}
fn each(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] * b[i])
}

/// A textured face, its corners in order around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Side {
    pub at: [V3; 4],
    pub uv: [[f32; 2]; 4],
}
/// A box of a bone. A pack may leave sides of it out.
#[derive(Clone, Debug)]
pub struct Cube {
    lo: V3,
    hi: V3,
    pub sides: Vec<Side>,
}
impl Cube {
    /// Its lowest and highest corner as `into` sees them.
    pub fn span(&self, into: impl Fn(V3) -> V3) -> (V3, V3) {
        let mut out = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for n in 0..8 {
            let v = into(std::array::from_fn(|a| if n >> a & 1 == 0 { self.lo[a] } else { self.hi[a] }));
            for (a, v) in v.into_iter().enumerate() {
                (out.0[a], out.1[a]) = (out.0[a].min(v), out.1[a].max(v));
            }
        }
        out
    }
    /// The one around some faces.
    fn around(sides: Vec<Side>) -> Self {
        let all = || sides.iter().flat_map(|s| s.at);
        let lo = all().fold([f64::INFINITY; 3], |l, v| std::array::from_fn(|a| l[a].min(v[a])));
        let hi = all().fold([f64::NEG_INFINITY; 3], |h, v| std::array::from_fn(|a| h[a].max(v[a])));
        Self { lo, hi, sides }
    }
}
#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    parent: Option<usize>,
    rest: Placed,
    /// The pack's own name for it, or the game's.
    id: String,
    boxes: Vec<Cube>,
    /// The texture it and what hangs on it are drawn with, where that isn't the model's.
    texture: Option<String>,
}
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub bones: Vec<Bone>,
    index: HashMap<String, usize>,
    /// What all of it is drawn with, where a pack says so.
    pub texture: Option<String>,
}

/// The name the game gives the bones of a pack.
const PACKED: &str = "cem#";
/// How far from where the game has it a bone may be read.
const SAME: f64 = 0.02;

impl Bone {
    #[cfg(test)]
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Whether it is a pack's, and not one of the game's that a pack hangs its own on.
    pub fn is_packed(&self) -> bool {
        self.name.starts_with(PACKED)
    }
    pub fn cubes(&self) -> &[Cube] {
        &self.boxes
    }
}
impl Model {
    /// The game's own model.
    pub fn vanilla(tree: &ModelPart) -> Self {
        fn walk(part: &ModelPart, name: &str, parent: Option<usize>, out: &mut Model) {
            let boxes = part.polygons.chunks(6).map(|b| Cube::around(b.iter().map(side).collect()));
            let at = out.push(Bone {
                name: name.to_owned(),
                parent,
                rest: Placed::of(&part.initial_pose()),
                id: name.to_owned(),
                boxes: boxes.collect(),
                texture: None,
            });
            for (name, child) in part.children() {
                walk(child, name, Some(at), out);
            }
        }
        fn side(p: &ModelPolygon) -> Side {
            Side {
                at: p.vertices.map(|v| v.pos.map(f64::from)),
                uv: p.vertices.map(|v| [v.u, v.v]),
            }
        }
        let mut out = Self::default();
        walk(tree, "", None, &mut out);
        out
    }
    fn push(&mut self, bone: Bone) -> usize {
        let at = self.bones.len();
        self.index.entry(bone.name.clone()).or_insert(at);
        self.bones.push(bone);
        at
    }

    /// This model as a pack's `.jem` file changes it. `folder` is where the file is, and `read`
    /// gives the text of another file by its path.
    pub fn packed(&self, kind: &str, folder: &str, text: &str, read: &mut dyn FnMut(&str) -> Option<String>) -> Option<Self> {
        let file = parse(text.trim_start_matches('\u{feff}'))?;
        let mut out = self.clone();
        out.texture = word(&file, "texture").and_then(|t| sprite(folder, t));
        let size = numbers::<2>(file.get("textureSize")).unwrap_or([64.0, 32.0]);
        let mut made = 0;
        let mut known: HashMap<String, Value> = HashMap::new();
        for entry in list(file.get("models")) {
            let mut entry = entry.clone();
            if let Some(name) = word(&entry, "model") {
                let other = read(&path(folder, name)).and_then(|t| parse(t.trim_start_matches('\u{feff}')));
                lay_under(&mut entry, other.as_ref());
            }
            let base = word(&entry, "baseId").and_then(|b| known.get(b)).cloned();
            lay_under(&mut entry, base.as_ref());
            if let Some(id) = word(&entry, "id") {
                known.entry(id.to_owned()).or_insert_with(|| entry.clone());
            }
            let Some(part) = word(&entry, "part") else { continue };
            let target = out.index.get(&own_name(kind, part)).or_else(|| out.index.get(part)).copied();
            let Some(target) = target else {
                // The game counts its bones all the same.
                out.count(&entry, &mut made);
                continue;
            };
            if !matches!(entry.get("attach"), Some(Value::Bool(true))) {
                out.bones[target].boxes.clear();
                out.bare(target);
            }
            out.hang(&entry, target, size, folder, &mut made);
        }
        Some(out)
    }
    /// A replaced part's own trimmings, a villager's nose, go with it.
    fn bare(&mut self, under: usize) {
        for i in 0..self.bones.len() {
            let b = &self.bones[i];
            if b.parent == Some(under) && !b.name.starts_with(PACKED) && !is_limb(&b.name) {
                self.bones[i].boxes.clear();
                self.bare(i);
            }
        }
    }
    fn count(&self, bone: &Value, made: &mut usize) {
        *made += 1;
        children(bone).for_each(|c| self.count(c, made));
    }
    fn hang(&mut self, bone: &Value, parent: usize, size: [f64; 2], folder: &str, made: &mut usize) {
        let axes = word(bone, "invertAxis").unwrap_or_default();
        let flips = ['x', 'y', 'z'].map(|a| if axes.contains(a) { -1.0 } else { 1.0 });
        let size = numbers::<2>(bone.get("textureSize")).unwrap_or(size);
        let to = numbers::<3>(bone.get("translate")).unwrap_or_default();
        let turn = numbers::<3>(bone.get("rotate")).unwrap_or_default().map(f64::to_radians);
        let scale = match bone.get("scale") {
            Some(Value::Number(n)) => [*n; 3],
            other => numbers::<3>(other).unwrap_or([1.0; 3]),
        };
        let [x, y, z] = each(flips, turn);
        let mirror = word(bone, "mirrorTexture").unwrap_or_default();
        let name = format!("{PACKED}{made}");
        *made += 1;
        let at = self.push(Bone {
            id: word(bone, "id").unwrap_or_default().to_owned(),
            name,
            parent: Some(parent),
            rest: Placed { pose: Pose { p: each(flips, to), q: Quat::euler_zyx(x, y, z) }, scale },
            boxes: list(bone.get("boxes")).filter_map(|b| cube(b, flips, mirror, size)).collect(),
            texture: word(bone, "texture").and_then(|t| sprite(folder, t)),
        });
        for c in children(bone) {
            self.hang(c, at, size, folder, made);
        }
    }

    /// Whether these are the bones the game draws, by their names and where they rest.
    pub fn is(&self, bones: &mut dyn Iterator<Item = (&str, PartPose)>) -> bool {
        let mut left = self.bones.iter().filter(|b| b.name.starts_with(PACKED)).count();
        for (name, rest) in bones.filter(|b| b.0.starts_with(PACKED)) {
            let Some(bone) = self.index.get(name).map(|i| &self.bones[*i]) else {
                return false;
            };
            let rest = Placed::of(&rest);
            let off = len(sub(rest.pose.p, bone.rest.pose.p));
            let turned = len(rest.pose.q.conj().then_local(bone.rest.pose.q).to_vec());
            if off > SAME || turned > SAME {
                return false;
            }
            left = left.saturating_sub(1);
        }
        left == 0
    }
    /// Where each bone is in its parent, from what the game tells of this frame.
    pub fn take(&self, bones: &mut dyn Iterator<Item = (&str, PartPose)>, out: &mut Vec<Placed>) {
        out.clear();
        out.extend(self.bones.iter().map(|b| b.rest));
        for (name, pose) in bones {
            if let Some(i) = self.index.get(name) {
                out[*i] = Placed::of(&pose);
            }
        }
    }
    pub fn resting(&self) -> Vec<Placed> {
        self.bones.iter().map(|b| b.rest).collect()
    }
    pub fn find(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }
    /// Where bone `i` is in the model's frame.
    pub fn place(&self, i: usize, now: &[Placed]) -> Placed {
        let own = now.get(i).copied().unwrap_or(self.bones[i].rest);
        match self.bones[i].parent {
            Some(p) => self.place(p, now).then(&own),
            None => own,
        }
    }
    /// The bone itself and all it hangs on, upwards.
    pub fn up(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(i), |i| self.bones[*i].parent)
    }
    pub fn texture_of(&self, i: usize) -> Option<&str> {
        self.up(i).find_map(|b| self.bones[b].texture.as_deref()).or(self.texture.as_deref())
    }
    pub fn under(&self, i: usize, any: &[usize]) -> bool {
        self.up(i).any(|b| any.contains(&b))
    }
}

/// What a part of a body is in a pack's model.
#[derive(Clone, Debug)]
pub struct Slot {
    pub bone: usize,
    /// From the part's own frame into the bone's.
    pub to: Pose,
    /// Boxes of the part, a snout or a nose, that the bone doesn't have: they hang on it apart.
    pub missing: Vec<usize>,
}
/// A box of a pack's model as it is drawn when the bones around it are hidden.
#[derive(Clone, Debug)]
pub struct Extra {
    pub bone: usize,
    pub sides: Vec<Side>,
    /// The part this box is, if it is one's.
    pub is: Option<usize>,
    /// The part it hangs on, and where its middle rests in that one's frame.
    pub on: Option<(usize, V3)>,
    /// It is about as big as that part, as a hat or a coat is.
    pub coat: bool,
}
#[derive(Clone, Debug)]
pub struct Fit {
    pub slots: Vec<Option<Slot>>,
    pub skin: Skin,
    pub extras: Vec<Extra>,
}

/// How much a part's box may differ from the pack's, in texels.
const SLACK: f64 = 1.05;

impl Model {
    /// Matches the parts of a body to bones. Those of `plain`, the game's own model, give a part
    /// its texture that none was found for.
    pub fn fit(&self, defs: &[PartDef], plain: Option<&Skin>) -> Fit {
        let now = self.resting();
        // Every box that could be a part: how badly it fits, the part, the bone, and its box.
        let mut all: Vec<(f64, usize, usize, usize, Pose)> = Vec::new();
        for (pi, def) in defs.iter().enumerate() {
            let rest = def.rest();
            for (bi, bone) in self.bones.iter().enumerate().filter(|b| !b.1.boxes.is_empty()) {
                let Some(known) = self.names(bi, def, defs) else { continue };
                let q = self.place(bi, &now).pose;
                // As it rests; or, where a pack parks its bones until they move, as it was made:
                // along the model's axes or along the part's.
                let ways = [rest.q.conj().then_local(q.q), rest.q.conj(), Quat::IDENTITY];
                for (k, cube) in bone.boxes.iter().enumerate() {
                    for (w, turn) in ways.iter().enumerate() {
                        let Some(off) = shifted(cube, *turn, def) else { continue };
                        // The bone's place in the part's frame is such that the boxes meet.
                        let from = Pose { p: mul(off, -1.0), q: *turn };
                        let far = len(sub(rest.apply(from.p), q.p)).min(24.0);
                        let bad = known + far * 0.5 + w as f64 * 4.0 + k as f64 * 0.1;
                        let to = Pose { p: from.unapply([0.0; 3]), q: turn.conj() };
                        all.push((bad, pi, bi, k, to));
                    }
                }
            }
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut slots: Vec<Option<Slot>> = vec![None; defs.len()];
        let mut whose: HashMap<(usize, usize), usize> = HashMap::new();
        for (_, pi, bi, k, to) in all {
            if slots[pi].is_none() && !slots.iter().flatten().any(|s| s.bone == bi) {
                slots[pi] = Some(Slot { bone: bi, to, missing: Vec::new() });
                whose.insert((bi, k), pi);
            }
        }
        let mut skins = Vec::new();
        for (pi, def) in defs.iter().enumerate() {
            let Some(slot) = &mut slots[pi] else {
                skins.push(plain.map_or(vec![None; def.boxes.len()], |p| p.of(pi)));
                continue;
            };
            let boxes = &self.bones[slot.bone].boxes;
            let mut own = Vec::new();
            for (n, b) in def.boxes.iter().enumerate() {
                let fits = |k: &usize| {
                    let (min, max) = boxes[*k].span(|v| slot.to.unapply(v));
                    let slack = if n == 0 { SLACK } else { 0.3 };
                    (0..3).all(|a| {
                        let (lo, hi) = (f64::from(b.min[a]), f64::from(b.min[a]) + f64::from(b.size[a]));
                        (min[a] - lo).abs() <= slack && (max[a] - hi).abs() <= slack
                    })
                };
                let free = |k: &usize| whose.get(&(slot.bone, *k)).is_none_or(|w| *w == pi);
                let found = (0..boxes.len()).filter(free).find(fits);
                if let Some(k) = found {
                    whose.insert((slot.bone, k), pi);
                } else {
                    slot.missing.push(n);
                }
                let plain = || plain.and_then(|p| p.of(pi).into_iter().nth(n).flatten());
                let skin = found.and_then(|k| BoxSkin::of(&boxes[k], |v| slot.to.unapply(v)));
                // Sides a pack leaves out, and boxes, look as the game has them.
                own.push(match skin {
                    Some(s) => Some(s.filled(plain)),
                    None => plain(),
                });
            }
            skins.push(own);
        }
        let extras = self.extras(defs, &slots, &whose, &now);
        Fit { slots, skin: Skin::new(skins), extras }
    }

    /// Where bone `i` rests, seen from the root: a model is scaled as a whole at its root, and a body's
    /// own boxes aren't.
    fn rest_in_root(&self, i: usize) -> Placed {
        match self.bones[i].parent {
            None => Placed::rigid(Pose { p: [0.0; 3], q: Quat::IDENTITY }),
            Some(p) => self.rest_in_root(p).then(&self.bones[i].rest),
        }
    }
    /// What each part of a body hangs on whose boxes are only near the model's: the bone of its name, or
    /// else the one whose boxes its middle is in or nearest to.
    pub fn near(&self, defs: &[PartDef]) -> Vec<Option<Slot>> {
        let bone = |def: &PartDef| {
            if let Some(i) = self.find(def.name) {
                return Some(i);
            }
            let b = &def.boxes[0];
            let mid = def.rest().apply(std::array::from_fn(|a| f64::from(b.min[a]) + f64::from(b.size[a]) * 0.5));
            let far = |i: usize| {
                let at = self.rest_in_root(i);
                let all = self.bones[i].boxes.iter().map(|c| {
                    let (lo, hi) = c.span(|v| at.apply(v));
                    let off: V3 = std::array::from_fn(|a| (lo[a] - mid[a]).max(mid[a] - hi[a]).max(0.0));
                    len(off)
                });
                all.fold(f64::INFINITY, f64::min)
            };
            let best = (0..self.bones.len()).filter(|i| !self.bones[*i].boxes.is_empty()).map(|i| (far(i), i)).min_by(|a, b| a.0.total_cmp(&b.0));
            best.filter(|b| b.0 < 12.0).map(|b| b.1)
        };
        defs.iter()
            .map(|def| {
                let bone = bone(def)?;
                let (at, rest) = (self.rest_in_root(bone).pose, def.rest());
                let to = Pose { p: at.unapply(rest.p), q: at.q.conj().then_local(rest.q) };
                Some(Slot { bone, to, missing: Vec::new() })
            })
            .collect()
    }
    /// How far off `from`, towards `way`, the surface of what moves with a part is, as it rests: both in
    /// the part's frame. None where the model has nothing within `reach` of it.
    pub fn surface(&self, slot: &Slot, from: V3, way: V3, reach: f64) -> Option<f64> {
        let host = self.rest_in_root(slot.bone).pose;
        let mut best: Option<f64> = None;
        for (i, bone) in self.bones.iter().enumerate().filter(|b| self.under(b.0, &[slot.bone])) {
            let here = self.rest_in_root(i).pose;
            // From the part's frame into this bone's.
            let point = |v: V3| here.unapply(host.apply(slot.to.apply(v)));
            let (o, d) = (point(from), sub(point(crate::math::add(from, way)), point(from)));
            for c in &bone.boxes {
                let start = sub(o, mul(d, reach));
                let Some((near, far)) = crate::math::ray_box(start, d, c.lo, c.hi) else { continue };
                // Flat ones, such as a bee's wings, count too.
                let at = far.max(near) - reach;
                if at.abs() <= reach {
                    best = Some(best.map_or(at, |b| b.max(at)));
                }
            }
        }
        best
    }

    /// Whether a bone can be `def` by what it and those it hangs on are called: how unlikely it
    /// is, or none when it is another part.
    fn names(&self, bone: usize, def: &PartDef, defs: &[PartDef]) -> Option<f64> {
        for b in self.up(bone) {
            let (id, own) = (self.bones[b].id.as_str(), self.bones[b].name.as_str());
            for name in [id, plain_name(id), own, plain_name(own)].iter().filter(|n| !n.is_empty()) {
                if *name == def.name {
                    return Some(0.0);
                }
                if defs.iter().any(|d| d.name == *name) {
                    return None;
                }
                let side = |d: &PartDef| match d.role {
                    Role::Arm(right) | Role::Leg(right) => Some(right),
                    _ => None,
                };
                // "left_something" is no right leg.
                let wrong = match side(def) {
                    Some(true) => name.contains("left"),
                    Some(false) => name.contains("right"),
                    None => false,
                };
                if wrong {
                    return None;
                }
            }
        }
        Some(12.0)
    }

    fn extras(&self, defs: &[PartDef], slots: &[Option<Slot>], whose: &HashMap<(usize, usize), usize>, now: &[Placed]) -> Vec<Extra> {
        let mut out = Vec::new();
        // Where the parts that rest as the game's do are, for what hangs on another bone than the one it
        // is at: a pack may hang the vines of a whole golem on its trunk.
        let known: Vec<Option<Placed>> = slots
            .iter()
            .zip(defs)
            .map(|(s, def)| {
                let s = s.as_ref()?;
                let at = self.place(s.bone, now).then(&Placed::rigid(s.to));
                (len(sub(at.pose.p, def.rest().p)) < 1.5).then_some(at)
            })
            .collect();
        let off = |pi: usize, at: V3| {
            let b = &defs[pi].boxes[0];
            let far = |a: usize| (f64::from(b.min[a]) - at[a]).max(at[a] - f64::from(b.min[a]) - f64::from(b.size[a])).max(0.0);
            len([far(0), far(1), far(2)])
        };
        for (bi, bone) in self.bones.iter().enumerate() {
            let on = self.up(bi).find_map(|b| slots.iter().position(|s| s.as_ref().is_some_and(|s| s.bone == b)));
            for (k, cube) in bone.boxes.iter().enumerate().filter(|b| !b.1.sides.is_empty()) {
                let on = on.and_then(|pi| {
                    let slot = slots[pi].as_ref()?;
                    let (host, here) = (self.place(slot.bone, now), self.place(bi, now));
                    let into = |v: V3| slot.to.unapply(host.pose.unapply(here.apply(v)));
                    let (min, max) = cube.span(into);
                    let size = defs[pi].boxes[0].size;
                    let coat = (0..3).all(|a| max[a] - min[a] >= f64::from(size[a]) * 0.7);
                    Some((pi, mul(add(min, max), 0.5), coat))
                });
                let here = self.place(bi, now);
                let (min, max) = cube.span(|v| here.apply(v));
                let middle = mul(add(min, max), 0.5);
                let nearest = || {
                    let all = known.iter().enumerate().filter_map(|(pi, at)| {
                        let at = at.as_ref()?.pose.unapply(middle);
                        Some((off(pi, at), pi, at))
                    });
                    all.min_by(|a, b| a.0.total_cmp(&b.0))
                };
                let on = match on {
                    Some((pi, at, false)) if known[pi].is_some() && off(pi, at) > 2.0 => {
                        let near = nearest().filter(|n| n.0 + 1.0 < off(pi, at));
                        near.map_or(on, |(_, pi, at)| Some((pi, at, false)))
                    }
                    None => nearest().filter(|n| n.0 < 3.0).map(|(_, pi, at)| (pi, at, false)),
                    on => on,
                };
                out.push(Extra {
                    bone: bi,
                    sides: cube.sides.clone(),
                    is: whose.get(&(bi, k)).copied(),
                    on: on.map(|(pi, mid, _)| (pi, mid)),
                    coat: on.is_some_and(|o| o.2),
                });
            }
        }
        out
    }
}

/// How far a box, turned by `turn`, is from the first of a part, if it has its shape.
fn shifted(cube: &Cube, turn: Quat, def: &PartDef) -> Option<V3> {
    let (min, max) = cube.span(|v| turn.rotate(v));
    let b = &def.boxes[0];
    let fits = (0..3).all(|a| (max[a] - min[a] - f64::from(b.size[a])).abs() <= SLACK);
    fits.then(|| std::array::from_fn(|a| (min[a] + max[a]) * 0.5 - f64::from(b.min[a]) - f64::from(b.size[a]) * 0.5))
}

/// A box of a pack's file.
fn cube(b: &Value, flips: V3, mirror: &str, size: [f64; 2]) -> Option<Cube> {
    let c = numbers::<6>(b.get("coordinates"))?;
    let all = number(b.get("sizeAdd")).unwrap_or(0.0);
    let mut grow = numbers::<3>(b.get("sizesAdd")).unwrap_or([all; 3]);
    for (g, key) in grow.iter_mut().zip(["sizeAddX", "sizeAddY", "sizeAddZ"]) {
        *g = number(b.get(key)).unwrap_or(*g);
    }
    let long = [c[3], c[4], c[5]];
    let low: V3 = std::array::from_fn(|a| if flips[a] < 0.0 { -(c[a] + long[a]) } else { c[a] });
    let lo: V3 = std::array::from_fn(|a| low[a] - grow[a]);
    let hi: V3 = std::array::from_fn(|a| low[a] + long[a] + grow[a]);
    // Each side by its axis, whether it is the high one, and its rectangle on the texture.
    let rects: [Option<[f64; 4]>; 6] = match numbers::<2>(b.get("textureOffset")) {
        Some([u, v]) => {
            // The game's own way of unfolding a box.
            let [w, h, d] = long;
            let side = |x: f64, wide: f64| [u + x, v + d, u + x + wide, v + d + h];
            [
                Some(side(0.0, d)),
                Some(side(d + w, d)),
                Some([u + d, v, u + d + w, v + d]),
                Some([u + d + w, v + d, u + d + 2.0 * w, v]),
                Some(side(d, w)),
                Some(side(2.0 * d + w, w)),
            ]
        }
        None => ["West", "East", "Up", "Down", "North", "South"].map(|n| {
            let old = match n {
                "West" => "uvLeft",
                "East" => "uvRight",
                "North" => "uvFront",
                "South" => "uvBack",
                _ => "",
            };
            let rect = b.get(&format!("uv{n}")).or_else(|| b.get(old));
            numbers::<4>(rect).filter(|r| r[0] != r[2] || r[1] != r[3])
        }),
    };
    let boxed = b.get("textureOffset").is_some();
    let (mirror_u, mirror_v) = (boxed && mirror.contains('u'), boxed && mirror.contains('v'));
    let mut out = Vec::new();
    for f in 0..6 {
        // A mirrored box shows the other side's picture, turned about.
        let from = if mirror_u && f < 2 { 1 - f } else { f };
        let Some(mut r) = rects[from] else { continue };
        if mirror_u {
            r.swap(0, 2);
        }
        if mirror_v {
            r.swap(1, 3);
        }
        let (axis, high) = (f / 2, f % 2 == 1);
        // Which corners are at the picture's left and top, as one looks at the side from outside.
        // Up is a low y.
        let corner = |left: bool, top: bool| -> V3 {
            let pick = |a: usize, high: bool| if high { hi[a] } else { lo[a] };
            match axis {
                0 => [pick(0, high), pick(1, !top), pick(2, left != high)],
                1 => [pick(0, !left), pick(1, high), pick(2, top != high)],
                _ => [pick(0, left == high), pick(1, !top), pick(2, high)],
            }
        };
        let uv = |left: bool, top: bool| {
            let (u, v) = (if left { r[0] } else { r[2] }, if top { r[1] } else { r[3] });
            [(u / size[0]) as f32, (v / size[1]) as f32]
        };
        let around = [(true, true), (true, false), (false, false), (false, true)];
        let side = Side {
            at: around.map(|(l, t)| corner(l, t)),
            uv: around.map(|(l, t)| uv(l, t)),
        };
        if side.at.iter().flatten().all(|v| v.is_finite()) && side.uv.iter().flatten().all(|v| v.is_finite()) {
            out.push(side);
        }
    }
    let whole = lo.iter().chain(&hi).all(|v| v.is_finite());
    whole.then_some(Cube { lo, hi, sides: out })
}
/// Some faces as the game draws them.
pub fn drawn(sides: &[Side]) -> ModelPart {
    let polygon = |s: &Side| {
        let n = crate::math::cross(sub(s.at[1], s.at[0]), sub(s.at[2], s.at[1]));
        let n = crate::math::norm_or(n, [0.0, 1.0, 0.0]).map(|v| v as f32);
        let corner = |i: usize| ModelVertex::new(s.at[i].map(|v| v as f32), s.uv[i][0], s.uv[i][1]);
        ModelPolygon::new(std::array::from_fn(corner), n)
    };
    ModelPart::new(sides.iter().map(polygon).collect(), Vec::new(), PartPose::ZERO)
}

/// The names of the files a creature's model may be in.
pub fn files(kind: &str) -> Vec<String> {
    let name = kind.trim_start_matches("minecraft:");
    let mut out = vec![name.to_owned()];
    match name {
        "player" => out.push("player_slim".into()),
        "zombified_piglin" => out.push("zombie_pigman".into()),
        _ => {}
    }
    out
}
fn is_limb(name: &str) -> bool {
    matches!(name, "head" | "hat" | "body" | "arms") || name.ends_with("_arm") || name.ends_with("_leg")
}
/// A bone's name without the number a pack tells its own by: `left_arm2`.
fn plain_name(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('_')
}
/// The game's name for what the packs' format calls a part.
fn own_name(kind: &str, part: &str) -> String {
    let kind = kind.trim_start_matches("minecraft:");
    let number = part.strip_prefix("leg").and_then(|n| n.parse::<usize>().ok());
    let spider = kind.ends_with("spider");
    let name = match (part, number) {
        (_, Some(n @ 1..=8)) if spider => {
            let row = ["hind", "middle_hind", "middle_front", "front"][(n - 1) / 2];
            return format!("{}_{row}_leg", if n % 2 == 1 { "right" } else { "left" });
        }
        (_, Some(n @ 1..=4)) => ["right_hind_leg", "left_hind_leg", "right_front_leg", "left_front_leg"][n - 1],
        ("neck", _) if spider => "body0",
        ("body", _) if spider => "body1",
        ("headwear", _) => "hat",
        ("headwear2", _) => "hat_rim",
        ("bodywear", _) => "jacket",
        ("bill", _) => "beak",
        ("chin", _) => "red_thing",
        ("back_left_leg", _) => "left_hind_leg",
        ("back_right_leg", _) => "right_hind_leg",
        ("front_left_leg", _) => "left_front_leg",
        ("front_right_leg", _) => "right_front_leg",
        ("neck", _) if kind.contains("horse") || matches!(kind, "donkey" | "mule") => "head_parts",
        _ => part,
    };
    name.to_owned()
}

// --- The file ---------------------------------------------------------------------------------

/// A file named in one in `folder`, from the pack's `assets/minecraft`.
fn path(folder: &str, name: &str) -> String {
    let name = name.trim_start_matches("minecraft:");
    if let Some(rest) = name.strip_prefix("~/") {
        return format!("optifine/{rest}");
    }
    if ["textures/", "optifine/", "emf/"].iter().any(|d| name.starts_with(d)) {
        return name.to_owned();
    }
    format!("{folder}/{}", name.trim_start_matches("./"))
}
/// What the game calls a pack's texture.
fn sprite(folder: &str, name: &str) -> Option<String> {
    let path = path(folder, name);
    let path = path.strip_suffix(".png").unwrap_or(&path);
    if path.is_empty() || path.contains("..") {
        return None;
    }
    Some(path.strip_prefix("textures/").map_or_else(|| format!("minecraft:{path}"), str::to_owned))
}
fn word<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    match v.get(key)? {
        Value::Text(t) => Some(t),
        _ => None,
    }
}
fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => Some(*n),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}
fn list(v: Option<&Value>) -> impl Iterator<Item = &Value> {
    let all: &[Value] = match v {
        Some(Value::List(l)) => l,
        _ => &[],
    };
    all.iter().filter(|v| matches!(v, Value::Map(_)))
}
fn numbers<const N: usize>(v: Option<&Value>) -> Option<[f64; N]> {
    match v? {
        Value::List(l) if l.len() >= N => Some(std::array::from_fn(|i| number(l.get(i)).unwrap_or(0.0))),
        _ => None,
    }
}
fn children(bone: &Value) -> impl Iterator<Item = &Value> {
    let one = bone.get("submodel").filter(|v| matches!(v, Value::Map(_)));
    one.into_iter().chain(list(bone.get("submodels")))
}
/// Gives `over` what `under` says and it doesn't.
fn lay_under(over: &mut Value, under: Option<&Value>) {
    if let (Value::Map(over), Some(Value::Map(under))) = (over, under) {
        for (k, v) in under {
            if !over.iter().any(|(o, _)| o == k) {
                over.push((k.clone(), v.clone()));
            }
        }
    }
}

#[cfg(test)]
pub mod tests;
