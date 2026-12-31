//! Puts a hit on a body: finds the voxel it meets, takes away what the wound's shape covers, and
//! works out what no longer holds.
use crate::damage::{Class, Wound};
use crate::math::{Pose, Rng, V3, add, any_perp, cross, dot, len, mul, norm_or, ray_box, sub};
use crate::model::Role;
use crate::voxel::{Bits, BodyState, Layout, Mat, bone_cut, pieces, texels};

/// A hit in the body's model frame (texels, +y down), its parts at rest.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub wound: Wound,
    pub from: V3,
    pub dir: V3,
    /// The damage over the entity's full health.
    pub ratio: f64,
    pub seed: u64,
    /// The entity dies of it: its trunk and head may come apart.
    pub lethal: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub dismember: bool,
    /// The chance that a limb with its bone cut hangs on, rather than coming off at once.
    pub hang_chance: f64,
    /// The most voxels one hit may take.
    pub max_voxels: usize,
}
/// A piece of one part: these voxels of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub part: u8,
    pub keep: Bits,
    pub hurt: Bits,
}
/// What a blow turned to bits, in voxels: what it took that isn't in a piece of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spill {
    pub flesh: u32,
    pub bone: u32,
    pub brain: u32,
    pub guts: u32,
}
impl Spill {
    /// Adds voxel `i` of part `part`.
    pub fn add(&mut self, layout: &Layout, part: usize, i: usize) {
        let p = &layout.parts[part];
        let n = match (p.mats[i], p.def.role) {
            (Mat::Bone, _) => &mut self.bone,
            (Mat::Organ, Role::Head) => &mut self.brain,
            (Mat::Organ, _) => &mut self.guts,
            _ => &mut self.flesh,
        };
        *n += 1;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub spill: Spill,
    /// Where it struck, in the model frame.
    pub at: V3,
    pub removed: usize,
    /// Pieces that came off, big enough to be things of their own.
    pub off: Vec<Fragment>,
    /// A limb began to hang.
    pub hung: bool,
}

/// The first voxel still there along the ray: its part, and where the ray meets it.
pub fn trace(layout: &Layout, body: &BodyState, from: V3, dir: V3) -> Option<(usize, V3)> {
    trace_voxel(layout, body, from, dir).map(|(part, _, at)| (part, at))
}
/// [`trace`], with the voxel met.
fn trace_voxel(layout: &Layout, body: &BodyState, from: V3, dir: V3) -> Option<(usize, usize, V3)> {
    let mut best: Option<(f64, usize, usize)> = None;
    for (pi, p) in layout.parts.iter().enumerate() {
        let rest = p.def.rest();
        let (o, d) = (rest.unapply(from), rest.q.unrotate(dir));
        for g in &p.grids {
            let min = g.def.min.map(f64::from);
            let max = std::array::from_fn(|a| min[a] + f64::from(g.def.size[a]));
            let Some((near, far)) = ray_box(o, d, min, max) else {
                continue;
            };
            if best.is_some_and(|(t, ..)| t <= near) {
                continue;
            }
            let mut t = near + 0.05;
            while t < far {
                let at = add(o, mul(d, t));
                let c = std::array::from_fn(|a| {
                    let cell = (at[a] - min[a]) / texels(layout.vs);
                    (cell.max(0.0) as usize).min(g.n[a] - 1)
                });
                if !body.parts[pi].gone.get(g.index(c)) {
                    if best.is_none_or(|(b, ..)| t < b) {
                        best = Some((t, pi, g.index(c)));
                    }
                    break;
                }
                t += 0.25;
            }
        }
    }
    best.map(|(t, pi, i)| (pi, i, add(from, mul(dir, t))))
}

/// A ray that does meet the body, for a hit whose own ray passes it by (the box vanilla tests is
/// larger than the body in it) or that has none: towards a voxel still there near the ray, or
/// any with no `dir`. `roles` limits it to some parts, when any of them is left.
pub fn aim(
    layout: &Layout,
    body: &BodyState,
    from: V3,
    dir: Option<V3>,
    seed: u64,
    roles: impl Fn(Role) -> bool,
) -> Option<V3> {
    let mut rng = Rng(seed);
    let mut best: Option<(f64, V3)> = None;
    let limited =
        (0..layout.parts.len()).any(|i| roles(layout.parts[i].def.role) && body.has(layout, i));
    for (pi, p) in layout.parts.iter().enumerate() {
        if limited && !roles(p.def.role) {
            continue;
        }
        let rest = p.def.rest();
        for i in 0..p.len() {
            if body.parts[pi].gone.get(i) || p.mats[i] != Mat::Skin {
                continue;
            }
            let at = rest.apply(p.centre(i, layout.vs));
            let score = match dir {
                Some(d) => {
                    let v = sub(at, from);
                    len(sub(v, mul(d, dot(v, d)))) + rng.unit()
                }
                None => rng.unit(),
            };
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, at));
            }
        }
    }
    best.map(|(_, at)| norm_or(sub(at, from), [0.0, 1.0, 0.0]))
}

/// What a wound takes away and what it bruises, around one point.
pub enum Shape {
    /// A flat cut: `n` across the blade, `side` along its edge.
    Slab {
        n: V3,
        side: V3,
        thick: f64,
        depth: f64,
        half: f64,
    },
    /// A channel that widens from `r0` by `grow` a texel, to at most `r1`.
    Channel {
        r0: f64,
        r1: f64,
        grow: f64,
        depth: f64,
    },
    Ball {
        r: f64,
    },
}
impl Shape {
    /// What `w` takes along `dir` at a hit worth `r` of a full health, and how far it bruises.
    pub fn of(w: &Wound, r: f64, dir: V3, rng: &mut Rng) -> Option<(Self, f64)> {
        Some(match w.class {
            Class::Blade => {
                // The blade comes across, tilted one way or the other.
                let level = norm_or(cross(dir, any_perp(dir)), [1.0, 0.0, 0.0]);
                let up = {
                    let y = [0.0, 1.0, 0.0];
                    norm_or(sub(y, mul(dir, dot(y, dir))), level)
                };
                let (s, c) = (rng.signed() * 0.7).sin_cos();
                let n = add(mul(up, c), mul(cross(dir, up), s));
                let cut = Self::Slab {
                    n,
                    side: cross(dir, n),
                    thick: 0.55 * w.width,
                    depth: (0.8 + 10.0 * r.powf(1.1)) * w.depth,
                    half: 2.0 + 8.0 * r,
                };
                (cut, 0.0)
            }
            Class::Pierce => {
                let hole = Self::Channel {
                    r0: 0.75 * w.width,
                    r1: 0.75 * w.width,
                    grow: 0.0,
                    depth: (1.0 + 12.0 * r) * w.depth,
                };
                (hole, 0.0)
            }
            Class::Ballistic => {
                let r0 = 0.8 * w.width;
                let hole = Self::Channel {
                    r0,
                    r1: r0 * w.exit,
                    grow: r0 * (w.exit - 1.0) / 6.0,
                    depth: 10.0 * w.depth,
                };
                (hole, 0.0)
            }
            Class::Blunt => {
                let dent = Self::Ball {
                    r: (0.3 + 2.2 * r) * w.depth,
                };
                (dent, (2.0 + 5.0 * r) * w.width)
            }
            Class::Blast => {
                let crater = Self::Ball {
                    r: (1.3 + 1.7 * r) * w.width,
                };
                (crater, 2.5)
            }
            Class::None => return None,
        })
    }
    pub fn takes(&self, v: V3, dir: V3) -> bool {
        let along = dot(v, dir);
        match *self {
            Self::Slab {
                n,
                side,
                thick,
                depth,
                half,
            } => {
                dot(v, n).abs() <= thick
                    && (-1.0..=depth).contains(&along)
                    && dot(v, side).abs() <= half
            }
            Self::Channel {
                r0,
                r1,
                grow,
                depth,
            } => {
                let r = (r0 + grow * along.max(0.0)).min(r1);
                (-1.0..=depth).contains(&along) && len(sub(v, mul(dir, along))) <= r
            }
            Self::Ball { r } => len(v) <= r,
        }
    }
}

/// Carves `hit` into `body`. None when it carves nothing or the body has nothing left to meet.
pub fn carve(layout: &Layout, body: &mut BodyState, hit: &Hit, limits: &Limits) -> Option<Outcome> {
    let w = hit.wound;
    if w.class == Class::None || hit.ratio.is_nan() || hit.ratio <= 0.0 {
        return None;
    }
    let (part, voxel, mut at) = trace_voxel(layout, body, hit.from, hit.dir)?;
    if matches!(w.class, Class::Pierce | Class::Ballistic) {
        // A hole is centred on the voxel it goes in by, so a thin one is one voxel wide wherever
        // in that voxel it struck.
        let p = &layout.parts[part];
        at = p.def.rest().apply(p.centre(voxel, layout.vs));
    }
    let mut rng = Rng(hit.seed);
    let r = hit.ratio.min(1.5);
    let mut out = Outcome {
        at,
        ..Outcome::default()
    };
    let before = body.clone();
    let mut spots = vec![at];
    let (shape, bruise) = Shape::of(&w, r, hit.dir, &mut rng)?;
    if w.class == Class::Blast {
        // Craters over the side that faces the blast.
        for _ in 0..(3.0 + 6.0 * r) as usize {
            let across = mul(rng.dir(), 9.0);
            let from = add(sub(at, mul(hit.dir, 40.0)), across);
            spots.extend(trace(layout, body, from, hit.dir).map(|(_, at)| at));
        }
    }
    for (pi, p) in layout.parts.iter().enumerate() {
        let rest = p.def.rest();
        for i in 0..p.len() {
            if body.parts[pi].gone.get(i) {
                continue;
            }
            let v = rest.apply(p.centre(i, layout.vs));
            for spot in &spots {
                let v = sub(v, *spot);
                // At the entry a voxel is always met, however thin the wound.
                if out.removed < limits.max_voxels
                    && (shape.takes(v, hit.dir) || w.class != Class::Blunt && len(v) < 0.7)
                {
                    body.parts[pi].gone.set(i, true);
                    out.removed += 1;
                    break;
                }
                if len(v) <= bruise {
                    body.parts[pi].hurt.set(i, true);
                }
            }
        }
    }
    if w.class == Class::Blast && limits.dismember {
        // A blast tears limbs off at the joint, and the head too once it kills.
        let chance = if hit.lethal { 0.3 + 0.6 * r } else { r - 0.45 };
        for (p, state) in layout.parts.iter().zip(&mut body.parts) {
            let torn = match p.def.role {
                Role::Torso => false,
                Role::Head => hit.lethal && rng.unit() < chance * 0.6,
                _ => rng.unit() < chance,
            };
            if torn {
                for i in (0..p.len()).filter(|&i| p.slice(i) == 0) {
                    state.gone.set(i, true);
                }
            }
        }
    }
    let limb = !layout.parts[part].def.role.vital();
    if w.class == Class::Blunt && limb && r * w.depth > 0.4 && limits.dismember {
        // A fracture: the bone breaks inside, across the limb where it was struck.
        let p = &layout.parts[part];
        let along = p.def.rest().unapply(at)[p.axis];
        for i in 0..p.len() {
            let near = (p.centre(i, layout.vs)[p.axis] - along).abs() <= 0.8;
            if near && p.mats[i] == Mat::Bone && !body.parts[part].gone.get(i) {
                body.parts[part].gone.set(i, true);
                out.removed += 1;
            }
        }
    }
    settle(
        layout, body, &before, hit.lethal, limits, &mut rng, &mut out,
    );
    for (pi, p) in layout.parts.iter().enumerate() {
        let (was, now) = (&before.parts[pi].gone, &body.parts[pi].gone);
        if was == now {
            continue;
        }
        let off: Vec<&Bits> = out.off.iter().filter(|f| usize::from(f.part) == pi).map(|f| &f.keep).collect();
        (0..p.len())
            .filter(|&i| now.get(i) && !was.get(i) && !off.iter().any(|f| f.get(i)))
            .for_each(|i| out.spill.add(layout, pi, i));
    }
    Some(out)
}

/// Takes off what no longer holds after a hit, part by part.
fn settle(
    layout: &Layout,
    body: &mut BodyState,
    before: &BodyState,
    lethal: bool,
    limits: &Limits,
    rng: &mut Rng,
    out: &mut Outcome,
) {
    for (pi, p) in layout.parts.iter().enumerate() {
        if body.parts[pi].gone == before.parts[pi].gone {
            continue;
        }
        let vital = p.def.role.vital();
        if vital && !lethal || !limits.dismember {
            hold(layout, body, before, pi);
            continue;
        }
        let state = &mut body.parts[pi];
        let mut pieces = pieces(p, &state.gone, layout.vs);
        if vital {
            // It is dying: every piece is cut free by the ragdoll. Only the crumbs go here.
            for piece in pieces.iter().filter(|b| b.count() < layout.chunk_min()) {
                piece.ones().for_each(|i| state.gone.set(i, true));
            }
            continue;
        }
        // What still reaches the joint stays.
        if let Some(at) = pieces
            .iter()
            .position(|b| b.ones().any(|i| p.slice(i) == 0))
        {
            pieces.remove(at);
        }
        let hurt = state.hurt.clone();
        let mut free = |state: &mut crate::voxel::PartState, keep: Bits| {
            keep.ones().for_each(|i| state.gone.set(i, true));
            if keep.count() >= layout.chunk_min() {
                let mut marks = hurt.clone();
                (0..p.len())
                    .filter(|&i| !keep.get(i))
                    .for_each(|i| marks.set(i, false));
                out.off.push(Fragment {
                    part: pi as u8,
                    keep,
                    hurt: marks,
                });
            }
        };
        for piece in pieces {
            free(state, piece);
        }
        let Some(cut) = bone_cut(p, &state.gone) else {
            state.hang = None;
            continue;
        };
        // One that already hangs comes off with the next hit that marks it.
        if state.hang.is_some() || rng.unit() >= limits.hang_chance {
            let mut rest = Bits::new(p.len());
            (0..p.len())
                .filter(|&i| p.slice(i) >= cut && !state.gone.get(i))
                .for_each(|i| rest.set(i, true));
            free(state, rest);
            state.hang = None;
        } else {
            out.hung = true;
            state.hang = Some(cut as u8);
        }
    }
}

/// Keeps a part in one piece: a living body's head and trunk, or everything with dismemberment
/// off. It first gets its bones back from this hit, then loses what little hangs loose, and if
/// it still comes apart the hit doesn't mark it.
fn hold(layout: &Layout, body: &mut BodyState, before: &BodyState, pi: usize) {
    let p = &layout.parts[pi];
    let (old, state) = (&before.parts[pi], &mut body.parts[pi]);
    for (i, mat) in p.mats.iter().enumerate() {
        if *mat == Mat::Bone && !old.gone.get(i) {
            state.gone.set(i, false);
        }
    }
    let pieces = pieces(p, &state.gone, layout.vs);
    let main = pieces.first().map_or(0, Bits::count);
    let loose: usize = pieces.iter().skip(1).map(Bits::count).sum();
    let left = main + loose;
    if left * 5 < p.len() * 2 || loose * 8 > left {
        state.gone = old.gone.clone();
        return;
    }
    for piece in pieces.iter().skip(1) {
        piece.ones().for_each(|i| state.gone.set(i, true));
    }
}

/// Where a part's voxels are centred, in the model frame at rest: a chunk's starting place.
pub fn centre_of(layout: &Layout, f: &Fragment) -> V3 {
    let p = &layout.parts[usize::from(f.part)];
    let rest: Pose = p.def.rest();
    let (mut sum, mut n) = ([0.0; 3], 0.0);
    for i in f.keep.ones() {
        sum = add(sum, p.centre(i, layout.vs));
        n += 1.0;
    }
    rest.apply(mul(sum, 1.0 / f64::max(n, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::round;
    use crate::model::species_index;

    const LIMITS: Limits = Limits {
        dismember: true,
        hang_chance: 1.0,
        max_voxels: 100_000,
    };
    fn zombie() -> &'static Layout {
        Layout::of(species_index("minecraft:zombie").unwrap(), 1)
    }
    /// A hit from the front (-z) at `x`, `y` of the model.
    fn front(class: Class, x: f64, y: f64, ratio: f64) -> Hit {
        Hit {
            wound: Wound::new(class),
            from: [x, y, -40.0],
            dir: [0.0, 0.0, 1.0],
            ratio,
            seed: 3,
            lethal: false,
        }
    }
    /// The right arm's middle.
    const ARM: (f64, f64) = (-6.0, 6.0);

    #[test]
    fn the_ray_finds_the_part_in_its_way() {
        let z = zombie();
        let b = BodyState::whole(z);
        let name =
            |x, y| trace(z, &b, [x, y, -40.0], [0.0, 0.0, 1.0]).map(|(p, _)| z.parts[p].def.name);
        assert_eq!(name(0.0, -4.0), Some("head"));
        assert_eq!(name(0.0, 6.0), Some("body"));
        assert_eq!(name(-6.0, 6.0), Some("right_arm"));
        assert_eq!(name(6.0, 6.0), Some("left_arm"));
        assert_eq!(name(-2.0, 18.0), Some("right_leg"));
        assert_eq!(name(20.0, 6.0), None);
    }
    #[test]
    fn the_ray_goes_through_a_hole() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        b.lose(z, 0);
        assert!(trace(z, &b, [0.0, 6.0, -40.0], [0.0, 0.0, 1.0]).is_none());
        let d = aim(z, &b, [0.0, 6.0, -40.0], Some([0.0, 0.0, 1.0]), 1, |_| true).unwrap();
        assert!(trace(z, &b, [0.0, 6.0, -40.0], d).is_some());
    }
    #[test]
    fn aiming_can_be_kept_to_the_legs() {
        let z = zombie();
        let b = BodyState::whole(z);
        let from = [0.0, 60.0, 0.0];
        for seed in 0..20 {
            let d = aim(z, &b, from, None, seed, |r| matches!(r, Role::Leg(_))).unwrap();
            let (p, _) = trace(z, &b, from, d).unwrap();
            assert!(matches!(z.parts[p].def.role, Role::Leg(_)));
        }
    }
    #[test]
    fn deeper_with_more_damage() {
        let z = zombie();
        for (class, ratios) in [
            (Class::Blade, [0.1, 0.4, 0.9]),
            // The trunk is 4 deep: an arrow worth more than a quarter of its health is through.
            (Class::Pierce, [0.03, 0.1, 0.25]),
            (Class::Blunt, [0.1, 0.4, 0.9]),
            (Class::Blast, [0.1, 0.4, 0.9]),
        ] {
            let taken: Vec<_> = ratios
                .into_iter()
                .map(|ratio| {
                    let mut b = BodyState::whole(z);
                    let mut h = front(class, 0.0, 6.0, ratio);
                    h.lethal = true;
                    carve(z, &mut b, &h, &LIMITS).unwrap().removed
                })
                .collect();
            assert!(
                taken[0] < taken[1] && taken[1] < taken[2],
                "{class:?} {taken:?}"
            );
        }
    }
    #[test]
    fn double_detail_takes_as_much_out() {
        let kind = species_index("minecraft:zombie").unwrap();
        let (one, half) = (Layout::of(kind, 1), Layout::of(kind, 0));
        let limits = Limits {
            max_voxels: usize::MAX,
            ..LIMITS
        };
        for class in [Class::Blade, Class::Pierce, Class::Ballistic, Class::Blunt, Class::Blast] {
            let share = |l: &Layout| {
                let mut all = 0.0;
                for (n, (x, y)) in [(0.0, 5.0), (1.5, 3.0), (-6.0, 4.0), (2.0, 17.0)]
                    .into_iter()
                    .enumerate()
                {
                    let mut b = BodyState::whole(l);
                    let mut h = front(class, x, y, 0.4);
                    h.seed = n as u64;
                    let took = carve(l, &mut b, &h, &limits);
                    all += took.map_or(0, |o| o.removed) as f64 / l.fineness();
                }
                all
            };
            let (a, b) = (share(one), share(half));
            // A hole a texel wide is one column of voxels there, and round here.
            let most = if class == Class::Pierce { 2.5 } else { 1.8 };
            assert!(b > a * 0.45 && b < a * most, "{class:?}: {a} and {b}");
        }
    }
    #[test]
    fn a_light_cut_only_marks_an_arm() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let o = carve(z, &mut b, &front(Class::Blade, ARM.0, ARM.1, 0.1), &LIMITS).unwrap();
        assert!(o.removed > 0 && o.off.is_empty() && !o.hung);
        assert!(b.works(z, 2));
    }
    #[test]
    fn cutting_the_bone_hangs_the_arm_and_cutting_on_takes_it_off() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let mut hung = false;
        let mut off = Vec::new();
        for _ in 0..6 {
            // The next swing lands on the arm, not in the gap the last one left.
            let mut h = front(Class::Blade, ARM.0, ARM.1, 0.25);
            let on_arm = |r| r == Role::Arm(true);
            h.dir = aim(z, &b, h.from, Some(h.dir), 3, on_arm).unwrap();
            let o = carve(z, &mut b, &h, &LIMITS).unwrap();
            hung |= o.hung;
            off.extend(o.off);
            if !off.is_empty() {
                break;
            }
        }
        assert!(hung, "the bone is cut before the flesh");
        assert_eq!(off.len(), 1);
        assert_eq!(off[0].part, 2);
        assert!(off[0].keep.count() > 40);
        assert!(!b.works(z, 2));
        // What came off is gone from the body: nothing is there twice.
        assert!(off[0].keep.ones().all(|i| b.parts[2].gone.get(i)));
    }
    #[test]
    fn a_heavy_cut_takes_an_arm_off_at_once() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let o = carve(z, &mut b, &front(Class::Blade, ARM.0, ARM.1, 0.6), &LIMITS).unwrap();
        assert_eq!(o.off.len(), 1);
    }
    #[test]
    fn no_tendon_means_it_comes_off_with_the_bone() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let limits = Limits {
            hang_chance: 0.0,
            ..LIMITS
        };
        let o = carve(z, &mut b, &front(Class::Blade, ARM.0, ARM.1, 0.3), &limits).unwrap();
        assert!(!o.hung);
        assert_eq!(o.off.len(), 1);
        assert_eq!(b.parts[2].hang, None);
    }
    #[test]
    fn a_living_trunk_never_comes_apart() {
        let z = zombie();
        for class in [Class::Blade, Class::Ballistic, Class::Blast] {
            let mut b = BodyState::whole(z);
            for seed in 0..40 {
                for y in [-1.0, 5.0, 9.0] {
                    let h = Hit {
                        seed,
                        ..front(class, 0.0, y, 0.9)
                    };
                    carve(z, &mut b, &h, &LIMITS);
                }
            }
            for part in [0, 1] {
                let left = pieces(&z.parts[part], &b.parts[part].gone, 1);
                assert_eq!(left.len(), 1, "{class:?}");
                assert!(left[0].count() * 5 >= z.parts[part].len() * 2);
            }
        }
    }
    #[test]
    fn a_killing_cut_splits_the_trunk() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let h = Hit {
            lethal: true,
            ..front(Class::Blade, 0.0, 7.0, 1.0)
        };
        carve(z, &mut b, &h, &LIMITS).unwrap();
        assert!(pieces(&z.parts[0], &b.parts[0].gone, 1).len() >= 2);
    }
    #[test]
    fn a_round_goes_through_and_leaves_wider() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let h = Hit {
            wound: round(9.0),
            lethal: true,
            ..front(Class::Ballistic, 0.0, 9.5, 0.45)
        };
        carve(z, &mut b, &h, &LIMITS).unwrap();
        let g = &z.parts[0].grids[0];
        let open = |z_cell| {
            (0..g.n[0])
                .flat_map(|x| (0..g.n[1]).map(move |y| [x, y, z_cell]))
                .filter(|c| b.parts[0].gone.get(g.index(*c)))
                .count()
        };
        assert!(open(0) > 0);
        assert!(open(3) > open(0), "{} then {}", open(0), open(3));
    }
    #[test]
    fn a_deadly_blast_leaves_a_body_in_pieces() {
        let z = zombie();
        let (mut torn, mut gone) = (0, 0);
        for seed in 0..40 {
            let mut b = BodyState::whole(z);
            let h = Hit {
                seed,
                lethal: true,
                ..front(Class::Blast, 0.0, 6.0, 1.0)
            };
            let o = carve(z, &mut b, &h, &LIMITS).unwrap();
            torn += usize::from(!o.off.is_empty());
            gone += b.gone();
        }
        assert!(torn >= 34, "{torn} of 40 lost a limb");
        // What flew off as chunks is counted here too.
        let share = gone as f64 / 40.0 / z.voxels() as f64;
        assert!((0.3..0.75).contains(&share), "{share} of it gone");
    }
    #[test]
    fn an_arrow_leaves_a_narrow_hole() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let o = carve(z, &mut b, &front(Class::Pierce, 0.0, 6.0, 0.2), &LIMITS).unwrap();
        assert!((1..=12).contains(&o.removed), "{}", o.removed);
    }
    #[test]
    fn a_hard_blow_bruises_and_breaks_the_bone_inside() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        let o = carve(z, &mut b, &front(Class::Blunt, ARM.0, ARM.1, 0.5), &LIMITS).unwrap();
        assert!(b.parts[2].hurt.any());
        assert!(o.hung && o.off.is_empty());
        assert!(!b.works(z, 2) && b.has(z, 2));
    }
    #[test]
    fn with_dismemberment_off_nothing_comes_off() {
        let z = zombie();
        let limits = Limits {
            dismember: false,
            ..LIMITS
        };
        for class in [Class::Blade, Class::Blunt, Class::Ballistic, Class::Blast] {
            let mut b = BodyState::whole(z);
            for seed in 0..30 {
                let h = Hit {
                    seed,
                    ..front(class, ARM.0, ARM.1, 0.9)
                };
                if let Some(o) = carve(z, &mut b, &h, &limits) {
                    assert!(o.off.is_empty() && !o.hung);
                }
            }
            assert!(b.works(z, 2), "{class:?}");
        }
    }
    #[test]
    fn the_voxel_limit_holds_and_the_same_seed_repeats() {
        let z = zombie();
        let limits = Limits {
            max_voxels: 10,
            ..LIMITS
        };
        let run = |limits: &Limits| {
            let mut b = BodyState::whole(z);
            let o = carve(z, &mut b, &front(Class::Blast, 0.0, 6.0, 0.8), limits).unwrap();
            (o.removed, b)
        };
        assert_eq!(run(&limits).0, 10);
        assert_eq!(run(&LIMITS), run(&LIMITS));
    }
    #[test]
    fn harmless_hits_carve_nothing() {
        let z = zombie();
        let mut b = BodyState::whole(z);
        for h in [
            front(Class::None, 0.0, 6.0, 1.0),
            front(Class::Blade, 0.0, 6.0, 0.0),
            front(Class::Blade, 0.0, 6.0, f64::NAN),
        ] {
            assert!(carve(z, &mut b, &h, &LIMITS).is_none());
        }
        assert!(b.unhurt());
    }
}
