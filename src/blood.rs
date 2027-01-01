//! Blood in the air: drops with a size, and from it their weight and how much the air holds them
//! back, so mist hangs and heavy drops carry.
//!
//! All of it is this client's own. Where a drop lands it leaves its volume in the films of
//! [`crate::stain`], stretched along its way the flatter it came in; what is more than a surface
//! holds comes back from there as new drops.
use crate::math::{Rng, V3, add, any_perp, cross, dot, len, mul, norm_or, sub};
use crate::stain::{Films, Ground, SIDE, Wet};

/// Blocks a tick, each tick: what the game's own items fall by.
const FALL: f64 = 0.04;
/// Air drag of a drop of size 1 at speed 1. A drop of 0.075 falls at most 9 blocks a second.
const DRAG: f64 = 0.0148;
/// Ticks a drop falls for before it is given up, and drifts in water before it is gone.
const DROP_LIFE: u16 = 160;
const CLOUD_LIFE: u16 = 36;
/// Volume is counted in texels filled one deep. This is what a drop one texel wide holds.
const DROP_FILL: f64 = 0.5;
/// A drop is never drawn thinner than this much of its distance: about a pixel and a half.
const THIN: f64 = 0.0018;

#[derive(Clone, Copy, Debug)]
struct Drop {
    p: V3,
    before: V3,
    v: V3,
    size: f64,
    color: u32,
    light: f32,
    lamps: [u8; 2],
    stains: bool,
    /// Thrown up by another drop's landing: it doesn't splash again.
    small: bool,
    /// In water, where it only spreads and thins out.
    cloud: bool,
    age: u16,
}
impl Drop {
    fn volume(&self) -> f64 {
        (self.size * SIDE).powi(3) * DROP_FILL
    }
}
/// The size of a drop of `volume`.
fn size_of(volume: f64) -> f64 {
    (volume / DROP_FILL).cbrt() / SIDE
}

/// A burst of drops.
#[derive(Clone, Copy, Debug)]
pub struct Jet {
    /// Inside the body, where no block is. The way from here to `at` is looked along, so that a
    /// wound held against a wall or the ground bleeds onto it, not into it.
    pub from: V3,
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

/// A drop as it is drawn: a streak along `way`, `long` from its middle to its ends.
#[derive(Clone, Copy, Debug)]
pub struct Streak {
    pub at: V3,
    pub way: V3,
    pub long: f64,
    pub wide: f64,
    pub color: u32,
    pub alpha: u32,
    pub light: f32,
    pub lamps: [u8; 2],
}

#[derive(Debug, Default)]
pub struct Blood {
    drops: Vec<Drop>,
    pub films: Films,
    /// The most drops in the air. A burst past it is made of fewer, bigger ones.
    pub most: usize,
}

impl Blood {
    pub fn jet(&mut self, j: &Jet, ground: &dyn Ground, rng: &mut Rng) {
        if j.count == 0 || self.most == 0 {
            return;
        }
        let Some(at) = open_start(j.from, j.at, ground) else {
            return;
        };
        let (light, lamps) = (ground.light(at), ground.lamps(at));
        // When the air is full a burst still shows, with its blood in fewer drops.
        let room = self.most.saturating_sub(self.drops.len());
        let least = j.count.min(self.most.div_ceil(24));
        let count = j.count.min(room.max(least));
        if self.drops.len() + count > self.most * 2 {
            return;
        }
        let size = j.size * (j.count as f64 / count as f64).cbrt().min(1.8);
        for _ in 0..count {
            let way = norm_or(
                add(mul(j.dir, 1.0 - j.spread), mul(rng.dir(), j.spread)),
                j.dir,
            );
            // Many small ones and a few big ones, as a stream breaks up.
            let bell = (0..4).map(|_| rng.unit() - 0.5).sum::<f64>() * 1.7;
            let v = mul(way, j.speed * (0.35 + 0.9 * rng.unit()));
            self.drops.push(Drop {
                p: at,
                before: at,
                v,
                size: size * (bell * 0.5).exp(),
                color: shade(j.color, 0.85 + 0.25 * rng.unit() as f32),
                light,
                lamps,
                stains: j.stains,
                small: false,
                cloud: false,
                age: 0,
            });
        }
    }

    /// Lets `volume` out onto the floor under `at`. What can't land is lost.
    pub fn seep(&mut self, at: V3, volume: f64, color: u32, ground: &dyn Ground) {
        let mut from = add(at, [0.0, 0.3, 0.0]);
        if ground.buried(from) {
            from = at;
        }
        if let Some((p, n)) = ground.meets(from, sub(at, [0.0, 1.0, 0.0]))
            && n[1] > 0.5
        {
            let (cell, plane) = self.films.cell(p, n);
            let deep = (volume / self.films.area()) as f32;
            self.films.land(cell, plane, deep, color, ground);
        }
    }

    /// A mark of `wide` texels where something that bleeds touched a block.
    pub fn smear(&mut self, at: V3, n: V3, wide: f64, volume: f64, color: u32, ground: &dyn Ground) {
        let d = Drop {
            p: at,
            before: at,
            v: mul(n, -0.1),
            size: wide / SIDE,
            color,
            light: 1.0,
            lamps: [15; 2],
            stains: true,
            small: true,
            cloud: false,
            age: 0,
        };
        self.land(&d, at, n, volume, ground);
    }

    /// A mark drawn out along `along`, half as wide as it is long: a footprint, or what a body
    /// leaves that is dragged. `wide` is in texels.
    #[allow(clippy::too_many_arguments)]
    pub fn streak(&mut self, at: V3, n: V3, along: V3, wide: f64, volume: f64, color: u32, ground: &dyn Ground) {
        let d = Drop {
            p: at,
            before: at,
            v: mul(add(mul(along, 0.9), mul(n, -0.44)), 0.05),
            size: wide / SIDE,
            color,
            light: 1.0,
            lamps: [15; 2],
            stains: true,
            small: true,
            cloud: false,
            age: 0,
        };
        self.land(&d, at, n, volume, ground);
    }

    /// One tick.
    pub fn tick(&mut self, keep_films: bool, ground: &dyn Ground, rng: &mut Rng) {
        if !keep_films && !self.films.is_empty() {
            self.films.wipe();
        }
        self.films.begin_tick(ground);
        self.fly(keep_films, ground, rng);
        let room = self.most.saturating_sub(self.drops.len());
        for drip in self.films.tick(room, ground) {
            self.drops.push(Drop {
                p: drip.at,
                before: drip.at,
                v: [0.0; 3],
                size: size_of(f64::from(drip.volume) * self.films.area()),
                color: drip.color,
                light: drip.light,
                lamps: ground.lamps(drip.at),
                stains: true,
                small: false,
                cloud: false,
                age: 0,
            });
        }
    }

    fn fly(&mut self, keep_films: bool, ground: &dyn Ground, rng: &mut Rng) {
        let mut drops = std::mem::take(&mut self.drops);
        let mut more = Vec::new();
        drops.retain_mut(|d| {
            d.age += 1;
            d.before = d.p;
            if d.cloud {
                d.v = mul(d.v, 0.75);
                d.v[1] -= FALL * 0.05;
                d.size *= 1.05;
            } else {
                // Drag grows with the speed squared, and against the weight as a drop gets
                // smaller. Taken so that it never turns a drop round.
                d.v[1] -= FALL;
                d.v = mul(d.v, 1.0 / (1.0 + DRAG * len(d.v) / d.size.max(0.004)));
            }
            let to = add(d.p, d.v);
            let life = if d.cloud { CLOUD_LIFE } else { DROP_LIFE };
            let Some((at, n)) = ground.meets(d.p, to) else {
                // Water is asked for where a drop comes into another block.
                let block = |p: V3| p.map(|v| v.floor() as i64);
                let new = d.age == 1 || block(to) != block(d.p);
                d.p = to;
                if !d.cloud && (new || d.age % 4 == 0) && ground.wet(to) == Wet::Water {
                    (d.cloud, d.age) = (true, 0);
                }
                return d.age < life;
            };
            if keep_films && d.stains && !d.cloud {
                let volume = self.splash(d, at, n, &mut more, rng);
                self.land(d, at, n, volume, ground);
            }
            false
        });
        let room = self.most.saturating_sub(drops.len());
        drops.extend(more.into_iter().take(room));
        self.drops = drops;
    }

    /// Throws off a landing drop's crown. Returns the volume that stays.
    fn splash(&self, d: &Drop, at: V3, n: V3, more: &mut Vec<Drop>, rng: &mut Rng) -> f64 {
        let volume = d.volume();
        let hard = -dot(d.v, n);
        // A drop breaks up when its speed beats what holds it together, which a small one needs
        // more speed for.
        let break_up = hard * hard * d.size / (0.3 * 0.3 * 0.06);
        let full = self.drops.len() + more.len() >= self.most;
        if d.small || full || break_up < 1.0 || volume < 0.15 {
            return volume;
        }
        let count = (1.0 + break_up.min(4.0)) as usize;
        let each = volume * (0.05 + 0.02 * break_up.min(4.0));
        let along = add(d.v, mul(n, hard));
        for _ in 0..count {
            let way = add(mul(n, 0.3 + 0.4 * rng.unit()), mul(rng.dir(), 0.45));
            let v = add(mul(along, 0.5 + 0.3 * rng.unit()), mul(way, hard * 0.45));
            let p = add(at, mul(n, 0.02));
            more.push(Drop {
                p,
                before: p,
                v,
                size: size_of(each),
                small: true,
                age: 0,
                ..*d
            });
        }
        volume - each * count as f64
    }

    /// Spreads a drop's volume over the cells it lands on: round from straight above, and the
    /// flatter it comes in the longer, ahead along its way.
    fn land(&mut self, d: &Drop, at: V3, n: V3, volume: f64, ground: &dyn Ground) {
        let speed = len(d.v);
        let steep = (-dot(d.v, n) / speed.max(1e-6)).clamp(0.25, 1.0);
        let wide = d.size * SIDE * 0.5 * (1.0 + 1.3 * (speed / 0.5).min(1.4));
        let long = wide / steep;
        let along = norm_or(add(d.v, mul(n, -dot(d.v, n))), any_perp(n));
        let across = cross(n, along);
        let (home, plane) = self.films.cell(at, n);
        let mut cells = vec![home];
        let reach = (long.min(8.0) * 2.0 * self.films.side() as f64 / SIDE).ceil() as i32;
        let ahead = mul(along, (long - wide) / SIDE);
        for b in -reach..=reach {
            for a in -reach..=reach {
                let c = self.films.beside(home, a, b);
                let off = mul(sub(sub(self.films.middle(c, plane), at), ahead), SIDE);
                let (x, y) = (dot(off, along) / long, dot(off, across) / wide);
                if c != home && x * x + y * y < 1.0 {
                    cells.push(c);
                }
            }
        }
        let share = (volume / self.films.area() / cells.len() as f64) as f32;
        let (mut left, mut held) = (0.0, None);
        for c in cells {
            if self.films.land(c, plane, share, d.color, ground) {
                held = held.or(Some(c));
            } else {
                left += share;
            }
        }
        // The first cell that holds any takes what the others could not.
        if let Some(c) = held.filter(|_| left > 0.0) {
            self.films.land(c, plane, left, d.color, ground);
        }
    }

    /// The drops to draw, each no thinner than the eye can see.
    /// No drop is in the air.
    pub fn dry(&self) -> bool {
        self.drops.is_empty()
    }
    pub fn streaks(&self, eye: V3, partial: f64, far: f64, mut show: impl FnMut(Streak)) {
        for d in &self.drops {
            let at = add(d.before, mul(sub(d.p, d.before), partial));
            let away = len(sub(at, eye));
            if away > far {
                continue;
            }
            // Drawn as long as it moves in a third of a tick, as the eye sees it.
            let way = norm_or(d.v, [0.0, -1.0, 0.0]);
            let blur = if d.cloud { 0.0 } else { (len(d.v) * 0.33).min(0.25) };
            // The longer the streak the thinner: it is the same blood.
            let wide = d.size / (1.0 + blur / d.size.max(0.004)).sqrt();
            let wide = wide.max(away * THIN);
            show(Streak {
                at,
                way,
                long: d.size.max(wide) * 0.5 + blur,
                wide,
                color: d.color,
                alpha: if d.cloud {
                    150 * u32::from(CLOUD_LIFE.saturating_sub(d.age)) / u32::from(CLOUD_LIFE)
                } else {
                    0xFF
                },
                light: d.light,
                lamps: d.lamps,
            });
        }
    }
}

/// Where something leaves a body for `at`: there, or on this side of the block in between.
pub fn open_start(from: V3, at: V3, ground: &dyn Ground) -> Option<V3> {
    if let Some((p, n)) = ground.meets(from, at) {
        return Some(add(p, mul(n, 0.03)));
    }
    if !ground.buried(at) {
        return Some(at);
    }
    // The body itself lies partly in the ground: up and out.
    (0..5)
        .map(|k| add(from, [0.0, 0.2 * f64::from(k), 0.0]))
        .find(|p| !ground.buried(*p))
}

impl Streak {
    /// The streak as a flat quad turned to the eye.
    pub fn quad(&self, eye: V3) -> [V3; 4] {
        let long = mul(self.way, self.long);
        let mut side = cross(self.way, sub(self.at, eye));
        if dot(side, side) < 1e-9 {
            side = any_perp(self.way);
        }
        let side = mul(norm_or(side, [1.0, 0.0, 0.0]), self.wide * 0.5);
        [
            add(self.at, sub(long, side)),
            sub(self.at, add(long, side)),
            add(self.at, sub(side, long)),
            add(self.at, add(long, side)),
        ]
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
    use crate::stain::{Seen, Spot};
    const JET: Jet = Jet {
        from: [0.5, 1.5, 0.5],
        at: [0.5, 1.5, 0.5],
        dir: [1.0, 0.0, 0.0],
        speed: 0.3,
        spread: 0.1,
        count: 50,
        size: 0.06,
        color: 0x8A_0303,
        stains: true,
    };
    /// A floor at y 0 up to `edge`, one at y -2 past it, and a wall at x 3 when asked.
    struct Room {
        edge: f64,
        wall: bool,
        wet: Wet,
    }
    const PLAIN: Room = Room {
        edge: 1e9,
        wall: false,
        wet: Wet::Dry,
    };
    impl Room {
        fn floor(&self, x: f64) -> f64 {
            if x < self.edge { 0.0 } else { -2.0 }
        }
        fn solid(&self, p: V3) -> bool {
            p[1] < self.floor(p[0]) || self.wall && p[0] > 3.0
        }
    }
    impl Ground for Room {
        fn meets(&self, from: V3, to: V3) -> Option<(V3, V3)> {
            let v = sub(to, from);
            let floor = self.floor(to[0]);
            if self.wall && to[0] > 3.0 && from[0] <= 3.0 {
                return Some((
                    add(from, mul(v, (3.0 - from[0]) / v[0])),
                    [-1.0, 0.0, 0.0],
                ));
            }
            (to[1] < floor && from[1] >= floor).then(|| {
                let mut p = add(from, mul(v, (from[1] - floor) / -v[1]));
                p[1] = floor;
                (p, [0.0, 1.0, 0.0])
            })
        }
        fn buried(&self, at: V3) -> bool {
            self.solid(at)
        }
        fn spot(&self, at: V3, n: V3) -> Spot {
            let axis = if n[1].abs() > 0.5 { 1 } else { 0 };
            if self.solid(add(at, mul(n, 0.05))) {
                Spot::Blocked
            } else if self.solid(sub(at, mul(n, 0.05))) {
                Spot::On(at[axis])
            } else {
                Spot::Edge
            }
        }
        fn light(&self, _: V3) -> f32 {
            1.0
        }
        fn wet(&self, _: V3) -> Wet {
            self.wet
        }
    }
    fn blood(most: usize) -> (Blood, Rng) {
        let b = Blood {
            most,
            ..Blood::default()
        };
        (b, Rng(3))
    }
    fn run(ticks: usize, films: bool, room: &Room) -> Blood {
        let (mut b, mut rng) = blood(400);
        b.jet(&JET, &PLAIN, &mut rng);
        for _ in 0..ticks {
            b.tick(films, room, &mut rng);
        }
        b
    }
    fn volume(b: &Blood) -> f64 {
        let air: f64 = b.drops.iter().map(Drop::volume).sum();
        air + b.films.volume()
    }
    fn falls(size: f64) -> f64 {
        let (mut b, mut rng) = blood(4);
        b.jet(
            &Jet {
                from: [0.0, 300.0, 0.0],
                at: [0.0, 300.0, 0.0],
                count: 1,
                ..JET
            },
            &PLAIN,
            &mut rng,
        );
        b.drops[0].size = size;
        for _ in 0..100 {
            b.tick(true, &PLAIN, &mut rng);
        }
        -b.drops[0].v[1]
    }

    #[test]
    fn small_drops_fall_slower_than_big_ones() {
        let (mist, drop) = (falls(0.01), falls(0.075));
        assert!((0.1..0.2).contains(&mist), "{mist}");
        assert!((0.4..0.5).contains(&drop), "{drop}");
    }
    #[test]
    fn a_jet_lands_and_no_blood_is_lost_or_made() {
        let before = volume(&run(0, true, &PLAIN));
        let b = run(120, true, &PLAIN);
        assert!(b.drops.is_empty() && b.films.all().len() > 50);
        let after = volume(&b);
        assert!((after - before).abs() < before * 0.02, "{before} {after}");
        assert!(b.films.all().iter().all(|f| f.2 == 0.0 && f.1));
        assert!(b.films.sound());
    }
    #[test]
    fn a_flat_hit_leaves_a_long_stain_and_a_steep_one_a_round_one() {
        let shape = |v: V3| {
            let (mut b, _) = blood(400);
            let d = Drop {
                p: [0.5, 0.1, 0.5],
                before: [0.0; 3],
                v,
                size: 0.12,
                color: 0,
                light: 1.0,
                lamps: [15; 2],
                stains: true,
                small: true,
                cloud: false,
                age: 0,
            };
            b.land(&d, [0.5, 0.0, 0.5], [0.0, 1.0, 0.0], d.volume(), &PLAIN);
            let cells = b.films.all();
            let span = |of: fn(&Seen) -> i32| {
                let all = cells.iter().map(of);
                all.clone().max().unwrap() - all.min().unwrap() + 1
            };
            (span(|f| f.3), span(|f| f.4))
        };
        let (x, z) = shape([0.0, -0.5, 0.0]);
        assert_eq!(x, z);
        let (x, z) = shape([0.5, -0.12, 0.0]);
        assert!(x > z * 2, "{x} by {z}");
    }
    #[test]
    fn a_hard_landing_throws_smaller_drops_up() {
        let (mut b, mut rng) = blood(400);
        let down = Jet {
            dir: [0.0, -1.0, 0.0],
            speed: 0.8,
            count: 5,
            size: 0.1,
            ..JET
        };
        b.jet(&down, &PLAIN, &mut rng);
        let mut thrown = 0;
        for _ in 0..20 {
            b.tick(true, &PLAIN, &mut rng);
            thrown = thrown.max(b.drops.iter().filter(|d| d.small).count());
        }
        assert!(thrown >= 5, "{thrown}");
    }
    #[test]
    fn much_blood_makes_a_pool_that_comes_to_rest() {
        let (mut b, mut rng) = blood(800);
        for _ in 0..100 {
            b.seep([0.5, 0.0, 0.5], 3.0, 0x8A_0303, &PLAIN);
            b.tick(true, &PLAIN, &mut rng);
        }
        for _ in 0..600 {
            b.tick(true, &PLAIN, &mut rng);
        }
        assert!((volume(&b) - 300.0).abs() < 3.0, "{}", volume(&b));
        // About as wide each way: a pool, not a line.
        let cells = b.films.all();
        let far = |of: fn(&Seen) -> i32| {
            cells.iter().map(|f| (of(f) - 8).abs()).max().unwrap()
        };
        let (x, z) = (far(|f| f.3), far(|f| f.4));
        assert!((6..=16).contains(&x) && (6..=16).contains(&z), "{x} {z}");
        assert!((150..=360).contains(&cells.len()), "{}", cells.len());
        assert!(b.films.moving() < 30, "{} still move", b.films.moving());
        assert!(b.films.count() <= 9, "a rectangle for each block, not for each cell");
    }
    #[test]
    fn a_pool_is_the_same_in_cells_of_any_size() {
        let pool = |side: i32| {
            let (mut b, mut rng) = blood(800);
            b.films.set_side(side);
            for t in 0..500 {
                if t < 100 {
                    b.seep([0.5, 0.0, 0.5], 3.0, 0x8A_0303, &PLAIN);
                }
                b.tick(true, &PLAIN, &mut rng);
            }
            assert!((volume(&b) - 300.0).abs() < 3.0, "{side}: {}", volume(&b));
            assert!(b.films.sound());
            b
        };
        let texels = |b: &Blood| b.films.all().len() as f64 * b.films.area();
        let mut plain = pool(16);
        for side in [8, 32, 64] {
            let ratio = texels(&pool(side)) / texels(&plain);
            assert!((0.6..1.4).contains(&ratio), "{side}: {ratio} times as wide");
        }
        plain.films.set_side(32);
        assert!(plain.films.is_empty(), "sizes don't mix");
    }
    #[test]
    fn a_pool_drips_over_an_edge() {
        let room = Room { edge: 0.8, ..PLAIN };
        let (mut b, mut rng) = blood(800);
        for _ in 0..200 {
            b.seep([0.5, 0.0, 0.5], 3.0, 0x8A_0303, &room);
            b.tick(true, &room, &mut rng);
        }
        let low = b.films.all().iter().filter(|f| f.2 == -2.0).count();
        assert!(low > 10, "{low} below");
        assert!(b.films.all().iter().all(|f| f.2 < 0.0 || f.3 < 13));
    }
    #[test]
    fn blood_runs_down_a_wall_to_the_floor() {
        let room = Room {
            wall: true,
            ..PLAIN
        };
        let (mut b, mut rng) = blood(800);
        let (cell, plane) = b.films.cell([3.0, 1.0, 0.5], [-1.0, 0.0, 0.0]);
        assert!(b.films.land(cell, plane, 20.0, 0x8A_0303, &room));
        for _ in 0..400 {
            b.tick(true, &room, &mut rng);
        }
        let cells = b.films.all();
        let lowest = cells.iter().filter(|f| f.0 == 0).map(|f| f.3).min().unwrap();
        assert_eq!(lowest, 0, "it reaches the bottom");
        assert!(cells.iter().any(|f| f.0 == 1), "and the floor");
        assert!((volume(&b) - 20.0).abs() < 0.5, "{}", volume(&b));
    }
    #[test]
    fn rain_and_water_wash_it_away() {
        let gone_after = |wet: Wet| {
            let mut b = run(120, true, &PLAIN);
            assert!(!b.films.is_empty());
            let room = Room { wet, ..PLAIN };
            let mut rng = Rng(9);
            (0..4800)
                .find(|_| {
                    b.tick(true, &room, &mut rng);
                    b.films.is_empty()
                })
                .unwrap()
        };
        let (water, rain) = (gone_after(Wet::Water), gone_after(Wet::Rain));
        assert!(water < 130, "{water}");
        assert!((100..400).contains(&rain), "{rain}");
    }
    #[test]
    fn a_drop_in_water_thins_out_and_stains_nothing() {
        let room = Room {
            wet: Wet::Water,
            ..PLAIN
        };
        let early = run(3, true, &room);
        assert!(!early.drops.is_empty() && early.drops.iter().all(|d| d.cloud));
        let b = run(80, true, &room);
        assert!(b.drops.is_empty() && b.films.is_empty());
    }
    #[test]
    fn films_can_be_off_and_go_in_time() {
        assert!(run(120, false, &PLAIN).films.is_empty());
        let after = |life: u32| {
            let (mut b, mut rng) = blood(400);
            b.films.life = life;
            b.jet(&JET, &PLAIN, &mut rng);
            for _ in 0..1500 {
                b.tick(true, &PLAIN, &mut rng);
            }
            b.films.is_empty()
        };
        assert!(after(1200) && !after(0), "0 is for good");
    }
    #[test]
    fn a_broken_block_takes_its_blood_along() {
        let mut b = run(120, true, &PLAIN);
        let hole = Room {
            edge: -1e9,
            ..PLAIN
        };
        let mut rng = Rng(1);
        for _ in 0..80 {
            b.tick(true, &hole, &mut rng);
        }
        assert!(b.films.is_empty());
    }
    #[test]
    fn the_limits_hold() {
        let (mut b, mut rng) = blood(20);
        b.films.most = 3;
        for _ in 0..200 {
            b.jet(&JET, &PLAIN, &mut rng);
            b.tick(true, &PLAIN, &mut rng);
            assert!(b.drops.len() <= 20 + 20, "{}", b.drops.len());
            assert!(b.films.count() <= 3 && b.films.sound());
        }
    }
    #[test]
    fn patches_and_sheets_cover_what_shows() {
        let mut b = run(120, true, &PLAIN);
        let (mut area, mut sheets) = (0.0, 0.0);
        let mut count = 0;
        for slot in b.films.slots() {
            let size = |q: &[V3; 4]| ((q[2][0] - q[0][0]) * (q[2][2] - q[0][2])).abs() * SIDE * SIDE;
            sheets += size(&b.films.sheet(slot).unwrap().0);
            let looks = b.films.changed(slot).unwrap().to_vec();
            let shown = looks.iter().filter(|l| *l >> 24 > 0).count();
            let own: f64 = b.films.patches(slot).iter().map(|p| size(&p.0)).sum();
            assert!((own - shown as f64).abs() < 1e-6, "{own} {shown}");
            area += own;
            count += b.films.patches(slot).len();
            b.films.took(slot);
            assert!(b.films.changed(slot).is_none() && b.films.taken(slot));
        }
        let cells = b.films.all().len();
        assert!((area - cells as f64).abs() < 1e-6, "{area}");
        assert!(count < cells && sheets >= area);
    }
    #[test]
    fn the_nearest_faces_are_shown_and_only_from_the_front() {
        let b = run(120, true, &PLAIN);
        let all = b.films.count();
        assert!(all > 1);
        assert_eq!(b.films.seen([0.5, 2.0, 0.5], 64.0, 1000).len(), all);
        assert_eq!(b.films.seen([0.5, 2.0, 0.5], 64.0, 1).len(), 1);
        assert!(b.films.seen([0.5, -2.0, 0.5], 64.0, 1000).is_empty());
        assert!(b.films.seen([500.0, 2.0, 0.5], 64.0, 1000).is_empty());
    }
    #[test]
    fn a_wound_against_a_wall_or_in_the_ground_still_bleeds() {
        let room = Room { wall: true, ..PLAIN };
        for (from, at) in [([2.8, 1.0, 0.5], [3.3, 1.0, 0.5]), ([0.5, 0.1, 0.5], [0.5, -0.1, 0.5]), ([0.5, -0.2, 0.5], [0.5, -0.3, 0.5])] {
            let (mut b, mut rng) = blood(400);
            b.jet(&Jet { from, at, ..JET }, &room, &mut rng);
            assert!(b.drops.iter().all(|d| !room.solid(d.p)), "{at:?}");
            let had = volume(&b);
            for _ in 0..60 {
                b.tick(true, &room, &mut rng);
            }
            assert!(b.films.volume() > had * 0.95, "{at:?}: {} of {had}", b.films.volume());
        }
    }
    #[test]
    fn a_burst_into_full_air_still_shows() {
        let (mut b, mut rng) = blood(100);
        b.jet(&Jet { count: 100, ..JET }, &PLAIN, &mut rng);
        let before = b.drops.len();
        b.jet(&JET, &PLAIN, &mut rng);
        assert!(b.drops.len() > before && b.drops.len() <= 200);
        for _ in 0..200 {
            b.jet(&JET, &PLAIN, &mut rng);
        }
        assert!(b.drops.len() <= 200);
    }
    #[test]
    fn no_landing_is_lost_however_many_come_at_once() {
        let (mut b, mut rng) = blood(4000);
        b.films.set_side(32);
        // A floor with posts on it, where every cell has to be asked for.
        struct Rough(Room);
        impl Ground for Rough {
            fn meets(&self, from: V3, to: V3) -> Option<(V3, V3)> {
                self.0.meets(from, to)
            }
            fn buried(&self, at: V3) -> bool {
                self.0.buried(at)
            }
            fn spot(&self, at: V3, n: V3) -> Spot {
                let inner = at[0].rem_euclid(1.0) > 0.02;
                if inner { self.0.spot(at, n) } else { Spot::Blocked }
            }
            fn light(&self, _: V3) -> f32 {
                1.0
            }
            fn wet(&self, _: V3) -> Wet {
                Wet::Dry
            }
        }
        let room = Rough(PLAIN);
        b.jet(&Jet { count: 3000, spread: 0.8, size: 0.08, ..JET }, &room, &mut rng);
        let had = volume(&b);
        for _ in 0..200 {
            b.tick(true, &room, &mut rng);
        }
        assert!(volume(&b) > had * 0.97, "{} of {had}", volume(&b));
    }
    #[test]
    fn drops_face_the_eye_and_never_get_too_thin() {
        let eye = [0.0, 1.6, -5.0];
        let mut all = Vec::new();
        run(4, true, &PLAIN).streaks(eye, 0.5, 64.0, |s| all.push(s));
        assert_eq!(all.len(), 50);
        for s in &all {
            let q = s.quad(eye);
            let n = cross(sub(q[1], q[0]), sub(q[2], q[1]));
            assert!(len(n) > 1e-6, "no drop is drawn edge on");
            assert!(s.wide >= len(sub(s.at, eye)) * THIN);
        }
        all.clear();
        run(4, true, &PLAIN).streaks([500.0, 0.0, 0.0], 0.5, 64.0, |s| all.push(s));
        assert!(all.is_empty());
    }
    #[test]
    fn light() {
        assert!(bright(0) > 0.1 && bright(15) > 0.99 && bright(7) < bright(12));
        assert_eq!(shade(0x80_4020, 0.5), 0x40_2010);
    }
}
