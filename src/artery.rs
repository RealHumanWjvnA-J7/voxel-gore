//! Cut arteries: what sprays from a stump in the beat of a heart that runs dry.
use crate::carve::{Fragment, centre_of};
use crate::math::{Rng, V3, len, mul, norm_or, sub};
use crate::model::Role;
use crate::voxel::{BodyState, Layout, PartLayout};

/// Where a wound opens: in its part's frame, in texels, and the way out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouth {
    /// The piece it is on; on a living body the part.
    pub piece: usize,
    pub at: V3,
    pub out: V3,
}

/// What is left of it in a tick, and the least that still sprays: about ten seconds.
const EBBS: f64 = 0.986;
const DRY: f64 = 0.07;
/// Ticks between two beats at first. They come half as often at the end.
const BEAT: f64 = 9.0;

#[derive(Clone, Copy, Debug)]
pub struct Artery {
    pub mouth: Mouth,
    /// How strong it still is, from 1 down.
    left: f64,
    clock: f64,
}
impl Artery {
    pub fn new(mouth: Mouth, strength: f64) -> Self {
        Self { mouth, left: strength, clock: 0.0 }
    }
    pub fn dry(&self) -> bool {
        self.left < DRY
    }
    /// One tick: how many drops, and how fast. `much` multiplies the drops.
    pub fn spurt(&mut self, much: f64, rng: &mut Rng) -> (usize, f64) {
        self.left *= EBBS;
        if self.dry() {
            return (0, 0.0);
        }
        self.clock += 1.0 / (BEAT * (2.0 - self.left.min(1.0)));
        // The heart pushes for less than half of a beat; between two it only runs.
        let at = self.clock.fract() / 0.4;
        let push = if at < 1.0 { (at * std::f64::consts::PI).sin() } else { 0.0 };
        let count = self.left * (0.5 + 4.5 * push) * much + rng.unit();
        (count as usize, 0.05 + 0.3 * self.left * push)
    }
}

/// The middle of what is left of a limb at slice `s`, and the way off it, in its own frame.
fn end_of(p: &PartLayout, s: usize, vs: u8) -> (V3, V3) {
    let def = &p.grids[0].def;
    let mut at: V3 = std::array::from_fn(|a| f64::from(def.min[a]) + f64::from(def.size[a]) * 0.5);
    at[p.axis] = p.slice_edge(s, vs);
    let mut out = [0.0; 3];
    out[p.axis] = if p.joint_high { -1.0 } else { 1.0 };
    (at, out)
}
fn cut_off(role: Role) -> bool {
    matches!(role, Role::Arm(_) | Role::Leg(_))
}

/// The stump of each limb a living body lost, by its part.
pub fn living(layout: &Layout, state: &BodyState) -> Vec<Mouth> {
    let parts = layout.parts.iter().zip(&state.parts).enumerate();
    parts
        .filter(|(i, (p, s))| cut_off(p.def.role) && s.hang.is_none() && !state.works(layout, *i))
        .map(|(piece, (p, s))| {
            let left = (0..p.len()).filter(|v| !s.gone.get(*v)).map(|v| p.slice(v) + 1).max();
            let (at, out) = end_of(p, left.unwrap_or(0), layout.vs);
            Mouth { piece, at, out }
        })
        .collect()
}

/// The stumps of a dead body: of limbs cut short, and where a limb or the head is gone whole.
pub fn dead(layout: &Layout, pieces: &[Fragment]) -> Vec<Mouth> {
    let mut all = Vec::new();
    let trunks: Vec<(usize, V3)> = pieces
        .iter()
        .enumerate()
        .filter(|(_, f)| layout.parts[usize::from(f.part)].def.role == Role::Torso)
        .map(|(i, f)| (i, centre_of(layout, f)))
        .collect();
    for (pi, p) in layout.parts.iter().enumerate() {
        let role = p.def.role;
        if !cut_off(role) && role != Role::Head {
            continue;
        }
        let own = pieces.iter().enumerate().filter(|(_, f)| usize::from(f.part) == pi);
        // How far from the joint each piece of it reaches.
        let ends = own.filter_map(|(i, f)| Some((f.keep.ones().map(|v| p.slice(v) + 1).max()?, i)));
        if let Some((end, piece)) = ends.max() {
            if cut_off(role) && end < p.slices() {
                let (at, out) = end_of(p, end, layout.vs);
                all.push(Mouth { piece, at, out });
            }
            continue;
        }
        let rest = p.def.rest();
        let joint = rest.apply([0.0; 3]);
        let near = |t: &&(usize, V3)| len(sub(t.1, joint));
        let Some((piece, _)) = trunks.iter().min_by(|a, b| near(a).total_cmp(&near(b))) else {
            continue;
        };
        let trunk = layout.parts[usize::from(pieces[*piece].part)].def.rest();
        let (_, out) = end_of(p, 0, layout.vs);
        let out = trunk.q.unrotate(rest.q.rotate(out));
        // A little way in, so that it comes out of the trunk and not from beside it.
        let at = sub(trunk.unapply(joint), mul(out, 0.5));
        all.push(Mouth { piece: *piece, at, out: norm_or(out, [0.0, -1.0, 0.0]) });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::species_index;
    use crate::ragdoll::assemble;

    fn body(kind: &str) -> (&'static Layout, BodyState) {
        let layout = Layout::of(species_index(kind).unwrap(), 1);
        (layout, BodyState::whole(layout))
    }
    fn part(layout: &Layout, name: &str) -> usize {
        layout.parts.iter().position(|p| p.def.name == name).unwrap()
    }
    const MOUTH: Mouth = Mouth { piece: 0, at: [0.0; 3], out: [0.0, 1.0, 0.0] };

    #[test]
    fn it_beats_weakens_and_stops() {
        let mut rng = Rng(4);
        let mut a = Artery::new(MOUTH, 1.0);
        let all: Vec<(usize, f64)> = (0..400).map(|_| a.spurt(1.0, &mut rng)).collect();
        assert!(a.dry() && all[250..].iter().all(|s| s.0 == 0));
        let fast = |r: std::ops::Range<usize>| all[r].iter().map(|s| s.1).fold(0.0, f64::max);
        assert!(fast(0..20) > 0.3 && fast(100..130) < 0.15, "{} {}", fast(0..20), fast(100..130));
        // Peaks with lulls between them.
        let peaks = (1..60).filter(|&i| all[i].1 > all[i - 1].1 && all[i].1 >= all[i + 1].1).count();
        assert!((4..=7).contains(&peaks), "{peaks}");
        let drops: usize = all.iter().map(|s| s.0).sum();
        assert!((60..220).contains(&drops), "{drops}");
    }
    #[test]
    fn a_whole_or_scratched_body_has_no_stump() {
        for s in crate::model::SPECIES {
            let (layout, mut state) = body(s.kind);
            assert!(living(layout, &state).is_empty());
            state.parts[0].gone.set(3, true);
            let parts = assemble(layout, &state, true);
            assert!(dead(layout, &parts.pieces).is_empty(), "{}", s.kind);
        }
    }
    #[test]
    fn a_lost_arm_and_a_lost_head_spray_from_where_they_were() {
        let (layout, mut state) = body("minecraft:player");
        let arm = part(layout, "right_arm");
        let p = &layout.parts[arm];
        // Cut through the middle.
        (0..p.len()).filter(|v| p.slice(*v) >= 6).for_each(|v| state.parts[arm].gone.set(v, true));
        let stump = living(layout, &state);
        assert_eq!(stump.len(), 1);
        assert_eq!((stump[0].piece, stump[0].at[1], stump[0].out), (arm, 4.0, [0.0, 1.0, 0.0]));
        let head = part(layout, "head");
        state.lose(layout, head);
        let pieces = assemble(layout, &state, true).pieces;
        let got = dead(layout, &pieces);
        assert_eq!(got.len(), 2);
        let neck = got.iter().find(|m| usize::from(pieces[m.piece].part) == 0).unwrap();
        // Up is less y in a model.
        assert!(neck.out[1] < -0.9 && neck.at[1].abs() < 1.0, "{neck:?}");
    }
}
