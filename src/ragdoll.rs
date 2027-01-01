//! Rigid pieces, real ball joints between them, and the ground.
//!
//! Horizon has no rigid bodies, joints or impulses to build on, only collision boxes to read, so
//! this is the mod's own small solver: position based dynamics with substeps (XPBD). A piece is a
//! box with the mass and inertia of the voxels in it. A joint holds two pieces together at a
//! point and limits how far they turn from rest. Pieces meet blocks at their corners; they don't
//! meet each other. Someone who walks into them shoves them, and a hand can hold one of them.
//!
//! Both sides run it. The server's run decides; a client follows its key frames
//! (`crate::state::Motion`).
use crate::carve::Fragment;
use crate::math::{Pose, Quat, V3, add, cross, dot, len, mul, norm_or, sub};
use crate::model::Role;
use crate::nerve::{Drive, Effort, Felt, Life, Nerves};
use crate::voxel::{Bits, BodyState, Layout, Mat, pieces, texels};

pub const TICK: f64 = 0.05;
const SUBSTEPS: usize = 10;
const GRAVITY: f64 = 24.0;
/// Blocks a second. At this speed a piece moves a quarter block a substep, so none passes a wall.
const MAX_SPEED: f64 = 50.0;
const MAX_SPIN: f64 = 25.0;
const FRICTION: f64 = 0.7;
const BOUNCE: f64 = 0.25;
/// Still for this many ticks, a ragdoll sleeps.
const REST_TICKS: u32 = 12;
/// It sleeps after this long whatever it does (10 seconds).
pub const MAX_TICKS: u32 = 200;
/// The most pieces one body makes.
pub const MAX_PIECES: usize = 24;

/// Pieces a death makes, and which hang together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assembly {
    pub pieces: Vec<Fragment>,
    pub joints: Vec<Joint>,
}
/// `a` and `b` meet at `at`, in the model frame at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub a: u8,
    pub b: u8,
    pub at: [f32; 3],
    /// How far they turn from rest, in radians.
    pub limit: f32,
}

/// Cuts what is left of a body into its rigid pieces: the head, two halves of the trunk, and two
/// of each limb, each split again where it no longer holds. With `jointed`, pieces that still
/// touch across a cut of ours, or whose joint is still there, stay together.
pub fn assemble(layout: &Layout, body: &BodyState, jointed: bool) -> Assembly {
    let mut out = Assembly::default();
    // For each part, its pieces: index, and whether each reaches the part's joint.
    let mut trunk: Vec<usize> = Vec::new();
    let mut hangs: Vec<(usize, usize)> = Vec::new();
    for (pi, p) in layout.parts.iter().enumerate() {
        let state = &body.parts[pi];
        let mid = match p.def.role {
            Role::Head | Role::Extra => None,
            // A spider's chest is no bigger than a fist.
            Role::Torso if p.slices() < if layout.vs == 0 { 14 } else { 7 } => None,
            _ if p.slices() < if layout.vs == 0 { 12 } else { 6 } => None,
            _ => Some(state.hang.map_or(p.slices() / 2, usize::from)),
        };
        for piece in pieces(p, &state.gone, layout.vs) {
            let halves = split(p.len(), &piece, |i| mid.is_some_and(|m| p.slice(i) >= m));
            let mut upper = None;
            for (far, keep) in halves.into_iter().enumerate() {
                if keep.count() == 0 || out.pieces.len() >= MAX_PIECES {
                    continue;
                }
                let at = out.pieces.len();
                let mut hurt = state.hurt.clone();
                (0..p.len())
                    .filter(|&i| !keep.get(i))
                    .for_each(|i| hurt.set(i, false));
                let joined = keep.ones().any(|i| p.slice(i) == 0);
                out.pieces.push(Fragment {
                    part: pi as u8,
                    keep,
                    hurt,
                });
                if p.def.role == Role::Torso {
                    trunk.push(at);
                    // More of a trunk hangs on the first of it.
                    if joined && layout.parts[..pi].iter().any(|q| q.def.role == Role::Torso) {
                        hangs.push((pi, at));
                    }
                } else if joined {
                    hangs.push((pi, at));
                }
                if far == 0 {
                    upper = Some(at);
                } else if let (Some(up), Some(m)) = (upper, mid) {
                    // The knee, elbow or waist: the middle of the slice they were cut at.
                    let g = &p.grids[0];
                    let mut v: V3 = std::array::from_fn(|a| {
                        f64::from(g.def.min[a]) + f64::from(g.def.size[a]) * 0.5
                    });
                    v[p.axis] = p.slice_edge(m, layout.vs);
                    let loose = state.hang.is_some();
                    let limit = match p.def.role {
                        Role::Torso => 0.5,
                        _ if loose => 2.6,
                        _ => 1.2,
                    };
                    out.joints.push(Joint {
                        a: up as u8,
                        b: at as u8,
                        at: p.def.rest().apply(v).map(|x| x as f32),
                        limit,
                    });
                }
            }
        }
    }
    for (pi, at) in hangs {
        let part = &layout.parts[pi].def;
        // The trunk piece nearest the joint, if the trunk is still there around it.
        let joint = part.joint().map(f64::from);
        let near = trunk
            .iter()
            .filter(|&&t| usize::from(out.pieces[t].part) != pi)
            .map(|&t| (t, distance(layout, &out.pieces[t], joint)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, d)| *d < 5.0);
        if let Some((t, _)) = near {
            out.joints.push(Joint {
                a: t as u8,
                b: at as u8,
                at: part.joint(),
                limit: match part.role {
                    Role::Head => 0.8,
                    Role::Torso => 0.5,
                    Role::Extra => 0.6,
                    _ => 1.5,
                },
            });
        }
    }
    if !jointed {
        out.joints.clear();
    }
    out
}
fn split(n: usize, piece: &Bits, far: impl Fn(usize) -> bool) -> [Bits; 2] {
    let mut out = [Bits::new(n), Bits::new(n)];
    piece
        .ones()
        .for_each(|i| out[usize::from(far(i))].set(i, true));
    out
}
pub fn distance(layout: &Layout, f: &Fragment, to: V3) -> f64 {
    let p = &layout.parts[usize::from(f.part)];
    let to = p.def.rest().unapply(to);
    f.keep
        .ones()
        .map(|i| len(sub(p.centre(i, layout.vs), to)))
        .fold(f64::INFINITY, f64::min)
}

/// One rigid piece. Its frame has its centre of mass at the origin and the part's axes.
#[derive(Clone, Debug)]
pub struct Body {
    pub pose: Pose,
    pub vel: V3,
    pub spin: V3,
    /// Its corners from the centre of mass, in blocks.
    lo: V3,
    hi: V3,
    /// The centre of mass in the part's frame, in texels.
    pub com: V3,
    inv_mass: f64,
    inv_inertia: V3,
    before: Pose,
    /// Where it was when the ragdoll last moved for real.
    mark: Pose,
}
impl Body {
    fn point_mass(&self, r: V3, n: V3) -> f64 {
        let c = self.pose.q.unrotate(cross(r, n));
        self.inv_mass
            + (0..3)
                .map(|i| c[i] * c[i] * self.inv_inertia[i])
                .sum::<f64>()
    }
    /// Moves the body as impulse `p` at offset `r` from its centre does.
    fn push(&mut self, r: V3, p: V3) {
        self.pose.p = add(self.pose.p, mul(p, self.inv_mass));
        self.turn(cross(r, p));
    }
    fn turn(&mut self, torque: V3) {
        let local = self.pose.q.unrotate(torque);
        let local = std::array::from_fn(|i| local[i] * self.inv_inertia[i]);
        self.pose.q = self.pose.q.nudged(self.pose.q.rotate(local));
    }
    /// Its lowest point.
    pub fn low(&self) -> f64 {
        (0..8).map(|i| self.pose.apply(self.corner(i))[1]).fold(f64::INFINITY, f64::min)
    }
    fn corner(&self, i: usize) -> V3 {
        std::array::from_fn(|a| {
            if i >> a & 1 == 1 {
                self.hi[a]
            } else {
                self.lo[a]
            }
        })
    }
}

struct Link {
    a: usize,
    b: usize,
    ra: V3,
    rb: V3,
    rest: Quat,
    limit: f64,
}

/// A block's collision box, `[min x, y, z, max x, y, z]`, as `LevelRef::collision_boxes` gives.
pub type Solid = [f64; 6];

/// A hand's grip on one piece: a point of the piece, in its own frame, and where the hand is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hold {
    pub piece: usize,
    pub at: V3,
    pub to: V3,
}
/// How fast a hand moves what it holds, blocks a second: faster than anyone sprints.
const HAUL: f64 = 9.0;
/// Someone on foot: their box, and how fast they go in blocks a second.
#[derive(Clone, Copy, Debug)]
pub struct Walker {
    pub lo: V3,
    pub hi: V3,
    pub vel: V3,
}
impl Walker {
    /// The same one, seen from `origin`.
    pub fn from(&self, origin: V3) -> Self {
        Self { lo: sub(self.lo, origin), hi: sub(self.hi, origin), vel: self.vel }
    }
}
/// Slower than this they stand, and move nothing.
const WALKS: f64 = 0.8;

pub struct Ragdoll {
    pub bodies: Vec<Body>,
    links: Vec<Link>,
    pub ticks: u32,
    still: u32,
    touched: bool,
    pub asleep: bool,
    /// What still moves it, and for how many ticks it has.
    nerves: Option<Nerves>,
    pub lived: u32,
    /// Ticks it has moved by its weight alone, which is what it may come to rest by.
    limp: u32,
    /// By piece: it touched a block in the last tick.
    feet: Vec<bool>,
    /// How much of its weight water carries: more than 1 floats.
    pub float: f64,
    pub hold: Option<Hold>,
    /// It got up in the last tick, and stays up.
    pub stood: bool,
}

/// Where a body stood as it died: its model frame in the world, positions from the entity's own.
#[derive(Clone, Copy, Debug)]
pub struct Stand {
    pub yaw: f64,
    pub scale: f64,
    /// The entity's velocity, blocks a second.
    pub vel: V3,
}
impl Stand {
    pub fn turn(&self) -> Quat {
        crate::model::yaw_turn(self.yaw).then_local(crate::model::model_turn())
    }
    /// A place in the model frame, from the entity's feet, in blocks.
    pub fn place(&self, v: V3) -> V3 {
        crate::model::yaw_turn(self.yaw).rotate(crate::model::model_to_entity(v, self.scale))
    }
    #[cfg(test)]
    pub fn dir(&self, v: V3) -> V3 {
        self.turn().rotate(v)
    }
    /// A place from the entity's feet, back in the model frame.
    pub fn unplace(&self, v: V3) -> V3 {
        crate::model::entity_to_model(crate::model::yaw_turn(self.yaw).unrotate(v), self.scale)
    }
    pub fn undir(&self, v: V3) -> V3 {
        self.turn().unrotate(v)
    }
}

impl Ragdoll {
    /// The pieces of `parts` as they stand at rest under `stand`.
    pub fn new(layout: &Layout, parts: &Assembly, stand: &Stand) -> Self {
        let texel = stand.scale / 16.0;
        let turn = stand.turn();
        let bodies: Vec<Body> = parts
            .pieces
            .iter()
            .map(|f| {
                let p = &layout.parts[usize::from(f.part)];
                let (mut com, mut weight) = ([0.0; 3], 0.0);
                let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                let half = texels(layout.vs) * 0.5;
                for i in f.keep.ones() {
                    let c = p.centre(i, layout.vs);
                    let w = if p.mats[i] == Mat::Bone { 1.8 } else { 1.0 };
                    com = add(com, mul(c, w));
                    weight += w;
                    for a in 0..3 {
                        lo[a] = lo[a].min(c[a] - half);
                        hi[a] = hi[a].max(c[a] + half);
                    }
                }
                let com = mul(com, 1.0 / f64::max(weight, 1e-6));
                let (lo, hi) = (mul(sub(lo, com), texel), mul(sub(hi, com), texel));
                // Water's weight is 1000 a block; a body is about that. Lighter pieces are
                // counted as heavier than they are, so no joint holds a mass ratio over 10.
                let mass = (weight / layout.fineness() * texel.powi(3) * 1000.0).max(1.5);
                let s = sub(hi, lo);
                let inertia = |a: f64, b: f64| mass / 12.0 * (a * a + b * b).max(0.02);
                let rest = p.def.rest();
                let pose = Pose {
                    p: stand.place(rest.apply(com)),
                    q: turn.then_local(rest.q),
                };
                Body {
                    pose,
                    vel: stand.vel,
                    spin: [0.0; 3],
                    lo,
                    hi,
                    com,
                    inv_mass: 1.0 / mass,
                    inv_inertia: [
                        1.0 / inertia(s[1], s[2]),
                        1.0 / inertia(s[0], s[2]),
                        1.0 / inertia(s[0], s[1]),
                    ],
                    before: pose,
                    mark: pose,
                }
            })
            .collect();
        let links = parts
            .joints
            .iter()
            .filter_map(|j| {
                let (a, b) = (usize::from(j.a), usize::from(j.b));
                let at = stand.place(j.at.map(f64::from));
                let (pa, pb) = (bodies.get(a)?.pose, bodies.get(b)?.pose);
                Some(Link {
                    a,
                    b,
                    ra: pa.unapply(at),
                    rb: pb.unapply(at),
                    rest: pa.q.conj().then_local(pb.q),
                    limit: f64::from(j.limit),
                })
            })
            .collect();
        let mut doll = Self {
            feet: vec![false; bodies.len()],
            bodies,
            links,
            ticks: 0,
            still: 0,
            touched: false,
            asleep: false,
            nerves: None,
            lived: 0,
            limp: 0,
            float: 1.05,
            hold: None,
            stood: false,
        };
        // A squid's arms hang far below its box: on the ground it comes to lie higher than it was.
        let sunk = -doll.lowest();
        if sunk > 0.1 {
            for b in &mut doll.bodies {
                b.pose.p[1] += sunk;
                (b.before, b.mark) = (b.pose, b.pose);
            }
        }
        doll
    }

    /// Whether it is on its way up.
    pub fn rising(&self) -> bool {
        self.nerves.as_ref().is_some_and(|n| n.rising(self.lived))
    }
    /// Gives it the nerves of a body that has just died, or has lived on for `lived` ticks.
    pub fn enliven(&mut self, nerves: Option<Nerves>, lived: u32) {
        (self.nerves, self.lived) = (nerves, lived);
    }
    /// The nerves this ragdoll of `parts` has if its body died this moment ([`Nerves::new`]).
    pub fn nerves_of(
        &self,
        layout: &Layout,
        parts: &Assembly,
        scale: f64,
        life: &Life,
    ) -> Option<Nerves> {
        let coms: Vec<V3> = self.bodies.iter().map(|b| b.com).collect();
        Nerves::new(layout, parts, &coms, scale / 16.0, life)
    }
    /// The way its chest faces, level.
    pub fn facing(&self) -> V3 {
        self.nerves.as_ref().and_then(|n| n.facing(|i| self.bodies[i].pose.q)).unwrap_or([0.0, 0.0, 1.0])
    }
    pub fn alive(&self) -> bool {
        self.nerves.as_ref().is_some_and(|n| self.lived < n.life)
    }
    /// The middle of the body and how fast it goes.
    #[cfg(test)]
    pub fn middle(&self) -> (V3, V3) {
        let mass: f64 = self.bodies.iter().map(|b| 1.0 / b.inv_mass).sum();
        let sum = |f: fn(&Body) -> V3| {
            let all = self.bodies.iter().map(|b| mul(f(b), 1.0 / b.inv_mass / mass));
            all.fold([0.0; 3], add)
        };
        (sum(|b| b.pose.p), sum(|b| b.vel))
    }

    /// The ragdoll of `parts`, cut from this one's pieces: `from` tells which of these each new
    /// piece was part of. They lie where they lay, and move as they moved.
    pub fn recut(&self, layout: &Layout, parts: &Assembly, stand: &Stand, from: &[usize]) -> Self {
        let texel = stand.scale / 16.0;
        let mut new = Self::new(layout, parts, stand);
        for (b, old) in new.bodies.iter_mut().zip(from.iter().map(|&i| &self.bodies[i])) {
            b.pose = Pose {
                p: old.pose.apply(mul(sub(b.com, old.com), texel)),
                q: old.pose.q,
            };
            (b.before, b.mark) = (b.pose, b.pose);
            (b.vel, b.spin) = (old.vel, old.spin);
        }
        new.float = self.float;
        // The hand keeps what the cut left nearest to it.
        new.hold = self.hold.and_then(|h| {
            let grip = self.bodies[h.piece].pose.apply(h.at);
            let of = (0..from.len()).filter(|&i| from[i] == h.piece);
            let near = |i: &usize| len(sub(new.bodies[*i].pose.p, grip));
            let piece = of.min_by(|a, b| near(a).total_cmp(&near(b)))?;
            Some(Hold { piece, at: new.nearest(piece, grip), to: h.to })
        });
        new
    }

    /// The blow: `impulse` (a change of speed, blocks a second) at `at`. Pieces near it take the
    /// most, and all of them some, so the body goes with it.
    pub fn strike(&mut self, at: V3, impulse: V3, burst: f64) {
        for b in &mut self.bodies {
            let r = sub(at, b.pose.p);
            let share = 0.35 + 0.65 / (1.0 + (len(r) * 2.5).powi(2));
            b.vel = add(b.vel, mul(impulse, share));
            // A blast also throws pieces away from its middle.
            let out = norm_or(mul(r, -1.0), [0.0, 1.0, 0.0]);
            b.vel = add(b.vel, mul(out, burst / (1.0 + len(r))));
            let twist = cross(r, impulse);
            b.spin = add(b.spin, mul(twist, 1.5 * share));
        }
    }

    /// The piece `i`'s own box, from its centre of mass, in blocks.
    pub fn hull(&self, i: usize) -> (V3, V3) {
        (self.bodies[i].lo, self.bodies[i].hi)
    }
    /// The point of piece `i` nearest to `p`, in the piece's own frame.
    fn nearest(&self, i: usize, p: V3) -> V3 {
        let b = &self.bodies[i];
        let v = b.pose.unapply(p);
        std::array::from_fn(|a| v[a].clamp(b.lo[a], b.hi[a]))
    }
    /// Takes hold of the piece at `p`.
    pub fn grip(&mut self, p: V3) {
        let off = |i: usize| len(sub(self.bodies[i].pose.apply(self.nearest(i, p)), p));
        let piece = (0..self.bodies.len()).min_by(|a, b| off(*a).total_cmp(&off(*b)));
        self.hold = piece.map(|piece| Hold { piece, at: self.nearest(piece, p), to: p });
        self.wake();
    }
    /// Where the held point is.
    pub fn held_at(&self) -> Option<V3> {
        let h = self.hold?;
        Some(self.bodies.get(h.piece)?.pose.apply(h.at))
    }
    pub fn wake(&mut self) {
        (self.asleep, self.still, self.limp) = (false, 0, 0);
    }
    /// Someone walks into it: what is in their way goes along with them. Whether anything was.
    pub fn shove(&mut self, who: &Walker) -> bool {
        let go = [who.vel[0], 0.0, who.vel[2]];
        if len(go) < WALKS {
            return false;
        }
        let mid = mul(add(who.lo, who.hi), 0.5);
        let mut met = false;
        for b in &mut self.bodies {
            // The box around the piece as it lies.
            let c = b.pose.apply(mul(add(b.lo, b.hi), 0.5));
            let half = mul(sub(b.hi, b.lo), 0.5);
            let axes: [V3; 3] = std::array::from_fn(|a| {
                b.pose.q.rotate(std::array::from_fn(|k| if k == a { half[a] } else { 0.0 }))
            });
            let wide = |a: usize| axes.iter().map(|x| x[a].abs()).sum::<f64>();
            if (0..3).any(|a| c[a] + wide(a) <= who.lo[a] || c[a] - wide(a) >= who.hi[a]) {
                continue;
            }
            let aside = [c[0] - mid[0], 0.0, c[2] - mid[2]];
            // Ahead of them, and a little to the side it already is on. What is behind stays.
            if dot(aside, go) < 0.0 {
                continue;
            }
            let n = norm_or(add(norm_or(go, [0.0; 3]), aside), [0.0, 1.0, 0.0]);
            let lacks = dot(go, n) - dot(b.vel, n);
            if lacks > 0.0 {
                b.vel = add(b.vel, mul(n, lacks));
            }
            met = true;
        }
        if met {
            self.wake();
        }
        met
    }
    /// Pushes only what is near `at`: the rest of a lying body stays put.
    pub fn nudge(&mut self, at: V3, impulse: V3) {
        for b in &mut self.bodies {
            let r = sub(at, b.pose.p);
            let share = 1.0 / (1.0 + (len(r) * 3.0).powi(2));
            b.vel = add(b.vel, mul(impulse, share));
            b.spin = add(b.spin, mul(cross(r, impulse), share));
        }
    }

    /// The box around every piece now, wide enough for one tick's move.
    pub fn reach(&self) -> [f64; 6] {
        let mut out = [f64::INFINITY, f64::INFINITY, f64::INFINITY, 0.0, 0.0, 0.0];
        out[3..].fill(f64::NEG_INFINITY);
        for b in &self.bodies {
            let r = len(b.lo).max(len(b.hi)) + len(b.vel).min(MAX_SPEED) * TICK + 0.1;
            for a in 0..3 {
                out[a] = out[a].min(b.pose.p[a] - r);
                out[a + 3] = out[a + 3].max(b.pose.p[a] + r);
            }
        }
        out
    }

    /// One game tick. `solids` are the blocks' boxes in [`Self::reach`], and `wet` tells whether
    /// a point is under water, both in the ragdoll's own coordinates.
    pub fn tick(&mut self, solids: &[Solid], wet: impl Fn(V3) -> bool) {
        if self.asleep {
            return;
        }
        self.ticks += 1;
        let h = TICK / SUBSTEPS as f64;
        let alive = self.alive();
        let effort = match &self.nerves {
            Some(nerves) if alive => {
                let felt = self.bodies.iter().zip(&self.feet).map(|(b, t)| Felt {
                    p: b.pose.p,
                    q: b.pose.q,
                    v: b.vel,
                    touches: *t,
                    mass: 1.0 / b.inv_mass,
                    low: b.low(),
                });
                let felt: Vec<Felt> = felt.collect();
                nerves.plan(self.lived, &felt)
            }
            _ => Effort::default(),
        };
        // Nobody gets up in someone's hands.
        let effort = if self.hold.is_some() { Effort { guides: [None; 2], lift: 0.0, ..effort } } else { effort };
        self.stood = effort.stood && self.hold.is_none();
        if self.hold.is_some() {
            (self.limp, self.still) = (0, 0);
        }
        self.lived += u32::from(alive);
        self.limp += u32::from(!alive);
        let limp = self.limp;
        self.feet.fill(false);
        // Muscle and gristle: a joint resists turning, and a body that has all but come to rest
        // is let come to rest. Without this, thin limbs under a joint limit tremble for ever.
        let slow = self
            .bodies
            .iter()
            .all(|b| len(b.vel) < 1.5 && len(b.spin) < 10.0);
        let soothe = if alive {
            1.0
        } else if slow && self.touched {
            12.0 + f64::from(limp) * 0.4 + f64::from(limp.saturating_sub(60)) * 1.5
        } else if self.hold.is_some() {
            // It dangles, and doesn't swing for ever.
            3.0
        } else {
            0.0
        };
        self.touched = false;
        // Asked once a tick: nothing sinks far in one.
        let (mut calm, mut sound) = (true, true);
        let wets: u64 = self
            .bodies
            .iter()
            .enumerate()
            .filter(|(i, b)| *i < 64 && wet(b.pose.p))
            .fold(0, |w, (i, _)| w | 1 << i);
        // The blocks each piece can reach in this tick: most bodies are in reach of many, and each
        // of their pieces of few.
        let mut close: Vec<Solid> = Vec::with_capacity(self.bodies.len() * 6);
        let near: Vec<std::ops::Range<usize>> = self
            .bodies
            .iter()
            .map(|b| {
                let start = close.len();
                let far = len(b.lo).max(len(b.hi)) + (len(b.vel) + 4.0).min(MAX_SPEED) * TICK + 0.25;
                let p = b.pose.p;
                let meets = |s: &&Solid| (0..3).all(|a| p[a] + far > s[a] && p[a] - far < s[a + 3]);
                close.extend(solids.iter().filter(meets));
                start..close.len()
            })
            .collect();
        for _ in 0..SUBSTEPS {
            for (i, b) in self.bodies.iter_mut().enumerate() {
                b.before = b.pose;
                let water = wets >> i.min(63) & 1 == 1;
                let g = if water {
                    GRAVITY * (1.0 - self.float)
                } else {
                    GRAVITY
                };
                b.vel[1] -= g * h * if water { 1.0 } else { 1.0 - effort.lift };
                let (drag, spin_drag) = if water {
                    (3.0, 4.0)
                } else {
                    (0.15 + soothe * 0.5, 0.8 + soothe)
                };
                for g in effort.guides.iter().flatten().filter(|g| g.b == i && !water) {
                    let want = limit(mul(sub(g.to, b.pose.p), 7.0), g.most);
                    b.vel = add(b.vel, mul(sub(want, b.vel), g.pull));
                }
                b.vel = add(b.vel, mul(effort.reel, h));
                b.vel = limit(mul(b.vel, (1.0 - drag * h).max(0.0)), MAX_SPEED);
                b.spin = limit(mul(b.spin, (1.0 - spin_drag * h).max(0.0)), MAX_SPIN);
                b.pose.p = add(b.pose.p, mul(b.vel, h));
                b.pose.q = b.pose.q.nudged(mul(b.spin, h));
            }
            for d in effort.drives.iter().flatten() {
                self.drive(d, h);
            }
            self.haul(h);
            // One piece in a hand carries the weight of all: its joints take more goes to hold.
            for _ in 0..if self.hold.is_some() { 4 } else { 1 } {
                for l in 0..self.links.len() {
                    self.solve_link(l);
                }
            }
            let mut touched = false;
            for ((b, foot), near) in self.bodies.iter_mut().zip(&mut self.feet).zip(&near) {
                let into = b.vel;
                // What its own muscles and joints did to it, before the ground answers.
                let own = mul(sub(b.pose.p, b.before.p), 1.0 / h);
                let hit = contacts(b, &close[near.clone()]);
                *foot |= hit.is_some();
                b.vel = mul(sub(b.pose.p, b.before.p), 1.0 / h);
                let turned = b.pose.q.then_local(b.before.q.conj());
                b.spin = mul(turned.to_vec(), 1.0 / h);
                touched |= hit.is_some();
                if let Some(n) = hit {
                    // Give back part of a fast landing, and nothing of a slow one.
                    let fell = -dot(into, n);
                    if fell > 2.0 {
                        let now = dot(b.vel, n);
                        b.vel = add(b.vel, mul(n, (fell * BOUNCE - now).max(0.0)));
                    } else {
                        // What correcting an overlap added is no speed of its own.
                        let now = dot(b.vel, n);
                        let lifts = if alive { dot(own, n).max(0.0) + 0.6 } else { 0.0 };
                        b.vel = sub(b.vel, mul(n, (now - lifts).max(0.0)));
                        b.spin = mul(b.spin, 1.0 - 6.0 * h);
                    }
                }
            }
            self.touched |= touched;
            for l in &self.links {
                if l.a != l.b {
                    let (a, b) = (self.bodies[l.a].spin, self.bodies[l.b].spin);
                    let share = mul(sub(b, a), (5.0 * h).min(0.5));
                    self.bodies[l.a].spin = add(a, share);
                    self.bodies[l.b].spin = sub(b, share);
                }
            }
        }
        for b in &mut self.bodies {
            sound &= crate::math::finite(b.pose.p) && crate::math::finite(b.vel);
            // By where it went, not how fast it moves: a small limb can tremble on the spot.
            let turned = b.pose.q.then_local(b.mark.q.conj()).to_vec();
            calm &= len(sub(b.pose.p, b.mark.p)) < 0.06 && len(turned) < 0.35;
        }
        if !calm {
            self.bodies.iter_mut().for_each(|b| b.mark = b.pose);
        }
        self.still = if calm && !alive && self.hold.is_none() { self.still + 1 } else { 0 };
        self.asleep = !sound || self.still >= REST_TICKS || limp >= MAX_TICKS;
        if self.asleep {
            self.bodies.iter_mut().for_each(|b| {
                (b.vel, b.spin) = ([0.0; 3], [0.0; 3]);
                if !crate::math::finite(b.pose.p) {
                    b.pose = b.before;
                }
            });
        }
    }

    /// A muscle's pull: turns one piece towards where it is wanted, against the other.
    fn drive(&mut self, d: &Drive, h: f64) {
        let b = &self.bodies[d.b];
        let now = b.pose.q.rotate(d.axis);
        let off = cross(now, d.to);
        let (s, c) = (len(off), dot(now, d.to));
        if s < 1e-6 {
            return;
        }
        let n = mul(off, 1.0 / s);
        let inv = |b: &Body| {
            let c = b.pose.q.unrotate(n);
            (0..3).map(|i| c[i] * c[i] * b.inv_inertia[i]).sum::<f64>()
        };
        let against = d.a.map(|a| &self.bodies[a]);
        let spin = dot(sub(b.spin, against.map_or([0.0; 3], |a| a.spin)), n);
        // A spring with as much damping as stops it from swinging past.
        let pull = d.gain * s.atan2(c) - 1.8 * d.gain.sqrt() * spin * h;
        let w = inv(b) + against.map_or(0.0, inv);
        let turn = mul(n, pull.clamp(-d.most, d.most) / w.max(1e-9));
        self.bodies[d.b].turn(turn);
        if let Some(a) = d.a {
            self.bodies[a].turn(mul(turn, -1.0));
        }
    }

    /// Moves the held point towards the hand.
    fn haul(&mut self, h: f64) {
        let Some(hold) = self.hold else { return };
        let Some(b) = self.bodies.get_mut(hold.piece) else {
            return;
        };
        let r = b.pose.q.rotate(hold.at);
        let step = limit(mul(sub(hold.to, add(b.pose.p, r)), 0.3), HAUL * h);
        let d = len(step);
        if d > 1e-7 {
            let w = b.point_mass(r, mul(step, 1.0 / d));
            b.push(r, mul(step, 1.0 / w.max(1e-9)));
        }
    }

    fn solve_link(&mut self, l: usize) {
        let link = &self.links[l];
        let (ia, ib) = (link.a, link.b);
        if ia == ib {
            return;
        }
        let (low, high) = self.bodies.split_at_mut(ia.max(ib));
        let (a, b) = if ia < ib {
            (&mut low[ia], &mut high[0])
        } else {
            (&mut high[0], &mut low[ib])
        };
        // How far they are turned from rest, and back to the limit if past it.
        let off = a.pose.q.then_local(link.rest).conj();
        let off = b.pose.q.then_local(off).to_vec();
        let angle = len(off);
        if angle > link.limit {
            let n = mul(off, 1.0 / angle);
            let inv = |b: &Body| {
                let c = b.pose.q.unrotate(n);
                (0..3).map(|i| c[i] * c[i] * b.inv_inertia[i]).sum::<f64>()
            };
            let w = inv(a) + inv(b);
            let fix = mul(n, (angle - link.limit) / w.max(1e-9) * 0.5);
            a.turn(fix);
            b.turn(mul(fix, -1.0));
        }
        // Then the point they share.
        let (ra, rb) = (a.pose.q.rotate(link.ra), b.pose.q.rotate(link.rb));
        let gap = sub(add(b.pose.p, rb), add(a.pose.p, ra));
        let d = len(gap);
        if d > 1e-7 {
            let n = mul(gap, 1.0 / d);
            let w = a.point_mass(ra, n) + b.point_mass(rb, n);
            let p = mul(gap, 1.0 / w.max(1e-9));
            a.push(ra, p);
            b.push(rb, mul(p, -1.0));
        }
    }

    /// The widest gap between two pieces a joint holds, in blocks.
    #[cfg(test)]
    fn gap(&self) -> f64 {
        self.links
            .iter()
            .map(|l| {
                let (a, b) = (&self.bodies[l.a], &self.bodies[l.b]);
                len(sub(a.pose.apply(l.ra), b.pose.apply(l.rb)))
            })
            .fold(0.0, f64::max)
    }

    /// Takes poses and speeds from a key frame. False when they don't fit this ragdoll.
    pub fn restore(&mut self, frames: &[(Pose, V3, V3)]) -> bool {
        if frames.len() != self.bodies.len() {
            return false;
        }
        for (b, (pose, vel, spin)) in self.bodies.iter_mut().zip(frames) {
            (b.pose, b.vel, b.spin) = (*pose, *vel, *spin);
        }
        true
    }
}
fn limit(v: V3, max: f64) -> V3 {
    let l = len(v);
    if l > max { mul(v, max / l) } else { v }
}

/// Moves `b` out of the blocks its corners are in, with friction. Returns the way out of the
/// deepest one.
fn contacts(b: &mut Body, solids: &[Solid]) -> Option<V3> {
    let mut deepest: Option<(f64, V3)> = None;
    for i in 0..8 {
        let local = b.corner(i);
        let at = b.pose.apply(local);
        let Some((n, depth)) = way_out(at, solids) else {
            continue;
        };
        if deepest.is_none_or(|(d, _)| depth > d) {
            deepest = Some((depth, n));
        }
        let r = sub(at, b.pose.p);
        let push = depth / b.point_mass(r, n).max(1e-9);
        b.push(r, mul(n, push));
        // Friction: the corner stays where it was along the face, as far as its grip goes.
        let now = b.pose.apply(local);
        let moved = sub(now, b.before.apply(local));
        let along = sub(moved, mul(n, dot(moved, n)));
        let slid = len(along);
        if slid > 1e-9 {
            let t = mul(along, 1.0 / slid);
            let r = sub(now, b.pose.p);
            let stop = slid / b.point_mass(r, t).max(1e-9);
            b.push(r, mul(t, -stop.min(FRICTION * push)));
        }
    }
    deepest.map(|(_, n)| n)
}

/// The shortest way from `at` out of the blocks: its direction and length. A face that another
/// block covers is no way out, so a floor's seams don't catch.
fn way_out(at: V3, solids: &[Solid]) -> Option<(V3, f64)> {
    let inside = |s: &Solid, v: V3| (0..3).all(|a| v[a] > s[a] && v[a] < s[a + 3]);
    let mut best: Option<(V3, f64)> = None;
    let mut buried = None;
    for s in solids.iter().filter(|s| inside(s, at)) {
        for (f, face) in s.iter().enumerate() {
            let (a, up) = (f % 3, f >= 3);
            let depth = (face - at[a]).abs();
            if best.is_some_and(|(_, d)| d <= depth) {
                continue;
            }
            let mut n = [0.0; 3];
            n[a] = if up { 1.0 } else { -1.0 };
            let there = add(at, mul(n, depth + 1e-4));
            if solids.iter().any(|o| inside(o, there)) {
                // Out through the top at least, when every side is covered.
                if up && a == 1 {
                    buried = Some((n, depth.min(0.05)));
                }
                continue;
            }
            best = Some((n, depth));
        }
    }
    best.or(buried)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::species_index;

    const STAND: Stand = Stand {
        yaw: 0.0,
        scale: 1.0,
        vel: [0.0; 3],
    };
    /// A floor of whole blocks under y 0, as a level gives it.
    fn floor() -> Vec<Solid> {
        (-8..8)
            .flat_map(|x| {
                (-8..8).map(move |z| {
                    let (x, z) = (f64::from(x), f64::from(z));
                    [x, -1.0, z, x + 1.0, 0.0, z + 1.0]
                })
            })
            .collect()
    }
    fn body(kind: &str) -> (&'static Layout, BodyState) {
        let l = Layout::of(species_index(kind).unwrap(), 1);
        (l, BodyState::whole(l))
    }
    fn lowest(r: &Ragdoll) -> f64 {
        let corner = |b: &Body, i| b.pose.apply(b.corner(i))[1];
        r.bodies
            .iter()
            .flat_map(|b| (0..8).map(move |i| corner(b, i)))
            .fold(f64::INFINITY, f64::min)
    }
    fn settle(r: &mut Ragdoll, solids: &[Solid]) {
        while !r.asleep {
            r.tick(solids, |_| false);
        }
    }

    #[test]
    fn a_whole_zombie_is_eleven_pieces_on_ten_joints() {
        let (z, b) = body("minecraft:zombie");
        let a = assemble(z, &b, true);
        assert_eq!((a.pieces.len(), a.joints.len()), (11, 10));
        let kept: usize = a.pieces.iter().map(|p| p.keep.count()).sum();
        assert_eq!(kept, z.voxels());
        assert!(assemble(z, &b, false).joints.is_empty());
    }
    #[test]
    fn a_spider_is_chest_abdomen_head_and_eight_bent_legs() {
        let (s, b) = body("minecraft:spider");
        let a = assemble(s, &b, true);
        assert_eq!((a.pieces.len(), a.joints.len()), (20, 19));
        // The abdomen hangs on the chest where they meet, and every leg on the chest.
        let part = |i: u8| usize::from(a.pieces[usize::from(i)].part);
        let waist = a.joints.iter().find(|j| [part(j.a), part(j.b)] == [0, 1]).unwrap();
        assert_eq!(waist.at, [0.0, 15.0, 3.0]);
        assert_eq!(a.joints.iter().filter(|j| part(j.a) == 0 && part(j.b) > 2).count(), 8);
        // Without its abdomen the rest still holds together.
        let (_, mut b) = body("minecraft:spider");
        b.lose(s, 1);
        let a = assemble(s, &b, true);
        assert_eq!((a.pieces.len(), a.joints.len()), (18, 17));
    }
    #[test]
    fn a_lost_arm_leaves_no_piece_and_no_joint() {
        let (z, mut b) = body("minecraft:zombie");
        b.lose(z, 2);
        let a = assemble(z, &b, true);
        assert_eq!((a.pieces.len(), a.joints.len()), (9, 8));
        assert!(a.pieces.iter().all(|p| p.part != 2));
    }
    #[test]
    fn a_split_trunk_is_two_ragdolls() {
        let (z, mut b) = body("minecraft:zombie");
        let p = &z.parts[0];
        (0..p.len())
            .filter(|&i| p.slice(i) == 6)
            .for_each(|i| b.parts[0].gone.set(i, true));
        let a = assemble(z, &b, true);
        // Join the pieces that joints connect, and count what is left apart.
        let mut group: Vec<usize> = (0..a.pieces.len()).collect();
        for _ in 0..a.joints.len() {
            for j in &a.joints {
                let (x, y) = (group[usize::from(j.a)], group[usize::from(j.b)]);
                group.iter_mut().for_each(|g| {
                    if *g == y {
                        *g = x;
                    }
                });
            }
        }
        group.sort_unstable();
        group.dedup();
        assert_eq!(group.len(), 2);
    }
    #[test]
    fn every_body_falls_settles_and_holds_together() {
        let solids = floor();
        for s in crate::model::SPECIES {
            let (l, b) = body(s.kind);
            let stand = Stand {
                scale: s.scale,
                ..STAND
            };
            let mut r = Ragdoll::new(l, &assemble(l, &b, true), &stand);
            r.strike([0.0, 1.2, 0.0], [0.0, 1.0, -5.0], 0.0);
            let (mut worst, mut top) = (0.0_f64, 0.0_f64);
            while !r.asleep {
                r.tick(&solids, |_| false);
                worst = worst.max(r.gap());
                top = r.bodies.iter().map(|b| b.pose.p[1]).fold(top, f64::max);
            }
            let high = r.bodies.iter().map(|b| b.pose.p[1]).fold(0.0, f64::max);
            assert!(r.ticks < MAX_TICKS, "{} never lay still", s.kind);
            assert!(worst < 0.12 * s.scale.max(1.0), "{} came {worst} apart", s.kind);
            assert!(lowest(&r) > -0.06, "{} sank to {}", s.kind, lowest(&r));
            assert!(high < top, "{} is still at {high}", s.kind);
            assert!(top < 6.0_f64.max(3.2 * s.scale), "{} flew to {top}", s.kind);
        }
    }
    const LONG: Life = Life { seconds: 5.0, seed: 1, wound: None, hard: 0.0, living: false, rises: 0.0 };
    fn dying(kind: &str, seconds: f64, seed: u32, push: V3) -> Ragdoll {
        let (l, b) = body(kind);
        let scale = crate::model::SPECIES[l.species].scale;
        let parts = assemble(l, &b, true);
        let mut r = Ragdoll::new(l, &parts, &Stand { scale, ..STAND });
        let life = Life { seconds, seed, wound: Some([1.0, 6.0, -2.0]), hard: len(push), ..Life::default() };
        r.enliven(r.nerves_of(l, &parts, scale, &life), 0);
        r.strike([0.0, 1.0 * scale, 0.0], push, 0.0);
        r
    }
    #[test]
    fn a_dying_body_stays_up_a_while_then_falls_and_lies_still() {
        let solids = floor();
        let head = |r: &Ragdoll| r.bodies.iter().map(|b| b.pose.p[1]).fold(0.0, f64::max);
        let (mut alive, mut limp) = (0, 0);
        for seed in 0..12 {
            for (seconds, up) in [(6.0, &mut alive), (0.0, &mut limp)] {
                let mut r = dying("minecraft:zombie", seconds, seed, [0.0, 0.3, -2.0]);
                for _ in 0..12 {
                    r.tick(&solids, |_| false);
                }
                *up += u32::from(head(&r) > 1.35);
                settle(&mut r, &solids);
                assert!(head(&r) < 1.0, "seed {seed}: still up at {}", head(&r));
                assert!(r.ticks < r.lived + MAX_TICKS, "seed {seed} never lay still");
            }
        }
        assert!(alive >= 7 && limp == 0, "{alive} and {limp} of 12 were up");
    }
    /// A living one that is knocked down and has it in it to get up at its first try.
    fn downed(kind: &str, seed: u32, rises: f64) -> Ragdoll {
        let (l, b) = body(kind);
        let scale = crate::model::SPECIES[l.species].scale;
        let parts = assemble(l, &b, true);
        let mut r = Ragdoll::new(l, &parts, &Stand { scale, ..STAND });
        let life = Life { seconds: 30.0, seed, hard: 8.0, living: true, rises, ..Life::default() };
        r.enliven(r.nerves_of(l, &parts, scale, &life), 0);
        r.strike([0.0, 1.0 * scale, 0.0], [0.5, 0.5, -5.0], 0.0);
        r
    }
    #[test]
    fn who_is_knocked_down_gets_up_again_when_it_can() {
        let solids = floor();
        let mut told = String::new();
        let mut bad = 0;
        for kind in ["zombie", "player", "skeleton", "villager", "enderman", "pig", "cow", "sheep", "creeper", "chicken", "horse", "wolf", "spider"] {
            let (mut up, mut fell, mut ticks, mut worst) = (0, 0, 0, 0.0_f64);
            for seed in 0..6 {
                let mut r = downed(&format!("minecraft:{kind}"), seed, 1.0);
                let mut lay = false;
                for _ in 0..400 {
                    r.tick(&solids, |_| false);
                    worst = worst.max(r.gap());
                    let low = r.bodies[0].pose.p[1];
                    lay |= r.ticks > 15 && r.feet[0] && low < 0.6;
                    if r.stood {
                        break;
                    }
                }
                fell += usize::from(lay);
                up += usize::from(r.stood);
                ticks += r.ticks;
            }
            bad += usize::from(up < 5);
            told += &format!("{kind}: {up} of 6 up, {fell} lay first, after {} ticks, gap {worst:.3}\n", ticks / 6);
        }
        println!("{told}");
        assert_eq!(bad, 0, "\n{told}");
        // Who can't, tries, and stays down.
        let ever = (0..10).any(|seed| {
            let mut r = downed("minecraft:zombie", seed, 0.0);
            (0..500).any(|_| {
                r.tick(&solids, |_| false);
                r.stood
            })
        });
        assert!(!ever);
    }
    /// Writes bodies getting up to a file, to be looked at: each piece's box, every few ticks.
    #[test]
    fn film() {
        let Some(file) = std::env::var_os("VOXEL_GORE_FILM") else { return };
        let solids = floor();
        let mut out = String::new();
        for (row, (kind, seed, rises)) in [("minecraft:zombie", 3, 1.0), ("minecraft:zombie", 7, 0.0), ("minecraft:cow", 2, 1.0)].into_iter().enumerate() {
            let mut r = downed(kind, seed, rises);
            for _ in 0..170 {
                if r.ticks.is_multiple_of(10) {
                    for (i, b) in r.bodies.iter().enumerate() {
                        let c: Vec<String> = (0..8).flat_map(|k| b.pose.apply(b.corner(k))).map(|v| format!("{v:.3}")).collect();
                        out += &format!("{row} {} {i} {}\n", r.ticks / 10, c.join(" "));
                    }
                }
                r.tick(&solids, |_| false);
            }
        }
        std::fs::write(file, out).unwrap();
    }
    #[test]
    fn every_dying_body_holds_together_and_goes_nowhere_far() {
        let solids = floor();
        for s in crate::model::SPECIES {
            let mut r = dying(s.kind, 4.0, 5, [1.0, 0.3, -1.5]);
            let (mut worst, mut fast) = (0.0_f64, 0.0_f64);
            while !r.asleep {
                r.tick(&solids, |_| false);
                worst = worst.max(r.gap());
                let (at, v) = r.middle();
                assert!(at[1] < 2.6 * s.scale && at[0].hypot(at[2]) < 4.5_f64.max(2.0 * s.scale), "{} at {at:?}", s.kind);
                fast = fast.max(len(v));
            }
            assert!(worst < 0.16 * s.scale.max(1.0), "{} came {worst} apart", s.kind);
            assert!(fast < 12.0, "{} went {fast}", s.kind);
            assert!(lowest(&r) > -0.08, "{} sank to {}", s.kind, lowest(&r));
        }
    }
    #[test]
    fn it_writhes_on_the_ground_and_a_limp_one_does_not() {
        let solids = floor();
        let moved = |seconds: f64| {
            let mut r = dying("minecraft:player", seconds, 3, [0.0, 0.5, -9.0]);
            for _ in 0..45 {
                r.tick(&solids, |_| false);
            }
            let mut way = 0.0;
            for _ in 0..40 {
                let was: Vec<V3> = r.bodies.iter().map(|b| b.pose.p).collect();
                r.tick(&solids, |_| false);
                way += r.bodies.iter().zip(&was).map(|(b, w)| len(sub(b.pose.p, *w))).sum::<f64>();
            }
            way
        };
        let (alive, limp) = (moved(8.0), moved(0.0));
        assert!(alive > 1.0 && limp < 0.1, "{alive} {limp}");
    }
    #[test]
    fn without_its_brain_a_body_is_limp() {
        let (l, whole) = body("minecraft:cow");
        let nerves = |b: &BodyState| {
            let parts = assemble(l, b, true);
            let r = Ragdoll::new(l, &parts, &STAND);
            r.nerves_of(l, &parts, 1.0, &LONG)
        };
        assert!(nerves(&whole).is_some());
        let mut shot = whole.clone();
        let brain: Vec<usize> = (0..l.parts[1].len()).filter(|&i| l.parts[1].mats[i] == Mat::Organ).collect();
        brain.iter().take(brain.len() / 2).for_each(|&i| shot.parts[1].gone.set(i, true));
        assert!(nerves(&shot).is_none(), "half its brain is gone");
        let mut headless = whole.clone();
        headless.lose(l, 1);
        assert!(nerves(&headless).is_none());
        // Its head cut from the trunk: the head may live, the body doesn't move.
        let parts = assemble(l, &whole, false);
        let r = Ragdoll::new(l, &parts, &STAND);
        assert!(r.nerves_of(l, &parts, 1.0, &LONG).is_none());
        let (g, golem) = body("minecraft:iron_golem");
        let parts = assemble(g, &golem, true);
        let r = Ragdoll::new(g, &parts, &STAND);
        assert!(r.nerves_of(g, &parts, 1.0, &LONG).is_none());
    }
    #[test]
    fn double_detail_weighs_and_falls_the_same() {
        for kind in ["minecraft:zombie", "minecraft:pig", "minecraft:horse"] {
            let at = |vs: u8| {
                let l = Layout::of(species_index(kind).unwrap(), vs);
                let parts = assemble(l, &BodyState::whole(l), true);
                let r = Ragdoll::new(l, &parts, &STAND);
                (parts.pieces.len(), parts.joints.len(), r)
            };
            let ((n, j, one), (m, k, mut half)) = (at(1), at(0));
            assert_eq!((n, j), (m, k), "{kind}");
            for (a, b) in one.bodies.iter().zip(&half.bodies) {
                assert!((a.inv_mass / b.inv_mass - 1.0).abs() < 0.35, "{kind}");
                assert!(len(sub(a.pose.p, b.pose.p)) < 0.05, "{kind}");
            }
            half.strike([0.0, 1.0, 0.0], [0.0, 1.0, -4.0], 0.0);
            settle(&mut half, &floor());
            assert!(half.ticks < MAX_TICKS && lowest(&half) > -0.06, "{kind}");
        }
    }
    #[test]
    fn a_dead_zombie_ends_lying_down() {
        let (z, b) = body("minecraft:zombie");
        let mut r = Ragdoll::new(z, &assemble(z, &b, true), &STAND);
        r.strike([0.0, 1.4, 0.0], [0.0, 0.5, -4.0], 0.0);
        settle(&mut r, &floor());
        let high = r.bodies.iter().map(|b| b.pose.p[1]).fold(0.0, f64::max);
        assert!(high < 0.75, "still at {high}");
        let z = r.bodies.iter().map(|b| b.pose.p[2]).sum::<f64>() / r.bodies.len() as f64;
        assert!(z < -0.3, "it fell the way it was struck, not to {z}");
    }
    #[test]
    fn a_harder_blow_throws_it_further() {
        let (z, b) = body("minecraft:zombie");
        let far = |speed: f64| {
            let mut r = Ragdoll::new(z, &assemble(z, &b, true), &STAND);
            r.strike([0.0, 1.2, 0.0], [speed, 2.0, 0.0], 0.0);
            settle(&mut r, &floor());
            r.bodies.iter().map(|b| b.pose.p[0]).sum::<f64>() / r.bodies.len() as f64
        };
        let (soft, hard) = (far(2.0), far(12.0));
        assert!(hard > soft + 1.0, "{soft} then {hard}");
    }
    #[test]
    fn a_wall_stops_a_fast_piece() {
        let (z, b) = body("minecraft:zombie");
        let mut solids = floor();
        for y in 0..5 {
            for x in -4..4 {
                let (x, y) = (f64::from(x), f64::from(y));
                solids.push([x, y, 3.0, x + 1.0, y + 1.0, 4.0]);
            }
        }
        let mut r = Ragdoll::new(z, &assemble(z, &b, false), &STAND);
        r.strike([0.0, 1.0, 0.0], [0.0, 1.0, 60.0], 0.0);
        settle(&mut r, &solids);
        for b in &r.bodies {
            assert!(b.pose.p[2] < 3.1, "a piece is at {:?}", b.pose.p);
        }
    }
    /// Someone who walks along x at `speed` for `ticks`, from `x`.
    fn walk(r: &mut Ragdoll, x: f64, speed: f64, ticks: usize) -> bool {
        let mut met = false;
        for t in 0..ticks {
            let x = x + speed * TICK * t as f64;
            let (lo, hi) = ([x - 0.3, 0.0, -0.3], [x + 0.3, 1.8, 0.3]);
            met |= r.shove(&Walker { lo, hi, vel: [speed, 0.0, 0.0] });
            r.tick(&floor(), |_| false);
        }
        met
    }
    #[test]
    fn walking_into_a_body_moves_it() {
        for kind in ["minecraft:zombie", "minecraft:cow", "minecraft:chicken"] {
            let (l, b) = body(kind);
            let mut r = Ragdoll::new(l, &assemble(l, &b, true), &STAND);
            r.strike([0.0, 1.0, 0.0], [0.5, 0.0, 0.5], 0.0);
            settle(&mut r, &floor());
            let from = r.middle().0;
            assert!(!walk(&mut r, from[0] - 0.2, 0.0, 5) && r.asleep, "{kind}: standing there");
            assert!(walk(&mut r, from[0] - 2.5, 4.3, 25), "{kind}");
            settle(&mut r, &floor());
            let moved = r.middle().0[0] - from[0];
            assert!((0.3..5.0).contains(&moved), "{kind} went {moved}");
            assert!(r.gap() < 0.1 && lowest(&r) > -0.06, "{kind}");
        }
    }
    #[test]
    fn a_held_body_hangs_from_the_hand_and_falls_when_let_go() {
        for kind in ["minecraft:zombie", "minecraft:cow", "minecraft:chicken"] {
            let (l, b) = body(kind);
            let mut r = Ragdoll::new(l, &assemble(l, &b, true), &STAND);
            r.strike([0.0, 1.0, 0.0], [0.5, 0.0, 0.5], 0.0);
            settle(&mut r, &floor());
            r.grip(r.bodies[0].pose.p);
            let mut far: f64 = 0.0;
            for t in 0..400 {
                // Carried about at a sprint, once it is up.
                let along = f64::from((t - 40i32).max(0)) * TICK * 5.6;
                r.hold.as_mut().unwrap().to = [2.0 * along.sin(), 1.6, 2.0 * along.cos()];
                r.tick(&floor(), |_| false);
                far = far.max(r.gap());
            }
            let hand = r.hold.unwrap().to;
            let off = len(sub(r.held_at().unwrap(), hand));
            assert!(off < 0.6, "{kind}: {off} from the hand");
            assert!(far < 0.15 && !r.asleep, "{kind}: {far} apart");
            r.hold = None;
            settle(&mut r, &floor());
            assert!(r.middle().0[1] < 0.8 && lowest(&r) > -0.06, "{kind}");
        }
    }
    #[test]
    fn loose_pieces_part_and_settle() {
        let (z, b) = body("minecraft:zombie");
        let mut r = Ragdoll::new(z, &assemble(z, &b, false), &STAND);
        r.strike([0.0, 0.8, 0.5], [0.0, 2.0, -4.0], 8.0);
        settle(&mut r, &floor());
        let spread = r
            .bodies
            .iter()
            .map(|b| len(sub(b.pose.p, r.bodies[0].pose.p)))
            .fold(0.0, f64::max);
        assert!(spread > 1.0, "{spread}");
        assert!(lowest(&r) > -0.06);
    }
    #[test]
    fn it_floats() {
        let (z, b) = body("minecraft:pig");
        let mut r = Ragdoll::new(z, &assemble(z, &b, true), &STAND);
        r.float = 1.3;
        for _ in 0..100 {
            r.tick(&[], |v| v[1] < 0.0);
        }
        let high = r
            .bodies
            .iter()
            .map(|b| b.pose.p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!((-1.0..1.0).contains(&high), "{high}");
    }
    #[test]
    fn it_repeats_exactly() {
        let (z, b) = body("minecraft:cow");
        let run = || {
            let mut r = Ragdoll::new(z, &assemble(z, &b, true), &STAND);
            r.strike([0.2, 0.9, 0.0], [3.0, 2.0, 1.0], 0.0);
            settle(&mut r, &floor());
            r.bodies.iter().map(|b| b.pose).collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }
    #[test]
    fn places_and_directions_go_there_and_back() {
        let s = Stand {
            yaw: 137.0,
            scale: 1.2,
            vel: [0.0; 3],
        };
        let v = [3.0, 9.0, -2.0];
        assert!(len(sub(s.unplace(s.place(v)), v)) < 1e-9);
        assert!(len(sub(s.undir(s.dir([0.0, 0.0, 1.0])), [0.0, 0.0, 1.0])) < 1e-9);
        // The model's front (-z) is the way the entity faces.
        let ahead = crate::model::yaw_turn(137.0).rotate([0.0, 0.0, 1.0]);
        assert!(len(sub(s.dir([0.0, 0.0, -1.0]), ahead)) < 1e-9);
    }
    #[test]
    fn seams_between_floor_blocks_push_up_only() {
        let s = floor();
        for x in [0.02, 0.98, 1.001] {
            let (n, d) = way_out([x, -0.05, 0.03], &s).unwrap();
            assert_eq!(n, [0.0, 1.0, 0.0]);
            assert!((d - 0.05).abs() < 1e-9);
        }
        assert!(way_out([0.5, 0.1, 0.5], &s).is_none());
    }
}
