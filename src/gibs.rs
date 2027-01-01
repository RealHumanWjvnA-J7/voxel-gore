//! What a wound throws out: bits of flesh, chips of bone, brain, and guts that hang from the belly.
//!
//! Like the blood it is this client's own, and like the blood it knows the ground: bits bounce and
//! come to rest, brain sticks where it hits and slides down walls, and guts are strands of linked
//! nodes that keep hold of the body they came from.
use crate::blood::{Jet, open_start};
use crate::math::{Pose, Quat, Rng, V3, add, any_perp, cross, dot, len, mul, norm_or, sub};
use crate::stain::Ground;

const FALL: f64 = 0.04;
/// Ticks a bit shrinks for once its time is up.
const SHRINK: u32 = 40;
/// How far two nodes of a strand are apart, and its half thickness, in blocks.
const LINK: f64 = 0.085;
const ROPE: f64 = 0.038;
/// Ticks between two looks at the ground under what lies still.
const CHECK: u32 = 24;
/// Longer than this for its length a strand between two halves tears.
const TEARS: f64 = 1.9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Flesh,
    Bone,
    Brain,
    Gut,
    /// Organs, whole: they are heavy and wet, slap down, roll a little and lie.
    Heart,
    Lung,
    Liver,
    /// A scrap of cloth, which flutters.
    Cloth,
    Hat,
}
impl Kind {
    /// What the ground gives back of a blow, and how much of its way along the ground is left.
    fn bounce(self) -> (f64, f64) {
        match self {
            Self::Bone => (0.42, 0.62),
            Self::Heart | Self::Lung | Self::Liver => (0.16, 0.78),
            Self::Cloth => (0.0, 0.3),
            Self::Hat => (0.34, 0.7),
            _ => (0.22, 0.62),
        }
    }
    /// How much of its weight it falls with, and of its speed the air leaves it in a tick.
    fn light(self) -> (f64, f64) {
        match self {
            Self::Cloth => (0.3, 0.86),
            Self::Hat => (0.85, 0.97),
            _ => (1.0, 0.985),
        }
    }
}

/// One bit.
#[derive(Clone, Debug)]
struct Bit {
    kind: Kind,
    pose: Pose,
    before: Pose,
    v: V3,
    spin: V3,
    /// Its edges, in blocks.
    size: V3,
    color: u32,
    lamps: [u8; 2],
    age: u32,
    still: bool,
    /// It holds to a wall or ceiling that faces this way.
    stuck: Option<V3>,
    /// What it still bleeds, in texels of a floor one deep.
    wet: f64,
    blood: Option<u32>,
}

/// A place on a body: which entity, which part, and where in the part's frame, in texels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hook {
    pub id: u32,
    pub part: usize,
    pub at: V3,
}
/// A length of gut to come: its two ends, what they hang on, and how many nodes it has.
#[derive(Clone, Copy, Debug)]
pub struct Cord {
    pub at: [V3; 2],
    pub ends: [Option<Hook>; 2],
    pub links: usize,
    pub color: u32,
    pub blood: Option<u32>,
}
/// A length of gut.
#[derive(Clone, Debug)]
struct Strand {
    nodes: Vec<V3>,
    /// Where the nodes were a tick ago, by which they move.
    before: Vec<V3>,
    /// What each end hangs on.
    ends: [Option<Hook>; 2],
    color: u32,
    lamps: [u8; 2],
    age: u32,
    calm: u32,
    blood: Option<u32>,
}

/// What comes out of one hit, counted in voxels of a texel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spill {
    pub flesh: f64,
    pub bone: f64,
    pub brain: f64,
}
/// How it comes out.
#[derive(Clone, Copy, Debug)]
pub struct Burst {
    pub from: V3,
    pub at: V3,
    pub dir: V3,
    pub speed: f64,
    pub spread: f64,
    /// Multiplies how many bits there are.
    pub much: f64,
    /// Colours of flesh, bone and brain.
    pub colors: [u32; 3],
    pub blood: Option<u32>,
}

/// A box to draw: its middle, its turn and its edges.
#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub kind: Kind,
    pub at: V3,
    pub q: Quat,
    pub size: V3,
    pub color: u32,
    pub lamps: [u8; 2],
}

/// A loose thing that bleeds nothing and is drawn by someone else.
pub struct Loose(Bit);
impl Loose {
    pub fn new(kind: Kind, pose: Pose, size: V3, v: V3, spin: V3) -> Self {
        Self(Bit {
            kind, pose, before: pose, v, spin, size, color: 0, lamps: [15; 2], age: 0, still: false, stuck: None, wet: 0.0, blood: None,
        })
    }
    pub fn tick(&mut self, ground: &dyn Ground, rng: &mut Rng, now: u32) {
        self.0.age += 1;
        self.0.before = self.0.pose;
        self.0.step(ground, rng, now, &mut Vec::new(), &mut Vec::new());
    }
    pub fn at(&self, partial: f64) -> Pose {
        self.0.before.lerp(&self.0.pose, partial)
    }
    pub fn kick(&mut self, low: V3, high: V3, vel: V3) {
        self.0.kick(low, high, vel);
    }
}

#[derive(Debug, Default)]
pub struct Gibs {
    bits: Vec<Bit>,
    strands: Vec<Strand>,
    now: u32,
    pub most: usize,
    pub most_strands: usize,
    /// Ticks they lie for.
    pub life: u32,
}

impl Gibs {
    pub fn is_empty(&self) -> bool {
        self.bits.is_empty() && self.strands.is_empty()
    }

    /// An organ that came loose at `at`, or a scrap of cloth. `v` is how it leaves, in blocks a tick.
    #[allow(clippy::too_many_arguments)]
    pub fn drop(&mut self, kind: Kind, at: V3, size: V3, v: V3, color: u32, blood: Option<u32>, ground: &dyn Ground, rng: &mut Rng) {
        if self.most == 0 {
            return;
        }
        if self.bits.len() >= self.most {
            let old = (0..self.bits.len()).max_by_key(|&i| (self.bits[i].still, self.bits[i].age));
            self.bits.swap_remove(old.unwrap_or(0));
        }
        let pose = Pose { p: at, q: Quat::axis_angle(rng.dir(), rng.unit() * 6.0) };
        let wet = if blood.is_some() { 7.0 } else { 0.0 };
        self.bits.push(Bit {
            kind, pose, before: pose, v, spin: mul(rng.dir(), 0.1 + 0.25 * rng.unit()), size, color,
            lamps: ground.lamps(at), age: 0, still: false, stuck: None, wet, blood,
        });
    }
    /// Somebody who moves at `vel` a tick walks through what lies between `low` and `high`.
    pub fn kick(&mut self, low: V3, high: V3, vel: V3) {
        self.bits.iter_mut().for_each(|b| b.kick(low, high, vel));
    }

    pub fn burst(&mut self, spill: &Spill, b: &Burst, ground: &dyn Ground, rng: &mut Rng) {
        let Some(at) = open_start(b.from, b.at, ground) else {
            return;
        };
        let lamps = ground.lamps(at);
        // A bit is worth some voxels; few hits throw many.
        let wanted = |n: f64, each: f64, most: f64, rng: &mut Rng| {
            ((n / each).min(most) * b.much + rng.unit() * f64::from(u8::from(n > 0.0))) as usize
        };
        for (kind, count, color) in [
            (Kind::Flesh, wanted(spill.flesh, 6.0, 14.0, rng), b.colors[0]),
            (Kind::Bone, wanted(spill.bone, 5.0, 10.0, rng), b.colors[1]),
            (Kind::Brain, wanted(spill.brain, 5.0, 18.0, rng), b.colors[2]),
        ] {
            for _ in 0..count {
                if self.most == 0 {
                    return;
                }
                if self.bits.len() >= self.most {
                    // The one that has lain longest makes room.
                    let old = (0..self.bits.len()).max_by_key(|&i| (self.bits[i].still, self.bits[i].age));
                    self.bits.swap_remove(old.unwrap_or(0));
                }
                let way = norm_or(add(mul(b.dir, 1.0 - b.spread), mul(rng.dir(), b.spread)), b.dir);
                let mut v = mul(way, b.speed * (0.25 + 0.9 * rng.unit()));
                v[1] += 0.05 + 0.1 * rng.unit();
                let r = |rng: &mut Rng, lo: f64, hi: f64| lo + (hi - lo) * rng.unit();
                let size = match kind {
                    Kind::Bone => [r(rng, 0.02, 0.04), r(rng, 0.05, 0.13), r(rng, 0.02, 0.04)],
                    Kind::Brain => [r(rng, 0.04, 0.085), r(rng, 0.03, 0.05), r(rng, 0.04, 0.085)],
                    _ => std::array::from_fn(|_| r(rng, 0.035, 0.11)),
                };
                let pose = Pose { p: at, q: Quat::axis_angle(rng.dir(), rng.unit() * 6.0) };
                self.bits.push(Bit {
                    kind,
                    pose,
                    before: pose,
                    v,
                    spin: mul(rng.dir(), 0.7 * rng.unit()),
                    size,
                    color: crate::blood::shade(color, 0.8 + 0.3 * rng.unit() as f32),
                    lamps,
                    age: 0,
                    still: false,
                    stuck: None,
                    wet: if kind == Kind::Bone { 0.3 } else { 1.6 },
                    blood: b.blood,
                });
            }
        }
    }

    pub fn string(&mut self, c: &Cord, ground: &dyn Ground, rng: &mut Rng) {
        if self.most_strands == 0 {
            return;
        }
        if self.strands.len() >= self.most_strands {
            self.strands.remove(0);
        }
        let (at, links) = (c.at, c.links.max(3));
        let nodes: Vec<V3> = (0..links)
            .map(|i| {
                let t = i as f64 / (links - 1) as f64;
                let line = add(at[0], mul(sub(at[1], at[0]), t));
                add(line, mul(rng.dir(), 0.03 * f64::from(u8::from(i > 0))))
            })
            .collect();
        // It is pushed out with some speed of its own.
        let push = mul(rng.dir(), 0.05);
        let before = nodes.iter().map(|p| sub(*p, push)).collect();
        self.strands.push(Strand {
            nodes,
            before,
            ends: c.ends,
            color: c.color,
            lamps: ground.lamps(at[0]),
            age: 0,
            calm: 0,
            blood: c.blood,
        });
    }
    /// The hooks in use, to be found anew each tick.
    pub fn hooked(&self, id: u32) -> usize {
        let ends = self.strands.iter().flat_map(|s| s.ends.iter().flatten());
        ends.filter(|h| h.id == id).count()
    }

    /// One tick. `find` tells where a hook is now, or none once its body is gone. What bleeds on
    /// the way comes back as jets, and the marks things leave as where, facing which way, how wide
    /// and how much, in which colour.
    pub fn tick(
        &mut self,
        ground: &dyn Ground,
        rng: &mut Rng,
        find: impl Fn(&Hook) -> Option<V3>,
        marks: &mut Vec<Mark>,
        jets: &mut Vec<Jet>,
    ) {
        self.now = self.now.wrapping_add(1);
        let (now, life) = (self.now, self.life);
        self.bits.retain_mut(|b| {
            b.age += 1;
            b.before = b.pose;
            b.step(ground, rng, now, marks, jets);
            b.age < life + SHRINK && b.pose.p[1] > -4096.0
        });
        self.strands.retain_mut(|s| {
            s.age += 1;
            s.step(ground, now, &find, marks);
            s.age < life + SHRINK
        });
    }

    /// What to draw at a moment between two ticks.
    pub fn blocks(&self, eye: V3, partial: f64, far: f64, mut show: impl FnMut(Block)) {
        let left = |age: u32| {
            let over = f64::from(age.saturating_sub(self.life));
            (1.0 - over / f64::from(SHRINK)).clamp(0.0, 1.0)
        };
        for b in &self.bits {
            let pose = b.before.lerp(&b.pose, partial);
            if len(sub(pose.p, eye)) > far {
                continue;
            }
            show(Block {
                kind: b.kind,
                at: pose.p,
                q: pose.q,
                size: mul(b.size, left(b.age)),
                color: b.color,
                lamps: b.lamps,
            });
        }
        for s in &self.strands {
            if len(sub(s.nodes[0], eye)) > far {
                continue;
            }
            // Nodes move by where they were: what stands still is drawn where it is.
            let at = |i: usize| {
                let t = if s.resting() { 1.0 } else { partial };
                add(s.before[i], mul(sub(s.nodes[i], s.before[i]), t))
            };
            let thick = ROPE * left(s.age);
            for i in 1..s.nodes.len() {
                let (a, b) = (at(i - 1), at(i));
                let way = sub(b, a);
                let long = len(way);
                // Every other link is a little thinner and darker, as guts are pinched.
                let (wide, shade) = if i % 2 == 0 { (thick * 1.7, 0.86) } else { (thick * 2.1, 1.0) };
                show(Block {
                    kind: Kind::Gut,
                    at: mul(add(a, b), 0.5),
                    q: Quat::between([0.0, 1.0, 0.0], norm_or(way, [0.0, 1.0, 0.0])),
                    size: [wide, long + thick, wide],
                    color: crate::blood::shade(s.color, shade),
                    lamps: s.lamps,
                });
            }
        }
    }
}

/// A mark something leaves on a block.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    pub at: V3,
    pub n: V3,
    /// In texels.
    pub wide: f64,
    pub volume: f64,
    pub color: u32,
}

impl Bit {
    /// Feet send it rolling.
    fn kick(&mut self, low: V3, high: V3, vel: V3) {
        let p = self.pose.p;
        let reach = self.size.iter().fold(0.0, |m: f64, s| m.max(*s)) * 0.5;
        let met = (0..3).all(|a| (low[a] - reach..=high[a] + reach).contains(&p[a])) && p[1] < low[1] + 0.6;
        let speed = len([vel[0], 0.0, vel[2]]);
        if !met || self.stuck.is_some() || speed < 0.03 || self.age < 6 || len(self.v) > speed {
            return;
        }
        // Out of the way as much as along.
        let off = sub(p, mul(add(low, high), 0.5));
        let way = norm_or(add(mul(norm_or([vel[0], 0.0, vel[2]], [0.0; 3]), 1.2), norm_or([off[0], 0.0, off[2]], [0.0; 3])), [1.0, 0.0, 0.0]);
        self.v = add(mul(way, speed * 1.1), [0.0, 0.05 + speed * 0.25, 0.0]);
        self.spin = mul(cross([0.0, 1.0, 0.0], way), 0.35);
        self.still = false;
    }
    /// How far its middle is off what it lies on.
    fn half(&self, n: V3) -> f64 {
        let n = self.pose.q.unrotate(n);
        (0..3).map(|a| n[a].abs() * self.size[a] * 0.5).sum()
    }
    fn bleed(&mut self, at: V3, n: V3, much: f64, marks: &mut Vec<Mark>) {
        let volume = much.min(self.wet);
        if let Some(color) = self.blood
            && volume > 0.05
        {
            self.wet -= volume;
            let wide = self.size[0].max(self.size[2]) * 16.0;
            marks.push(Mark { at, n, wide, volume, color });
        }
    }
    fn step(
        &mut self,
        ground: &dyn Ground,
        rng: &mut Rng,
        now: u32,
        marks: &mut Vec<Mark>,
        jets: &mut Vec<Jet>,
    ) {
        if let Some(n) = self.stuck {
            // Down the wall, slower and slower, with a trail.
            let p = self.pose.p;
            if n[1].abs() < 0.5 && self.age < 400 {
                let down = 0.012 / (1.0 + f64::from(self.age) * 0.03);
                self.pose.p[1] -= down;
                if self.age.is_multiple_of(6) {
                    self.bleed(sub(p, mul(n, self.half(n))), n, 0.12, marks);
                }
            }
            let held = !self.age.is_multiple_of(8) || {
                let reach = self.half(n) + 0.1;
                ground.meets(self.pose.p, sub(self.pose.p, mul(n, reach))).is_some()
            };
            if !held {
                (self.stuck, self.v) = (None, [0.0; 3]);
            }
            return;
        }
        if self.still {
            if (now + self.age).is_multiple_of(CHECK) {
                let p = self.pose.p;
                let below = [p[0], p[1] - self.half([0.0, 1.0, 0.0]) - 0.08, p[2]];
                self.still = ground.meets(p, below).is_some();
                self.lamps = ground.lamps(p);
            }
            return;
        }
        let (weight, air) = self.kind.light();
        self.v[1] -= FALL * weight;
        self.v = mul(self.v, air);
        if self.kind == Kind::Cloth {
            let sway = (f64::from(self.age) * 0.45 + self.size[0] * 90.0).sin() * 0.012;
            self.v = add(self.v, self.pose.q.rotate([sway, 0.0, 0.0]));
        }
        let from = self.pose.p;
        self.pose.q = self.pose.q.nudged(self.spin);
        let to = add(from, self.v);
        let Some((at, n)) = ground.meets(from, add(to, mul(norm_or(self.v, [0.0; 3]), 0.02))) else {
            self.pose.p = to;
            if self.age.is_multiple_of(4) {
                self.lamps = ground.lamps(to);
            }
            // It drips on the way.
            if let Some(color) = self.blood
                && self.wet > 0.4
                && len(self.v) > 0.12
                && rng.unit() < 0.4
            {
                self.wet -= 0.12;
                jets.push(Jet {
                    from,
                    at: from,
                    dir: norm_or(self.v, [0.0, 1.0, 0.0]),
                    speed: len(self.v) * 0.6,
                    spread: 0.25,
                    count: 1,
                    size: 0.035,
                    color,
                    stains: true,
                });
            }
            return;
        };
        let hard = -dot(self.v, n);
        self.bleed(at, n, 0.35 + hard * 1.2, marks);
        if self.kind == Kind::Brain && (n[1] < 0.5 || hard > 0.1) {
            // Flat against it.
            self.pose.q = Quat::between([0.0, 1.0, 0.0], n);
            self.size[1] *= 0.6;
            self.pose.p = add(at, mul(n, self.half(n)));
            if n[1] > 0.5 {
                self.still = true;
            } else {
                self.stuck = Some(n);
            }
            return;
        }
        let (bounce, slides) = self.kind.bounce();
        let along = add(self.v, mul(n, hard));
        self.v = add(mul(along, slides), mul(n, hard * bounce));
        self.spin = mul(add(self.spin, mul(cross(n, along), 2.0)), 0.55);
        self.pose.p = add(at, mul(n, self.half(n).max(0.01)));
        if n[1] > 0.5 && len(self.v) < 0.06 {
            // At rest on its broadest side.
            let thin = (0..3).min_by(|&a, &b| self.size[a].total_cmp(&self.size[b])).unwrap_or(1);
            let mut axis = [0.0; 3];
            axis[thin] = 1.0;
            let up = self.pose.q.rotate(axis);
            let up = if up[1] < 0.0 { mul(up, -1.0) } else { up };
            self.pose.q = Quat::between(up, n).then_local(self.pose.q);
            self.pose.p = add(at, mul(n, self.size[thin] * 0.5));
            (self.still, self.v, self.spin) = (true, [0.0; 3], [0.0; 3]);
            self.lamps = ground.lamps(self.pose.p);
        }
    }
}

impl Strand {
    fn resting(&self) -> bool {
        self.calm > 20
    }
    fn step(
        &mut self,
        ground: &dyn Ground,
        now: u32,
        find: &impl Fn(&Hook) -> Option<V3>,
        marks: &mut Vec<Mark>,
    ) {
        let n = self.nodes.len();
        let mut held = [None; 2];
        for (end, at) in self.ends.iter_mut().zip(&mut held) {
            *at = end.as_ref().and_then(find);
            if at.is_none() && end.take().is_some() {
                self.calm = 0;
            }
        }
        let reach = LINK * (n - 1) as f64;
        if let [Some(a), Some(b)] = held
            && len(sub(a, b)) > reach * TEARS
        {
            (self.ends[1], held[1]) = (None, None);
        }
        // Wakes when what it hangs on moves.
        let moved = [(0, held[0]), (n - 1, held[1])]
            .iter()
            .any(|(i, at)| at.is_some_and(|p| len(sub(p, self.nodes[*i])) > 0.01));
        if moved {
            self.calm = 0;
        }
        if self.resting() {
            if (now + self.age).is_multiple_of(CHECK) {
                self.lamps = ground.lamps(self.nodes[n / 2]);
                let p = self.nodes[n - 1];
                let hangs = self.ends[1].is_some() || ground.meets(p, sub(p, [0.0, 0.3, 0.0])).is_some();
                if !hangs && self.ends[0].is_none() {
                    self.calm = 0;
                }
            }
            return;
        }
        let was = self.nodes.clone();
        for i in 0..n {
            let v = limit(mul(sub(self.nodes[i], self.before[i]), 0.94), 0.8);
            self.nodes[i] = add(self.nodes[i], add(v, [0.0, -FALL, 0.0]));
        }
        for _ in 0..8 {
            if let Some(p) = held[0] {
                self.nodes[0] = p;
            }
            if let Some(p) = held[1] {
                self.nodes[n - 1] = p;
            }
            for i in 1..n {
                let way = sub(self.nodes[i], self.nodes[i - 1]);
                let d = len(way).max(1e-6);
                let (a, b) = match (i == 1 && held[0].is_some(), i == n - 1 && held[1].is_some()) {
                    (true, true) => (0.0, 0.0),
                    (true, false) => (0.0, 1.0),
                    (false, true) => (1.0, 0.0),
                    _ => (0.5, 0.5),
                };
                let fix = mul(way, (d - LINK) / d);
                self.nodes[i - 1] = add(self.nodes[i - 1], mul(fix, a));
                self.nodes[i] = sub(self.nodes[i], mul(fix, b));
            }
        }
        // What hangs on one end is no longer than it is, however it swings.
        let exact = |from: V3, to: V3| add(from, mul(norm_or(sub(to, from), [0.0, -1.0, 0.0]), LINK));
        match held {
            [Some(_), None] => {
                (1..n).for_each(|i| self.nodes[i] = exact(self.nodes[i - 1], self.nodes[i]));
            }
            [None, Some(_)] => {
                (1..n).rev().for_each(|i| self.nodes[i - 1] = exact(self.nodes[i], self.nodes[i - 1]));
            }
            _ => {}
        }
        let mut most = 0.0_f64;
        for (i, was) in was.iter().enumerate() {
            let pinned = i == 0 && held[0].is_some() || i == n - 1 && held[1].is_some();
            if !pinned {
                // From where it was to where it goes, with its own thickness.
                let to = self.nodes[i];
                let way = norm_or(sub(to, *was), [0.0, -1.0, 0.0]);
                if let Some((at, face)) = ground.meets(*was, add(to, mul(way, ROPE))) {
                    let flat = add(to, mul(face, dot(sub(at, to), face) + ROPE));
                    // The block holds it: it slides little.
                    self.nodes[i] = add(*was, mul(sub(flat, *was), 0.5));
                    let off = dot(sub(self.nodes[i], at), face);
                    if off < ROPE {
                        self.nodes[i] = add(self.nodes[i], mul(face, ROPE - off));
                    }
                    if let Some(color) = self.blood
                        && self.age < 200
                        && (self.age + i as u32 * 7).is_multiple_of(40)
                    {
                        marks.push(Mark { at, n: face, wide: 1.6, volume: 0.5, color });
                    }
                }
            }
            most = most.max(len(sub(self.nodes[i], *was)));
        }
        self.before = was;
        self.calm = if most < 0.006 { self.calm + 1 } else { 0 };
        if self.age.is_multiple_of(8) {
            self.lamps = ground.lamps(self.nodes[n / 2]);
        }
    }
}
fn limit(v: V3, most: f64) -> V3 {
    let l = len(v);
    if l > most { mul(v, most / l) } else { v }
}

impl Block {
    /// The corners of the sides the eye sees, for where boxes can't be drawn as models, with how
    /// bright each side is.
    pub fn faces(&self, eye: V3, mut face: impl FnMut([V3; 4], f32)) {
        for axis in 0..3 {
            let mut n = [0.0; 3];
            n[axis] = 1.0;
            let out = self.q.rotate(n);
            let out = if dot(out, sub(eye, self.at)) < 0.0 { mul(out, -1.0) } else { out };
            let [a, b] = [(axis + 1) % 3, (axis + 2) % 3];
            let edge = |i: usize| {
                let mut v = [0.0; 3];
                v[i] = self.size[i] * 0.5;
                self.q.rotate(v)
            };
            let mid = add(self.at, mul(out, self.size[axis] * 0.5));
            let (x, y) = (edge(a), edge(b));
            let shade = 0.72 + 0.28 * out[1] as f32;
            face(
                [sub(sub(mid, x), y), sub(add(mid, y), x), add(add(mid, x), y), sub(add(mid, x), y)],
                shade,
            );
        }
    }
    /// The matrix that takes a block's own box, 0 to 1 each way, to this one: three rows of four.
    pub fn matrix(&self) -> [f32; 12] {
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let cols: [V3; 3] = std::array::from_fn(|i| mul(self.q.rotate(axes[i]), self.size[i]));
        let mut m = [0.0; 12];
        for r in 0..3 {
            for c in 0..3 {
                m[r * 4 + c] = cols[c][r] as f32;
            }
            m[r * 4 + 3] = (-0.5 * (cols[0][r] + cols[1][r] + cols[2][r])) as f32;
        }
        m
    }
}

/// A turn that has `way` as its length, for a drop drawn as a box.
pub fn along(way: V3) -> Quat {
    let way = norm_or(way, any_perp([0.0, 1.0, 0.0]));
    Quat::between([0.0, 1.0, 0.0], way)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stain::{Spot, Wet};

    /// A floor at y 0 and a wall at x 2.
    struct Room;
    impl Ground for Room {
        fn meets(&self, a: V3, b: V3) -> Option<(V3, V3)> {
            let v = sub(b, a);
            let wall = (a[0] <= 2.0 && b[0] > 2.0).then(|| ((2.0 - a[0]) / v[0], [-1.0, 0.0, 0.0]));
            let floor = (a[1] >= 0.0 && b[1] < 0.0).then(|| (a[1] / -v[1], [0.0, 1.0, 0.0]));
            let first = [wall, floor].into_iter().flatten().min_by(|a, b| a.0.total_cmp(&b.0));
            first.map(|(t, n)| (add(a, mul(v, t)), n))
        }
        fn buried(&self, p: V3) -> bool {
            p[1] < 0.0 || p[0] > 2.0
        }
        fn spot(&self, p: V3, _: V3) -> Spot {
            Spot::On(p[1])
        }
        fn light(&self, _: V3) -> f32 {
            1.0
        }
        fn wet(&self, _: V3) -> Wet {
            Wet::Dry
        }
    }
    fn gibs() -> (Gibs, Rng) {
        let g = Gibs { most: 200, most_strands: 8, life: 400, ..Gibs::default() };
        (g, Rng(5))
    }
    const CORD: Cord = Cord { at: [[0.0, 1.0, 0.0]; 2], ends: [None, None], links: 9, color: 0xC8_7A78, blood: None };
    const BURST: Burst = Burst {
        from: [0.0, 1.5, 0.0],
        at: [0.2, 1.5, 0.0],
        dir: [1.0, 0.0, 0.0],
        speed: 0.5,
        spread: 0.4,
        much: 1.0,
        colors: [0xB4_2C26, 0xEC_E3CB, 0xD8_A0A0],
        blood: Some(0x8A_0303),
    };

    #[test]
    fn bits_fly_out_bleed_and_come_to_rest() {
        let (mut g, mut rng) = gibs();
        g.burst(&Spill { flesh: 60.0, bone: 30.0, brain: 0.0 }, &BURST, &Room, &mut rng);
        assert!((12..30).contains(&g.bits.len()), "{}", g.bits.len());
        let (mut marks, mut jets) = (Vec::new(), Vec::new());
        for _ in 0..160 {
            g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets);
            assert!(g.bits.iter().all(|b| b.pose.p[1] > 0.0 && b.pose.p[0] < 2.0));
        }
        assert!(g.bits.iter().all(|b| b.still), "all lie");
        assert!(g.bits.iter().any(|b| b.pose.p[0] > 1.0), "some went far");
        assert!(marks.len() >= g.bits.len() && !jets.is_empty());
        for _ in 0..400 {
            g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets);
        }
        assert!(g.is_empty(), "and go in time");
    }
    #[test]
    fn brain_sticks_to_a_wall_and_slides_down() {
        let (mut g, mut rng) = gibs();
        g.burst(&Spill { brain: 90.0, ..Spill::default() }, &Burst { speed: 0.9, spread: 0.1, ..BURST }, &Room, &mut rng);
        assert!(g.bits.len() > 10);
        let (mut marks, mut jets) = (Vec::new(), Vec::new());
        for _ in 0..30 {
            g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets);
        }
        let high: Vec<f64> = g.bits.iter().filter(|b| b.stuck.is_some()).map(|b| b.pose.p[1]).collect();
        assert!(high.len() > 5, "{}", high.len());
        for _ in 0..100 {
            g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets);
        }
        let low: Vec<f64> = g.bits.iter().filter(|b| b.stuck.is_some()).map(|b| b.pose.p[1]).collect();
        assert!(low.iter().sum::<f64>() < high.iter().sum::<f64>() - 0.1);
    }
    #[test]
    fn guts_hang_from_the_body_and_lie_when_it_falls() {
        let (mut g, mut rng) = gibs();
        let hook = Hook { id: 7, part: 0, at: [0.0; 3] };
        let at = [0.0, 1.2, 0.0];
        g.string(&Cord { at: [at, add(at, [0.2, 0.0, 0.0])], ends: [Some(hook), None], links: 12, ..CORD }, &Room, &mut rng);
        assert_eq!((g.hooked(7), g.hooked(8)), (1, 0));
        let (mut marks, mut jets) = (Vec::new(), Vec::new());
        for _ in 0..200 {
            g.tick(&Room, &mut rng, |h| (h.id == 7).then_some(at), &mut marks, &mut jets);
        }
        let s = &g.strands[0];
        assert!(len(sub(s.nodes[0], at)) < 1e-9);
        let low = s.nodes[11][1];
        assert!((0.1..0.5).contains(&low), "hangs to {low}");
        for w in s.nodes.windows(2) {
            assert!((len(sub(w[1], w[0])) - LINK).abs() < LINK * 0.3);
        }
        // The body goes: it drops, lies on the floor and comes to rest.
        for _ in 0..150 {
            g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets);
        }
        let s = &g.strands[0];
        assert!(s.nodes.iter().all(|p| p[1] > 0.0 && p[1] < 0.3), "{:?}", s.nodes);
        assert!(s.resting());
    }
    #[test]
    fn a_strand_between_two_halves_tears_when_they_part() {
        let (mut g, mut rng) = gibs();
        let hook = |id| Some(Hook { id, part: 0, at: [0.0; 3] });
        g.string(&Cord { at: [[0.0, 1.0, 0.0], [0.5, 1.0, 0.0]], ends: [hook(1), hook(2)], links: 10, ..CORD }, &Room, &mut rng);
        let far = std::cell::Cell::new(0.5);
        let find = |h: &Hook| Some(if h.id == 1 { [0.0, 1.0, 0.0] } else { [0.0, 1.0, far.get()] });
        for _ in 0..40 {
            g.tick(&Room, &mut rng, find, &mut Vec::new(), &mut Vec::new());
        }
        assert_eq!(g.hooked(2), 1);
        far.set(4.0);
        g.tick(&Room, &mut rng, find, &mut Vec::new(), &mut Vec::new());
        assert_eq!((g.hooked(1), g.hooked(2)), (1, 0));
    }
    #[test]
    fn the_limits_hold_and_boxes_are_where_they_say() {
        let (mut g, mut rng) = gibs();
        (g.most, g.most_strands) = (20, 2);
        for _ in 0..30 {
            g.burst(&Spill { flesh: 60.0, bone: 30.0, brain: 40.0 }, &BURST, &Room, &mut rng);
            g.string(&CORD, &Room, &mut rng);
            g.tick(&Room, &mut rng, |_| None, &mut Vec::new(), &mut Vec::new());
            assert!(g.bits.len() <= 20 && g.strands.len() <= 2);
        }
        let mut all = Vec::new();
        g.blocks([0.0; 3], 0.5, 64.0, |b| all.push(b));
        assert_eq!(all.len(), 20 + 2 * 8);
        for b in &all {
            let m = b.matrix();
            // The middle of the unit box goes to the middle of this one.
            let mid: V3 = std::array::from_fn(|r| (0..3).map(|c| f64::from(m[r * 4 + c]) * 0.5).sum::<f64>() + f64::from(m[r * 4 + 3]));
            assert!(len(mid) < 1e-5);
            let mut sides = 0;
            b.faces([0.0, 5.0, 0.0], |_, _| sides += 1);
            assert_eq!(sides, 3);
        }
    }
    #[test]
    fn organs_and_hats_come_to_rest_and_feet_send_them_rolling() {
        let mut rng = Rng(4);
        for kind in [Kind::Heart, Kind::Lung, Kind::Liver, Kind::Hat, Kind::Cloth] {
            let size = if kind == Kind::Cloth { [0.1, 0.008, 0.08] } else { [0.3, 0.2, 0.25] };
            let mut g = Gibs { most: 50, life: 9999, ..Gibs::default() };
            g.drop(kind, [0.0, 1.6, 0.0], size, [0.08, 0.1, 0.03], 0x80_2020, Some(0x80_0000), &Room, &mut rng);
            let (mut marks, mut jets) = (Vec::new(), Vec::new());
            let mut ticks = 0;
            while !g.bits[0].still && ticks < 400 {
                g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets);
                ticks += 1;
            }
            let p = g.bits[0].pose.p;
            assert!(g.bits[0].still && (0.0..0.2).contains(&p[1]), "{kind:?} at {p:?} after {ticks}");
            assert!(!marks.is_empty(), "{kind:?} is wet");
            // Cloth takes longer down than a liver.
            assert!(if kind == Kind::Cloth { ticks > 20 } else { ticks < 90 }, "{kind:?} {ticks}");
            let feet = [[p[0] - 0.7, 0.0, p[2] - 0.3], [p[0] - 0.02, 1.8, p[2] + 0.3]];
            g.kick(feet[0], feet[1], [0.2, 0.0, 0.0]);
            (0..60).for_each(|_| g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets));
            let now = g.bits[0].pose.p;
            assert!(now[0] > p[0] + if kind == Kind::Cloth { 0.05 } else { 0.15 } && now[1] > 0.0, "{kind:?} went from {p:?} to {now:?}");
            // Who stands still kicks nothing.
            g.kick([now[0] - 0.2, 0.0, now[2] - 0.2], [now[0] + 0.2, 1.8, now[2] + 0.2], [0.0; 3]);
            (0..40).for_each(|_| g.tick(&Room, &mut rng, |_| None, &mut marks, &mut jets));
            assert!(g.bits[0].still, "{kind:?}");
        }
    }
}
