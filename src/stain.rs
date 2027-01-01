//! Blood that landed: a film on the faces of blocks, in cells of a texel or a part of one.
//!
//! It is kept by block face, not by cell. A face is found once and its cells are then a step in an
//! array; what the world is asked (is the block still there, is it wet, how bright is it) is asked
//! for the face; and a face is one rectangle to draw, whatever lies on it.
use crate::math::{V3, add, dot, len, mul, sub};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Texels to a block.
pub const SIDE: f64 = 16.0;
/// What a cell holds against its weight, by what it lies on.
const HOLD_FLOOR: f32 = 0.9;
const HOLD_WALL: f32 = 0.5;
const HOLD_CEILING: f32 = 1.2;
/// Ticks until blood is half as runny, and until it is dry.
const THICKENS: f32 = 400.0;
const DRY: u32 = 1800;
/// Ticks it takes to go once its time is up.
const FADE: u32 = 400;
/// Every face is looked at once in this many ticks: its light, its block, and the weather.
const ROUND: usize = 32;
/// Questions to the world in one tick, past which the rest waits for the next.
const ASKS: usize = 900;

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
    /// Whether a point is inside a block.
    fn buried(&self, at: V3) -> bool;
    /// What is at `at` on a surface that faces `n`.
    fn spot(&self, at: V3, n: V3) -> Spot;
    /// How bright a place is, 0 to 1.
    fn light(&self, at: V3) -> f32;
    fn wet(&self, at: V3) -> Wet;
    /// The block and sky light of a place, 0 to 15 each.
    fn lamps(&self, _: V3) -> [u8; 2] {
        [15, 15]
    }
}

/// A block face: the axis it faces along and which way, where along it in texels, and its block on
/// the face's own two axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    axis: u8,
    up: bool,
    plane: i32,
    a: i32,
    b: i32,
}
/// A quick hash for the few small numbers of a key: a face is looked up for every cell blood
/// flows to.
#[derive(Clone, Copy, Debug, Default)]
struct Mix(u64);
impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 29
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u32(u32::from(*b)));
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u32(v.into());
    }
    fn write_i32(&mut self, v: i32) {
        self.write_u32(v as u32);
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(23) ^ u64::from(v)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// A cell of any face: `a` and `b` count cells, not blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell(Key);

/// A face's own two axes.
fn sides(axis: u8) -> [usize; 2] {
    match axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    }
}
impl Key {
    fn out(self) -> V3 {
        let mut n = [0.0; 3];
        n[usize::from(self.axis)] = if self.up { 1.0 } else { -1.0 };
        n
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
    fn at(self, plane: f64, a: f64, b: f64) -> V3 {
        let [x, y] = sides(self.axis);
        let mut p = [plane; 3];
        (p[x], p[y]) = (a, b);
        p
    }
}
impl Cell {
    fn beside(self, a: i32, b: i32) -> Self {
        Self(Key {
            a: self.0.a + a,
            b: self.0.b + b,
            ..self.0
        })
    }
    /// Always the same for one cell: no surface is even, so a pool's edge isn't.
    fn noise(self) -> u32 {
        let mut h = 0x811C_9DC5_u32;
        for v in [i32::from(self.0.axis), self.0.plane, self.0.a, self.0.b] {
            h = (h ^ v as u32).wrapping_mul(0x0100_0193);
            h ^= h >> 15;
        }
        h
    }
    /// The next one down a wall, a little to the side in some places, so that runs wander.
    fn below(self) -> Self {
        let side = match self.noise() % 9 {
            0 => 1,
            1 => -1,
            _ => 0,
        };
        // A wall's upright axis is the first of an east or west face, the second of the others.
        if self.0.axis == 0 {
            self.beside(-1, side)
        } else {
            self.beside(side, -1)
        }
    }
}

/// The film on one cell.
#[derive(Clone, Copy, Debug, Default)]
struct Dab {
    /// How deep it is, in texels. None is 0.
    volume: f32,
    color: u32,
    born: u32,
    /// How much of it rain and water took, 0 to 1.
    washed: f32,
    /// It may still flow.
    moves: bool,
}
const UNKNOWN: u8 = 0;
const HOLDS: u8 = 1;
const EDGE: u8 = 2;
const BLOCKED: u8 = 3;

#[derive(Clone, Debug)]
struct Face {
    key: Key,
    plane: f64,
    light: f32,
    dabs: Vec<Dab>,
    filled: usize,
    /// All of it holds blood: nothing has to be asked of its cells.
    open: bool,
    /// What each cell was found to be, where it isn't.
    known: Vec<u8>,
    next: usize,
    /// When blood last came to it.
    fresh: u32,
    /// Its cells' colours, and the first and last of them that show, along both axes.
    looks: Vec<u32>,
    shows: Option<[usize; 4]>,
    stale: bool,
    looked: u32,
    /// The looks changed since they were last taken, and which state of all the faces' they are in.
    dirty: bool,
    state: u32,
    taken: bool,
    patches: Option<Vec<([V3; 4], u32)>>,
}

/// Blood that has to wait for its turn to land.
type Late = (Cell, f64, f32, u32);
/// Blood that falls from a film: where, its depth over one cell, its colour and light.
#[derive(Clone, Copy, Debug)]
pub struct Drip {
    pub at: V3,
    pub volume: f32,
    pub color: u32,
    pub light: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Poured {
    Held,
    /// Nothing is there to hold it.
    Lost,
    Later,
}

#[derive(Debug)]
pub struct Films {
    /// Cells along a face's side.
    side: i32,
    faces: Vec<Option<Box<Face>>>,
    free: Vec<usize>,
    index: HashMap<Key, usize, BuildHasherDefault<Mix>>,
    moving: Vec<(usize, usize)>,
    late: Vec<Late>,
    drips: Vec<Drip>,
    now: u32,
    asks: usize,
    states: u32,
    /// The most faces with blood on them.
    pub most: usize,
    /// Ticks blood stays, or 0 for good.
    pub life: u32,
    /// Ticks between two steps of the flow.
    pub every: u32,
}
impl Default for Films {
    fn default() -> Self {
        Self {
            side: SIDE as i32,
            faces: Vec::new(),
            free: Vec::new(),
            index: HashMap::default(),
            moving: Vec::new(),
            late: Vec::new(),
            drips: Vec::new(),
            now: 0,
            asks: ASKS,
            states: 1,
            most: 1000,
            life: 0,
            every: 1,
        }
    }
}

impl Films {
    /// Cells along a face's side. What lies there in another size is wiped away.
    pub fn set_side(&mut self, side: i32) {
        if self.side != side {
            self.side = side;
            self.wipe();
        }
    }
    pub fn side(&self) -> usize {
        self.side as usize
    }
    /// The texels one cell covers.
    pub fn area(&self) -> f64 {
        (SIDE / f64::from(self.side)).powi(2)
    }
    pub fn is_empty(&self) -> bool {
        self.index.is_empty() && self.late.is_empty()
    }
    pub fn wipe(&mut self) {
        let keep = (self.side, self.most, self.life, self.every, self.now, self.states + 1);
        *self = Self::default();
        (self.side, self.most, self.life, self.every, self.now, self.states) = keep;
    }

    pub fn cell(&self, p: V3, n: V3) -> (Cell, f64) {
        let axis = (0..3)
            .max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs()))
            .unwrap_or(1);
        let [a, b] = sides(axis as u8);
        let cell = |v: f64| (v * f64::from(self.side)).floor() as i32;
        let key = Key {
            axis: axis as u8,
            up: n[axis] > 0.0,
            plane: (p[axis] * SIDE).round() as i32,
            a: cell(p[a]),
            b: cell(p[b]),
        };
        (Cell(key), p[axis])
    }
    pub fn beside(&self, c: Cell, a: i32, b: i32) -> Cell {
        c.beside(a, b)
    }
    pub fn middle(&self, c: Cell, plane: f64) -> V3 {
        let at = |v: i32| (f64::from(v) + 0.5) / f64::from(self.side);
        c.0.at(plane, at(c.0.a), at(c.0.b))
    }
    /// The face a cell is on, and its place there.
    fn place(&self, c: Cell) -> (Key, usize) {
        let n = self.side;
        let (a, b) = (c.0.a.rem_euclid(n), c.0.b.rem_euclid(n));
        let key = Key {
            a: c.0.a.div_euclid(n),
            b: c.0.b.div_euclid(n),
            ..c.0
        };
        (key, (b * n + a) as usize)
    }
    fn cell_of(&self, key: Key, i: usize) -> Cell {
        let n = self.side;
        Cell(Key {
            a: key.a * n + i as i32 % n,
            b: key.b * n + i as i32 / n,
            ..key
        })
    }
    /// The slot of a face, begun if it is new.
    fn face(&mut self, key: Key, plane: f64, ground: &dyn Ground) -> usize {
        if let Some(&slot) = self.index.get(&key) {
            return slot;
        }
        while self.index.len() >= self.most.max(1) {
            // The one that has gone longest without fresh blood makes room.
            let old = self.faces.iter().enumerate();
            let old = old.filter_map(|(i, f)| Some((f.as_ref()?.fresh, i))).min();
            let Some((_, i)) = old else { break };
            self.drop_face(i);
        }
        let cells = (self.side * self.side) as usize;
        let (a, b) = (f64::from(key.a), f64::from(key.b));
        let inset = 0.5 / f64::from(self.side);
        let ends = [inset, 1.0 - inset];
        let corners = ends.map(|x| ends.map(|y| (x, y)));
        let open = corners.iter().flatten().chain(&[(0.5, 0.5)]).all(|(x, y)| {
            let spot = ground.spot(key.at(plane, a + x, b + y), key.out());
            matches!(spot, Spot::On(p) if (p - plane).abs() < 0.01)
        });
        self.asks = self.asks.saturating_sub(5);
        self.states += 1;
        let face = Box::new(Face {
            key,
            plane,
            light: ground.light(add(key.at(plane, a + 0.5, b + 0.5), mul(key.out(), 0.1))),
            dabs: vec![Dab::default(); cells],
            filled: 0,
            open,
            known: if open { Vec::new() } else { vec![UNKNOWN; cells] },
            next: 0,
            fresh: self.now,
            looks: vec![0; cells],
            shows: None,
            stale: true,
            looked: 0,
            dirty: true,
            state: self.states,
            taken: false,
            patches: None,
        });
        let slot = self.free.pop().unwrap_or(self.faces.len());
        if slot == self.faces.len() {
            self.faces.push(None);
        }
        self.faces[slot] = Some(face);
        self.index.insert(key, slot);
        slot
    }
    fn drop_face(&mut self, slot: usize) {
        if let Some(f) = self.faces.get_mut(slot).and_then(Option::take) {
            self.index.remove(&f.key);
            self.free.push(slot);
            self.moving.retain(|(s, _)| *s != slot);
        }
    }

    /// What a cell of a face is. None when it has to be asked and there are no questions left.
    fn hold(&mut self, slot: usize, i: usize, ground: &dyn Ground) -> Option<u8> {
        let (key, plane) = {
            let f = self.faces[slot].as_ref()?;
            if f.open {
                return Some(HOLDS);
            }
            if f.known[i] != UNKNOWN {
                return Some(f.known[i]);
            }
            (f.key, f.plane)
        };
        self.asks = self.asks.checked_sub(1)?;
        let at = self.middle(self.cell_of(key, i), plane);
        let found = match ground.spot(at, key.out()) {
            Spot::On(_) => HOLDS,
            Spot::Edge => EDGE,
            Spot::Blocked => BLOCKED,
        };
        self.faces[slot].as_mut()?.known[i] = found;
        Some(found)
    }

    /// The cell beside one of a face, by slot and place, when its face is there. Most often it is
    /// the same one, and nothing has to be looked up.
    fn near(&self, slot: usize, i: usize, c: Cell) -> Option<(usize, usize)> {
        let n = self.side;
        let (a, b) = (c.0.a.rem_euclid(n), c.0.b.rem_euclid(n));
        let there = (b * n + a) as usize;
        // Cells of one face are at most a step apart, those of the next a face's width.
        let (x, y) = (i as i32 % n, i as i32 / n);
        if (a - x).abs() <= 1 && (b - y).abs() <= 1 {
            return Some((slot, there));
        }
        let (key, there) = self.place(c);
        Some((*self.index.get(&key)?, there))
    }

    /// Adds to a cell, or begins it.
    fn pour(&mut self, c: Cell, plane: f64, volume: f32, color: u32, ground: &dyn Ground) -> Poured {
        let (key, i) = self.place(c);
        if !self.index.contains_key(&key) && self.asks == 0 {
            return Poured::Later;
        }
        let slot = self.face(key, plane, ground);
        match self.hold(slot, i, ground) {
            Some(HOLDS) => {}
            Some(_) => {
                self.leave_bare(slot);
                return Poured::Lost;
            }
            None => return Poured::Later,
        }
        self.add(slot, i, volume, color);
        Poured::Held
    }
    /// Lets a face go that was begun for blood it can't hold.
    fn leave_bare(&mut self, slot: usize) {
        if self.faces[slot].as_ref().is_some_and(|f| f.filled == 0 && f.fresh != self.now) {
            self.drop_face(slot);
        }
    }
    fn add(&mut self, slot: usize, i: usize, volume: f32, color: u32) {
        let now = self.now;
        let Some(f) = self.faces[slot].as_mut() else { return };
        let hold = f.key.hold();
        let d = &mut f.dabs[i];
        if d.volume <= 0.0 {
            f.filled += 1;
            *d = Dab { volume, color, born: now, washed: 0.0, moves: false };
        } else {
            d.volume += volume;
            if volume > 0.3 * d.volume {
                // Fresh blood over old.
                (d.color, d.born, d.washed) = (color, now, 0.0);
            }
        }
        if d.volume > hold && !d.moves {
            d.moves = true;
            self.moving.push((slot, i));
        }
        (f.fresh, f.stale) = (now, true);
    }

    /// Lets blood onto a cell. What must wait lands next tick; false when nothing can hold it.
    pub fn land(&mut self, c: Cell, plane: f64, volume: f32, color: u32, ground: &dyn Ground) -> bool {
        match self.pour(c, plane, volume, color, ground) {
            Poured::Held => true,
            Poured::Lost => false,
            Poured::Later => {
                self.late.push((c, plane, volume, color));
                true
            }
        }
    }

    /// Takes up to `most` of the wet blood within `reach` blocks of `p`, and its colour: what
    /// sticks to a foot. What has dried stays.
    pub fn soak(&mut self, p: V3, n: V3, reach: f64, most: f64) -> Option<(f64, u32)> {
        let (home, _) = self.cell(p, n);
        let far = (reach * f64::from(self.side)).ceil() as i32;
        let area = self.area();
        let mut got: Option<(f64, u32)> = None;
        for (a, b) in (-far..=far).flat_map(|b| (-far..=far).map(move |a| (a, b))) {
            let left = most - got.map_or(0.0, |g| g.0);
            if left <= 0.0 {
                break;
            }
            let (key, i) = self.place(home.beside(a, b));
            let now = self.now;
            let face = self.index.get(&key).and_then(|s| self.faces[*s].as_mut());
            let Some(f) = face else { continue };
            let d = &mut f.dabs[i];
            if d.volume < 0.15 || now.wrapping_sub(d.born) > DRY / 2 {
                continue;
            }
            let take = (f64::from(d.volume) * 0.35).min(left / area);
            d.volume -= take as f32;
            f.stale = true;
            got = Some((got.map_or(0.0, |g| g.0) + take * area, d.color));
        }
        got
    }

    /// One tick. `room` is how many drops may still fall. Returns what falls from the films.
    pub fn tick(&mut self, room: usize, ground: &dyn Ground) -> Vec<Drip> {
        if self.now.is_multiple_of(self.every.max(1)) {
            // Half as far a step takes two for the same way.
            for _ in 0..(self.side / SIDE as i32).max(1) {
                self.flow(room, ground);
            }
        }
        self.look_round(ground);
        if self.now.is_multiple_of(self.every.max(1)) {
            for slot in 0..self.faces.len() {
                if self.faces[slot].as_ref().is_some_and(|f| f.stale) {
                    self.look(slot);
                }
            }
        }
        std::mem::take(&mut self.drips)
    }
    /// Begins a tick: what waited lands first.
    pub fn begin_tick(&mut self, ground: &dyn Ground) {
        self.now = self.now.wrapping_add(1);
        self.asks = ASKS;
        for (c, plane, volume, color) in std::mem::take(&mut self.late) {
            self.land(c, plane, volume, color, ground);
        }
    }

    /// Moves what is more than its surface holds.
    fn flow(&mut self, room: usize, ground: &dyn Ground) {
        for (slot, i) in std::mem::take(&mut self.moving) {
            let Some(f) = self.faces.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            let (key, plane, light) = (f.key, f.plane, f.light);
            let d = f.dabs[i];
            if !d.moves {
                continue;
            }
            let age = self.now.wrapping_sub(d.born);
            let spare = d.volume - key.hold();
            if spare <= 0.03 || age > DRY && d.washed == 0.0 {
                f.dabs[i].moves = false;
                continue;
            }
            let runny = 1.0 / (1.0 + age as f32 / THICKENS);
            let c = self.cell_of(key, i);
            let full = self.drips.len() >= room;
            let from = Source { slot, i, c, d, plane, light, full };
            let lost = if key.wall() {
                self.run(&from, spare, runny, ground)
            } else if key.up {
                self.spread(&from, spare, runny, ground)
            } else {
                // A ceiling lets go of a whole drop at a time.
                self.fall(&from, self.middle(c, plane), spare * 0.9)
            };
            // At rest until more comes; one that only waits for its turn stays awake.
            let awake = lost > 0.0 || self.asks == 0 || full;
            if let Some(f) = self.faces.get_mut(slot).and_then(Option::as_mut)
                && f.key == key
            {
                f.dabs[i].volume -= lost;
                f.dabs[i].moves = awake;
                f.stale |= lost > 0.0;
                if awake {
                    self.moving.push((slot, i));
                }
            }
        }
    }
    fn spread(&mut self, f: &Source, spare: f32, runny: f32, ground: &dyn Ground) -> f32 {
        let mut lost = 0.0;
        for (a, b) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let c = f.c.beside(a, b);
            let near = self.near(f.slot, f.i, c);
            let there = near.and_then(|(s, i)| Some(self.faces[s].as_ref()?.dabs[i].volume));
            if let (Some((s, i)), Some(there)) = (near, there.filter(|v| *v > 0.0)) {
                // Level with its neighbour.
                let more = f.d.volume - there;
                if more > 0.04 {
                    let m = (more * 0.22 * runny).min(spare * 0.25);
                    self.add(s, i, m, f.d.color);
                    lost += m;
                }
                continue;
            }
            // The rim holds until enough stands behind it, in some places more than in others.
            let rim = 0.12 + (c.noise() % 64) as f32 / 64.0 * 0.5;
            if spare < rim {
                continue;
            }
            let m = spare * 0.25 * runny;
            match self.next(c, f.plane, ground) {
                Some(HOLDS) if self.pour(c, f.plane, m, f.d.color, ground) == Poured::Held => {
                    lost += m;
                }
                Some(EDGE) => lost += self.fall(f, self.middle(c, f.plane), spare * 0.5),
                _ => {}
            }
        }
        lost
    }
    /// What a cell is that blood would flow to, on this face or the next.
    fn next(&mut self, c: Cell, plane: f64, ground: &dyn Ground) -> Option<u8> {
        let (key, i) = self.place(c);
        if let Some(&slot) = self.index.get(&key) {
            return self.hold(slot, i, ground);
        }
        self.asks = self.asks.checked_sub(1)?;
        Some(match ground.spot(self.middle(c, plane), key.out()) {
            Spot::On(_) => HOLDS,
            Spot::Edge => EDGE,
            Spot::Blocked => BLOCKED,
        })
    }
    fn run(&mut self, f: &Source, spare: f32, runny: f32, ground: &dyn Ground) -> f32 {
        let c = f.c.below();
        let m = spare * 0.4 * runny;
        let near = self.near(f.slot, f.i, c);
        let wet = near.is_some_and(|(s, i)| {
            self.faces[s].as_ref().is_some_and(|f| f.dabs[i].volume > 0.0)
        });
        if !wet && spare < 0.15 {
            return 0.0;
        }
        match self.next(c, f.plane, ground) {
            Some(HOLDS) if self.pour(c, f.plane, m, f.d.color, ground) == Poured::Held => m,
            // The wall ends, or a floor does it: it drips off, and lands on what is below.
            Some(EDGE | BLOCKED) => {
                let at = add(self.middle(f.c, f.plane), mul(f.c.0.out(), 0.04));
                self.fall(f, at, spare * 0.8)
            }
            _ => 0.0,
        }
    }
    /// A drop falls from the film at `at` and takes `volume` of its depth. Returns what fell.
    fn fall(&mut self, f: &Source, at: V3, volume: f32) -> f32 {
        // As much blood as makes a drop, however small the cells are.
        if volume < 0.12 || f.full {
            return 0.0;
        }
        self.drips.push(Drip {
            at: add(at, mul(f.c.0.out(), 0.02)),
            volume,
            color: f.d.color,
            light: f.light,
        });
        volume
    }

    /// Looks at a share of the faces: what time, the weather and broken blocks did to them.
    fn look_round(&mut self, ground: &dyn Ground) {
        for slot in (self.now as usize % ROUND..self.faces.len()).step_by(ROUND) {
            self.visit(slot, ground);
        }
    }
    fn visit(&mut self, slot: usize, ground: &dyn Ground) {
        let side = self.side;
        let Some(f) = self.faces.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        let (key, plane) = (f.key, f.plane);
        let mid = key.at(plane, f64::from(key.a) + 0.5, f64::from(key.b) + 0.5);
        let above = add(mid, mul(key.out(), 0.1));
        // The block went, or another stands on it now: all of the face is looked at.
        let there = |spot: Spot| matches!(spot, Spot::On(p) if (p - plane).abs() < 0.07);
        let mut look = Vec::new();
        if f.open {
            if !there(ground.spot(mid, key.out())) {
                f.open = false;
                f.known = vec![UNKNOWN; f.dabs.len()];
                look.extend(0..f.dabs.len());
            }
        } else {
            f.known.fill(UNKNOWN);
            let n = f.dabs.len();
            let from = f.next;
            let some = (0..n).map(|k| (from + k) % n).filter(|&i| f.dabs[i].volume > 0.0);
            look.extend(some.take(40));
            f.next = look.last().map_or(0, |i| i + 1);
        }
        // Finer cells than texels stand and fall by the texel.
        let step = (side / SIDE as i32).max(1);
        let mut asked: HashMap<(i32, i32), bool> = HashMap::new();
        for i in look {
            if f.dabs[i].volume <= 0.0 {
                continue;
            }
            let (a, b) = (i as i32 % side / step, i as i32 / side / step);
            let holds = *asked.entry((a, b)).or_insert_with(|| {
                let at = |block: i32, v: i32| {
                    f64::from(block) + (f64::from(v) + 0.5) * f64::from(step) / f64::from(side)
                };
                there(ground.spot(key.at(plane, at(key.a, a), at(key.b, b)), key.out()))
            });
            if !holds {
                f.dabs[i] = Dab::default();
                f.filled -= 1;
            }
        }
        let light = ground.light(above);
        // Drying shows in steps far apart.
        let mut stale = (light - f.light).abs() > 0.01 || self.now.wrapping_sub(f.looked) > 100;
        let had = f.filled;
        f.light = light;
        let wet = ground.wet(above);
        let (washed, thinner) = match wet {
            Wet::Dry => (0.0, 1.0),
            // Ten seconds or so of rain; water takes two or three.
            Wet::Rain => (0.15, 0.88),
            Wet::Water => (0.5, 0.5),
        };
        let mut wake = Vec::new();
        for (i, d) in f.dabs.iter_mut().enumerate().filter(|(_, d)| d.volume > 0.0) {
            d.washed += washed;
            d.volume *= thinner;
            let old = self.life > 0 && self.now.wrapping_sub(d.born) >= self.life;
            if old || d.washed >= 1.0 || d.volume < 0.004 {
                *d = Dab::default();
                f.filled -= 1;
            } else if wet == Wet::Rain && key.wall() {
                // Rain on a wall runs down, and takes the blood with it.
                d.volume += 0.35;
                if !d.moves {
                    d.moves = true;
                    wake.push((slot, i));
                }
            }
        }
        stale |= wet != Wet::Dry || f.filled != had;
        f.stale |= stale;
        let bare = f.filled == 0;
        self.moving.extend(wake);
        if bare {
            self.drop_face(slot);
        }
    }

    /// Works out a face's colours anew.
    fn look(&mut self, slot: usize) {
        let (now, life, side) = (self.now, self.life, self.side as usize);
        let Some(f) = self.faces[slot].as_mut() else { return };
        f.stale = false;
        let mut shows: Option<[usize; 4]> = None;
        let mut changed = false;
        f.looked = now;
        let light = f.light;
        let mut last: Option<(Dab, u32)> = None;
        for (i, d) in f.dabs.iter().enumerate() {
            let look = match &last {
                _ if d.volume <= 0.0 => 0,
                // Neighbours are often alike.
                Some((l, look))
                    if l.volume == d.volume && l.born == d.born && l.color == d.color && l.washed == d.washed =>
                {
                    *look
                }
                _ => shade_of(d, light, now.wrapping_sub(d.born), life),
            };
            if d.volume > 0.0 {
                last = Some((*d, look));
            }
            if look >> 24 > 0 {
                let (a, b) = (i % side, i / side);
                let [a0, b0, a1, b1] = shows.unwrap_or([a, b, a, b]);
                shows = Some([a0.min(a), b0.min(b), a1.max(a), b1.max(b)]);
            }
            if f.looks[i] != look {
                f.looks[i] = look;
                f.dirty = true;
                changed = true;
                f.patches = None;
            }
        }
        f.shows = shows;
        if changed {
            self.states += 1;
            f.state = self.states;
        }
    }
    /// A face's colours, and a number that no other colours of any face have had.
    pub fn state(&self, slot: usize) -> (u32, &[u32]) {
        self.faces[slot].as_ref().map_or((0, &[]), |f| (f.state, &f.looks))
    }

    /// The faces to draw, at most `most` of them, the nearest: those that show and that the eye is
    /// in front of.
    pub fn seen(&self, eye: V3, far: f64, most: usize) -> Vec<usize> {
        let mut near: Vec<(f64, usize)> = Vec::new();
        for (slot, f) in self.faces.iter().enumerate() {
            let Some(f) = f else { continue };
            if f.shows.is_none() {
                continue;
            }
            let mid = f.key.at(f.plane, f64::from(f.key.a) + 0.5, f64::from(f.key.b) + 0.5);
            let to = sub(eye, mid);
            let d = len(to);
            if d <= far && dot(to, f.key.out()) > 0.0 {
                near.push((d, slot));
            }
        }
        if near.len() > most {
            near.select_nth_unstable_by(most, |a, b| a.0.total_cmp(&b.0));
            near.truncate(most);
        }
        near.into_iter().map(|n| n.1).collect()
    }
    /// The rectangle around what shows of a face, and where its corners are on it, 0 to 1.
    pub fn sheet(&self, slot: usize) -> Option<([V3; 4], [[f32; 2]; 4])> {
        let f = self.faces.get(slot)?.as_ref()?;
        let [a0, b0, a1, b1] = f.shows?;
        let n = f64::from(self.side);
        let ends = [(a0, b0), (a1 + 1, b0), (a1 + 1, b1 + 1), (a0, b1 + 1)];
        let ends = ends.map(|(a, b)| (a as f64 / n, b as f64 / n));
        // Off the face by a hair, so that it isn't drawn into it.
        let plane = f.plane + if f.key.up { 0.0035 } else { -0.0035 };
        let at = |(a, b): (f64, f64)| f.key.at(plane, f64::from(f.key.a) + a, f64::from(f.key.b) + b);
        Some((ends.map(at), ends.map(|(a, b)| [a as f32, b as f32])))
    }
    /// Whether a face's colours were taken before.
    pub fn taken(&self, slot: usize) -> bool {
        self.faces[slot].as_ref().is_some_and(|f| f.taken)
    }
    /// A face's colours, if they changed since they were last taken with success.
    pub fn changed(&self, slot: usize) -> Option<&[u32]> {
        let f = self.faces.get(slot)?.as_ref()?;
        f.dirty.then_some(&f.looks)
    }
    pub fn took(&mut self, slot: usize) {
        if let Some(f) = &mut self.faces[slot] {
            (f.dirty, f.taken) = (false, true);
        }
    }
    /// All faces have to be taken again.
    pub fn untake(&mut self) {
        for f in self.faces.iter_mut().flatten() {
            (f.dirty, f.taken) = (true, false);
        }
    }

    /// A face as rectangles of one colour, for where it can't be drawn whole.
    pub fn patches(&mut self, slot: usize) -> &[([V3; 4], u32)] {
        let side = self.side as usize;
        let Some(f) = self.faces.get_mut(slot).and_then(Option::as_mut) else {
            return &[];
        };
        if f.patches.is_none() {
            let plane = f.plane + if f.key.up { 0.0035 } else { -0.0035 };
            let at = |a: usize, b: usize| {
                let on = |block: i32, v: usize| f64::from(block) + v as f64 / side as f64;
                f.key.at(plane, on(f.key.a, a), on(f.key.b, b))
            };
            let mut out: Vec<([usize; 4], u32)> = Vec::new();
            let mut above: Vec<usize> = Vec::new();
            for b in 0..side {
                let mut row = Vec::new();
                let mut a = 0;
                while a < side {
                    let look = f.looks[b * side + a];
                    let end = (a..side).find(|&x| f.looks[b * side + x] != look).unwrap_or(side);
                    if look >> 24 > 0 {
                        // The row before may only have to be made longer.
                        let same = above.iter().copied().find(|&p| {
                            let ([a0, _, a1, _], l) = out[p];
                            (a0, a1, l) == (a, end, look)
                        });
                        let p = same.unwrap_or_else(|| {
                            out.push(([a, b, end, b], look));
                            out.len() - 1
                        });
                        out[p].0[3] = b + 1;
                        row.push(p);
                    }
                    a = end;
                }
                above = row;
            }
            let corners = |[a0, b0, a1, b1]: [usize; 4]| [at(a0, b0), at(a1, b0), at(a1, b1), at(a0, b1)];
            f.patches = Some(out.into_iter().map(|(r, look)| (corners(r), look)).collect());
        }
        f.patches.as_deref().unwrap_or(&[])
    }
}

/// The cell blood flows from.
struct Source {
    slot: usize,
    i: usize,
    c: Cell,
    d: Dab,
    plane: f64,
    light: f32,
    /// No more drops may fall.
    full: bool,
}

/// A cell's colour: thin blood shows what is under it, old blood is brown. In few steps, so that
/// cells beside each other share one and small changes change nothing.
fn shade_of(d: &Dab, light: f32, age: u32, life: u32) -> u32 {
    let step = |v: f32, n: f32| (v.clamp(0.0, 1.0) * n).round() / n;
    let thick = step(0.45 + d.volume * 0.75, 6.0);
    let left = if life == 0 {
        1.0
    } else {
        life.saturating_sub(age).min(FADE) as f32 / FADE as f32
    };
    let alpha = 240.0 * thick * step(left, 8.0) * step(1.0 - d.washed, 8.0);
    let dry = step(age as f32 / DRY as f32, 6.0);
    let [r, g, b] = [16, 8, 0].map(|s| (d.color >> s & 255) as f32);
    // Red goes first; the other colours only darken.
    let grey = (r + g + b) / 3.0;
    let dried = [r, g, b].map(|c| c * (1.0 - 0.62 * dry) + grey * 0.12 * dry);
    let light = step(light, 12.0);
    let rgb = dried
        .into_iter()
        .fold(0, |n, c| n << 8 | (c * light).clamp(0.0, 255.0) as u32);
    (alpha as u32) << 24 | rgb
}

/// A cell as the tests see it.
#[cfg(test)]
pub type Seen = (u8, bool, f64, i32, i32, f32);
#[cfg(test)]
impl Films {
    pub fn count(&self) -> usize {
        self.index.len()
    }
    /// Every cell with blood: the face's axis and side, its plane, the cell, and its depth.
    pub fn all(&self) -> Vec<Seen> {
        let faces = self.faces.iter().flatten();
        let cells = faces.flat_map(|f| {
            let dabs = f.dabs.iter().enumerate().filter(|(_, d)| d.volume > 0.0);
            dabs.map(|(i, d)| {
                let c = self.cell_of(f.key, i).0;
                (c.axis, c.up, f.plane, c.a, c.b, d.volume)
            })
        });
        cells.collect()
    }
    pub fn volume(&self) -> f64 {
        let late: f64 = self.late.iter().map(|l| f64::from(l.2)).sum();
        (self.all().iter().map(|c| f64::from(c.5)).sum::<f64>() + late) * self.area()
    }
    pub fn moving(&self) -> usize {
        self.moving.len()
    }
    pub fn slots(&self) -> Vec<usize> {
        self.index.values().copied().collect()
    }
    /// The counts kept beside the cells are right.
    pub fn sound(&self) -> bool {
        self.index.len() == self.faces.iter().flatten().count()
            && self.faces.iter().flatten().all(|f| {
                f.filled == f.dabs.iter().filter(|d| d.volume > 0.0).count() && f.filled > 0
            })
    }
}
