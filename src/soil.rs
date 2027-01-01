//! Blood on a body: on skin and clothes, in spots of a texel, and on what a hand holds.
//!
//! It lies on the faces of the body's boxes, so it goes with every move. What a wound takes away
//! takes its blood along, water washes it off, and it stays on the body when its owner dies.
use crate::math::{Quat, Rng, V3, add, cross, mul, norm_or, sub};
use crate::model::Role;
use crate::voxel::{Bits, Layout};
use mod_api::{ModelPart, ModelPolygon, ModelVertex, PartPose};
use std::collections::HashMap;

/// The most spots one body has on it.
const MOST: usize = 700;
/// How far over the skin they lie, in texels: past a sleeve, past hair or a hat, and past armour
/// where some is worn.
const OVER: f64 = 0.28;
const OVER_HEAD: f64 = 0.54;
const OVER_ARMOUR: f64 = 1.06;
/// Ticks until it is dry, and darker.
const DRIES: u32 = 900;

/// A texel of a side of a part's first box. Sides are counted as two times the axis, and one
/// more for the high one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Spot {
    part: u8,
    side: u8,
    at: [u8; 2],
}
#[derive(Clone, Copy, Debug)]
struct Dab {
    color: u32,
    born: u32,
}
#[derive(Clone, Debug, Default)]
pub struct Soil {
    spots: HashMap<Spot, Dab>,
    /// By part: a colour, and what is drawn in it.
    pub ready: Vec<Vec<(u32, ModelPart)>>,
    /// What is drawn is no longer what there is.
    pub stale: bool,
    drawn_at: u32,
}

/// A side's own two axes.
fn plane(axis: usize) -> [usize; 2] {
    [[1, 2], [0, 2], [0, 1]][axis]
}

impl Soil {
    pub fn clean(&self) -> bool {
        self.spots.is_empty()
    }
    #[cfg(test)]
    fn count(&self) -> usize {
        self.spots.len()
    }
    /// Blood meets part `part` at `at`, in its own frame: a splash `wide` texels across, which
    /// runs down a little.
    #[allow(clippy::too_many_arguments)]
    pub fn hit(&mut self, layout: &Layout, part: usize, at: V3, wide: f64, color: u32, now: u32, rng: &mut Rng) {
        let Some(p) = layout.parts.get(part) else { return };
        let def = &p.grids[0].def;
        let (min, size) = (def.min.map(f64::from), def.size.map(f64::from));
        // The side it is nearest to.
        let off = |side: usize| {
            let a = side / 2;
            let end = if side % 2 == 1 { min[a] + size[a] } else { min[a] };
            (at[a] - end).abs()
        };
        let side = (0..6).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(0);
        let [s, t] = plane(side / 2);
        let (x, y) = (at[s] - min[s], at[t] - min[t]);
        let r = wide * 0.5;
        let reach = (r + 1.0).ceil() as i32;
        let mut wet = Vec::new();
        for j in -reach..=reach {
            for i in -reach..=reach {
                let (cx, cy) = (x.floor() + f64::from(i) + 0.5, y.floor() + f64::from(j) + 0.5);
                let far = (cx - x).hypot(cy - y);
                // Full in the middle, broken at the edge, with a speck beside it here and there.
                let most = r * (0.55 + 0.6 * rng.unit());
                if i == 0 && j == 0 || far < most || far < r + 1.0 && rng.unit() < 0.07 {
                    wet.push([cx, cy]);
                }
            }
        }
        // Down is high y for the model, whichever way the part is turned.
        let down = p.def.rest().q.unrotate([0.0, 1.0, 0.0]);
        let along = if down[s].abs() > down[t].abs() { (down[s].signum(), 0.0) } else { (0.0, down[t].signum()) };
        if down[s].abs().max(down[t].abs()) > 0.7 {
            for from in wet.clone() {
                if rng.unit() < 0.3 {
                    let long = (rng.unit() * rng.unit() * wide * 3.0) as i32;
                    wet.extend((1..=long).map(|k| [from[0] + along.0 * f64::from(k), from[1] + along.1 * f64::from(k)]));
                }
            }
        }
        for [cx, cy] in wet {
            if cx < 0.0 || cy < 0.0 || cx >= size[s] || cy >= size[t] {
                continue;
            }
            let spot = Spot { part: part as u8, side: side as u8, at: [cx as u8, cy as u8] };
            if self.spots.len() < MOST || self.spots.contains_key(&spot) {
                // No two drops are of one shade.
                let color = crate::blood::shade(color, [0.82, 0.92, 1.0][(rng.unit() * 3.0) as usize % 3]);
                self.spots.insert(spot, Dab { color, born: now });
                self.stale = true;
            }
        }
    }
    /// What it walks through clings to the ends of its legs.
    pub fn wade(&mut self, layout: &Layout, share: f64, color: u32, now: u32, rng: &mut Rng) {
        for (i, p) in layout.parts.iter().enumerate() {
            if !matches!(p.def.role, Role::Leg(_)) || rng.unit() > share {
                continue;
            }
            let def = &p.grids[0].def;
            let end = p.slice_edge(p.slices(), layout.vs);
            let mut at: V3 = std::array::from_fn(|a| f64::from(def.min[a]) + f64::from(def.size[a]) * rng.unit());
            at[p.axis] = end + (p.slice_edge(0, layout.vs) - end).signum() * rng.unit() * 2.5;
            // On one of its upright sides.
            let a = (p.axis + 1 + (rng.unit() * 2.0) as usize) % 3;
            at[a] = f64::from(def.min[a]) + if rng.unit() < 0.5 { 0.0 } else { f64::from(def.size[a]) };
            self.hit(layout, i, at, 1.6, color, now, rng);
        }
    }
    /// Takes about this share of it away.
    pub fn wash(&mut self, share: f64, rng: &mut Rng) {
        let had = self.spots.len();
        self.spots.retain(|_, _| rng.unit() >= share);
        self.stale |= self.spots.len() != had;
    }
    /// Forgets what is older than `life` ticks, bit by bit.
    pub fn fade(&mut self, now: u32, life: u32, rng: &mut Rng) {
        let had = self.spots.len();
        self.spots.retain(|_, d| now.wrapping_sub(d.born) < life || rng.unit() > 0.1);
        self.stale |= self.spots.len() != had || now.wrapping_sub(self.drawn_at) > DRIES / 2;
    }

    /// Makes what is drawn. `worn` tells for which parts armour is over the skin.
    pub fn draw_anew(&mut self, layout: &Layout, worn: impl Fn(Role) -> bool, gone: &[Option<&Bits>], now: u32) {
        (self.stale, self.drawn_at) = (false, now);
        self.ready = (0..layout.parts.len())
            .map(|i| {
                let over = if worn(layout.parts[i].def.role) { OVER_ARMOUR } else { 0.0 };
                self.film(layout, i, over, |v| gone.get(i).copied().flatten().is_none_or(|g| !g.get(v)), now)
            })
            .collect();
    }
    /// What is drawn of it on the voxels of part `part` that `there` tells are there.
    pub fn film(&self, layout: &Layout, part: usize, over: f64, there: impl Fn(usize) -> bool, now: u32) -> Vec<(u32, ModelPart)> {
        let p = &layout.parts[part];
        let g = &p.grids[0];
        let (min, size) = (g.def.min.map(f64::from), g.def.size.map(usize::from));
        let skin = if p.def.role == Role::Head { OVER_HEAD } else { OVER };
        let over = over.max(skin);
        let mut out: Vec<(u32, Vec<ModelPolygon>)> = Vec::new();
        for side in 0..6_u8 {
            let (axis, high) = (usize::from(side / 2), side % 2 == 1);
            let [s, t] = plane(axis);
            let mut mask: Vec<Option<u32>> = vec![None; size[s] * size[t]];
            let mut any = false;
            for (spot, dab) in self.spots.iter().filter(|(k, _)| usize::from(k.part) == part && k.side == side) {
                let [x, y] = spot.at.map(usize::from);
                // The voxel under its middle.
                let c = std::array::from_fn(|a| {
                    let n = g.n[a];
                    match a {
                        _ if a == axis && high => n - 1,
                        _ if a == axis => 0,
                        _ => {
                            let at = if a == s { x } else { y };
                            ((at * 2 + 1) * n / (size[a] * 2)).min(n - 1)
                        }
                    }
                });
                if x < size[s] && y < size[t] && there(g.index(c)) {
                    let dry = now.wrapping_sub(dab.born) > DRIES;
                    mask[x + y * size[s]] = Some(if dry { crate::blood::shade(dab.color, 0.62) } else { dab.color });
                    any = true;
                }
            }
            if !any {
                continue;
            }
            let at = if high { min[axis] + size[axis] as f64 + over } else { min[axis] - over };
            // Spread as the cloth over the skin is, so that the edges meet.
            let spread = |a: usize, v: usize| {
                let share = v as f64 / size[a] as f64;
                min[a] - over + share * (size[a] as f64 + 2.0 * over)
            };
            crate::mesh::merge(&mut mask, 16, size[s], size[t], |lo, hi, color| {
                let point = |x: usize, y: usize| {
                    let mut v = [0.0; 3];
                    (v[axis], v[s], v[t]) = (at, spread(s, x), spread(t, y));
                    v
                };
                let mut c = [point(lo[0], lo[1]), point(lo[0], hi[1]), point(hi[0], hi[1]), point(hi[0], lo[1])];
                let out_way = if high { 1.0 } else { -1.0 };
                if cross(sub(c[1], c[0]), sub(c[2], c[1]))[axis] * out_way < 0.0 {
                    c.reverse();
                }
                let n = norm_or(cross(sub(c[1], c[0]), sub(c[2], c[1])), [0.0, 1.0, 0.0]).map(|v| v as f32);
                let uv = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
                let corner = |i: usize| ModelVertex::new(c[i].map(|v| v as f32), uv[i][0], uv[i][1]);
                let face = ModelPolygon::new(std::array::from_fn(corner), n);
                match out.iter_mut().find(|o| o.0 == color) {
                    Some(o) => o.1.push(face),
                    None => out.push((color, vec![face])),
                }
            });
        }
        out.into_iter().map(|(c, f)| (c, ModelPart::new(f, Vec::new(), PartPose::ZERO))).collect()
    }
}

/// What is on a thing in the hand, 0 to 1, and its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grime {
    pub much: f64,
    pub color: u32,
}
impl Grime {
    pub fn add(&mut self, share: f64, color: u32) {
        self.much = (self.much + share).min(1.0);
        self.color = color;
    }
    /// What the thing's own colours are multiplied by.
    pub fn tint(self) -> u32 {
        // A third of the light at most is lost to blood, so that the thing is still itself.
        let by = (self.much * 0.62) as f32;
        [16, 8, 0].into_iter().fold(0, |out, s| {
            let c = (self.color >> s & 255) as f32 * 1.35 + 24.0;
            let v = 255.0 + (c.min(255.0) - 255.0) * by;
            out | (v.clamp(0.0, 255.0) as u32) << s
        })
    }
}

/// The game's own way of holding a thing before the eye and swinging it: where it is, and how it
/// is turned. `down` is how far it is lowered, `swing` how far the swing has come, both 0 to 1.
pub fn held(left: bool, down: f64, swing: f64) -> (V3, Quat) {
    use std::f64::consts::{PI, TAU};
    let side = if left { -1.0 } else { 1.0 };
    let root = swing.sqrt();
    let place = [
        side * (0.56 - 0.4 * (root * PI).sin()),
        -0.52 - down * 0.6 + 0.2 * (root * TAU).sin(),
        -0.72 - 0.2 * (swing * PI).sin(),
    ];
    let turn = |axis: V3, degrees: f64| Quat::axis_angle(axis, degrees.to_radians());
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let q = turn(y, side * (45.0 - 20.0 * (swing * swing * PI).sin()))
        .then_local(turn(z, side * -20.0 * (root * PI).sin()))
        .then_local(turn(x, -80.0 * (root * PI).sin()))
        .then_local(turn(y, side * -45.0));
    (place, q)
}
/// Whether the game holds and swings a thing of this name in its plain way, and blood shows on it.
pub fn is_tool(id: &str) -> bool {
    let name = id.rsplit(':').next().unwrap_or(id);
    ["_sword", "_axe", "_pickaxe", "_shovel", "_hoe", "knife", "dagger"].iter().any(|t| name.ends_with(t))
        || matches!(name, "mace" | "stick" | "bone" | "blaze_rod")
}

/// Where a ray from `from` comes to lie on a body at rest: the part, and the place in its frame.
pub fn meets(layout: &Layout, whole: &crate::voxel::BodyState, from: V3, dir: V3) -> Option<(usize, V3)> {
    let (part, at) = crate::carve::trace(layout, whole, from, dir)?;
    // A hair back, onto the surface.
    let at = add(at, mul(dir, -0.05));
    Some((part, layout.parts[part].def.rest().unapply(at)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SPECIES, species_index};
    use crate::voxel::BodyState;

    fn zombie() -> &'static Layout {
        Layout::of(species_index("minecraft:zombie").unwrap(), 1)
    }
    fn faces(s: &Soil, l: &Layout, part: usize) -> Vec<ModelPolygon> {
        s.film(l, part, 0.0, |_| true, 0).into_iter().flat_map(|(_, m)| m.polygons).collect()
    }
    #[test]
    fn a_splash_lies_where_it_hit_and_runs_down() {
        let l = zombie();
        let (mut s, mut rng) = (Soil::default(), Rng(5));
        // On the chest, which faces low z.
        for _ in 0..6 {
            s.hit(l, 0, [0.0, 3.0, -2.0], 3.0, 0x8A_0303, 0, &mut rng);
        }
        assert!((8..90).contains(&s.count()), "{}", s.count());
        let f = faces(&s, l, 0);
        assert!(f.iter().all(|f| f.normal[2] < -0.9 && f.vertices.iter().all(|v| (v.pos[2] + 2.28).abs() < 1e-4)));
        let ys: Vec<f32> = f.iter().flat_map(|f| f.vertices).map(|v| v.pos[1]).collect();
        let (low, high) = ys.iter().fold((9.0_f32, -9.0_f32), |(l, h), y| (l.min(*y), h.max(*y)));
        assert!(high - 3.0 > 3.0 - low, "{low} {high}");
        assert!(faces(&s, l, 1).is_empty());
    }
    #[test]
    fn faces_look_out_on_every_side_of_every_body() {
        for (i, sp) in SPECIES.iter().enumerate() {
            let l = Layout::of(i, 1);
            let (mut s, mut rng) = (Soil::default(), Rng(1));
            for (pi, p) in l.parts.iter().enumerate() {
                let d = &p.grids[0].def;
                let mid: V3 = std::array::from_fn(|a| f64::from(d.min[a]) + f64::from(d.size[a]) * 0.5);
                for side in 0..6 {
                    let mut at = mid;
                    at[side / 2] = f64::from(d.min[side / 2]) + if side % 2 == 1 { f64::from(d.size[side / 2]) } else { 0.0 };
                    s.hit(l, pi, at, 2.0, 1, 0, &mut rng);
                }
                let f = faces(&s, l, pi);
                let ways: std::collections::HashSet<[i8; 3]> = f.iter().map(|f| f.normal.map(|v| v.round() as i8)).collect();
                assert!(ways.len() >= 5 || d.size.iter().any(|n| *n < 3), "{} {}: {ways:?}", sp.kind, p.def.name);
                for f in f {
                    let out: f64 = (0..3).map(|a| (f64::from(f.vertices[0].pos[a]) - mid[a]) * f64::from(f.normal[a])).sum();
                    assert!(out > 0.0);
                }
            }
        }
    }
    #[test]
    fn what_is_cut_away_takes_its_blood_and_water_takes_the_rest() {
        let l = zombie();
        let (mut s, mut rng) = (Soil::default(), Rng(2));
        s.hit(l, 2, [-1.0, 8.0, -2.0], 3.0, 9, 0, &mut rng);
        s.hit(l, 2, [-1.0, 0.0, -2.0], 3.0, 9, 0, &mut rng);
        let all = faces(&s, l, 2).len();
        let p = &l.parts[2];
        let half: usize = s.film(l, 2, 0.0, |v| p.slice(v) < 6, 0).iter().map(|f| f.1.polygons.len()).sum();
        assert!(half > 0 && half < all, "{half} {all}");
        for _ in 0..30 {
            s.wash(0.3, &mut rng);
        }
        assert!(s.clean() && s.stale);
    }
    #[test]
    fn it_finds_who_stands_in_its_way_and_dries() {
        let l = zombie();
        let whole = BodyState::whole(l);
        // From ahead at the height of the chest.
        let (part, at) = meets(l, &whole, [0.0, 4.0, -40.0], [0.0, 0.0, 1.0]).unwrap();
        assert!(part == 0 && (at[2] + 2.0).abs() < 0.2, "{part} {at:?}");
        assert!(meets(l, &whole, [30.0, 4.0, -40.0], [0.0, 0.0, 1.0]).is_none());
        let (mut s, mut rng) = (Soil::default(), Rng(2));
        s.hit(l, 0, at, 2.0, 0x8A_0303, 0, &mut rng);
        let red = |now| s.film(l, 0, 0.0, |_| true, now).iter().map(|c| c.0 >> 16).max().unwrap();
        assert!(red(0) > red(2000));
        s.wade(l, 1.0, 1, 0, &mut rng);
        assert!(!faces(&s, l, 4).is_empty() && faces(&s, l, 4).iter().flat_map(|f| f.vertices).all(|v| v.pos[1] > 7.0));
        for _ in 0..200 {
            s.fade(5000, 4000, &mut rng);
        }
        assert!(s.clean());
    }
    #[test]
    fn a_bloody_blade_is_still_a_blade() {
        let mut g = Grime::default();
        assert_eq!(g.tint(), 0xFF_FFFF);
        g.add(5.0, 0x8A_0303);
        let [r, gr, b] = [16, 8, 0].map(|s| g.tint() >> s & 255);
        assert!(r > 200 && gr > 90 && gr < 140 && gr == b, "{r} {gr} {b}");
        assert!(is_tool("minecraft:iron_sword") && is_tool("minecraft:mace") && !is_tool("minecraft:bow"));
        assert!(!is_tool("tacz:modern_kinetic_gun"));
    }
    #[test]
    fn a_thing_at_rest_is_held_to_the_right() {
        let (p, q) = held(false, 0.0, 0.0);
        assert!(crate::math::len(sub(p, [0.56, -0.52, -0.72])) < 1e-9 && crate::math::len(q.to_vec()) < 1e-6);
        let (a, b) = (held(false, 0.2, 0.3), held(true, 0.2, 0.3));
        assert!((a.0[0] + b.0[0]).abs() < 1e-9 && a.0[1] == b.0[1]);
        assert!(crate::math::len(a.1.to_vec()) > 0.5);
    }
}
