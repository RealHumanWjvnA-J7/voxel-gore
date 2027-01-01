//! Turns the voxels a piece keeps into as few textured quads as hold its look.
//!
//! What was the outside keeps the creature's own texture, by the corners of the model the game
//! itself baked. What a wound opened shows what it is made of.
use crate::math::{V3, add, cross, dot, sub};
use crate::model::{BodyDef, Tissue};
use crate::rig::Cube;
use crate::voxel::{Bits, Grid, Layout, Mat, Organ, halves};
use mod_api::ModelPart;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// The creature's texture.
    Skin,
    Flesh,
    Bone,
    Organ,
    Brain,
    Heart,
    Lung,
    Liver,
    Gut,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    /// Top left, bottom left, bottom right, top right seen from outside; texels, in the part's
    /// frame.
    pub corners: [V3; 4],
    /// `u0, v0, u1, v1`, 16 across the texture.
    pub uv: [f32; 4],
    pub paint: Paint,
    pub hurt: bool,
}

/// A face's texture: `at + a * s + b * t`, with `s` and `t` 0 to 1 along the face's two axes.
#[derive(Clone, Copy, Debug)]
struct Face {
    at: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
}
/// A box as the model has it that is really drawn.
#[derive(Clone, Copy, Debug)]
pub struct BoxSkin {
    min: V3,
    max: V3,
    faces: [Option<Face>; 6],
}
/// The textures of a species' boxes, by part and box.
#[derive(Clone, Debug)]
pub struct Skin(Vec<Vec<Option<BoxSkin>>>);
impl Skin {
    pub fn new(parts: Vec<Vec<Option<BoxSkin>>>) -> Self {
        Self(parts)
    }
    /// The boxes of part `i`.
    pub fn of(&self, i: usize) -> Vec<Option<BoxSkin>> {
        self.0.get(i).cloned().unwrap_or_default()
    }
}
impl BoxSkin {
    /// The box as `into` sees it. Sides that aren't there stay untextured.
    pub fn of(cube: &Cube, into: impl Fn(V3) -> V3) -> Option<Self> {
        let (min, max) = cube.span(&into);
        let mut skin = Self { min, max, faces: [None; 6] };
        for s in &cube.sides {
            let at = s.at.map(&into);
            let n = cross(sub(at[1], at[0]), sub(at[2], at[1]));
            let axis = (0..3).max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))?;
            let [x, y] = plane(axis);
            let corner = |high_x: bool, high_y: bool| {
                let mid = |a: usize| (min[a] + max[a]) * 0.5;
                let found = at.iter().position(|v| (v[x] > mid(x)) == high_x && (v[y] > mid(y)) == high_y)?;
                Some(s.uv[found].map(|t| f64::from(t) * 16.0))
            };
            if let (Some(at), Some(a), Some(b)) = (corner(false, false), corner(true, false), corner(false, true)) {
                skin.faces[axis * 2 + usize::from(n[axis] > 0.0)] =
                    Some(Face { at, a: [a[0] - at[0], a[1] - at[1]], b: [b[0] - at[0], b[1] - at[1]] });
            }
        }
        Some(skin)
    }
    /// With the sides it lacks from another.
    pub fn filled(mut self, other: impl FnOnce() -> Option<Self>) -> Self {
        if self.faces.iter().any(Option::is_none)
            && let Some(other) = other()
        {
            for (own, other) in self.faces.iter_mut().zip(other.faces) {
                *own = own.or(other);
            }
        }
        self
    }
}

/// A face's own two axes.
fn plane(axis: usize) -> [usize; 2] {
    match axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    }
}

/// Matches a body to the model the client baked. None when a part is missing, stands elsewhere
/// or has another shape: the creature is then drawn by the game alone. A box may be a texel off,
/// which fits the wide player's arms to a slim one's.
pub fn skin_of(tree: &ModelPart, body: &BodyDef) -> Option<Skin> {
    let mut parts = Vec::new();
    for def in body.parts {
        let (part, at) = find(tree, def.name, [0.0; 3])?;
        let far = (0..3).any(|a| (at[a] - def.pivot[a]).abs() > 1.05);
        let (is, [y, z]) = (part.initial_pose(), def.yz_rot);
        let turned = [is.x_rot - def.x_rot, is.y_rot - y, is.z_rot - z];
        if far || turned.iter().any(|d| d.abs() > 0.1) {
            return None;
        }
        let mut boxes = Vec::new();
        for (i, b) in def.boxes.iter().enumerate() {
            let min = b.min.map(f64::from);
            let max = std::array::from_fn(|a| min[a] + f64::from(b.size[a]));
            let own = closest(part, [0.0; 3], min, max, if i == 0 { 1.05 } else { 0.05 });
            if i == 0 {
                boxes.push(Some(own?));
                continue;
            }
            // A villager's nose is a part of its own on the head.
            boxes.push(own.or_else(|| {
                part.children().find_map(|(_, c)| {
                    let p = c.initial_pose();
                    let by = [p.x, p.y, p.z].map(f64::from);
                    closest(c, by, min, max, 0.05)
                })
            }));
        }
        parts.push(boxes);
    }
    Some(Skin(parts))
}

/// The textures for a body whose boxes are only near the model's: each takes the box of its part
/// nearest it in size, and stretches that one's texture over its own shape.
pub fn skin_near(tree: &ModelPart, body: &BodyDef) -> Skin {
    fn boxes<'a>(part: &'a ModelPart, out: &mut Vec<&'a [mod_api::ModelPolygon; 6]>) {
        out.extend(part.polygons.as_chunks::<6>().0);
        part.children().for_each(|(_, c)| boxes(c, out));
    }
    fn like<'a>(tree: &'a ModelPart, words: &[&str], side: &str) -> Option<&'a ModelPart> {
        tree.children().find_map(|(n, c)| {
            let fits = words.iter().any(|w| n.contains(w)) && n.contains(side);
            fits.then_some(c).or_else(|| like(c, words, side))
        })
    }
    let part = |def: &crate::model::PartDef| {
        use crate::model::Role;
        let (words, side): (&[&str], _) = match def.role {
            Role::Head => (&["head"], ""),
            Role::Torso => (&["body", "bone"], ""),
            Role::Arm(right) => (&["arm"], if right { "right" } else { "left" }),
            Role::Leg(right) => (
                &["leg", "foot", "haunch"],
                if right { "right" } else { "left" },
            ),
            Role::Extra => (&["tail"], ""),
        };
        let own = find(tree, def.name, [0.0; 3]).map(|f| f.0);
        let mut all = Vec::new();
        if let Some(part) = own.or_else(|| like(tree, words, side)) {
            boxes(part, &mut all);
        }
        let skins: Vec<BoxSkin> = all.iter().filter_map(|b| box_skin(b, [0.0; 3])).collect();
        def.boxes
            .iter()
            .map(|b| {
                let size = |s: &BoxSkin, a: usize| s.max[a] - s.min[a];
                let off = |s: &BoxSkin| -> f64 {
                    (0..3)
                        .map(|a| (size(s, a) - f64::from(b.size[a])).abs())
                        .sum()
                };
                let near = skins.iter().min_by(|x, y| off(x).total_cmp(&off(y)))?;
                let min = b.min.map(f64::from);
                Some(BoxSkin {
                    min,
                    max: std::array::from_fn(|a| min[a] + f64::from(b.size[a])),
                    faces: near.faces,
                })
            })
            .collect()
    };
    Skin(body.parts.iter().map(part).collect())
}

fn find<'a>(tree: &'a ModelPart, name: &str, at: [f32; 3]) -> Option<(&'a ModelPart, [f32; 3])> {
    for (n, c) in tree.children() {
        let p = c.initial_pose();
        let here = [at[0] + p.x, at[1] + p.y, at[2] + p.z];
        if n == name {
            return Some((c, here));
        }
        // Below a turned part the sum would not be the place.
        if (p.x_rot, p.y_rot, p.z_rot) == (0.0, 0.0, 0.0)
            && let Some(found) = find(c, name, here)
        {
            return Some(found);
        }
    }
    None
}

/// The box of `part` nearest the wanted one, if every side is within `slack`.
fn closest(part: &ModelPart, by: V3, min: V3, max: V3, slack: f64) -> Option<BoxSkin> {
    part.polygons
        .as_chunks::<6>()
        .0
        .iter()
        .filter_map(|faces| {
            let skin = box_skin(faces, by)?;
            let off = (0..3)
                .map(|a| {
                    let (low, high) = (skin.min[a] - min[a], skin.max[a] - max[a]);
                    low.abs().max(high.abs())
                })
                .fold(0.0, f64::max);
            Some((off, skin))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(off, _)| *off <= slack)
        .map(|(_, skin)| skin)
}
/// Where a baked box, its six faces, is and how it is textured.
fn box_skin(faces: &[mod_api::ModelPolygon; 6], by: V3) -> Option<BoxSkin> {
    let mut skin = BoxSkin {
        min: [f64::INFINITY; 3],
        max: [f64::NEG_INFINITY; 3],
        faces: [None; 6],
    };
    for v in faces.iter().flat_map(|f| &f.vertices) {
        let at = add(v.pos.map(f64::from), by);
        for (a, at) in at.into_iter().enumerate() {
            skin.min[a] = skin.min[a].min(at);
            skin.max[a] = skin.max[a].max(at);
        }
    }
    for f in faces {
        let axis = (0..3).max_by(|&a, &b| f.normal[a].abs().total_cmp(&f.normal[b].abs()))?;
        let [s, t] = plane(axis);
        // The texture at the face's corner with these ends of its two axes.
        let corner = |high_s: bool, high_t: bool| {
            f.vertices.iter().find_map(|v| {
                let on = |a: usize, high: bool| {
                    let end = if high { skin.max[a] } else { skin.min[a] };
                    (f64::from(v.pos[a]) + by[a] - end).abs() < 0.01
                };
                (on(s, high_s) && on(t, high_t))
                    .then(|| [f64::from(v.u) * 16.0, f64::from(v.v) * 16.0])
            })
        };
        let at = corner(false, false)?;
        let (a, b) = (corner(true, false)?, corner(false, true)?);
        skin.faces[axis * 2 + usize::from(f.normal[axis] > 0.0)] = Some(Face {
            at,
            a: [a[0] - at[0], a[1] - at[1]],
            b: [b[0] - at[0], b[1] - at[1]],
        });
    }
    Some(skin)
}

/// What an organ is painted as. A body without organs of its own has one mass of them.
fn organ(layout: &Layout, part: usize, g: &Grid, c: [usize; 3]) -> Paint {
    if !matches!(layout.tissue, Tissue::Flesh | Tissue::Rotten) {
        return Paint::Organ;
    }
    match crate::voxel::organ(layout.parts[part].def.role, g, c) {
        Organ::Brain => Paint::Brain,
        Organ::Heart => Paint::Heart,
        Organ::Lung => Paint::Lung,
        Organ::Liver => Paint::Liver,
        Organ::Gut => Paint::Gut,
        Organ::Other => Paint::Organ,
    }
}

/// The quads around the voxels `keep` of part `part`.
pub fn build(
    layout: &Layout,
    part: usize,
    keep: &Bits,
    hurt: &Bits,
    skin: Option<&Skin>,
    out: &mut Vec<Quad>,
) {
    // A texture is 16 texels long.
    let most = 32 / halves(layout.vs).min(2);
    let p = &layout.parts[part];
    let mut mask: Vec<Option<(Paint, bool)>> = Vec::new();
    for (gi, g) in p.grids.iter().enumerate() {
        let fit = skin.and_then(|s| s.0[part][gi].as_ref());
        for f in 0..6 {
            let (axis, up) = (f / 2, f % 2 == 1);
            let [s, t] = plane(axis);
            let (ns, nt) = (g.n[s], g.n[t]);
            for layer in 0..g.n[axis] {
                mask.clear();
                mask.resize(ns * nt, None);
                let edge = layer == if up { g.n[axis] - 1 } else { 0 };
                let mut any = false;
                for j in 0..nt {
                    for i in 0..ns {
                        let mut c = [0; 3];
                        (c[axis], c[s], c[t]) = (layer, i, j);
                        let v = g.index(c);
                        if !keep.get(v) {
                            continue;
                        }
                        if !edge {
                            let mut o = c;
                            o[axis] = if up { layer + 1 } else { layer - 1 };
                            if keep.get(g.index(o)) {
                                continue;
                            }
                        }
                        let paint = match p.mats[v] {
                            Mat::Skin if edge => Paint::Skin,
                            // Skin is one texel deep: from inside it is flesh. A skeleton has
                            // only bone.
                            Mat::Skin if layout.tissue.solid() => Paint::Bone,
                            Mat::Skin | Mat::Flesh => Paint::Flesh,
                            Mat::Bone => Paint::Bone,
                            Mat::Organ => organ(layout, part, g, c),
                        };
                        mask[i + j * ns] = Some((paint, hurt.get(v)));
                        any = true;
                    }
                }
                if any {
                    let plane_at = if up { layer + 1 } else { layer };
                    merge(&mut mask, most, ns, nt, |lo, hi, (paint, hurt)| {
                        let face = fit.and_then(|b| b.faces[f]);
                        // Without a place on the skin's sheet it would show all of that at once.
                        let paint = if paint == Paint::Skin && face.is_none() && skin.is_some() { Paint::Flesh } else { paint };
                        out.push(quad(
                            layout, g, fit, axis, up, plane_at, lo, hi, paint, hurt, face,
                        ));
                    });
                }
            }
        }
    }
}

/// The wounds of a part drawn over the game's own model, for a model a resource pack reshaped: its
/// eyes or jaw may be parts of their own, which hiding the part would take away. What is gone from
/// the surface shows as what lies behind it, darker the deeper the hole.
pub fn painted(
    layout: &Layout,
    part: usize,
    gone: &Bits,
    hurt: &Bits,
    skin: Option<&Skin>,
    out: &mut Vec<Quad>,
) {
    // A texture is 16 texels long.
    let most = 32 / halves(layout.vs).min(2);
    let p = &layout.parts[part];
    let g = &p.grids[0];
    let fit = skin.and_then(|s| s.0[part][0].as_ref());
    let mut mask: Vec<Option<(Paint, bool)>> = Vec::new();
    for f in 0..6 {
        let (axis, up) = (f / 2, f % 2 == 1);
        let [s, t] = plane(axis);
        let (ns, nt) = (g.n[s], g.n[t]);
        mask.clear();
        mask.resize(ns * nt, None);
        for j in 0..nt {
            for i in 0..ns {
                let at = |deep: usize| {
                    let mut c = [0; 3];
                    let layer = if up { g.n[axis] - 1 - deep } else { deep };
                    (c[axis], c[s], c[t]) = (layer, i, j);
                    g.index(c)
                };
                if !gone.get(at(0)) {
                    continue;
                }
                let floor = (1..g.n[axis]).find(|&d| !gone.get(at(d)));
                let organ = |d: usize| organ(layout, part, g, g.cell(at(d)));
                let paint = match floor.map(|d| p.mats[at(d)]) {
                    Some(Mat::Bone) => Paint::Bone,
                    Some(Mat::Skin) if layout.tissue.solid() => Paint::Bone,
                    Some(Mat::Skin | Mat::Flesh) => Paint::Flesh,
                    Some(Mat::Organ) => floor.map_or(Paint::Organ, organ),
                    None => Paint::Organ,
                };
                let deep = floor.is_none_or(|d| d > 2) || hurt.get(at(0));
                mask[i + j * ns] = Some((paint, deep));
            }
        }
        let plane_at = if up { g.n[axis] } else { 0 };
        merge(&mut mask, most, ns, nt, |lo, hi, (paint, deep)| {
            let mut q = quad(
                layout, g, fit, axis, up, plane_at, lo, hi, paint, deep, None,
            );
            for c in &mut q.corners {
                c[axis] += if up { 0.12 } else { -0.12 };
            }
            out.push(q);
        });
    }
}

/// The wounds of a part that is only near the model's, drawn over the living creature: `surface` gives how
/// far off a cell's middle the model's own surface is, towards the side it faces, or none where there is
/// none to draw on.
pub fn painted_near(
    layout: &Layout,
    part: usize,
    gone: &Bits,
    surface: impl Fn(V3, V3) -> Option<f64>,
    out: &mut Vec<Quad>,
) {
    let most = 32 / halves(layout.vs).min(2);
    let p = &layout.parts[part];
    let mut mask: Vec<Option<(Paint, bool, i32)>> = Vec::new();
    for g in &p.grids {
        for f in 0..6 {
            let (axis, up) = (f / 2, f % 2 == 1);
            let [s, t] = plane(axis);
            let (ns, nt) = (g.n[s], g.n[t]);
            let mut way = [0.0; 3];
            way[axis] = if up { 1.0 } else { -1.0 };
            mask.clear();
            mask.resize(ns * nt, None);
            for (i, j) in (0..nt).flat_map(|j| (0..ns).map(move |i| (i, j))) {
                let cell = |deep: usize| {
                    let mut c = [0; 3];
                    (c[axis], c[s], c[t]) = (if up { g.n[axis] - 1 - deep } else { deep }, i, j);
                    c
                };
                let at = |deep: usize| g.index(cell(deep));
                if !gone.get(at(0)) {
                    continue;
                }
                let floor = (1..g.n[axis]).find(|&d| !gone.get(at(d)));
                let paint = match floor.map(|d| p.mats[at(d)]) {
                    Some(Mat::Bone) => Paint::Bone,
                    Some(Mat::Skin) if layout.tissue.solid() => Paint::Bone,
                    Some(Mat::Skin | Mat::Flesh) => Paint::Flesh,
                    Some(Mat::Organ) => floor.map_or(Paint::Organ, |d| organ(layout, part, g, cell(d))),
                    None => Paint::Organ,
                };
                let mut mid = g.centre(cell(0), layout.vs);
                mid[axis] = g.edge(axis, if up { g.n[axis] } else { 0 }, layout.vs);
                let Some(off) = surface(mid, way) else { continue };
                // In tenths of a texel, so that cells alike are one rectangle.
                mask[i + j * ns] = Some((paint, floor.is_none_or(|d| d > 2), (off * 10.0).round() as i32));
            }
            let plane_at = if up { g.n[axis] } else { 0 };
            merge(&mut mask, most, ns, nt, |lo, hi, (paint, deep, off)| {
                let mut q = quad(layout, g, None, axis, up, plane_at, lo, hi, paint, deep, None);
                let off = f64::from(off) * 0.1 + 0.15;
                for c in &mut q.corners {
                    c[axis] += if up { off } else { -off };
                }
                out.push(q);
            });
        }
    }
}

/// Covers the mask's cells with rectangles of one look, at most `most` long.
pub(crate) fn merge<K: Copy + PartialEq>(
    mask: &mut [Option<K>],
    most: usize,
    ns: usize,
    nt: usize,
    mut emit: impl FnMut([usize; 2], [usize; 2], K),
) {
    for j in 0..nt {
        for i in 0..ns {
            let Some(key) = mask[i + j * ns] else {
                continue;
            };
            let same = |i: usize, j: usize, mask: &[Option<K>]| mask[i + j * ns] == Some(key);
            let mut w = 1;
            while i + w < ns && w < most && same(i + w, j, mask) {
                w += 1;
            }
            let mut h = 1;
            while j + h < nt && h < most && (i..i + w).all(|x| same(x, j + h, mask)) {
                h += 1;
            }
            for y in j..j + h {
                mask[i + y * ns..i + w + y * ns].fill(None);
            }
            emit([i, j], [i + w, j + h], key);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn quad(
    layout: &Layout,
    g: &Grid,
    fit: Option<&BoxSkin>,
    axis: usize,
    up: bool,
    plane_at: usize,
    lo: [usize; 2],
    hi: [usize; 2],
    paint: Paint,
    hurt: bool,
    face: Option<Face>,
) -> Quad {
    let [s, t] = plane(axis);
    // How far along the box's side an edge is, 0 to 1.
    let share = |a: usize, at: usize| {
        (g.edge(a, at, layout.vs) - f64::from(g.def.min[a])) / f64::from(g.def.size[a])
    };
    let place = |a: usize, at: usize| match fit {
        Some(b) => b.min[a] + (b.max[a] - b.min[a]) * share(a, at),
        None => g.edge(a, at, layout.vs),
    };
    let point = |i: usize, j: usize| {
        let mut v = [0.0; 3];
        (v[axis], v[s], v[t]) = (place(axis, plane_at), place(s, i), place(t, j));
        v
    };
    let texture = |i: usize, j: usize| -> [f64; 2] {
        match face.filter(|_| paint == Paint::Skin) {
            Some(f) => {
                let (x, y) = (share(s, i), share(t, j));
                std::array::from_fn(|k| f.at[k] + f.a[k] * x + f.b[k] * y)
            }
            // A texel for a voxel's texel, kept inside the texture.
            None => {
                let along = |i: usize, lo: usize, hi: usize| {
                    // In half texels, as a voxel may be one.
                    let (vs, long) = (halves(layout.vs), hi - lo);
                    let start = lo * vs % 32;
                    let start = start.min(32usize.saturating_sub(long * vs));
                    (start + (i - lo) * vs).min(32) as f64 * 0.5
                };
                [along(i, lo[0], hi[0]), along(j, lo[1], hi[1])]
            }
        }
    };
    let ends = [
        (lo[0], lo[1]),
        (hi[0], lo[1]),
        (lo[0], hi[1]),
        (hi[0], hi[1]),
    ];
    let spots = ends.map(|(i, j)| (point(i, j), texture(i, j)));
    // Down is the way v grows; right is what is then on the right seen from outside.
    let (across, along) = (sub(spots[1].0, spots[0].0), sub(spots[2].0, spots[0].0));
    let (dv_s, dv_t) = (spots[1].1[1] - spots[0].1[1], spots[2].1[1] - spots[0].1[1]);
    let down = if dv_s.abs() > dv_t.abs() {
        across.map(|v| v * dv_s.signum())
    } else {
        along.map(|v| v * dv_t.signum())
    };
    let mut n = [0.0; 3];
    n[axis] = if up { 1.0 } else { -1.0 };
    let right = cross(n, down);
    let middle = add(spots[0].0, spots[3].0).map(|v| v * 0.5);
    let corner = |r: f64, d: f64| {
        spots
            .iter()
            .max_by(|a, b| {
                let score = |v: V3| {
                    let v = sub(v, middle);
                    (dot(v, right) * r).signum() + (dot(v, down) * d).signum()
                };
                score(a.0).total_cmp(&score(b.0))
            })
            .unwrap_or(&spots[0])
    };
    let (tl, bl) = (corner(-1.0, -1.0), corner(-1.0, 1.0));
    let (br, tr) = (corner(1.0, 1.0), corner(1.0, -1.0));
    Quad {
        corners: [tl.0, bl.0, br.0, tr.0],
        uv: [tl.1[0], tl.1[1], br.1[0], br.1[1]].map(|v| v as f32),
        paint,
        hurt,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::{SPECIES, species_index};
    use mod_api::{CubeListBuilder, LayerDefinition, MeshDefinition, PartPose};

    fn zombie() -> &'static Layout {
        Layout::of(species_index("minecraft:zombie").unwrap(), 1)
    }
    fn whole(l: &Layout, part: usize) -> Vec<Quad> {
        let n = l.parts[part].len();
        let mut out = Vec::new();
        build(l, part, &Bits::full(n), &Bits::new(n), None, &mut out);
        out
    }
    fn normal(q: &Quad) -> V3 {
        // Top left, bottom left, bottom right: counterclockwise from outside.
        cross(
            sub(q.corners[1], q.corners[0]),
            sub(q.corners[2], q.corners[1]),
        )
    }
    fn area(q: &Quad) -> f64 {
        crate::math::len(normal(q))
    }

    #[test]
    fn a_whole_part_is_six_quads() {
        let z = zombie();
        for part in 0..z.parts.len() {
            assert_eq!(whole(z, part).len(), 6, "{}", z.parts[part].def.name);
        }
        assert!(whole(z, 0).iter().all(|q| q.paint == Paint::Skin));
    }
    #[test]
    fn quads_face_out() {
        for i in 0..SPECIES.len() {
            let l = Layout::of(i, 1);
            for part in 0..l.parts.len() {
                let b = &l.parts[part].grids[0].def;
                let mid: V3 =
                    std::array::from_fn(|a| f64::from(b.min[a]) + f64::from(b.size[a]) * 0.5);
                for q in whole(l, part).iter().take(6) {
                    let out = sub(q.corners[0], mid);
                    assert!(dot(normal(q), out) > 0.0, "{q:?}");
                }
            }
        }
    }
    /// The trunk's middle and the head, opened from the front.
    #[test]
    fn organs_lie_where_they_belong() {
        for kind in ["minecraft:player", "minecraft:pig"] {
            let l = Layout::of(crate::model::species_index(kind).unwrap(), 0);
            let mut all = Vec::new();
            for (part, p) in l.parts.iter().enumerate().take(2) {
                let g = &p.grids[0];
                let z = g.n[2] / 2 - 1;
                for y in 0..g.n[1] {
                    let row: String = (0..g.n[0])
                        .map(|x| match p.mats[g.index([x, y, z])] {
                            Mat::Skin => '#',
                            Mat::Flesh => '.',
                            Mat::Bone => 'o',
                            Mat::Organ => {
                                let organ = organ(l, part, g, [x, y, z]);
                                all.push(organ);
                                format!("{organ:?}").chars().next().unwrap()
                            }
                        })
                        .collect();
                    println!("{row}");
                }
            }
            for organ in [Paint::Brain, Paint::Heart, Paint::Lung, Paint::Liver, Paint::Gut] {
                assert!(all.contains(&organ), "{kind}: {organ:?}");
            }
        }
    }
    #[test]
    fn a_hole_opens_onto_flesh_and_closes_the_surface() {
        let z = zombie();
        let p = &z.parts[0];
        let g = &p.grids[0];
        let mut keep = Bits::full(p.len());
        keep.set(g.index([4, 6, 0]), false);
        keep.set(g.index([4, 6, 1]), false);
        let mut out = Vec::new();
        build(z, 0, &keep, &Bits::new(p.len()), None, &mut out);
        assert!(out.iter().any(|q| q.paint == Paint::Flesh));
        // A closed surface's areas cancel out.
        let sum = out.iter().fold([0.0; 3], |s, q| add(s, normal(q)));
        assert!(crate::math::len(sum) < 1e-6, "{sum:?}");
        // The body's own 352 texels, and the walls of a hole 2 deep.
        let total: f64 = out.iter().map(area).sum();
        assert!((total - (352.0 + 8.0)).abs() < 1e-6, "{total}");
    }
    #[test]
    fn a_painted_wound_lies_on_the_surface_and_shows_what_is_behind() {
        let z = zombie();
        let p = &z.parts[1];
        let g = &p.grids[0];
        let mut gone = Bits::new(p.len());
        gone.set(g.index([3, 3, 0]), true);
        let mut out = Vec::new();
        painted(z, 1, &gone, &Bits::new(p.len()), None, &mut out);
        assert_eq!(out.len(), 1);
        // Behind the skin of the face is the skull.
        assert_eq!(out[0].paint, Paint::Bone);
        assert!(out[0].corners.iter().all(|c| (c[2] + 4.12).abs() < 1e-9));
        assert_eq!(area(&out[0]), 1.0);
        assert!(normal(&out[0])[2] < 0.0);
    }
    #[test]
    fn bruises_are_drawn_apart() {
        let z = zombie();
        let n = z.parts[0].len();
        let mut hurt = Bits::new(n);
        hurt.set(z.parts[0].grids[0].index([3, 3, 0]), true);
        let mut out = Vec::new();
        build(z, 0, &Bits::full(n), &hurt, None, &mut out);
        assert_eq!(out.iter().filter(|q| q.hurt).count(), 1);
    }
    #[test]
    fn a_torn_body_stays_cheap() {
        let z = zombie();
        let mut rng = crate::math::Rng(5);
        let mut out = Vec::new();
        for part in 0..z.parts.len() {
            let n = z.parts[part].len();
            let mut keep = Bits::full(n);
            (0..n)
                .filter(|_| rng.unit() < 0.15)
                .for_each(|i| keep.set(i, false));
            build(z, part, &keep, &Bits::new(n), None, &mut out);
        }
        // Worse than any wound: scattered holes everywhere.
        assert!(out.len() < 5000, "{}", out.len());
    }

    /// `body` baked by the API's own mesh builder, every box at 0, 16 of a 64 by 64 texture.
    pub fn tree(body: &BodyDef, slimmer: bool) -> ModelPart {
        let mut mesh = MeshDefinition::new();
        let root = mesh.root();
        for def in body.parts {
            let mut cubes = CubeListBuilder::create().tex_offs(0, 16);
            for b in def.boxes {
                let (mut min, mut size) = (b.min, b.size.map(f32::from));
                if slimmer && def.name.ends_with("arm") {
                    size[0] -= 1.0;
                    if def.name == "right_arm" {
                        min[0] += 1.0;
                    }
                }
                cubes = cubes.add_box(min, size);
            }
            let [x, y, z] = def.pivot;
            let pose = PartPose::offset_and_rotation(x, y, z, def.x_rot, def.yz_rot[0], def.yz_rot[1]);
            mesh.add_or_replace_child(root, def.name, cubes, pose);
        }
        LayerDefinition::create(mesh, 64, 64).bake_root()
    }

    #[test]
    fn a_body_takes_its_texture_from_the_baked_model() {
        let z = zombie();
        let skin = skin_of(
            &tree(SPECIES[z.species].body, false),
            SPECIES[z.species].body,
        )
        .unwrap();
        let n = z.parts[0].len();
        let mut out = Vec::new();
        build(z, 0, &Bits::full(n), &Bits::new(n), Some(&skin), &mut out);
        assert_eq!(out.len(), 6);
        // The front (towards -z): u 4 to 12 and v 20 to 32 of a 64 texel texture, in 16ths.
        let front = out.iter().find(|q| normal(q)[2] < 0.0).unwrap();
        assert_eq!(front.uv, [1.0, 5.0, 3.0, 8.0]);
        // Its top left seen from the front is the body's right shoulder.
        assert_eq!(front.corners[0], [-4.0, 0.0, -2.0]);
        assert_eq!(front.corners[2], [4.0, 12.0, -2.0]);
    }
    #[test]
    fn a_cut_face_keeps_each_texel_in_place() {
        let z = zombie();
        let skin = skin_of(
            &tree(SPECIES[z.species].body, false),
            SPECIES[z.species].body,
        )
        .unwrap();
        let p = &z.parts[0];
        let mut keep = Bits::full(p.len());
        (0..p.len())
            .filter(|&i| p.slice(i) < 6)
            .for_each(|i| keep.set(i, false));
        let mut out = Vec::new();
        build(z, 0, &keep, &Bits::new(p.len()), Some(&skin), &mut out);
        let front = out
            .iter()
            .find(|q| normal(q)[2] < 0.0 && q.paint == Paint::Skin)
            .unwrap();
        assert_eq!(front.uv, [1.0, 6.5, 3.0, 8.0]);
    }
    #[test]
    fn wide_arms_fit_a_slim_model() {
        let l = Layout::of(0, 1);
        let skin = skin_of(
            &tree(SPECIES[l.species].body, true),
            SPECIES[l.species].body,
        )
        .unwrap();
        let n = l.parts[2].len();
        let mut out = Vec::new();
        build(l, 2, &Bits::full(n), &Bits::new(n), Some(&skin), &mut out);
        let xs = || out.iter().flat_map(|q| q.corners.map(|c| c[0]));
        let (lo, hi) = (xs().fold(9.0, f64::min), xs().fold(-9.0, f64::max));
        assert_eq!((lo, hi), (-2.0, 1.0));
    }
    #[test]
    fn another_shape_is_left_to_the_game() {
        let z = zombie();
        let pig = &SPECIES[species_index("minecraft:pig").unwrap()];
        assert!(skin_of(&tree(pig.body, false), SPECIES[z.species].body).is_none());
        assert!(skin_of(&tree(pig.body, false), pig.body).is_some());
        let empty = ModelPart::new(Vec::new(), Vec::new(), PartPose::default());
        assert!(skin_of(&empty, SPECIES[z.species].body).is_none());
    }
}
