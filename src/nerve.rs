//! What a dying body still does of its own: it stumbles to stay up, throws its arms out as it
//! falls, holds its wound and writhes, weaker and weaker, until it goes limp.
//!
//! It is a layer over the ragdoll, not an animation. Once a tick it looks at how the body stands
//! and what touches the ground, and picks where each limb wants to be; the ragdoll's solver then
//! turns the joints that way with no more than a muscle's strength, against weight, blows and the
//! ground. All of it hangs on the brain: a body without one, or a piece cut off from it, is limp.
use crate::math::{Quat, V3, add, cross, len, mul, norm_or, sub};
use crate::model::{Role, Tissue};
use crate::ragdoll::Assembly;
use crate::voxel::{Layout, Mat};

const TAU: f64 = std::f64::consts::TAU;
/// The share of its brain a body needs left to move.
const BRAIN: f64 = 0.7;
/// The most joints driven at once.
const DRIVES: usize = 16;

/// An arm, a leg or a wing that the brain still reaches.
#[derive(Clone, Debug)]
struct Limb {
    role: Role,
    /// The ragdoll's pieces: the half at the joint, and the other if the limb has two.
    upper: usize,
    lower: Option<usize>,
    /// The trunk piece it hangs on.
    trunk: usize,
    /// The way it points at rest, in the model's frame, and along each half in its own.
    rest: V3,
    axis: V3,
    /// Which side, as -1 or 1 along the model's x, and whether it is in the front half.
    side: f64,
    front: bool,
    /// Its own rhythm.
    beat: f64,
    phase: f64,
}

/// Turns piece `b` so that its `axis` points to `to`, against piece `a`.
#[derive(Clone, Copy, Debug)]
pub struct Drive {
    pub a: Option<usize>,
    pub b: usize,
    pub axis: V3,
    pub to: V3,
    /// The share of the way it is turned in a substep, and the most of it, in radians.
    pub gain: f64,
    pub most: f64,
}

/// What the muscles do for one tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct Effort {
    pub drives: [Option<Drive>; DRIVES],
    /// The share of its weight the legs carry.
    pub lift: f64,
    /// Where the trunk is pushed to by limbs that get it up.
    pub guides: [Option<Guide>; 2],
    /// What makes it reel while it is on its feet: a change of speed, blocks a second each second.
    pub reel: V3,
    /// It is up again and stays so.
    pub stood: bool,
}
/// Brings piece `b` towards `to`, no faster than `most`.
#[derive(Clone, Copy, Debug)]
pub struct Guide {
    pub b: usize,
    pub to: V3,
    pub most: f64,
    /// How hard, 0 to 1.
    pub pull: f64,
}
impl Effort {
    fn add(&mut self, d: Drive) {
        if let Some(free) = self.drives.iter_mut().find(|d| d.is_none()) {
            *free = Some(d);
        }
    }
}

/// A piece as the brain feels it.
#[derive(Clone, Copy, Debug)]
pub struct Felt {
    pub p: V3,
    pub q: Quat,
    pub v: V3,
    pub touches: bool,
    pub mass: f64,
    /// Its lowest point.
    pub low: f64,
}

/// What keeps a dying body moving, the same on both sides.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Life {
    /// How long a whole body goes on, in seconds. 0 is limp.
    pub seconds: f64,
    pub seed: u32,
    /// Where the last blow struck, in the model's frame at rest, and how fast it threw the body.
    pub wound: Option<V3>,
    pub hard: f64,
    /// It isn't dead: it lies, and may come round.
    pub living: bool,
    /// How likely each try to get up ends on its feet, 0 to 1.
    pub rises: f64,
}

/// A try to get up.
#[derive(Clone, Copy, Debug)]
struct Try {
    /// When it starts, in ticks, and how long the way up takes.
    from: f64,
    long: f64,
    /// How far up its strength gives out. Past 1 it gets there.
    fails: f64,
    /// How long it then stays.
    stays: f64,
}

#[derive(Clone, Debug)]
pub struct Nerves {
    /// Ticks until it goes limp, and how many of them it tries to stay up.
    pub life: u32,
    stands: f64,
    seed: u64,
    chest: usize,
    hips: usize,
    head: usize,
    limbs: Vec<Limb>,
    /// By piece: from its frame to the model's at rest. None for one the brain doesn't reach.
    model: Vec<Option<Quat>>,
    /// Goes on two legs.
    biped: bool,
    /// Goes on more than four, spread to its sides.
    crawler: bool,
    /// Where it was hit: the piece, and the place in its frame, in blocks.
    wound: Option<(usize, V3)>,
    tries: Vec<Try>,
    living: bool,
    /// How high the middles of the chest and the hips are when it stands.
    chest_high: f64,
    hips_high: f64,
}

fn random(seed: u64, n: u64) -> f64 {
    let mut x = seed ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ x >> 31) >> 11) as f64 / (1u64 << 53) as f64
}
fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The share of its brain a body has left.
pub fn brain_left(layout: &Layout, parts: &Assembly) -> f64 {
    let (mut all, mut left) = (0usize, 0usize);
    for (pi, p) in layout.parts.iter().enumerate() {
        if p.def.role != Role::Head {
            continue;
        }
        // A skull of bone all through counts whole.
        let organ = p.mats.contains(&Mat::Organ);
        let brain = |i: usize| !organ || p.mats[i] == Mat::Organ;
        all += (0..p.len()).filter(|&i| brain(i)).count();
        let most = parts.pieces.iter().filter(|f| usize::from(f.part) == pi);
        left += most.map(|f| f.keep.ones().filter(|&i| brain(i)).count()).max().unwrap_or(0);
    }
    if all == 0 { 0.0 } else { left as f64 / all as f64 }
}

/// When it tries to get up, and how each try ends. Both sides work out the same.
fn tries(by: &Life, life: f64, stands: f64, legs: f64, whole: usize, brain: f64) -> Vec<Try> {
    let mut out = Vec::new();
    let seed = u64::from(by.seed);
    // On no legs it doesn't think of it.
    if whole == 0 || legs < 0.3 || whole > 2 && legs < 0.5 {
        return out;
    }
    // On too few it only tries.
    let able = if whole <= 2 { legs > 0.9 } else { legs > 0.7 };
    let chance = match (able, by.living) {
        (false, _) => 0.0,
        (_, true) => by.rises,
        // The dying do too, now and then, for a moment.
        _ => 0.24 * brain,
    };
    let mut at = stands + 22.0 + 45.0 * random(seed, 60);
    // Not everyone has the will. Some stay where they fell, and some give it up after a try or two.
    // The worse they are, the more of them.
    let weak = (1.0 - chance).clamp(0.0, 1.0);
    let sure = by.living && chance > 0.99;
    let will = random(seed, 57);
    let gives_up = if sure { 0.0 } else { 0.3 + 0.35 * weak };
    if will < gives_up {
        return out;
    }
    let most = if !sure && will < gives_up + 0.22 { 1 + usize::from(random(seed, 58) < 0.5) } else { 24 };
    if !sure {
        // And it takes them a while.
        at += 160.0 * weak * random(seed, 59);
    }
    for n in 0..most as u64 {
        let dice = |k: u64| random(seed, 61 + n * 5 + k);
        let long = 26.0 + 18.0 * dice(0);
        if at + long > if by.living { life } else { life * 0.72 } {
            break;
        }
        let up = dice(1) < chance;
        let fails = if up { 2.0 } else { 0.2 + 0.72 * dice(2) };
        let stays = match (up, by.living) {
            (true, true) => 200.0,
            _ => 10.0 + 34.0 * dice(3),
        };
        out.push(Try { from: at, long, fails, stays });
        if up && by.living {
            break;
        }
        at += long * fails.min(1.0) + if up { stays } else { 0.0 } + 26.0 + 60.0 * dice(4);
    }
    out
}

impl Nerves {
    /// The nerves of a body that has just died, or none when nothing can move it. `coms` are its
    /// pieces' centres in their parts' frames.
    pub fn new(
        layout: &Layout,
        parts: &Assembly,
        coms: &[V3],
        texel: f64,
        by: &Life,
    ) -> Option<Self> {
        let (seconds, seed, hard) = (by.seconds, u64::from(by.seed), by.hard);
        let left = brain_left(layout, parts);
        if seconds <= 0.0 || left < BRAIN || layout.tissue == Tissue::Metal {
            return None;
        }
        let role = |i: usize| layout.parts[usize::from(parts.pieces[i].part)].def.role;
        let n = parts.pieces.len();
        let head = (0..n)
            .filter(|&i| role(i) == Role::Head)
            .max_by_key(|&i| parts.pieces[i].keep.count())?;
        // What hangs together with the head.
        let mut reached = vec![false; n];
        reached[head] = true;
        for _ in 0..parts.joints.len() {
            for j in &parts.joints {
                let (a, b) = (usize::from(j.a), usize::from(j.b));
                (reached[a], reached[b]) = (reached[a] | reached[b], reached[a] | reached[b]);
            }
        }
        let trunk: Vec<usize> = (0..n).filter(|&i| reached[i] && role(i) == Role::Torso).collect();
        let at = |i: usize| {
            let def = &layout.parts[usize::from(parts.pieces[i].part)].def;
            def.rest().apply(coms[i])
        };
        let neck = at(head);
        let near = |i: &usize| len(sub(at(*i), neck));
        let chest = trunk.iter().copied().min_by(|a, b| near(a).total_cmp(&near(b)))?;
        let hips = trunk.iter().copied().max_by(|a, b| near(a).total_cmp(&near(b)))?;
        let mid = mul(add(at(chest), at(hips)), 0.5);
        let mut limbs = Vec::new();
        for j in &parts.joints {
            let (t, upper) = (usize::from(j.a), usize::from(j.b));
            let r = role(upper);
            if !reached[upper] || role(t) != Role::Torso || matches!(r, Role::Torso | Role::Head) {
                continue;
            }
            let lower = parts.joints.iter().find(|k| usize::from(k.a) == upper).map(|k| usize::from(k.b));
            let pivot = j.at.map(f64::from);
            let rest = norm_or(sub(at(lower.unwrap_or(upper)), pivot), [0.0, 1.0, 0.0]);
            let def = &layout.parts[usize::from(parts.pieces[upper].part)].def;
            let k = limbs.len() as u64;
            limbs.push(Limb {
                role: r,
                upper,
                lower,
                trunk: t,
                rest,
                axis: def.rest().q.unrotate(rest),
                side: if pivot[0] < 0.0 { -1.0 } else { 1.0 },
                front: pivot[2] < mid[2],
                beat: 0.7 + 0.8 * random(seed, 10 + k),
                phase: random(seed, 40 + k),
            });
        }
        let legs = limbs.iter().filter(|l| matches!(l.role, Role::Leg(_))).count();
        let whole = layout.parts.iter().filter(|p| matches!(p.def.role, Role::Leg(_))).count();
        let model = (0..n)
            .map(|i| {
                let def = &layout.parts[usize::from(parts.pieces[i].part)].def;
                reached[i].then(|| def.rest().q.conj())
            })
            .collect();
        let wound = by.wound.and_then(|w| {
            let i = (0..n).filter(|&i| reached[i]).min_by(|&a, &b| {
                len(sub(at(a), w)).total_cmp(&len(sub(at(b), w)))
            })?;
            let def = &layout.parts[usize::from(parts.pieces[i].part)].def;
            Some((i, mul(sub(def.rest().unapply(w), coms[i]), texel)))
        });
        // A shot brain, a lost leg or a hard blow leave less of it.
        let life = seconds * 20.0 * (0.55 + 0.75 * random(seed, 1)) * left;
        let up = if legs * 2 > whole && whole > 0 { 1.0 } else { 0.0 };
        let life = if by.living { seconds * 20.0 } else { life };
        let stands = 20.0 * (0.6 + 2.2 * random(seed, 2)) * up * (1.0 - hard / 11.0).clamp(0.0, 1.0);
        let stands = stands.min(life * 0.45);
        let high = |i: usize| ((24.0 - at(i)[1]) * texel).max(0.05);
        Some(Self {
            tries: tries(by, life, stands, legs as f64 / whole.max(1) as f64, whole, left),
            living: by.living,
            chest_high: high(chest),
            hips_high: high(hips),
            life: life as u32,
            stands,
            seed,
            chest,
            hips,
            head,
            limbs,
            model,
            biped: whole <= 2,
            crawler: whole > 4,
            wound,
        })
    }

    /// The way the chest faces, level, by how its piece is turned.
    pub fn facing(&self, turned: impl Fn(usize) -> Quat) -> Option<V3> {
        let chest = turned(self.chest).then_local(self.model[self.chest]?);
        let ahead = chest.rotate([0.0, 0.0, -1.0]);
        Some(norm_or([ahead[0], 0.0, ahead[2]], [0.0, 0.0, 1.0]))
    }
    /// Whether it is on its way up at tick `t`.
    pub fn rising(&self, t: u32) -> bool {
        let t = f64::from(t);
        self.tries.iter().any(|y| (y.from..y.from + y.long * y.fails.min(1.0)).contains(&t))
    }
    /// Picks what the muscles do this tick, `t` ticks after death.
    pub fn plan(&self, t: u32, felt: &[Felt]) -> Effort {
        let mut e = Effort::default();
        if t >= self.life {
            return e;
        }
        let (now, life) = (f64::from(t), f64::from(self.life));
        let time = now / 20.0;
        // Strength: whole at first, gone at the end. One that isn't dying rests now and then.
        let ebbs = if self.living { 0.55 + 0.25 * (time * 0.35 + random(self.seed, 9) * TAU).sin() } else { 1.0 };
        let vigor = smooth((life - now) / (life * 0.75)) * ebbs;
        let turn = |i: usize| self.model[i].map(|m| felt[i].q.then_local(m));
        let (Some(chest), Some(hips)) = (turn(self.chest), turn(self.hips)) else {
            return e;
        };
        let up = chest.rotate([0.0, -1.0, 0.0]);
        let ahead = chest.rotate([0.0, 0.0, -1.0]);
        let level = |v: V3| [v[0], 0.0, v[2]];
        let facing = norm_or(level(ahead), norm_or(level(mul(up, -1.0)), [0.0, 0.0, 1.0]));
        // Its left, seen from itself: the model's x.
        let left = cross([0.0, 1.0, 0.0], facing);
        let (mut p, mut v, mut mass) = ([0.0; 3], [0.0; 3], 0.0);
        for (f, _) in felt.iter().zip(&self.model).filter(|(_, m)| m.is_some()) {
            p = add(p, mul(f.p, f.mass));
            v = add(v, mul(f.v, f.mass));
            mass += f.mass;
        }
        let (p, v) = (mul(p, 1.0 / mass), mul(v, 1.0 / mass));
        let drift = level(v);
        let speed = len(drift);

        let is_leg = |l: &&Limb| matches!(l.role, Role::Leg(_));
        let foot = |l: &Limb| l.lower.unwrap_or(l.upper);
        let legs = self.limbs.iter().filter(is_leg).count().max(1) as f64;
        let planted = self.limbs.iter().filter(is_leg).filter(|l| felt[foot(l)].touches).count() as f64;
        let lies = felt[self.chest].touches || felt[self.hips].touches;
        // It stands as long as it has the will to, its feet are under it and it isn't past saving.
        let upright = if self.biped { up[1] } else { chest.rotate([0.0, -1.0, 0.0])[1] };
        let will = smooth((self.stands - now) / 8.0 + 0.5) * f64::from(u8::from(self.stands > 2.0));
        // How far up it is on its way, past 1 once it stands again.
        let rise = self.tries.iter().find_map(|t| {
            let way = (now - t.from) / t.long;
            let ends = if t.fails < 1.0 { t.fails } else { 1.0 + t.stays / t.long };
            (0.0..ends).contains(&way).then_some((way, t))
        });
        let again = rise.filter(|r| r.0 >= 1.0 && upright > 0.45);
        let will = if again.is_some() { 1.0 } else { will };
        let rise = rise.filter(|_| again.is_none() && will < 0.3).map(|r| r.0);
        let stand = if (lies || upright < 0.45) && again.is_none() || rise.is_some() { 0.0 } else { will };
        let on_feet = (planted / legs * 2.5).min(1.0);
        e.lift = stand * on_feet * (0.72 + 0.28 * upright);
        let falls = !lies && stand < 0.35 && v[1] < -0.8 && rise.is_none();
        let floor = {
            let low = |touching: bool| {
                let all = felt.iter().filter(|f| f.touches || !touching);
                all.map(|f| f.low).fold(f64::INFINITY, f64::min)
            };
            let ground = low(true);
            if ground.is_finite() { ground } else { low(false) }
        };
        if let Some(way) = rise.or(again.map(|_| 1.0)) {
            // First the chest comes up over the arms, then the hips over the feet.
            let (high_c, high_h) = (smooth(way * 1.3), smooth((way - 0.15) / 0.75));
            let over = felt[self.hips].p;
            let guide = |b: usize, high: f64, share: f64| {
                let own = felt[b].p;
                // On two legs the one stands on the other.
                let aim = if self.biped { over } else { own };
                let near = add(mul(own, 0.4), mul(aim, 0.6));
                Guide { b, to: [near[0], floor + high * (0.18 + 0.82 * share), near[2]], most: 1.9, pull: 0.16 }
            };
            e.guides = [Some(guide(self.chest, self.chest_high, high_c)), Some(guide(self.hips, self.hips_high, high_h))];
            if self.chest == self.hips {
                e.guides[1] = None;
            }
            e.lift = 0.9;
        }
        if let Some((_, t)) = again {
            let up_now = felt[self.hips].p[1] - floor > self.hips_high * 0.78;
            e.stood = now > t.from + t.long + 10.0 && up_now && upright > 0.8;
        }
        if stand > 0.0 {
            // Off balance one way, then another.
            let much = if again.is_some() && self.living { 1.2 } else { 3.4 } * stand * on_feet;
            let turn = |n: u64, rate: f64| ((time * rate + random(self.seed, n)) * TAU).sin();
            e.reel = mul([turn(21, 0.43) + 0.5 * turn(22, 1.1), 0.0, turn(23, 0.37) + 0.5 * turn(24, 0.9)], much);
        }

        let wave = |l: &Limb, rate: f64| ((time * l.beat * rate + l.phase) * TAU).sin();
        let calm = |n: u64, rate: f64| ((time * rate + random(self.seed, n)) * TAU).sin();

        // The trunk: held up over the feet, or arched and rolled on the ground.
        if let Some(way) = rise {
            let lean = mul(facing, if self.biped { 0.75 * (1.0 - smooth(way)) } else { 0.0 });
            let to = norm_or(add([0.0, 1.0, 0.0], lean), [0.0, 1.0, 0.0]);
            for (i, q) in [(self.hips, hips), (self.chest, chest)] {
                let axis = felt[i].q.unrotate(q.rotate([0.0, -1.0, 0.0]));
                e.add(Drive { a: None, b: i, axis, to, gain: 0.03, most: 0.03 });
            }
        } else if stand > 0.0 {
            let lean = mul(drift, -0.05);
            let sway = mul(left, 0.10 * calm(3, 0.6));
            let to = norm_or(add([0.0, 1.0, 0.0], add(lean, sway)), [0.0, 1.0, 0.0]);
            for (i, q) in [(self.hips, hips), (self.chest, chest)] {
                e.add(Drive {
                    a: None,
                    b: i,
                    axis: felt[i].q.unrotate(q.rotate([0.0, -1.0, 0.0])),
                    to,
                    gain: 0.010 * stand * on_feet,
                    most: 0.012,
                });
            }
        } else if self.chest != self.hips {
            // Bent at the waist around the wound, and stretched again.
            let bend = 0.25 + 0.55 * calm(4, 0.45);
            let along = hips.rotate([0.0, -1.0, 0.0]);
            let to = norm_or(add(along, mul(hips.rotate([0.0, 0.0, -1.0]), bend)), along);
            e.add(Drive {
                a: Some(self.hips),
                b: self.chest,
                axis: felt[self.chest].q.unrotate(up),
                to,
                gain: 0.035 * vigor,
                most: 0.03,
            });
        }
        // The neck: the head stays level while it stands, is drawn in as it falls, and lolls.
        let nape = turn(self.head).map(|q| q.rotate([0.0, -1.0, 0.0])).unwrap_or(up);
        let to = if stand > 0.35 || rise.is_some() {
            norm_or(add([0.0, 1.0, 0.0], mul(facing, 0.15 + 0.2 * calm(5, 0.7))), up)
        } else if falls {
            let away = mul([0.0, 1.0, 0.0], 0.9);
            norm_or(add(up, away), up)
        } else {
            let lifts = 0.5 * (calm(6, 0.35) * 0.5 + 0.5);
            let side = mul(cross(up, ahead), 0.45 * calm(7, 0.5));
            norm_or(add(add(up, [0.0, lifts, 0.0]), side), up)
        };
        e.add(Drive {
            a: Some(self.chest),
            b: self.head,
            axis: felt[self.head].q.unrotate(nape),
            to,
            gain: 0.02 * vigor.max(stand),
            most: 0.02,
        });

        // One hand goes to the wound: the nearer.
        let wound = self.wound.map(|(i, at)| add(felt[i].p, felt[i].q.rotate(at)));
        let holds = wound.and_then(|w| {
            let arms = self.limbs.iter().enumerate().filter(|(_, l)| matches!(l.role, Role::Arm(_)));
            let far = |l: &Limb| len(sub(felt[l.upper].p, w));
            let arm = arms.min_by(|a, b| far(a.1).total_cmp(&far(b.1)))?;
            // Not where that arm itself was hit.
            let own = self.wound.is_some_and(|(i, _)| i == arm.1.upper || Some(i) == arm.1.lower);
            (!own).then_some((arm.0, w))
        });

        for (k, l) in self.limbs.iter().enumerate() {
            let base = if l.trunk == self.chest { chest } else { hips };
            let hang = base.rotate(l.rest);
            let (fore, out) = (base.rotate([0.0, 0.0, -1.0]), base.rotate([l.side, 0.0, 0.0]));
            // Where the limb goes, how its far half bends from that, and with what strength.
            let (to, bend, gain) = match l.role {
                Role::Leg(_) if self.crawler => {
                    let down = base.rotate([0.0, 1.0, 0.0]);
                    if stand > 0.0 {
                        let to = add(hang, mul(fore, 0.3 * wave(l, 1.6)));
                        (to, mul(down, 0.8), 0.012 * stand)
                    } else {
                        // They curl up under it, twitching.
                        let curl = 0.9 + 0.7 * wave(l, 1.4) * vigor;
                        let to = add(hang, mul(down, curl));
                        (to, add(mul(down, 1.2), mul(out, -1.1)), 0.03 * vigor)
                    }
                }
                Role::Leg(_) if rise.is_some() => {
                    // Drawn in under it, and then pushed straight, one foot before the other.
                    let way = rise.unwrap_or_default();
                    let fold = 1.0 - smooth((way - 0.35) / 0.55);
                    let first = if self.biped && l.side > 0.0 { 0.35 * (1.0 - way) } else { 0.0 };
                    let to = add([0.0, -1.0, 0.0], mul(facing, 1.0 * fold + first));
                    (to, mul(facing, -1.5 * fold), 0.03)
                }
                Role::Arm(_) if rise.is_some_and(|w| w < 0.6) => {
                    // Hands to the ground.
                    let to = add([0.0, -1.0, 0.0], add(mul(facing, 0.35), mul(out, 0.3)));
                    (to, [0.0; 3], 0.03)
                }
                Role::Leg(_) if stand > 0.0 => {
                    // Steps under a body that drifts, one leg after the other.
                    let even = if self.biped { l.side > 0.0 } else { (l.side > 0.0) != l.front };
                    let rate = 1.1 + speed * 0.55;
                    let step = (time * rate + if even { 0.5 } else { 0.0 }) * TAU;
                    let stride = (speed * 0.22).min(0.65) + 0.05;
                    let way = norm_or(drift, facing);
                    let down = add([0.0, -1.0, 0.0], mul(left, l.side * 0.10));
                    let to = add(down, mul(way, step.sin() * stride + stride * 0.35));
                    // The knee gives as the will does.
                    let lifted = (step.cos().max(0.0) * (speed * 0.5).min(0.8) + (1.0 - will) * 0.7).min(1.1);
                    (to, mul(facing, -lifted), 0.016 * stand)
                }
                Role::Leg(_) => {
                    let kick = wave(l, if self.biped { 0.6 } else { 1.0 });
                    // Drawn up to the belly and pushed out again; four legs run on the spot.
                    let draw = if self.biped { 0.6 + 0.8 * kick } else { 0.95 * kick };
                    let to = add(hang, mul(fore, draw));
                    (to, mul(fore, -(0.3 + 0.9 * draw.max(0.0))), 0.05 * vigor)
                }
                Role::Arm(_) if holds.is_some_and(|h| h.0 == k) && !falls => {
                    let w = holds.map_or(p, |h| h.1);
                    let shoulder = sub(felt[l.upper].p, mul(felt[l.upper].q.rotate(l.axis), 0.12));
                    let to = norm_or(sub(w, shoulder), hang);
                    // The elbow out, the hand in.
                    let to = add(to, mul(out, 0.35));
                    (to, mul(out, -0.9), (0.03 * vigor).max(0.014 * stand))
                }
                Role::Arm(_) if falls => {
                    // Out against the ground that comes.
                    let to = add(norm_or(drift, fore), [0.0, -0.9, 0.0]);
                    (add(to, mul(out, 0.35)), [0.0; 3], 0.010 * vigor)
                }
                Role::Arm(_) if stand > 0.0 => {
                    // Thrown out for balance.
                    let lift = 0.25 + 0.55 * wave(l, 0.9).abs();
                    let to = add(mul(hang, 0.8), add(mul(out, 0.7), [0.0, lift, 0.0]));
                    (add(to, mul(fore, 0.35 * wave(l, 0.6))), mul(fore, 0.45), 0.008 * stand)
                }
                Role::Arm(_) => {
                    let to = add(hang, add(mul(out, 0.6 + 0.6 * wave(l, 0.5)), mul(fore, 1.1 * wave(l, 0.45))));
                    (to, mul(fore, 0.5 + 0.5 * wave(l, 0.7)), 0.045 * vigor)
                }
                _ => {
                    // Wings beat, tails thrash.
                    let beat = wave(l, if stand > 0.0 || falls { 4.5 } else { 3.0 });
                    let to = add(hang, add(mul(out, 0.6), mul(base.rotate([0.0, -1.0, 0.0]), 0.7 * beat)));
                    (to, [0.0; 3], 0.02 * vigor)
                }
            };
            let to = norm_or(to, hang);
            // Muscles tremble as they fail.
            let shake = (1.0 - vigor) * vigor * 0.35 * (time * 9.0 * TAU + l.phase * 9.0).sin();
            let to = norm_or(add(to, mul(out, shake)), to);
            let most = gain * 1.4;
            e.add(Drive { a: Some(l.trunk), b: l.upper, axis: l.axis, to, gain, most });
            if let Some(lower) = l.lower {
                let to = norm_or(add(to, bend), to);
                e.add(Drive { a: Some(l.upper), b: lower, axis: l.axis, to, gain: gain * 0.8, most });
            }
        }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_everyone_tries_to_get_up() {
        let count = |rises: f64| {
            let of = |seed| tries(&Life { seconds: 32.0, seed, living: true, rises, ..Life::default() }, 640.0, 0.0, 1.0, 2, 1.0);
            let all: Vec<usize> = (0..400).map(|s| of(s).len()).collect();
            let never = all.iter().filter(|n| **n == 0).count();
            let once_or_twice = all.iter().filter(|n| (1..3).contains(*n)).count();
            let up = (0..400).filter(|s| of(*s).last().is_some_and(|t| t.fails > 1.0)).count();
            (never, once_or_twice, up)
        };
        // At their best after a knock-down, and badly hurt.
        let (never, few, up) = count(0.6);
        assert!((140..210).contains(&never) && few > 60 && (120..240).contains(&up), "{never} {few} {up}");
        let (never, _, up) = count(0.15);
        assert!((210..270).contains(&never) && (20..130).contains(&up), "{never} {up}");
        assert_eq!(count(1.0).0, 0);
    }
}
