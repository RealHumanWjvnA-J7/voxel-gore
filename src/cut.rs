//! Hits on a body that already lies: they carve its pieces where these are now, and cut them
//! into smaller ones.
//!
//! A living body is carved at rest, in its model's frame. A dead one's pieces each lie their own
//! way, so here the wound's shape stays in the world and every piece is held against it.
use crate::carve::{Fragment, Shape, Spill};
use crate::damage::{Class, Wound};
use crate::math::{Rng, V3, add, dot, len, mul, norm_or, ray_box, sub};
use crate::ragdoll::{Assembly, Joint, MAX_PIECES, Ragdoll, Stand, distance};
use crate::voxel::{Bits, Layout, pieces, texels};

/// A body as it lies.
#[derive(Clone, Copy)]
pub struct Body<'a> {
    pub layout: &'a Layout,
    pub stand: &'a Stand,
    pub parts: &'a Assembly,
    pub doll: &'a Ragdoll,
}
/// Texels from a joint within which a piece still hangs on it.
const HOLDS: f64 = 2.6;

impl Body<'_> {
    fn texel(&self) -> f64 {
        self.stand.scale / 16.0
    }
    /// Every voxel of piece `i`, and where it is now.
    fn voxels(&self, i: usize) -> impl Iterator<Item = (usize, V3)> + '_ {
        let f = &self.parts.pieces[i];
        let b = &self.doll.bodies[i];
        let p = &self.layout.parts[usize::from(f.part)];
        let texel = self.texel();
        f.keep.ones().map(move |v| {
            let at = p.centre(v, self.layout.vs);
            (v, b.pose.apply(mul(sub(at, b.com), texel)))
        })
    }
    /// The first voxel along a line of length `reach`: how far it is, and where.
    pub fn meet(&self, from: V3, dir: V3, reach: f64) -> Option<(f64, V3)> {
        let near = self.texel() * 0.8 * texels(self.layout.vs);
        let mut best: Option<(f64, V3)> = None;
        for (i, b) in self.doll.bodies.iter().enumerate() {
            let (lo, hi) = self.doll.hull(i);
            let (o, d) = (b.pose.unapply(from), b.pose.q.unrotate(dir));
            let far = best.map_or(reach, |b| b.0);
            if ray_box(o, d, lo, hi).is_none_or(|t| t.0 > far) {
                continue;
            }
            for (_, at) in self.voxels(i) {
                let v = sub(at, from);
                let along = dot(v, dir);
                let first = best.is_none_or(|b| along < b.0);
                if (0.0..=reach).contains(&along) && first && len(sub(v, mul(dir, along))) <= near {
                    best = Some((along, at));
                }
            }
        }
        best
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Blow {
    pub wound: Wound,
    pub from: V3,
    pub dir: V3,
    pub reach: f64,
    pub ratio: f64,
    pub seed: u64,
    /// Limbs may come off.
    pub dismember: bool,
}
pub struct Cut {
    /// Where it struck, from the body's origin.
    pub at: V3,
    pub parts: Assembly,
    pub spill: Spill,
    /// Which of the old pieces each new one was part of.
    pub from: Vec<usize>,
}

/// Cuts a lying body. None when the blow misses it or takes nothing.
pub fn cut(body: &Body<'_>, blow: &Blow) -> Option<Cut> {
    let (_, at) = body.meet(blow.from, blow.dir, blow.reach)?;
    let mut rng = Rng(blow.seed);
    let r = blow.ratio.clamp(0.0, 1.5);
    let (shape, bruise) = Shape::of(&blow.wound, r, blow.dir, &mut rng)?;
    let mut spots = vec![at];
    if blow.wound.class == Class::Blast {
        for _ in 0..(3.0 + 6.0 * r) as usize {
            let aside = add(at, mul(rng.dir(), 0.6));
            let dir = norm_or(sub(aside, blow.from), blow.dir);
            spots.extend(body.meet(blow.from, dir, blow.reach + 1.5).map(|m| m.1));
        }
    }
    let texel = body.texel();
    let old = &body.parts.pieces;
    let mut new: Vec<(usize, Fragment)> = Vec::new();
    let mut touched = false;
    let mut spill = Spill::default();
    for (i, f) in old.iter().enumerate() {
        let (mut keep, mut hurt) = (f.keep.clone(), f.hurt.clone());
        let mut lost = false;
        for (v, p) in body.voxels(i) {
            for spot in &spots {
                let off = mul(sub(p, *spot), 1.0 / texel);
                let first = blow.wound.class != Class::Blunt && len(off) < 0.7;
                if shape.takes(off, blow.dir) || first {
                    keep.set(v, false);
                    spill.add(body.layout, usize::from(f.part), v);
                    hurt.set(v, false);
                    lost = true;
                    break;
                }
                if len(off) <= bruise && !hurt.get(v) {
                    hurt.set(v, true);
                    touched = true;
                }
            }
        }
        touched |= lost;
        if !lost {
            let part = f.part;
            new.push((i, Fragment { part, keep, hurt }));
            continue;
        }
        let p = &body.layout.parts[usize::from(f.part)];
        let mut gone = Bits::new(p.len());
        (0..p.len())
            .filter(|&v| !keep.get(v))
            .for_each(|v| gone.set(v, true));
        for keep in pieces(p, &gone, body.layout.vs) {
            if keep.count() < body.layout.chunk_min() {
                continue;
            }
            let mut marks = Bits::new(p.len());
            keep.ones()
                .filter(|&v| hurt.get(v))
                .for_each(|v| marks.set(v, true));
            let part = f.part;
            new.push((
                i,
                Fragment {
                    part,
                    keep,
                    hurt: marks,
                },
            ));
        }
    }
    if !touched {
        return None;
    }
    // The smallest go when there are more than a body may have.
    if new.len() > MAX_PIECES {
        new.sort_by_key(|(_, f)| std::cmp::Reverse(f.keep.count()));
        new.truncate(MAX_PIECES);
    }
    let tears = blow.wound.class == Class::Blast && blow.dismember;
    let mut joints: Vec<Joint> = Vec::new();
    for j in &body.parts.joints {
        // A joint goes with whichever pieces of its two are left around it.
        let end = |old: u8| {
            new.iter()
                .enumerate()
                .filter(|(_, (from, _))| *from == usize::from(old))
                .map(|(n, (from, f))| {
                    let now = distance(body.layout, f, j.at.map(f64::from));
                    let was = distance(body.layout, &body.parts.pieces[*from], j.at.map(f64::from));
                    (n, now - was)
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, far)| *far < HOLDS)
        };
        let torn = tears && rng.unit() < 0.25 + 0.6 * r;
        if let (Some((a, _)), Some((b, _)), false) = (end(j.a), end(j.b), torn) {
            joints.push(Joint {
                a: a as u8,
                b: b as u8,
                ..*j
            });
        }
    }
    let (from, pieces) = new.into_iter().unzip();
    Some(Cut {
        at,
        parts: Assembly { pieces, joints },
        spill,
        from,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::round;
    use crate::model::species_index;
    use crate::ragdoll::assemble;
    use crate::voxel::BodyState;

    const STAND: Stand = Stand {
        yaw: 40.0,
        scale: 1.0,
        vel: [0.0; 3],
    };
    fn lying(kind: &str) -> (&'static Layout, Assembly, Ragdoll) {
        let layout = Layout::of(species_index(kind).unwrap(), 1);
        let parts = assemble(layout, &BodyState::whole(layout), true);
        let mut doll = Ragdoll::new(layout, &parts, &STAND);
        doll.strike([0.0, 1.0, 0.0], [2.0, 0.0, 1.0], 0.0);
        let floor = [[-20.0, -1.0, -20.0, 20.0, 0.0, 20.0]];
        for _ in 0..200 {
            doll.tick(&floor, |_| false);
        }
        (layout, parts, doll)
    }
    /// Straight down on the piece of part `part`.
    fn down(doll: &Ragdoll, parts: &Assembly, part: u8, wound: Wound, ratio: f64) -> Blow {
        let i = parts.pieces.iter().position(|f| f.part == part).unwrap();
        Blow {
            wound,
            from: add(doll.bodies[i].pose.p, [0.0, 3.0, 0.0]),
            dir: [0.0, -1.0, 0.0],
            reach: 5.0,
            ratio,
            seed: 7,
            dismember: true,
        }
    }
    #[test]
    fn a_hand_keeps_hold_of_a_body_that_is_cut() {
        let (l, parts, mut doll) = lying("minecraft:zombie");
        let part = parts.pieces[2].part;
        doll.grip(doll.bodies[2].pose.p);
        let blow = down(&doll, &parts, part, round(40.0), 1.0);
        let out = cut(&body(l, &parts, &doll), &blow).unwrap();
        let new = doll.recut(l, &out.parts, &STAND, &out.from);
        let hold = new.hold.unwrap();
        assert_eq!(out.from[hold.piece], 2);
        let slid = len(sub(new.held_at().unwrap(), doll.held_at().unwrap()));
        assert!(slid < 0.3, "{slid}");
    }
    fn count(a: &Assembly) -> usize {
        a.pieces.iter().map(|f| f.keep.count()).sum()
    }
    fn body<'a>(l: &'a Layout, parts: &'a Assembly, doll: &'a Ragdoll) -> Body<'a> {
        Body {
            layout: l,
            stand: &STAND,
            parts,
            doll,
        }
    }

    #[test]
    fn a_round_makes_a_hole_and_moves_nothing() {
        let (l, parts, doll) = lying("minecraft:zombie");
        let b = body(l, &parts, &doll);
        let out = cut(&b, &down(&doll, &parts, 0, round(6.0), 0.3)).unwrap();
        assert!(count(&out.parts) < count(&parts));
        assert!(out.parts.pieces.len() >= parts.pieces.len());
        let new = doll.recut(l, &out.parts, &STAND, &out.from);
        // Every voxel left is where it was.
        for (n, &old) in out.from.iter().enumerate() {
            let now = Body {
                parts: &out.parts,
                doll: &new,
                ..b
            };
            let was: std::collections::HashMap<usize, V3> = b.voxels(old).collect();
            for (v, at) in now.voxels(n) {
                assert!(len(sub(at, was[&v])) < 1e-6);
            }
        }
    }
    #[test]
    fn hacking_at_a_leg_takes_it_off() {
        let (l, mut parts, mut doll) = lying("minecraft:cow");
        let leg = parts.pieces.iter().find(|f| f.part > 1).unwrap().part;
        let joints = parts.joints.len();
        for seed in 0..12 {
            let mut blow = down(&doll, &parts, leg, Wound::new(Class::Blade), 0.45);
            blow.seed = seed;
            if let Some(c) = cut(&body(l, &parts, &doll), &blow) {
                doll = doll.recut(l, &c.parts, &STAND, &c.from);
                parts = c.parts;
            }
        }
        assert!(parts.joints.len() < joints, "{} joints", parts.joints.len());
        assert!(parts.pieces.len() <= MAX_PIECES);
    }
    #[test]
    fn a_blast_leaves_it_in_pieces() {
        let (l, parts, doll) = lying("minecraft:zombie");
        let blow = down(&doll, &parts, 0, Wound::new(Class::Blast), 1.0);
        let out = cut(&body(l, &parts, &doll), &blow).unwrap();
        assert!(count(&out.parts) * 10 < count(&parts) * 9);
        assert!(out.parts.joints.len() * 2 < parts.joints.len());
    }
    #[test]
    fn a_miss_is_a_miss() {
        let (l, parts, doll) = lying("minecraft:pig");
        let mut blow = down(&doll, &parts, 0, round(6.0), 0.3);
        blow.from[0] += 6.0;
        assert!(cut(&body(l, &parts, &doll), &blow).is_none());
        blow.from[0] -= 6.0;
        blow.reach = 1.0;
        assert!(cut(&body(l, &parts, &doll), &blow).is_none());
    }
    #[test]
    fn a_body_can_be_cut_to_nothing() {
        let (l, mut parts, mut doll) = lying("minecraft:chicken");
        let mut rng = Rng(5);
        for seed in 0..400 {
            let Some(b) = doll.bodies.first() else { break };
            let blow = Blow {
                wound: Wound::new(Class::Blast),
                from: add(b.pose.p, mul(rng.dir(), 2.0)),
                dir: [0.0; 3],
                reach: 4.0,
                ratio: 1.0,
                seed,
                dismember: true,
            };
            let dir = norm_or(sub(b.pose.p, blow.from), [0.0, -1.0, 0.0]);
            if let Some(c) = cut(&body(l, &parts, &doll), &Blow { dir, ..blow }) {
                doll = doll.recut(l, &c.parts, &STAND, &c.from);
                parts = c.parts;
            }
        }
        assert!(count(&parts) < 60, "{} left", count(&parts));
    }
}
