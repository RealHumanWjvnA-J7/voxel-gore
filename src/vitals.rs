//! What keeps a creature alive: its blood, its heart, its brain and spine, and how it feels.
//!
//! What is hurt is read off the voxels when they change. The rest is a handful of numbers worked
//! out twice a second, and only for creatures that something happened to.
use crate::model::{Role, Tissue};
use crate::voxel::{BodyState, Layout, Mat, Organ};
use mod_api::PayloadCodec;

/// Millilitres of blood in a block's volume of creature: five litres in a player.
const ML: f64 = 7100.0;
/// Seconds between two looks.
pub const STEP: f64 = 0.5;
/// Below these a creature can't go on: the share left of its brain, its heart and its blood.
const BRAIN_DIES: f64 = 0.4;
const HEART_DIES: f64 = 0.35;
const BLOOD_DIES: f64 = 0.4;
/// And below these it can't stay up.
const BRAIN_DROPS: f64 = 0.72;
const BLOOD_DROPS: f64 = 0.58;
const SPINE_DROPS: f64 = 0.45;

/// How much more one that lies takes, in its full health.
pub const FINISHED: f64 = 0.5;
/// The share of a hit's harm that one to a limb alone spares.
pub const LIMBS: f64 = 0.4;

/// Where a body's vital voxels are, by part and number.
#[derive(Debug, Default)]
pub struct Anatomy {
    brain: Vec<(u8, u32)>,
    spine: Vec<(u8, u32)>,
    pub heart: Vec<(u8, u32)>,
    organs: Vec<(u8, u32)>,
}
impl Anatomy {
    pub fn of(layout: &Layout) -> Self {
        let mut out = Self::default();
        for (pi, p) in layout.parts.iter().enumerate() {
            let g = &p.grids[0];
            for i in 0..g.len() {
                let (c, at) = (g.cell(i), (pi as u8, i as u32));
                match (p.def.role, p.mats[i]) {
                    // A skull of bone all through is its own brain.
                    (Role::Head, Mat::Organ) => out.brain.push(at),
                    (Role::Head, Mat::Bone) if layout.tissue.solid() => out.brain.push(at),
                    (Role::Torso, Mat::Organ) => match crate::voxel::organ(p.def.role, g, c) {
                        Organ::Heart => out.heart.push(at),
                        _ => out.organs.push(at),
                    },
                    (Role::Torso, Mat::Bone) if crate::voxel::is_spine(g, c, layout.vs) => out.spine.push(at),
                    _ => {}
                }
            }
        }
        // A hen's head is too thin to have an inside: all of it is the brain then, and so on.
        let all = |role: Role, mats: &[Mat]| -> Vec<(u8, u32)> {
            let parts = layout.parts.iter().enumerate().filter(|(_, p)| p.def.role == role);
            parts.flat_map(|(pi, p)| (0..p.len()).filter(|i| mats.contains(&p.mats[*i])).map(move |i| (pi as u8, i as u32))).collect()
        };
        if out.brain.is_empty() {
            out.brain = all(Role::Head, &[Mat::Skin, Mat::Flesh, Mat::Bone]);
        }
        if layout.tissue.bleeds() && out.organs.is_empty() {
            out.organs = all(Role::Torso, &[Mat::Flesh, Mat::Organ]);
        }
        if layout.tissue.bleeds() && out.organs.is_empty() {
            // As thin as a parrot or a bat.
            out.organs = all(Role::Torso, &[Mat::Skin, Mat::Bone]);
        }
        if layout.tissue.bleeds() && out.heart.is_empty() {
            out.heart.clone_from(&out.organs);
        }
        if out.spine.is_empty() {
            out.spine = all(Role::Torso, &[Mat::Bone]);
        }
        if out.spine.is_empty() {
            out.spine = all(Role::Torso, &[Mat::Skin]);
        }
        out
    }
}
/// What is left of an organ some of whose voxels are gone; bruised ones count half. `frail` is
/// how many times worse it is than the share that is missing: a brain stands little.
fn whole(all: &[(u8, u32)], state: &BodyState, frail: f64) -> f64 {
    if all.is_empty() {
        return 1.0;
    }
    let left: f64 = all
        .iter()
        .map(|(p, i)| {
            let s = &state.parts[usize::from(*p)];
            match (s.gone.get(*i as usize), s.hurt.get(*i as usize)) {
                (true, _) => 0.0,
                (_, true) => 0.5,
                _ => 1.0,
            }
        })
        .sum();
    (1.0 - (1.0 - left / all.len() as f64) * frail).clamp(0.0, 1.0)
}

/// What is left of the parts that matter, 0 to 1 each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub brain: f64,
    pub spine: f64,
    pub heart: f64,
    pub organs: f64,
    /// Limbs that no longer work, of all.
    pub lame: f64,
    /// Legs that no longer work, of all.
    pub legless: f64,
}
impl Parts {
    pub const WHOLE: Self = Self { brain: 1.0, spine: 1.0, heart: 1.0, organs: 1.0, lame: 0.0, legless: 0.0 };
    pub fn of(layout: &Layout, state: &BodyState) -> Self {
        let a = layout.anatomy();
        let share = |is: fn(Role) -> bool| {
            let all: Vec<usize> = (0..layout.parts.len()).filter(|i| is(layout.parts[*i].def.role)).collect();
            let lost = all.iter().filter(|i| !state.works(layout, **i)).count();
            if all.is_empty() { 0.0 } else { lost as f64 / all.len() as f64 }
        };
        Self {
            brain: whole(&a.brain, state, 3.2),
            spine: whole(&a.spine, state, 1.7),
            heart: whole(&a.heart, state, 1.6),
            organs: whole(&a.organs, state, 1.3),
            lame: share(|r| matches!(r, Role::Arm(_) | Role::Leg(_))),
            legless: share(|r| matches!(r, Role::Leg(_))),
        }
    }
}

/// How a kind of creature works inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Alive,
    /// It bleeds a little and needs none of it: only its brain and its frame count.
    Undead,
    /// Nothing flows in it.
    Dry,
}
impl Sort {
    pub fn of(kind: &str, tissue: Option<Tissue>) -> Self {
        let name = kind.rsplit(':').next().unwrap_or(kind);
        match tissue {
            Some(t) if t.solid() || t.jelly() || t == Tissue::Fire => Self::Dry,
            Some(Tissue::Rotten) => Self::Undead,
            Some(_) => Self::Alive,
            None if ["skeleton", "golem", "shulker", "blaze", "breeze", "vex", "allay"].iter().any(|n| name.contains(n)) => Self::Dry,
            None if ["zombi", "zoglin", "phantom", "wither"].iter().any(|n| name.contains(n)) => Self::Undead,
            None => Self::Alive,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mood {
    Calm,
    Happy,
    Sad,
    Worried,
    Scared,
    Panicked,
    Angry,
    Hurting,
    Ptsd,
    Unconscious,
    Hungry,
    Mindless,
}
impl Mood {
    pub const ALL: [(Self, &'static str, u32); 12] = [
        (Self::Calm, "calm", 0xFF_B8D8E8),
        (Self::Happy, "happy", 0xFF_8CE07A),
        (Self::Sad, "sad", 0xFF_7C9CD8),
        (Self::Worried, "worried", 0xFF_E0D080),
        (Self::Scared, "scared", 0xFF_F0B050),
        (Self::Panicked, "panicked", 0xFF_FF7040),
        (Self::Angry, "angry", 0xFF_F04848),
        (Self::Hurting, "hurting", 0xFF_E07878),
        (Self::Ptsd, "ptsd", 0xFF_B07CE0),
        (Self::Unconscious, "unconscious", 0xFF_909090),
        (Self::Hungry, "hungry", 0xFF_C0A060),
        (Self::Mindless, "mindless", 0xFF_A8A8A8),
    ];
}

/// What a creature is doing, for its mood.
#[derive(Clone, Copy, Debug, Default)]
pub struct Doing {
    pub hunts: bool,
    pub tame: bool,
    pub baby: bool,
    pub down: bool,
    pub act: Act,
}

/// What one is at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Act {
    #[default]
    Idle,
    Looking,
    Wandering,
    Running,
    Following,
    Eating,
    Drinking,
    Farming,
    Working,
    Talking,
    Trading,
    Resting,
    Sleeping,
    GoingHome,
    Playing,
    Breeding,
    Laying,
    Pollinating,
    Begging,
    Sitting,
    Guarding,
    Giving,
    Calling,
    Carrying,
    Riding,
    Swimming,
    Flying,
    Climbing,
    Hiding,
    Fleeing,
    Hunting,
    Fighting,
    Shooting,
    Casting,
    Blocking,
    Exploding,
    Using,
    Burning,
    Unconscious,
    BleedingOut,
    LyingDown,
    GettingUp,
}
impl Act {
    /// The key of each one's name, in order.
    pub const ALL: [&str; 42] = [
        "idle",
        "looking",
        "wandering",
        "running",
        "following",
        "eating",
        "drinking",
        "farming",
        "working",
        "talking",
        "trading",
        "resting",
        "sleeping",
        "going_home",
        "playing",
        "breeding",
        "laying",
        "pollinating",
        "begging",
        "sitting",
        "guarding",
        "giving",
        "calling",
        "carrying",
        "riding",
        "swimming",
        "flying",
        "climbing",
        "hiding",
        "fleeing",
        "hunting",
        "fighting",
        "shooting",
        "casting",
        "blocking",
        "exploding",
        "using",
        "burning",
        "unconscious",
        "bleeding_out",
        "lying_down",
        "getting_up",
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vitals {
    pub sort: Sort,
    /// Millilitres: what it has when whole, what it has, and what it loses in a second.
    pub full: f64,
    pub blood: f64,
    pub loss: f64,
    /// Beats a minute at rest, and now.
    calm: f64,
    pub rate: f64,
    pub parts: Parts,
    /// 0 to 1.
    pub pain: f64,
    pub panic: f64,
    /// What it has been through and doesn't forget, and whom it lost.
    pub trauma: f64,
    grief: f64,
}
/// What becomes of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Stands,
    /// It can't stay up, but may come round.
    Drops,
    Dies,
}

impl Vitals {
    /// A whole creature `wide` and `tall` blocks big.
    pub fn new(sort: Sort, wide: f64, tall: f64) -> Self {
        let size = (wide * wide * tall).clamp(0.01, 60.0);
        let full = if sort == Sort::Dry { 0.0 } else { size * ML };
        // The smaller the faster.
        let calm = if sort == Sort::Alive { (72.0 * (0.7 / size).powf(0.27)).clamp(25.0, 420.0) } else { 0.0 };
        Self {
            sort,
            full,
            blood: full,
            loss: 0.0,
            calm,
            rate: calm,
            parts: Parts::WHOLE,
            pain: 0.0,
            panic: 0.0,
            trauma: 0.0,
            grief: 0.0,
        }
    }
    pub fn blood_left(&self) -> f64 {
        if self.full > 0.0 { self.blood / self.full } else { 1.0 }
    }

    /// A hit worth `ratio` of its health opened `torn` texels of it. `parts` is what is left.
    pub fn hit(&mut self, ratio: f64, torn: f64, parts: Parts) {
        let was = std::mem::replace(&mut self.parts, parts);
        let feels = match self.sort {
            Sort::Alive => 1.0,
            Sort::Undead => 0.12,
            Sort::Dry => 0.0,
        };
        let vital = (was.brain - parts.brain) + (was.heart - parts.heart) + (was.spine - parts.spine);
        self.pain = (self.pain + feels * (ratio * 0.7 + vital.max(0.0) * 0.5 + (parts.lame - was.lame).max(0.0))).min(1.0);
        self.panic = (self.panic + feels * (0.12 + ratio * 0.9)).min(1.0);
        self.trauma = (self.trauma + feels * ratio * 0.25).min(1.0);
        // By the volume of the body: the same hole drains a chicken sooner than a horse.
        let share = match self.sort {
            Sort::Alive => 1.0,
            Sort::Undead => 0.15,
            Sort::Dry => 0.0,
        };
        let inner = (was.organs - parts.organs).max(0.0) * 0.05 + (was.heart - parts.heart).max(0.0) * 0.12;
        let limbs = (parts.lame - was.lame).max(0.0) * 0.06;
        let open = (torn.sqrt() * 0.0011).min(0.02);
        self.loss = (self.loss + self.full * share * (open + inner + limbs)).min(self.full * 0.09);
    }
    /// It healed: its parts are as they are now.
    pub fn mends(&mut self, parts: Parts, share: f64) {
        self.parts = parts;
        self.loss *= 1.0 - share;
        self.blood += (self.full - self.blood) * share;
        self.pain *= 1.0 - share;
    }
    /// It saw another one hurt (`much` up to 1), or die.
    pub fn saw(&mut self, much: f64, died: bool, kin: bool) {
        if self.sort != Sort::Alive {
            return;
        }
        let near = if kin { 1.0 } else { 0.5 };
        self.panic = (self.panic + near * (0.1 + 0.35 * much)).min(1.0);
        if died {
            self.trauma = (self.trauma + 0.16 * near).min(1.0);
            self.grief = (self.grief + 0.7 * near).min(1.0);
        }
    }

    /// Half a second passes.
    pub fn step(&mut self) {
        self.blood = (self.blood - self.loss * STEP).max(0.0);
        // It clots, the big wounds slowest.
        let wide = if self.full > 0.0 { (self.loss / self.full / 0.05).min(1.0) } else { 0.0 };
        self.loss *= 1.0 - 0.04 * (1.0 - 0.6 * wide);
        if self.loss < self.full * 0.0002 {
            self.loss = 0.0;
            self.blood = (self.blood + self.full * 0.0009).min(self.full);
        }
        let floor = (self.parts.lame * 0.35 + (1.0 - self.parts.organs) * 0.3).min(0.6) * f64::from(u8::from(self.sort == Sort::Alive));
        self.pain += (floor - self.pain) * 0.025;
        self.panic *= 0.982;
        self.trauma *= 0.9997;
        self.grief *= 0.996;
        let to = self.pulse();
        self.rate += (to - self.rate) * 0.35;
        if self.rate < 1.0 {
            self.rate = 0.0;
        }
    }
    fn pulse(&self) -> f64 {
        if self.sort != Sort::Alive || self.parts.heart < HEART_DIES || self.parts.brain < BRAIN_DIES * 0.5 {
            return 0.0;
        }
        let left = self.blood_left();
        // It races to make up for what is lost, until it no longer can.
        let races = 1.0 + 0.55 * self.panic + 0.3 * self.pain + 1.6 * (1.0 - left);
        let fails = ((left - 0.3) / 0.25).clamp(0.0, 1.0);
        self.calm * races * fails * (0.45 + 0.55 * self.parts.heart)
    }

    pub fn fate(&self) -> Fate {
        let (p, left) = (&self.parts, self.blood_left());
        let dies = match self.sort {
            Sort::Alive => p.brain < BRAIN_DIES || p.heart < HEART_DIES || left < BLOOD_DIES || p.organs < 0.12,
            // Cut to pieces they fall apart too.
            Sort::Undead => p.brain < BRAIN_DIES || p.spine < 0.12 || p.organs < 0.1,
            Sort::Dry => p.brain < BRAIN_DIES || p.spine < 0.2,
        };
        let drops = p.brain < BRAIN_DROPS
            || p.spine < SPINE_DROPS
            || p.legless > 0.7
            || self.sort == Sort::Alive && (left < BLOOD_DROPS || self.pain > 0.97);
        match (dies, drops) {
            (true, _) => Fate::Dies,
            (_, true) => Fate::Drops,
            _ => Fate::Stands,
        }
    }
    /// How likely one that lies gets up at a try, 0 to 1.
    pub fn may_rise(&self) -> f64 {
        let p = &self.parts;
        if p.legless > 0.4 || p.spine < SPINE_DROPS || p.brain < 0.55 {
            return 0.0;
        }
        let blood = ((self.blood_left() - 0.5) / 0.35).clamp(0.0, 1.0);
        let blood = if self.sort == Sort::Alive { blood } else { 1.0 };
        let head = ((p.brain - 0.5) / 0.4).clamp(0.0, 1.0);
        (0.62 * blood * head * (1.0 - 0.45 * self.pain) * (1.0 - p.lame * 0.5)).clamp(0.0, 1.0)
    }
    /// What its pain and the loss of blood take of its speed, 0 to 1.
    pub fn slows(&self) -> f64 {
        let drained = if self.sort == Sort::Alive { ((0.85 - self.blood_left()) * 1.6).clamp(0.0, 0.5) } else { 0.0 };
        (self.pain * 0.3 + drained).min(0.6)
    }

    pub fn mood(&self, d: Doing) -> Mood {
        if d.down && (self.parts.brain < 0.6 || self.sort == Sort::Alive && self.blood_left() < BLOOD_DROPS) {
            return Mood::Unconscious;
        }
        match self.sort {
            Sort::Dry => if d.hunts { Mood::Angry } else { Mood::Mindless },
            Sort::Undead => if d.hunts { Mood::Angry } else { Mood::Hungry },
            Sort::Alive => match self {
                _ if d.hunts && self.panic < 0.75 => Mood::Angry,
                v if v.panic > 0.65 => Mood::Panicked,
                v if v.pain > 0.5 => Mood::Hurting,
                v if v.panic > 0.3 => Mood::Scared,
                v if v.trauma > 0.35 => Mood::Ptsd,
                v if v.grief > 0.25 => Mood::Sad,
                v if v.panic > 0.08 || v.pain > 0.15 || v.loss > 0.0 => Mood::Worried,
                _ if d.tame || d.baby => Mood::Happy,
                _ => Mood::Calm,
            },
        }
    }
    /// Nothing worth keeping in mind.
    pub fn well(&self) -> bool {
        self.loss == 0.0
            && self.parts == Parts::WHOLE
            && self.blood_left() > 0.999
            && self.pain < 0.01
            && self.panic < 0.02
            && self.trauma < 0.03
            && self.grief < 0.03
    }
    pub fn chart(&self, id: u32, d: Doing) -> Chart {
        Chart {
            id: id as i32,
            full: self.full as f32,
            blood: self.blood as f32,
            loss: self.loss as f32,
            rate: self.rate as f32,
            brain: self.parts.brain as f32,
            spine: self.parts.spine as f32,
            heart: self.parts.heart as f32,
            organs: self.parts.organs as f32,
            pain: self.pain as f32,
            panic: self.panic as f32,
            mood: self.mood(d) as u8,
            act: d.act as u8,
        }
    }
}

/// A creature's vitals, for who looks at it.
#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct Chart {
    pub id: i32,
    pub full: f32,
    pub blood: f32,
    pub loss: f32,
    pub rate: f32,
    pub brain: f32,
    pub spine: f32,
    pub heart: f32,
    pub organs: f32,
    pub pain: f32,
    pub panic: f32,
    pub mood: u8,
    pub act: u8,
}
/// A player looks at a creature and wants to know.
#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct Look {
    pub id: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::species_index;

    fn body(kind: &str) -> (&'static Layout, BodyState) {
        let layout = Layout::of(species_index(kind).unwrap(), 1);
        (layout, BodyState::whole(layout))
    }
    fn man() -> Vitals {
        Vitals::new(Sort::Alive, 0.6, 1.95)
    }
    fn wait(v: &mut Vitals, seconds: f64) {
        (0..(seconds / STEP) as usize).for_each(|_| v.step());
    }

    #[test]
    fn a_whole_body_is_whole_and_has_all_that_matters() {
        for s in crate::model::SPECIES {
            for vs in [0, 1, 2] {
                let layout = Layout::of(species_index(s.kind).unwrap(), vs);
                let a = layout.anatomy();
                assert_eq!(Parts::of(layout, &BodyState::whole(layout)), Parts::WHOLE, "{}", s.kind);
                if s.body.parts.iter().any(|p| p.role == Role::Head) && !s.tissue.solid() {
                    assert!(!a.brain.is_empty(), "{}: brain", s.kind);
                    if s.tissue != Tissue::Insect {
                        assert!(!a.heart.is_empty(), "{}: heart {}", s.kind, vs);
                        assert!(!a.spine.is_empty() && !a.organs.is_empty(), "{}", s.kind);
                    }
                }
            }
        }
    }
    #[test]
    fn a_man_has_five_litres_and_a_slower_heart_than_a_hen() {
        let (m, hen, horse) = (man(), Vitals::new(Sort::Alive, 0.4, 0.7), Vitals::new(Sort::Alive, 1.4, 1.6));
        assert!((4800.0..5200.0).contains(&m.full), "{}", m.full);
        assert!(hen.rate > 1.5 * m.rate && horse.rate < m.rate, "{} {} {}", hen.rate, m.rate, horse.rate);
        assert_eq!(Vitals::new(Sort::Undead, 0.6, 1.95).rate, 0.0);
        assert_eq!(Vitals::new(Sort::Dry, 0.6, 1.99).full, 0.0);
    }
    #[test]
    fn a_lost_brain_or_heart_kills_and_an_arm_does_not() {
        let (layout, state) = body("minecraft:player");
        let after = |cut: &dyn Fn(&mut BodyState)| {
            let mut s = state.clone();
            cut(&mut s);
            let mut v = man();
            v.hit(0.4, 20.0, Parts::of(layout, &s));
            v
        };
        let head = after(&|s| s.lose(layout, 1));
        assert_eq!(head.fate(), Fate::Dies);
        let arm = after(&|s| s.lose(layout, 2));
        assert_eq!(arm.fate(), Fate::Stands);
        assert!(arm.loss > 30.0 && arm.pain > 0.3, "{arm:?}");
        let heart = after(&|s| layout.anatomy().heart.iter().for_each(|(p, i)| s.parts[usize::from(*p)].gone.set(*i as usize, true)));
        assert_eq!(heart.fate(), Fate::Dies);
        let spine = after(&|s| layout.anatomy().spine.iter().for_each(|(p, i)| s.parts[usize::from(*p)].gone.set(*i as usize, true)));
        assert_eq!((spine.fate(), spine.may_rise()), (Fate::Drops, 0.0));
        let legs = after(&|s| {
            s.lose(layout, 4);
            s.lose(layout, 5);
        });
        assert_eq!((legs.fate(), legs.may_rise()), (Fate::Drops, 0.0));
    }
    #[test]
    fn a_scratch_clots_and_a_torn_body_bleeds_out() {
        let mut scratch = man();
        scratch.hit(0.1, 6.0, Parts::WHOLE);
        wait(&mut scratch, 90.0);
        assert!(scratch.loss == 0.0 && scratch.blood_left() > 0.9, "{scratch:?}");
        let mut torn = man();
        let parts = Parts { organs: 0.5, lame: 0.25, legless: 0.0, ..Parts::WHOLE };
        torn.hit(0.9, 120.0, parts);
        let mut at = None;
        for n in 0..240 {
            torn.step();
            if torn.fate() == Fate::Dies {
                at = Some(f64::from(n) * STEP);
                break;
            }
        }
        assert!(at.is_some_and(|t| (6.0..60.0).contains(&t)), "{at:?} {torn:?}");
        // The heart raced, and then failed.
        assert!(torn.rate < 200.0);
    }
    /// Plays a fight: hits worth `ratio` of its health each, one every `every` seconds, aimed by
    /// `aim` at a height in the model's frame. Gives the hits it took to fall and to die, and the
    /// seconds to its death.
    fn fight(kind: &str, class: crate::damage::Class, ratio: f64, every: f64, y: [f64; 2], seed: u64) -> (usize, usize, f64) {
        use crate::carve::{Hit, Limits, carve};
        let (layout, mut state) = body(kind);
        let s = &crate::model::SPECIES[layout.species];
        let mut v = Vitals::new(Sort::of(kind, Some(s.tissue)), 0.6, 1.9);
        let mut rng = crate::math::Rng(seed);
        let (mut health, mut fell, mut taken) = (1.0, 0, 0.0);
        for n in 1..200 {
            let wound = match class {
                crate::damage::Class::Ballistic => crate::damage::round(ratio as f32 * 20.0),
                c => crate::damage::Wound::new(c),
            };
            let spared = ratio >= health - 1e-9 && fell == 0;
            let hit = Hit {
                wound,
                from: [rng.signed() * 5.0, y[0] + (y[1] - y[0]) * rng.unit(), -60.0],
                dir: [0.0, 0.0, 1.0],
                ratio,
                seed: rng.next(),
                lethal: spared,
            };
            let limits = Limits { dismember: true, hang_chance: 0.6, max_voxels: 9999 };
            let torn = carve(layout, &mut state, &hit, &limits).map_or(0.0, |o| o.removed as f64);
            v.hit(ratio, torn, Parts::of(layout, &state));
            let limb = y[0] > 12.0;
            health -= if limb { ratio * (1.0 - LIMBS) } else { ratio };
            if fell > 0 {
                taken += ratio;
            }
            if fell == 0 && (spared || health <= 0.0 || v.fate() != Fate::Stands) {
                fell = n;
            }
            for k in 0..(every / STEP) as usize {
                if v.fate() == Fate::Dies || taken > FINISHED {
                    return (fell, n, (n - 1) as f64 * every + k as f64 * STEP);
                }
                v.step();
            }
        }
        (fell, 200, 999.0)
    }
    #[test]
    fn fights_take_about_as_long_as_they_did_and_aim_counts() {
        use crate::damage::Class::{Ballistic, Blade};
        let mean = |kind: &str, class, ratio, every, y| {
            let all: Vec<_> = (0..24).map(|s| fight(kind, class, ratio, every, y, s * 77 + 5)).collect();
            let of = |f: &dyn Fn(&(usize, usize, f64)) -> f64| all.iter().map(f).sum::<f64>() / all.len() as f64;
            (of(&|f| f.0 as f64), of(&|f| f.1 as f64), of(&|f| f.2))
        };
        let (chest, head, legs) = ([0.0, 11.0], [-7.0, -1.0], [14.0, 23.0]);
        let mut told = String::new();
        for (what, kind, class, ratio, every) in [
            ("iron sword", "minecraft:zombie", Blade, 0.3, 0.7),
            ("iron sword", "minecraft:villager", Blade, 0.3, 0.7),
            ("fist", "minecraft:pig", crate::damage::Class::Blunt, 0.1, 0.5),
            ("pistol", "minecraft:zombie", Ballistic, 0.25, 0.5),
            ("rifle", "minecraft:villager", Ballistic, 0.45, 0.5),
            ("arrow", "minecraft:skeleton", crate::damage::Class::Pierce, 0.35, 1.0),
        ] {
            for (where_, y) in [("chest", chest), ("head", head), ("legs", legs)] {
                let m = mean(kind, class, ratio, every, y);
                told += &format!("{what} {kind} {where_}: falls after {:.1}, dead after {:.1} hits, {:.1} s\n", m.0, m.1, m.2);
            }
        }
        println!("{told}");
        let head_shot = mean("minecraft:zombie", Ballistic, 0.25, 0.5, head);
        let body_shot = mean("minecraft:zombie", Ballistic, 0.25, 0.5, chest);
        assert!(head_shot.1 < body_shot.1 * 0.7, "{told}");
        // Nobody takes for ever.
        assert!(mean("minecraft:pig", crate::damage::Class::Blunt, 0.1, 0.5, chest).1 < 22.0, "{told}");
        assert!(body_shot.1 < 10.0, "{told}");
    }
    #[test]
    fn the_undead_feel_little_and_need_no_blood() {
        let mut z = Vitals::new(Sort::Undead, 0.6, 1.95);
        z.hit(0.9, 200.0, Parts { organs: 0.5, heart: 0.0, ..Parts::WHOLE });
        wait(&mut z, 60.0);
        assert!(z.fate() == Fate::Stands && z.pain < 0.2 && z.rate == 0.0, "{z:?}");
        assert_eq!(z.mood(Doing::default()), Mood::Hungry);
        z.hit(0.5, 30.0, Parts { brain: 0.2, ..Parts::WHOLE });
        assert_eq!(z.fate(), Fate::Dies);
    }
    #[test]
    fn moods_go_by_what_happened() {
        let none = Doing::default();
        let mut v = man();
        assert_eq!(v.mood(none), Mood::Calm);
        assert_eq!(v.mood(Doing { tame: true, ..none }), Mood::Happy);
        assert_eq!(v.mood(Doing { hunts: true, ..none }), Mood::Angry);
        v.saw(1.0, true, true);
        assert_eq!(v.mood(none), Mood::Scared);
        wait(&mut v, 60.0);
        assert_eq!(v.mood(none), Mood::Sad);
        (0..4).for_each(|_| v.saw(1.0, true, true));
        assert_eq!(v.mood(none), Mood::Panicked);
        wait(&mut v, 300.0);
        assert_eq!(v.mood(none), Mood::Ptsd);
        assert!(!v.well() && man().well());
        for (i, m) in Mood::ALL.iter().enumerate() {
            assert_eq!(m.0 as usize, i);
        }
    }
    #[test]
    fn who_is_hardly_hurt_gets_up_and_who_bled_dry_does_not() {
        let mut v = man();
        v.hit(1.0, 20.0, Parts::WHOLE);
        assert!((0.2..0.7).contains(&v.may_rise()), "{}", v.may_rise());
        v.blood = v.full * 0.45;
        assert!(v.may_rise() == 0.0 && v.fate() == Fate::Drops && v.slows() > 0.4);
        assert_eq!(v.mood(Doing { down: true, ..Doing::default() }), Mood::Unconscious);
    }
}
