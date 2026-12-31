//! Blood in the air and where it lands: drops that leave a wound, fall, and stain what they meet.
//!
//! All of it is this client's own. A drop is a streak facing the camera; a stain is a flat square
//! on the block face it hit, and runs down a wall.
use crate::math::{Rng, V3, add, any_perp, cross, dot, len, mul, norm_or, sub};
use std::collections::VecDeque;

/// Blocks a tick, each tick.
const FALL: f64 = 0.045;
const DRAG: f64 = 0.985;
/// Ticks a drop falls for before it is given up.
const DROP_LIFE: u16 = 80;
pub const STAIN_LIFE: u32 = 900;
/// Over these last ticks a stain fades.
const FADE: u32 = 100;

#[derive(Clone, Copy, Debug)]
struct Drop {
    p: V3,
    before: V3,
    v: V3,
    size: f64,
    color: u32,
    light: f32,
    stains: bool,
    age: u16,
}
#[derive(Clone, Copy, Debug)]
struct Stain {
    p: V3,
    /// Out of the face it is on, and its two sides along the face.
    n: V3,
    a: V3,
    b: V3,
    size: f64,
    color: u32,
    light: f32,
    age: u32,
    wall: bool,
}
/// A burst of drops.
#[derive(Clone, Copy, Debug)]
pub struct Jet {
    pub at: V3,
    pub dir: V3,
    /// Blocks a tick.
    pub speed: f64,
    /// How far drops stray from `dir`: 0 not at all, 1 all ways.
    pub spread: f64,
    pub count: usize,
    pub size: f64,
    pub color: u32,
    pub stains: bool,
}
/// Where a drop's way ends: the place, and the way out of the face.
pub type Meets = Option<(V3, V3)>;

#[derive(Debug, Default)]
pub struct Blood {
    drops: Vec<Drop>,
    stains: VecDeque<Stain>,
    /// The most of each. New drops past it are not made; a new stain replaces the oldest.
    pub most: usize,
}

impl Blood {
    pub fn jet(&mut self, j: &Jet, light: f32, rng: &mut Rng) {
        let room = self.most.saturating_sub(self.drops.len());
        for _ in 0..j.count.min(room) {
            let way = norm_or(
                add(mul(j.dir, 1.0 - j.spread), mul(rng.dir(), j.spread)),
                j.dir,
            );
            let v = mul(way, j.speed * (0.45 + 0.8 * rng.unit()));
            self.drops.push(Drop {
                p: j.at,
                before: j.at,
                v,
                size: j.size * (0.6 + 0.8 * rng.unit()),
                color: shade(j.color, 0.8 + 0.3 * rng.unit() as f32),
                light,
                stains: j.stains,
                age: 0,
            });
        }
    }

    /// One tick. `meets` tells where the way from one point to another hits a block, and `light`
    /// how bright a place is, 0 to 1.
    pub fn tick(
        &mut self,
        keep_stains: bool,
        meets: impl Fn(V3, V3) -> Meets,
        light: impl Fn(V3) -> f32,
        rng: &mut Rng,
    ) {
        let (stains, most) = (&mut self.stains, self.most);
        self.drops.retain_mut(|d| {
            d.age += 1;
            d.v = mul(d.v, DRAG);
            d.v[1] -= FALL;
            let to = add(d.p, d.v);
            d.before = d.p;
            if let Some((at, n)) = meets(d.p, to) {
                if keep_stains && d.stains {
                    let wall = n[1].abs() < 0.5;
                    let (a, b) = if wall {
                        // Upright, so that it runs straight down.
                        (
                            norm_or(cross([0.0, 1.0, 0.0], n), [1.0, 0.0, 0.0]),
                            [0.0, 1.0, 0.0],
                        )
                    } else {
                        let turn = rng.unit() * std::f64::consts::TAU;
                        let side = any_perp(n);
                        let other = cross(n, side);
                        let a = add(mul(side, turn.cos()), mul(other, turn.sin()));
                        (a, cross(n, a))
                    };
                    if stains.len() >= most.max(1) {
                        stains.pop_front();
                    }
                    stains.push_back(Stain {
                        // Each a hair apart, so that stains that cross don't flicker.
                        p: add(at, mul(n, 0.004 + 0.006 * rng.unit())),
                        n,
                        a,
                        b,
                        size: d.size * (1.3 + 1.6 * rng.unit()),
                        color: shade(d.color, 0.8),
                        light: light(add(at, mul(n, 0.1))),
                        age: 0,
                        wall,
                    });
                }
                return false;
            }
            d.p = to;
            d.age < DROP_LIFE
        });
        self.stains.iter_mut().for_each(|s| s.age += 1);
        while self.stains.front().is_some_and(|s| s.age >= STAIN_LIFE) {
            self.stains.pop_front();
        }
        // The day goes on: a few of them see it each tick.
        let n = self.stains.len();
        for i in 0..(n / 40 + 1).min(n) {
            let at = (rng.next() as usize).wrapping_add(i) % n;
            let s = &mut self.stains[at];
            s.light = light(add(s.p, mul(s.n, 0.1)));
        }
    }

    /// The quads to draw: corners, and the colour with its alpha.
    pub fn draw(&self, eye: V3, partial: f64, far: f64, mut quad: impl FnMut([V3; 4], u32)) {
        for s in &self.stains {
            if len(sub(s.p, eye)) > far {
                continue;
            }
            let grown = (0.35 + f64::from(s.age) / 6.0).min(1.0) * s.size;
            let (a, up) = (mul(s.a, grown), mul(s.b, grown));
            // Down a wall it runs on for some seconds.
            let run = if s.wall {
                1.0 + (f64::from(s.age) / 40.0).min(2.5)
            } else {
                1.0
            };
            let down = mul(up, run);
            let left = STAIN_LIFE.saturating_sub(s.age).min(FADE);
            let alpha = 235 * left / FADE;
            quad(
                [
                    add(s.p, sub(up, a)),
                    sub(s.p, add(down, a)),
                    add(s.p, sub(a, down)),
                    add(s.p, add(up, a)),
                ],
                alpha << 24 | shade(s.color, s.light),
            );
        }
        for d in &self.drops {
            let p = add(d.before, mul(sub(d.p, d.before), partial));
            let view = sub(p, eye);
            if len(view) > far {
                continue;
            }
            let way = norm_or(d.v, [0.0, -1.0, 0.0]);
            let long = mul(way, d.size * 0.5 + (len(d.v) * 0.35).min(0.25));
            let mut side = cross(way, view);
            if dot(side, side) < 1e-9 {
                side = any_perp(way);
            }
            let side = mul(norm_or(side, [1.0, 0.0, 0.0]), d.size * 0.5);
            quad(
                [
                    add(p, sub(long, side)),
                    sub(p, add(long, side)),
                    add(p, sub(side, long)),
                    add(p, add(long, side)),
                ],
                0xFF << 24 | shade(d.color, d.light),
            );
        }
    }
}

/// `rgb` times `by`, each channel kept in range.
pub fn shade(rgb: u32, by: f32) -> u32 {
    [16, 8, 0]
        .into_iter()
        .map(|s| ((((rgb >> s & 255) as f32) * by).clamp(0.0, 255.0) as u32) << s)
        .sum()
}
/// What a light level of 0 to 15 looks like, 0 to 1: vanilla's curve, with a floor so that blood
/// in the dark is not a hole.
pub fn bright(level: i32) -> f32 {
    let l = level.clamp(0, 15) as f32 / 15.0;
    0.12 + 0.88 * l / (4.0 - 3.0 * l)
}

#[cfg(test)]
mod tests {
    use super::*;
    const JET: Jet = Jet {
        at: [0.0, 1.5, 0.0],
        dir: [1.0, 0.0, 0.0],
        speed: 0.3,
        spread: 0.1,
        count: 50,
        size: 0.06,
        color: 0x8A_0303,
        stains: true,
    };
    /// A floor at y 0.
    fn floor(from: V3, to: V3) -> Meets {
        (to[1] < 0.0).then(|| {
            let t = from[1] / (from[1] - to[1]);
            (add(from, mul(sub(to, from), t)), [0.0, 1.0, 0.0])
        })
    }
    fn run(ticks: usize, stains: bool, meets: fn(V3, V3) -> Meets) -> Blood {
        let mut b = Blood {
            most: 200,
            ..Blood::default()
        };
        let mut rng = Rng(3);
        b.jet(&JET, 1.0, &mut rng);
        for _ in 0..ticks {
            b.tick(stains, meets, |_| 1.0, &mut rng);
        }
        b
    }
    #[test]
    fn a_jet_flies_out_falls_and_stains_the_floor() {
        let air = run(3, true, floor);
        assert_eq!(air.drops.len(), 50);
        assert!(air.drops.iter().all(|d| d.p[0] > 0.2 && d.p[1] > 0.0));
        let b = run(60, true, floor);
        assert!(b.drops.is_empty());
        assert_eq!(b.stains.len(), 50);
        for s in &b.stains {
            assert!((0.0..0.02).contains(&s.p[1]) && s.p[0] > 0.5, "{:?}", s.p);
        }
    }
    #[test]
    fn stains_can_be_off_and_go_in_time() {
        assert!(run(60, false, floor).stains.is_empty());
        assert!(run(60 + STAIN_LIFE as usize, true, floor).stains.is_empty());
    }
    #[test]
    fn drops_that_meet_nothing_are_given_up() {
        assert!(
            run(DROP_LIFE as usize + 1, true, |_, _| None)
                .drops
                .is_empty()
        );
    }
    #[test]
    fn the_limits_hold() {
        let mut b = Blood {
            most: 20,
            ..Blood::default()
        };
        let mut rng = Rng(1);
        for _ in 0..100 {
            b.jet(&JET, 1.0, &mut rng);
            b.tick(true, floor, |_| 1.0, &mut rng);
            assert!(b.drops.len() <= 20 && b.stains.len() <= 20);
        }
    }
    #[test]
    fn what_is_drawn_is_flat_on_the_floor_and_faces_the_eye_in_the_air() {
        let eye = [0.0, 1.6, -5.0];
        let mut quads = Vec::new();
        run(60, true, floor).draw(eye, 0.5, 64.0, |q, c| quads.push((q, c)));
        assert_eq!(quads.len(), 50);
        for (q, c) in &quads {
            assert!(q.iter().all(|p| (p[1] - q[0][1]).abs() < 1e-9));
            assert!(c >> 24 > 200 && c >> 16 & 255 > c >> 8 & 255);
        }
        quads.clear();
        run(4, true, floor).draw(eye, 0.5, 64.0, |q, c| quads.push((q, c)));
        assert_eq!(quads.len(), 50);
        for (q, _) in &quads {
            let n = cross(sub(q[1], q[0]), sub(q[2], q[1]));
            assert!(len(n) > 1e-5, "no drop is drawn edge on");
        }
        quads.clear();
        run(60, true, floor).draw([500.0, 0.0, 0.0], 0.5, 64.0, |q, c| quads.push((q, c)));
        assert!(quads.is_empty());
    }
    #[test]
    fn light() {
        assert!(bright(0) > 0.1 && bright(15) > 0.99 && bright(7) < bright(12));
        assert_eq!(shade(0x80_4020, 0.5), 0x40_2010);
    }
}
