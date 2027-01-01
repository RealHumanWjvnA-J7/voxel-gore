//! Feet that walked through blood, and the prints they leave until it is gone from them.
//!
//! What a foot picks up is taken from the pool it stepped in, and what it leaves is taken from the
//! foot: walking makes no blood.
use crate::blood::Blood;
use crate::math::{V3, add, len, mul, sub};
use crate::stain::{Ground, SIDE};
use std::collections::HashMap;

/// What a pair of feet carries at most, in texels filled one deep, and what shows no more.
const FULL: f64 = 9.0;
const CLEAN: f64 = 0.3;
/// The share of it that stays in a print.
const LEAVES: f64 = 0.24;
/// Further than this in one go nothing walks, in blocks.
const LEAP: f64 = 3.0;
/// Ticks after which one that wasn't seen is forgotten.
const FORGET: u32 = 200;

#[derive(Clone, Copy, Debug)]
struct Feet {
    last: V3,
    right: bool,
    load: f64,
    color: u32,
    seen: u32,
}
#[derive(Debug, Default)]
pub struct Treads(HashMap<u32, Feet>);

impl Treads {
    /// Nobody's feet carry blood.
    pub fn clean(&self) -> bool {
        self.0.values().all(|f| f.load <= CLEAN)
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn forget(&mut self, now: u32) {
        self.0.retain(|_, f| now.wrapping_sub(f.seen) < FORGET);
    }
    /// `id` stands at `at`, as wide as `wide`. Once it has gone a step it sets a foot down. Tells
    /// what it stepped in: how deep, 0 to 1, and its colour.
    pub fn walk(&mut self, id: u32, at: V3, wide: f64, now: u32, blood: &mut Blood, ground: &dyn Ground) -> Option<(f64, u32)> {
        let f = self.0.entry(id).or_insert(Feet { last: at, right: false, load: 0.0, color: 0, seen: now });
        f.seen = now;
        let way = [at[0] - f.last[0], 0.0, at[2] - f.last[2]];
        let far = len(way);
        if far < (0.35 + 0.45 * wide).min(1.2) {
            return None;
        }
        f.last = at;
        f.right = !f.right;
        if far > LEAP {
            return None;
        }
        let along = mul(way, 1.0 / far);
        let side = if f.right { 0.2 } else { -0.2 } * wide;
        let foot = add(at, [-along[2] * side, 0.0, along[0] * side]);
        let (p, n) = ground.meets(add(foot, [0.0, 0.2, 0.0]), sub(foot, [0.0, 0.1, 0.0]))?;
        if n[1] < 0.5 {
            return None;
        }
        let size = (wide / 0.6).clamp(0.5, 2.0);
        let reach = 2.0 * size / SIDE;
        let got = blood.films.soak(p, n, reach, FULL * size - f.load);
        if let Some((volume, color)) = got {
            (f.load, f.color) = (f.load + volume, color);
        }
        if f.load > CLEAN {
            let volume = f.load * LEAVES;
            f.load -= volume;
            blood.streak(p, n, along, 2.6 * size, volume, f.color, ground);
        }
        got.map(|(volume, color)| ((volume / FULL).min(1.0), color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stain::{Spot, Wet};

    struct Floor;
    impl Ground for Floor {
        fn meets(&self, from: V3, to: V3) -> Option<(V3, V3)> {
            (from[1] >= 0.0 && to[1] < 0.0).then(|| ([from[0], 0.0, from[2]], [0.0, 1.0, 0.0]))
        }
        fn buried(&self, at: V3) -> bool {
            at[1] < 0.0
        }
        fn spot(&self, at: V3, _: V3) -> Spot {
            Spot::On(at[1])
        }
        fn light(&self, _: V3) -> f32 {
            1.0
        }
        fn wet(&self, _: V3) -> Wet {
            Wet::Dry
        }
    }
    fn walked(pool: f64) -> (Blood, Treads) {
        let (mut blood, mut feet) = (Blood::default(), Treads::default());
        blood.most = 100;
        if pool > 0.0 {
            for z in 0..8 {
                let at = [0.3 + f64::from(z) * 0.1, 0.0, 0.5];
                blood.streak(at, [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 8.0, pool / 8.0, 0x8A_0303, &Floor);
            }
        }
        for t in 0..60_u32 {
            let at = [f64::from(t) * 0.2 - 1.0, 0.0, 0.5];
            feet.walk(7, at, 0.6, t, &mut blood, &Floor);
        }
        (blood, feet)
    }
    #[test]
    fn prints_lead_out_of_a_pool_on_both_sides_and_fade() {
        let (blood, feet) = walked(120.0);
        let all = blood.films.all();
        let past: Vec<_> = all.iter().filter(|c| c.3 > 24).collect();
        assert!(past.len() > 20, "{}", past.len());
        assert!(past.iter().any(|c| c.4 < 7) && past.iter().any(|c| c.4 > 8));
        let depth = |r: std::ops::Range<i32>| {
            past.iter().filter(|c| r.contains(&c.3)).map(|c| c.5).fold(0.0, f32::max)
        };
        assert!(depth(24..50) > 2.0 * depth(100..176), "{} {}", depth(24..50), depth(100..176));
        // Nothing is made or lost.
        let on: f64 = feet.0.values().map(|f| f.load).sum();
        let now = blood.films.volume() + on;
        assert!((now - 120.0).abs() < 1.0, "{now}");
    }
    #[test]
    fn clean_feet_leave_nothing() {
        let (blood, mut feet) = walked(0.0);
        assert!(blood.films.is_empty() && feet.clean() && feet.0.len() == 1);
        feet.forget(1000);
        assert!(feet.0.is_empty());
    }
}
