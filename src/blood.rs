//! Blood as a fluid: drops in the air, and a film on the faces of blocks.
//!
//! All of it is this client's own. A drop has a size, and from it its weight and how much the air
//! holds it back, so mist hangs and heavy drops carry. Where one lands it leaves its volume in a
//! film of texel cells, stretched along its way the flatter it came in. The film keeps its volume:
//! what is more than the surface holds spreads over a floor, runs down a wall, and falls from an
//! edge or a ceiling as new drops. It thickens as it dries, and rain and water carry it off.
use crate::math::{Rng, V3, add, any_perp, cross, dot, len, mul, norm_or, sub};
use std::collections::HashMap;

/// Texels to a block.
const SIDE: f64 = 16.0;
/// Blocks a tick, each tick: what the game's own items fall by.
const FALL: f64 = 0.04;
/// Air drag of a drop of size 1 at speed 1. A drop of 0.075 falls at most 9 blocks a second.
const DRAG: f64 = 0.0148;
/// Ticks a drop falls for before it is given up, and drifts in water before it is gone.
const DROP_LIFE: u16 = 160;
const CLOUD_LIFE: u16 = 36;
/// Volume is counted in texels filled one deep, and a film by how deep it is. This is what a drop one cell wide holds.
const DROP_FILL: f64 = 0.5;
/// What a cell holds against its weight, by what it lies on.
const HOLD_FLOOR: f32 = 0.9;
const HOLD_WALL: f32 = 0.5;
const HOLD_CEILING: f32 = 1.2;
/// Ticks until blood is half as runny, until it is dry, and until it is gone.
const THICKENS: f32 = 400.0;
const DRY: u32 = 1800;
pub const FILM_LIFE: u32 = 4800;
const FADE: u32 = 400;
/// Every cell is looked at once in this many ticks: its light, its block, and the weather.
const ROUND: usize = 32;
/// The most cells begun in one tick. Each asks the world what is there.
const NEW_CELLS: usize = 400;
/// Cells there may be for each drop there may be.
const CELLS_PER_DROP: usize = 6;

/// What the way out of a surface point finds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    /// The surface goes on here, at this height along its axis.
    On(f64),
    /// Nothing holds it here.
    Edge,
    /// Another block stands on it here.
    Blocked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wet {
    Dry,
    Rain,
    Water,
}
/// The world as blood meets it.
pub trait Ground {
    /// Where the way from one point to another hits a block, and the way out of its face.
    fn meets(&self, from: V3, to: V3) -> Option<(V3, V3)>;
    /// What is at `at` on a surface that faces `n`.
    fn spot(&self, at: V3, n: V3) -> Spot;
    /// How bright a place is, 0 to 1.
    fn light(&self, at: V3) -> f32;
    fn wet(&self, at: V3) -> Wet;
}

#[derive(Clone, Copy, Debug)]
struct Drop {
    p: V3,
    before: V3,
    v: V3,
    size: f64,
    color: u32,
    light: f32,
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

/// A texel of a block face: the axis it faces along and which way, where along it, and its place
/// on the face's own two axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Cell {
    /// Half a texel wide, for double detail.
    fine: bool,
    axis: u8,
    up: bool,
    plane: i32,
    b: i32,
    a: i32,
}
/// Cells to a block, and the texels one covers.
fn side(fine: bool) -> f64 {
    if fine { SIDE * 2.0 } else { SIDE }
}
fn area(fine: bool) -> f64 {
    if fine { 0.25 } else { 1.0 }
}
/// A face's own two axes.
fn sides(axis: u8) -> [usize; 2] {
    match axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    }
}
impl Cell {
    fn at(p: V3, n: V3, fine: bool) -> (Self, f64) {
        let axis = (0..3)
            .max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs()))
            .unwrap_or(1);
        let [a, b] = sides(axis as u8);
        let cell = |v: f64| (v * side(fine)).floor() as i32;
        let me = Self {
            fine,
            axis: axis as u8,
            up: n[axis] > 0.0,
            plane: (p[axis] * SIDE).round() as i32,
            a: cell(p[a]),
            b: cell(p[b]),
        };
        (me, p[axis])
    }
    fn out(self) -> V3 {
        let mut n = [0.0; 3];
        n[usize::from(self.axis)] = if self.up { 1.0 } else { -1.0 };
        n
    }
    fn middle(self, plane: f64) -> V3 {
        let [a, b] = sides(self.axis);
        let mut p = [plane; 3];
        p[a] = (f64::from(self.a) + 0.5) / side(self.fine);
        p[b] = (f64::from(self.b) + 0.5) / side(self.fine);
        p
    }
    fn beside(self, a: i32, b: i32) -> Self {
        Self {
            a: self.a + a,
            b: self.b + b,
            ..self
        }
    }
    /// The next one down a wall, a little to the side in some places, so that runs wander.
    fn below(self) -> Self {
        let side = match self.noise() % 9 {
            0 => 1,
            1 => -1,
            _ => 0,
        };
        // A wall's upright axis is the first of an east or west face, the second of the others.
        if self.axis == 0 {
            self.beside(-1, side)
        } else {
            self.beside(side, -1)
        }
    }
    fn wall(self) -> bool {
        self.axis != 1
    }
    fn hold(self) -> f32 {
        match (self.wall(), self.up) {
            (true, _) => HOLD_WALL,
            (_, true) => HOLD_FLOOR,
            _ => HOLD_CEILING,
        }
    }
    /// Always the same for one cell: no surface is even, so a pool's edge isn't.
    fn noise(self) -> u32 {
        let mut h = 0x811C_9DC5_u32;
        for v in [i32::from(self.axis), self.plane, self.a, self.b] {
            h = (h ^ v as u32).wrapping_mul(0x0100_0193);
            h ^= h >> 15;
        }
        h
    }
}
#[derive(Clone, Copy, Debug)]
struct Film {
    cell: Cell,
    plane: f64,
    /// How deep it is, in texels.
    volume: f32,
    color: u32,
    born: u32,
    light: f32,
    /// How much of it rain and water took, 0 to 1.
    washed: f32,
    /// It may still flow.
    moves: bool,
}
/// One rectangle of film, as it is drawn.
#[derive(Clone, Copy, Debug)]
struct Patch {
    corners: [V3; 4],
    argb: u32,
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

#[derive(Debug, Default)]
pub struct Blood {
    drops: Vec<Drop>,
    films: Vec<Film>,
    index: HashMap<Cell, usize>,
    moving: Vec<Cell>,
    patches: Vec<Patch>,
    stale: bool,
    now: u32,
    round: usize,
    begun: usize,
    /// The most drops in the air. New ones past it are not made.
    pub most: usize,
    fine: bool,
}

impl Blood {
    /// Cells of half a texel. What lies there in the other size is wiped away.
    pub fn set_fine(&mut self, fine: bool) {
        if self.fine != fine {
            self.fine = fine;
            self.wipe();
        }
    }
    fn wipe(&mut self) {
        self.films.clear();
        self.index.clear();
        self.moving.clear();
        self.stale = true;
    }
    fn new_cells(&self) -> usize {
        if self.fine { NEW_CELLS * 2 } else { NEW_CELLS }
    }
    fn most_cells(&self) -> usize {
        let each = if self.fine { CELLS_PER_DROP * 3 } else { CELLS_PER_DROP };
        (self.most * each).max(1)
    }
    pub fn jet(&mut self, j: &Jet, light: f32, rng: &mut Rng) {
        let room = self.most.saturating_sub(self.drops.len());
        for _ in 0..j.count.min(room) {
            let way = norm_or(
                add(mul(j.dir, 1.0 - j.spread), mul(rng.dir(), j.spread)),
                j.dir,
            );
            // Many small ones and a few big ones, as a stream breaks up.
            let bell = (0..4).map(|_| rng.unit() - 0.5).sum::<f64>() * 1.7;
            let v = mul(way, j.speed * (0.35 + 0.9 * rng.unit()));
            self.drops.push(Drop {
                p: j.at,
                before: j.at,
                v,
                size: j.size * (bell * 0.5).exp(),
                color: shade(j.color, 0.85 + 0.25 * rng.unit() as f32),
                light,
                stains: j.stains,
                small: false,
                cloud: false,
                age: 0,
            });
        }
    }

    /// Lets `volume` out onto the floor under `at`. What can't land is lost.
    pub fn seep(&mut self, at: V3, volume: f64, color: u32, ground: &dyn Ground) {
        let from = add(at, [0.0, 0.3, 0.0]);
        if let Some((p, n)) = ground.meets(from, sub(at, [0.0, 1.0, 0.0]))
            && n[1] > 0.5
        {
            let (cell, plane) = Cell::at(p, n, self.fine);
            let deep = (volume / area(self.fine)) as f32;
            self.pour(cell, plane, deep, color, ground);
        }
    }

    /// One tick.
    pub fn tick(&mut self, keep_films: bool, ground: &dyn Ground, rng: &mut Rng) {
        self.now = self.now.wrapping_add(1);
        self.begun = 0;
        if !keep_films && !self.films.is_empty() {
            self.wipe();
        }
        self.fly(keep_films, ground, rng);
        // Half as far a step takes two for the same way.
        for _ in 0..if self.fine { 2 } else { 1 } {
            self.flow(ground);
        }
        self.look_round(ground);
        if self.stale || self.now.is_multiple_of(40) {
            self.stale = false;
            self.cover();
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
                d.p = to;
                if !d.cloud && ground.wet(to) == Wet::Water {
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
        // What fell from the films meanwhile.
        drops.append(&mut self.drops);
        self.drops = drops;
    }

    /// Throws off a landing drop's crown. Returns the volume that stays.
    fn splash(&self, d: &Drop, at: V3, n: V3, more: &mut Vec<Drop>, rng: &mut Rng) -> f64 {
        let volume = d.volume();
        let hard = -dot(d.v, n);
        // A drop breaks up when its speed beats what holds it together, which a small one needs
        // more speed for.
        let break_up = hard * hard * d.size / (0.3 * 0.3 * 0.06);
        if d.small || break_up < 1.0 || volume < 0.15 {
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
        let (home, plane) = Cell::at(at, n, self.fine);
        let mut cells = vec![home];
        let reach = (long.ceil().min(8.0) * 2.0 * side(self.fine) / SIDE) as i32;
        let ahead = mul(along, (long - wide) / SIDE);
        for b in -reach..=reach {
            for a in -reach..=reach {
                let c = home.beside(a, b);
                let off = mul(sub(sub(c.middle(plane), at), ahead), SIDE);
                let (x, y) = (dot(off, along) / long, dot(off, across) / wide);
                if c != home && x * x + y * y < 1.0 {
                    cells.push(c);
                }
            }
        }
        let share = (volume / area(self.fine) / cells.len() as f64) as f32;
        let mut left = 0.0;
        for c in cells.into_iter().rev() {
            // The first cell, last in this order, takes what the others could not.
            let v = if c == home { share + left } else { share };
            if !self.pour(c, plane, v, d.color, ground) {
                left += share;
            }
        }
    }

    /// Adds to a cell, or begins it. False when nothing is there to hold it.
    fn pour(&mut self, c: Cell, plane: f64, volume: f32, color: u32, ground: &dyn Ground) -> bool {
        if let Some(&i) = self.index.get(&c) {
            let f = &mut self.films[i];
            f.volume += volume;
            if volume > 0.3 * f.volume {
                // Fresh blood over old.
                (f.color, f.born, f.washed) = (color, self.now, 0.0);
            }
            if f.volume > c.hold() && !f.moves {
                f.moves = true;
                self.moving.push(c);
            }
            self.stale = true;
            return true;
        }
        if self.begun >= self.new_cells() {
            return false;
        }
        self.begun += 1;
        let Spot::On(plane) = ground.spot(c.middle(plane), c.out()) else {
            return false;
        };
        self.begin(c, plane, volume, color, ground);
        true
    }
    fn begin(&mut self, c: Cell, plane: f64, volume: f32, color: u32, ground: &dyn Ground) {
        if self.films.len() >= self.most_cells() {
            // The oldest of a few makes room.
            let n = self.films.len();
            let pick = (0..8)
                .map(|i| (self.round + i * 97) % n)
                .min_by_key(|&i| self.films[i].born);
            self.drop_film(pick.unwrap_or(0));
        }
        let moves = volume > c.hold();
        if moves {
            self.moving.push(c);
        }
        self.index.insert(c, self.films.len());
        self.films.push(Film {
            cell: c,
            plane,
            volume,
            color,
            born: self.now,
            light: ground.light(add(c.middle(plane), mul(c.out(), 0.1))),
            washed: 0.0,
            moves,
        });
        self.stale = true;
    }
    fn drop_film(&mut self, i: usize) {
        let gone = self.films.swap_remove(i);
        self.index.remove(&gone.cell);
        if let Some(moved) = self.films.get(i) {
            self.index.insert(moved.cell, i);
        }
        self.stale = true;
    }

    /// Moves what is more than its surface holds.
    fn flow(&mut self, ground: &dyn Ground) {
        let moving = std::mem::take(&mut self.moving);
        for c in moving {
            let Some(&i) = self.index.get(&c) else {
                continue;
            };
            let f = self.films[i];
            let age = self.now.wrapping_sub(f.born);
            let spare = f.volume - c.hold();
            if spare <= 0.03 || age > DRY && f.washed == 0.0 {
                self.films[i].moves = false;
                continue;
            }
            let runny = 1.0 / (1.0 + age as f32 / THICKENS);
            let lost = if c.wall() {
                self.run(&f, spare, runny, ground)
            } else if c.up {
                self.spread(&f, spare, runny, ground)
            } else {
                // A ceiling lets go of a whole drop at a time.
                self.fall(&f, c.middle(f.plane), spare * 0.9)
            };
            // The cell may stand elsewhere in the list by now.
            if let Some(&i) = self.index.get(&c) {
                self.films[i].volume -= lost;
                // At rest until more comes; one that only waits for its turn stays awake.
                let awake = lost > 0.0 || self.begun >= self.new_cells() || self.drops.len() >= self.most;
                self.films[i].moves = awake;
                if awake {
                    self.moving.push(c);
                }
                self.stale |= lost > 0.0;
            }
        }
    }
    fn spread(&mut self, f: &Film, spare: f32, runny: f32, ground: &dyn Ground) -> f32 {
        let mut lost = 0.0;
        for (a, b) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let c = f.cell.beside(a, b);
            if let Some(&i) = self.index.get(&c) {
                // Level with its neighbour.
                let more = f.volume - self.films[i].volume;
                if more > 0.04 {
                    let m = (more * 0.22 * runny).min(spare * 0.25);
                    self.pour(c, f.plane, m, f.color, ground);
                    lost += m;
                }
                continue;
            }
            // The rim holds until enough stands behind it, in some places more than in others.
            let rim = 0.12 + (c.noise() % 64) as f32 / 64.0 * 0.5;
            if spare < rim || self.begun >= self.new_cells() {
                continue;
            }
            self.begun += 1;
            let m = spare * 0.25 * runny;
            match ground.spot(c.middle(f.plane), c.out()) {
                Spot::On(plane) => {
                    self.begin(c, plane, m, f.color, ground);
                    lost += m;
                }
                Spot::Edge => lost += self.fall(f, c.middle(f.plane), spare * 0.5),
                Spot::Blocked => {}
            }
        }
        lost
    }
    fn run(&mut self, f: &Film, spare: f32, runny: f32, ground: &dyn Ground) -> f32 {
        let c = f.cell.below();
        let m = spare * 0.4 * runny;
        if self.index.contains_key(&c) {
            self.pour(c, f.plane, m, f.color, ground);
            return m;
        }
        if spare < 0.15 || self.begun >= self.new_cells() {
            return 0.0;
        }
        self.begun += 1;
        match ground.spot(c.middle(f.plane), c.out()) {
            Spot::On(plane) => {
                self.begin(c, plane, m, f.color, ground);
                m
            }
            // The wall ends, or a floor does it: it drips off, and lands on what is below.
            Spot::Edge | Spot::Blocked => {
                let at = add(f.cell.middle(f.plane), mul(f.cell.out(), 0.04));
                self.fall(f, at, spare * 0.8)
            }
        }
    }
    /// A drop falls from the film at `at` and takes `volume` of its depth. Returns what fell.
    fn fall(&mut self, f: &Film, at: V3, volume: f32) -> f32 {
        if volume < 0.12 || self.drops.len() >= self.most {
            return 0.0;
        }
        let p = add(at, mul(f.cell.out(), 0.02));
        self.drops.push(Drop {
            p,
            before: p,
            v: [0.0; 3],
            size: size_of(f64::from(volume) * area(f.cell.fine)),
            color: f.color,
            light: f.light,
            stains: true,
            small: false,
            cloud: false,
            age: 0,
        });
        volume
    }

    /// Looks at a share of the cells: what time, the weather and broken blocks did to them.
    fn look_round(&mut self, ground: &dyn Ground) {
        for _ in 0..self.films.len().div_ceil(ROUND) {
            if self.round >= self.films.len() {
                self.round = 0;
            }
            let Some(f) = self.films.get(self.round).copied() else {
                return;
            };
            let at = f.cell.middle(f.plane);
            let above = add(at, mul(f.cell.out(), 0.1));
            let wet = ground.wet(above);
            let (washed, thinner) = match wet {
                Wet::Dry => (0.0, 1.0),
                // Ten seconds or so of rain; water takes two or three.
                Wet::Rain => (0.15, 0.88),
                Wet::Water => (0.5, 0.5),
            };
            let there = matches!(ground.spot(at, f.cell.out()), Spot::On(_));
            let old = self.now.wrapping_sub(f.born) >= FILM_LIFE;
            if !there || old || f.washed + washed >= 1.0 || f.volume * thinner < 0.004 {
                // Another takes its place in the list, so the round stays where it is.
                self.drop_film(self.round);
                continue;
            }
            let light = ground.light(above);
            let me = &mut self.films[self.round];
            self.stale |= washed > 0.0 || (light - me.light).abs() > 0.04;
            me.light = light;
            me.washed += washed;
            me.volume *= thinner;
            if wet == Wet::Rain && f.cell.wall() {
                // Rain on a wall runs down, and takes the blood with it.
                me.volume += 0.35;
                if !me.moves {
                    me.moves = true;
                    self.moving.push(f.cell);
                }
            }
            self.round += 1;
        }
    }

    /// Covers the films with rectangles of one look.
    fn cover(&mut self) {
        let mut cells: Vec<(Cell, u32, f64)> = self
            .films
            .iter()
            .map(|f| (f.cell, self.look(f), f.plane))
            .collect();
        cells.sort_unstable_by_key(|c| c.0);
        self.patches.clear();
        // The rows of the line before, which the next line may lengthen: where, look and patch.
        let mut last: Vec<([i32; 2], u32, usize)> = Vec::new();
        let mut row: Vec<([i32; 2], u32, usize)> = Vec::new();
        let mut line: Option<Cell> = None;
        let mut i = 0;
        while i < cells.len() {
            let (c, look, plane) = cells[i];
            let mut j = i + 1;
            while j < cells.len()
                && cells[j].1 == look
                && cells[j].0 == c.beside((j - i) as i32, 0)
            {
                j += 1;
            }
            let start = Cell { a: 0, ..c };
            if line != Some(start) {
                let next = line == Some(start.beside(0, -1));
                last = if next {
                    std::mem::take(&mut row)
                } else {
                    row.clear();
                    Vec::new()
                };
                line = Some(start);
            }
            let ends = [c.a, c.a + (j - i) as i32];
            let [a, b] = sides(c.axis);
            let high = f64::from(c.b + 1) / side(self.fine);
            let same = last.iter().find(|l| l.0 == ends && l.1 == look);
            let patch = if let Some(&(_, _, p)) = same {
                self.patches[p].corners[2][b] = high;
                self.patches[p].corners[3][b] = high;
                p
            } else {
                // Off the face by a hair, so that it isn't drawn into it.
                let mut at = [plane + if c.up { 0.0035 } else { -0.0035 }; 3];
                at[b] = f64::from(c.b) / side(self.fine);
                at[a] = f64::from(ends[0]) / side(self.fine);
                let mut corners = [at; 4];
                corners[1][a] = f64::from(ends[1]) / side(self.fine);
                corners[2][a] = corners[1][a];
                corners[2][b] = high;
                corners[3][b] = high;
                self.patches.push(Patch {
                    corners,
                    argb: look,
                });
                self.patches.len() - 1
            };
            row.push((ends, look, patch));
            i = j;
        }
    }
    /// A cell's colour: thin blood shows what is under it, old blood is brown. In few steps, so
    /// that cells beside each other share one.
    fn look(&self, f: &Film) -> u32 {
        let age = self.now.wrapping_sub(f.born);
        let step = |v: f32, n: f32| (v.clamp(0.0, 1.0) * n).round() / n;
        let thick = step(0.45 + f.volume * 0.75, 6.0);
        let left = FILM_LIFE.saturating_sub(age).min(FADE) as f32 / FADE as f32;
        let alpha = 240.0 * thick * step(left, 8.0) * step(1.0 - f.washed, 8.0);
        let dry = step(age as f32 / DRY as f32, 6.0);
        let [r, g, b] = [16, 8, 0].map(|s| (f.color >> s & 255) as f32);
        // Red goes first; the other colours only darken.
        let grey = (r + g + b) / 3.0;
        let dried = [r, g, b].map(|c| c * (1.0 - 0.62 * dry) + grey * 0.12 * dry);
        let light = step(f.light, 12.0);
        let rgb = dried
            .into_iter()
            .fold(0, |n, c| n << 8 | (c * light).clamp(0.0, 255.0) as u32);
        (alpha as u32) << 24 | rgb
    }

    /// The quads to draw: corners, and the colour with its alpha.
    pub fn draw(&self, eye: V3, partial: f64, far: f64, mut quad: impl FnMut([V3; 4], u32)) {
        for p in &self.patches {
            if len(sub(p.corners[0], eye)) <= far && p.argb >> 24 > 0 {
                quad(p.corners, p.argb);
            }
        }
        for d in &self.drops {
            let p = add(d.before, mul(sub(d.p, d.before), partial));
            let view = sub(p, eye);
            if len(view) > far {
                continue;
            }
            // Drawn as long as it moves in a third of a tick, as the eye sees it.
            let way = norm_or(d.v, [0.0, -1.0, 0.0]);
            let blur = if d.cloud { 0.0 } else { len(d.v) * 0.33 };
            let blur = blur.min(0.25);
            let long = mul(way, d.size * 0.5 + blur);
            // The longer the streak the thinner: it is the same blood.
            let wide = d.size / (1.0 + blur / d.size.max(0.004)).sqrt();
            let mut side = cross(way, view);
            if dot(side, side) < 1e-9 {
                side = any_perp(way);
            }
            let side = mul(norm_or(side, [1.0, 0.0, 0.0]), wide * 0.5);
            let alpha = if d.cloud {
                150 * u32::from(CLOUD_LIFE.saturating_sub(d.age)) / u32::from(CLOUD_LIFE)
            } else {
                0xFF
            };
            quad(
                [
                    add(p, sub(long, side)),
                    sub(p, add(long, side)),
                    add(p, sub(side, long)),
                    add(p, add(long, side)),
                ],
                alpha << 24 | shade(d.color, d.light),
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
        b.jet(&JET, 1.0, &mut rng);
        for _ in 0..ticks {
            b.tick(films, room, &mut rng);
        }
        b
    }
    fn volume(b: &Blood) -> f64 {
        let air: f64 = b.drops.iter().map(Drop::volume).sum();
        air + b.films.iter().map(|f| f64::from(f.volume)).sum::<f64>() * area(b.fine)
    }
    fn falls(size: f64) -> f64 {
        let (mut b, mut rng) = blood(4);
        b.jet(
            &Jet {
                at: [0.0, 300.0, 0.0],
                count: 1,
                ..JET
            },
            1.0,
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
        assert!(b.drops.is_empty() && b.films.len() > 50);
        let after = volume(&b);
        assert!((after - before).abs() < before * 0.02, "{before} {after}");
        assert!(b.films.iter().all(|f| f.plane == 0.0 && f.cell.up));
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
                stains: true,
                small: true,
                cloud: false,
                age: 0,
            };
            b.land(&d, [0.5, 0.0, 0.5], [0.0, 1.0, 0.0], d.volume(), &PLAIN);
            let span = |of: fn(&Film) -> i32| {
                let all = b.films.iter().map(of);
                all.clone().max().unwrap() - all.min().unwrap() + 1
            };
            (span(|f| f.cell.a), span(|f| f.cell.b))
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
        b.jet(&down, 1.0, &mut rng);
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
        let far = |of: fn(&Film) -> i32| b.films.iter().map(|f| (of(f) - 8).abs()).max().unwrap();
        let (x, z) = (far(|f| f.cell.a), far(|f| f.cell.b));
        assert!((6..=16).contains(&x) && (6..=16).contains(&z), "{x} {z}");
        assert!((150..=360).contains(&b.films.len()), "{}", b.films.len());
        assert!(b.moving.len() < 30, "{} still move", b.moving.len());
        assert!(b.patches.len() < b.films.len());
    }
    #[test]
    fn double_detail_is_the_same_pool_in_smaller_cells() {
        let pool = |fine: bool| {
            let (mut b, mut rng) = blood(800);
            b.set_fine(fine);
            for t in 0..500 {
                if t < 100 {
                    b.seep([0.5, 0.0, 0.5], 3.0, 0x8A_0303, &PLAIN);
                }
                b.tick(true, &PLAIN, &mut rng);
            }
            assert!((volume(&b) - 300.0).abs() < 3.0, "{}", volume(&b));
            b
        };
        let (plain, fine) = (pool(false), pool(true));
        let ratio = fine.films.len() as f64 / plain.films.len() as f64;
        assert!((3.0..5.2).contains(&ratio), "{ratio} times the cells");
        let mut b = plain;
        b.set_fine(true);
        assert!(b.films.is_empty(), "sizes don't mix");
    }
    #[test]
    fn a_pool_drips_over_an_edge() {
        let room = Room { edge: 0.8, ..PLAIN };
        let (mut b, mut rng) = blood(800);
        for _ in 0..200 {
            b.seep([0.5, 0.0, 0.5], 3.0, 0x8A_0303, &room);
            b.tick(true, &room, &mut rng);
        }
        let low = b.films.iter().filter(|f| f.plane == -2.0).count();
        assert!(low > 10, "{low} below");
        assert!(b.films.iter().all(|f| f.plane < 0.0 || f.cell.a < 13));
    }
    #[test]
    fn blood_runs_down_a_wall_to_the_floor() {
        let room = Room {
            wall: true,
            ..PLAIN
        };
        let (mut b, mut rng) = blood(800);
        let (cell, plane) = Cell::at([3.0, 1.0, 0.5], [-1.0, 0.0, 0.0], false);
        assert!(b.pour(cell, plane, 20.0, 0x8A_0303, &room));
        for _ in 0..400 {
            b.tick(true, &room, &mut rng);
        }
        let wall = b.films.iter().filter(|f| f.cell.axis == 0);
        let lowest = wall.map(|f| f.cell.a).min().unwrap();
        assert_eq!(lowest, 0, "it reaches the bottom");
        assert!(b.films.iter().any(|f| f.cell.axis == 1), "and the floor");
        assert!((volume(&b) - 20.0).abs() < 0.5, "{}", volume(&b));
    }
    #[test]
    fn rain_and_water_wash_it_away() {
        let gone_after = |wet: Wet| {
            let mut b = run(120, true, &PLAIN);
            assert!(!b.films.is_empty());
            let room = Room { wet, ..PLAIN };
            let mut rng = Rng(9);
            (0..FILM_LIFE as usize)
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
        assert!(
            run(200 + FILM_LIFE as usize, true, &PLAIN)
                .films
                .is_empty()
        );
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
        for _ in 0..200 {
            b.jet(&JET, 1.0, &mut rng);
            b.tick(true, &PLAIN, &mut rng);
            assert!(b.drops.len() <= 20 + 20, "{}", b.drops.len());
            assert!(b.films.len() <= 20 * CELLS_PER_DROP);
            assert_eq!(b.films.len(), b.index.len());
        }
    }
    #[test]
    fn patches_cover_each_cell_once() {
        let b = run(120, true, &PLAIN);
        let area: f64 = b
            .patches
            .iter()
            .map(|p| {
                let d = sub(p.corners[2], p.corners[0]);
                (d[0] * d[2]).abs() * SIDE * SIDE
            })
            .sum();
        assert!((area - b.films.len() as f64).abs() < 1e-6, "{area}");
        assert!(b.patches.len() < b.films.len());
    }
    #[test]
    fn drops_face_the_eye() {
        let eye = [0.0, 1.6, -5.0];
        let mut quads = Vec::new();
        run(4, true, &PLAIN).draw(eye, 0.5, 64.0, |q, c| quads.push((q, c)));
        assert_eq!(quads.len(), 50);
        for (q, _) in &quads {
            let n = cross(sub(q[1], q[0]), sub(q[2], q[1]));
            assert!(len(n) > 1e-6, "no drop is drawn edge on");
        }
        quads.clear();
        run(120, true, &PLAIN).draw([500.0, 0.0, 0.0], 0.5, 64.0, |q, c| quads.push((q, c)));
        assert!(quads.is_empty());
    }
    #[test]
    fn light() {
        assert!(bright(0) > 0.1 && bright(15) > 0.99 && bright(7) < bright(12));
        assert_eq!(shade(0x80_4020, 0.5), 0x40_2010);
    }
}
