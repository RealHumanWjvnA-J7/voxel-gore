//! A body as voxels: what each one is made of, which are gone, and what still holds together.
//!
//! A body's state is one bit a voxel (gone, bruised) for each part. A whole humanoid is under
//! 500 bytes, so a wound is synced as the new state, once per hit.
use crate::math::V3;
use crate::model::{BoxDef, PartDef, Role, SPECIES, Tissue};
use std::sync::OnceLock;

/// The voxel edges a server may choose, by the number they are saved and sent as. That is the
/// edge in texels, but 0 is half a texel.
pub const SIZES: [u8; 3] = [0, 1, 2];
/// A voxel's edge in half texels.
pub fn halves(vs: u8) -> usize {
    [1, 2, 4][usize::from(vs.min(2))]
}
/// A voxel's edge in texels.
pub fn texels(vs: u8) -> f64 {
    halves(vs) as f64 * 0.5
}
/// Bits past this many bytes a body are sent packed.
fn packed(vs: u8) -> bool {
    vs == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mat {
    Skin,
    Flesh,
    Bone,
    Organ,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bits(Vec<u64>);
impl Bits {
    pub fn new(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)])
    }
    pub fn full(len: usize) -> Self {
        let mut bits = Self::new(len);
        for i in 0..len {
            bits.set(i, true);
        }
        bits
    }
    pub fn get(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 == 1)
    }
    pub fn set(&mut self, i: usize, on: bool) {
        if let Some(w) = self.0.get_mut(i / 64) {
            if on {
                *w |= 1 << (i % 64);
            } else {
                *w &= !(1 << (i % 64));
            }
        }
    }
    pub fn count(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }
    pub fn any(&self) -> bool {
        self.0.iter().any(|w| *w != 0)
    }
    pub fn ones(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(at, &word)| {
            std::iter::successors((word != 0).then_some(word), |w| {
                let next = w & (w - 1);
                (next != 0).then_some(next)
            })
            .map(move |w| at * 64 + w.trailing_zeros() as usize)
        })
    }
    /// Writes them as bodies of voxel size `vs` are sent: the finest packed, for they are many and
    /// mostly alike. A length byte below 128 is followed by one more bytes than it says; one above
    /// by a single byte that stands for as many as it is over 126.
    pub fn put(&self, len: usize, vs: u8, out: &mut Vec<u8>) {
        if !packed(vs) {
            return self.write(len, out);
        }
        let mut plain = Vec::new();
        self.write(len, &mut plain);
        let mut rest = plain.as_slice();
        let run = |s: &[u8]| s.iter().take(129).take_while(|b| **b == s[0]).count();
        while !rest.is_empty() {
            let same = run(rest);
            if same > 1 {
                out.extend([(same + 126) as u8, rest[0]]);
                rest = &rest[same..];
                continue;
            }
            let n = (1..rest.len().min(128)).find(|&i| run(&rest[i..]) > 2);
            let n = n.unwrap_or(rest.len().min(128));
            out.push((n - 1) as u8);
            out.extend(&rest[..n]);
            rest = &rest[n..];
        }
    }
    pub fn get_from(len: usize, vs: u8, input: &mut &[u8]) -> Option<Self> {
        if !packed(vs) {
            return Self::read(len, input);
        }
        let mut plain = Vec::new();
        while plain.len() < len.div_ceil(8) {
            let n = usize::from(take(input, 1)?[0]);
            if n < 128 {
                plain.extend(take(input, n + 1)?);
            } else {
                let b = take(input, 1)?[0];
                plain.resize(plain.len() + n - 126, b);
            }
        }
        let mut plain = plain.as_slice();
        Self::read(len, &mut plain).filter(|_| plain.is_empty())
    }
    pub fn write(&self, len: usize, out: &mut Vec<u8>) {
        let bytes = self.0.iter().flat_map(|w| w.to_le_bytes());
        out.extend(bytes.take(len.div_ceil(8)));
    }
    pub fn read(len: usize, input: &mut &[u8]) -> Option<Self> {
        let bytes = take(input, len.div_ceil(8))?;
        let mut bits = Self::new(len);
        for i in 0..len {
            if bytes[i / 8] >> (i % 8) & 1 == 1 {
                bits.set(i, true);
            }
        }
        Some(bits)
    }
}

pub fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = input.split_at_checked(n)?;
    *input = tail;
    Some(head)
}

/// One box cut into voxels.
#[derive(Clone, Debug)]
pub struct Grid {
    pub def: BoxDef,
    /// Where its voxels start in the part's list.
    pub start: usize,
    pub n: [usize; 3],
}
impl Grid {
    pub fn index(&self, c: [usize; 3]) -> usize {
        self.start + c[0] + self.n[0] * (c[1] + self.n[1] * c[2])
    }
    pub fn cell(&self, i: usize) -> [usize; 3] {
        let i = i - self.start;
        [
            i % self.n[0],
            i / self.n[0] % self.n[1],
            i / (self.n[0] * self.n[1]),
        ]
    }
    pub fn len(&self) -> usize {
        self.n[0] * self.n[1] * self.n[2]
    }
    /// The voxel edge `at` along `axis`, in texels in the part's frame. The last voxel is cut to
    /// the box, so a 3 wide arm stays 3 wide at a voxel size of 2.
    pub fn edge(&self, axis: usize, at: usize, vs: u8) -> f64 {
        let along = (at * halves(vs)).min(usize::from(self.def.size[axis]) * 2);
        f64::from(self.def.min[axis]) + along as f64 * 0.5
    }
    pub fn centre(&self, c: [usize; 3], vs: u8) -> V3 {
        std::array::from_fn(|a| (self.edge(a, c[a], vs) + self.edge(a, c[a] + 1, vs)) * 0.5)
    }
    pub fn neighbours(&self, c: [usize; 3]) -> impl Iterator<Item = [usize; 3]> + '_ {
        (0..6).filter_map(move |f| {
            let (axis, up) = (f / 2, f % 2 == 1);
            let mut o = c;
            o[axis] = if up {
                (c[axis] + 1 < self.n[axis]).then_some(c[axis] + 1)?
            } else {
                c[axis].checked_sub(1)?
            };
            Some(o)
        })
    }
}

#[derive(Debug)]
pub struct PartLayout {
    pub def: &'static PartDef,
    pub grids: Vec<Grid>,
    pub mats: Vec<Mat>,
    pub vs: u8,
    /// The axis its slices are counted along, and whether the joint is at the high end.
    pub axis: usize,
    pub joint_high: bool,
}
impl PartLayout {
    pub fn len(&self) -> usize {
        self.mats.len()
    }
    pub fn grid_of(&self, i: usize) -> &Grid {
        self.grids
            .iter()
            .rfind(|g| i >= g.start)
            .unwrap_or(&self.grids[0])
    }
    pub fn centre(&self, i: usize, vs: u8) -> V3 {
        let g = self.grid_of(i);
        g.centre(g.cell(i), vs)
    }
    pub fn slices(&self) -> usize {
        self.grids[0].n[self.axis]
    }
    /// How many slices from the joint voxel `i` is. A voxel of an extra box counts as the far
    /// end, so a snout goes with the head it is on.
    pub fn slice(&self, i: usize) -> usize {
        let g = &self.grids[0];
        if i >= g.start + g.len() {
            return self.slices() - 1;
        }
        let at = g.cell(i)[self.axis];
        if self.joint_high {
            self.slices() - 1 - at
        } else {
            at
        }
    }
    /// Where slice `s` begins, seen from the joint, in the part's frame along its axis.
    pub fn slice_edge(&self, s: usize, vs: u8) -> f64 {
        let at = if self.joint_high {
            self.slices().saturating_sub(s)
        } else {
            s
        };
        self.grids[0].edge(self.axis, at, vs)
    }
}

/// A species' body at one voxel size: made once, shared by every entity of it.
#[derive(Debug)]
pub struct Layout {
    pub species: usize,
    pub vs: u8,
    pub tissue: Tissue,
    pub parts: Vec<PartLayout>,
    anatomy: OnceLock<crate::vitals::Anatomy>,
}

/// What the soft inside of a body is at some place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Organ {
    Brain,
    Heart,
    Lung,
    Liver,
    Gut,
    /// One mass of them.
    Other,
}
/// Which organ the voxel at `c` belongs to, by where it lies: the brain in the head; in the chest
/// the heart between the lungs; below them the liver on the right and the rest guts.
pub fn organ(role: Role, g: &Grid, c: [usize; 3]) -> Organ {
    match role {
        Role::Head => Organ::Brain,
        Role::Torso => {
            // The neck's end is at low y, also in a quadruped's lying body, and its right at low x.
            let down = (c[1] as f64 + 0.5) / g.n[1] as f64;
            let side = (c[0] as f64 + 0.5) / g.n[0] as f64 - 0.5;
            match down {
                d if d < 0.2 => Organ::Lung,
                d if d < 0.42 && (-0.05..0.2).contains(&side) => Organ::Heart,
                d if d < 0.55 => Organ::Lung,
                d if d < 0.7 && side < 0.05 => Organ::Liver,
                _ => Organ::Gut,
            }
        }
        _ => Organ::Other,
    }
}
/// Whether the voxel at `c` of a trunk is of its spine, which runs along the back.
pub fn is_spine(g: &Grid, c: [usize; 3], vs: u8) -> bool {
    let at = g.centre(c, vs);
    let thick = texels(vs).max(1.0);
    let off = (at[0] - f64::from(g.def.min[0]) - f64::from(g.def.size[0]) * 0.5).abs();
    // The back is at the box's high z, also in a quadruped's lying body.
    let back = f64::from(g.def.min[2]) + f64::from(g.def.size[2]) - at[2];
    off <= 1.0 && (thick..2.0 * thick).contains(&back)
}

impl Layout {
    /// The layout of species `species` at voxel size `vs` (one of [`SIZES`]).
    pub fn of(species: usize, vs: u8) -> &'static Self {
        static ALL: OnceLock<Vec<[OnceLock<Layout>; 3]>> = OnceLock::new();
        let all = ALL.get_or_init(|| SPECIES.iter().map(|_| Default::default()).collect());
        let vs = vs.min(2);
        all[species][usize::from(vs)].get_or_init(|| Self::build(species, vs))
    }
    /// How many voxels make up what one of a texel does. Counts are set against it, so that a
    /// hit does the same at every size.
    pub fn fineness(&self) -> f64 {
        texels(self.vs).powi(3).recip()
    }
    /// Pieces with fewer voxels than this are spray, not chunks.
    pub fn chunk_min(&self) -> usize {
        if self.vs == 0 { 48 } else { 6 }
    }
    fn build(species: usize, vs: u8) -> Self {
        let s = &SPECIES[species];
        let parts = s.body.parts.iter().map(|def| part(def, s.tissue, vs));
        Self {
            species,
            vs,
            tissue: s.tissue,
            parts: parts.collect(),
            anatomy: OnceLock::new(),
        }
    }
    /// Where its vital voxels are.
    pub fn anatomy(&self) -> &crate::vitals::Anatomy {
        self.anatomy.get_or_init(|| crate::vitals::Anatomy::of(self))
    }
    #[cfg(test)]
    pub fn voxels(&self) -> usize {
        self.parts.iter().map(PartLayout::len).sum()
    }
}

fn part(def: &'static PartDef, tissue: Tissue, vs: u8) -> PartLayout {
    let mut grids = Vec::with_capacity(def.boxes.len());
    let mut mats = Vec::new();
    for b in def.boxes {
        let grid = Grid {
            def: *b,
            start: mats.len(),
            n: b.size.map(|s| (usize::from(s) * 2).div_ceil(halves(vs))),
        };
        for i in 0..grid.len() {
            mats.push(material(def, &grid, grid.cell(grid.start + i), tissue, vs));
        }
        grids.push(grid);
    }
    let first = &def.boxes[0];
    let ends = |a: usize| {
        let low = f64::from(first.min[a]).abs();
        let high = (f64::from(first.min[a]) + f64::from(first.size[a])).abs();
        (low, high)
    };
    let axis = match def.role {
        // The neck is where the head's box comes nearest its pivot.
        Role::Head => [2, 1, 0]
            .into_iter()
            .min_by(|&a, &b| {
                let near = |a| ends(a).0.min(ends(a).1);
                near(a).total_cmp(&near(b))
            })
            .unwrap_or(1),
        Role::Extra => 1,
        _ => def.long_axis(),
    };
    let (low, high) = ends(axis);
    PartLayout {
        def,
        grids,
        mats,
        vs,
        axis,
        joint_high: high < low,
    }
}

/// What the voxel at `c` is: skin outside, then flesh, then bone, with organs inside the trunk
/// and a brain inside the skull.
fn material(def: &PartDef, g: &Grid, c: [usize; 3], tissue: Tissue, vs: u8) -> Mat {
    if (0..3).any(|a| c[a] == 0 || c[a] + 1 == g.n[a]) {
        return Mat::Skin;
    }
    if tissue.solid() {
        return Mat::Bone;
    }
    let at = g.centre(c, vs);
    // From the box's middle, and from its nearest face.
    let off: V3 = std::array::from_fn(|a| {
        (at[a] - f64::from(g.def.min[a]) - f64::from(g.def.size[a]) * 0.5).abs()
    });
    let depth = (0..3)
        .map(|a| f64::from(g.def.size[a]) * 0.5 - off[a])
        .fold(f64::INFINITY, f64::min);
    // Bones and skull are as thick at half a texel as at one.
    let thick = texels(vs).max(1.0);
    match def.role {
        Role::Head if depth < 1.0 + thick => Mat::Bone,
        Role::Head => Mat::Organ,
        // A jelly has a core, and no bones.
        Role::Torso if tissue.jelly() => {
            if off.iter().all(|o| *o < 2.0) { Mat::Organ } else { Mat::Flesh }
        }
        Role::Torso => {
            let spine = is_spine(g, c, vs);
            let rib_cage = c[1] * 5 < g.n[1] * 3;
            let row = if vs == 0 { c[1] / 2 } else { c[1] };
            let rib = rib_cage && row % 2 == 1 && depth < 1.0 + thick;
            if spine || rib {
                Mat::Bone
            } else if off[0] < f64::from(g.def.size[0]) * 0.5 - 2.0 {
                Mat::Organ
            } else {
                Mat::Flesh
            }
        }
        Role::Arm(_) | Role::Leg(_) => {
            let long = def.long_axis();
            let core =
                (0..3).all(|a| a == long || off[a] <= (f64::from(g.def.size[a]) * 0.25).max(0.5));
            if core { Mat::Bone } else { Mat::Flesh }
        }
        Role::Extra => Mat::Flesh,
    }
}

/// One part's wounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartState {
    pub gone: Bits,
    pub hurt: Bits,
    /// The slice the limb's bone is cut at, when the rest hangs from there by its flesh.
    pub hang: Option<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyState {
    pub parts: Vec<PartState>,
}

impl BodyState {
    pub fn whole(layout: &Layout) -> Self {
        let parts = layout.parts.iter().map(|p| PartState {
            gone: Bits::new(p.len()),
            hurt: Bits::new(p.len()),
            hang: None,
        });
        Self {
            parts: parts.collect(),
        }
    }
    pub fn unhurt(&self) -> bool {
        self.parts
            .iter()
            .all(|p| !p.gone.any() && !p.hurt.any() && p.hang.is_none())
    }
    pub fn gone(&self) -> usize {
        self.parts.iter().map(|p| p.gone.count()).sum()
    }
    /// Whether anything of part `i` is still on the body.
    pub fn has(&self, layout: &Layout, i: usize) -> bool {
        self.parts[i].gone.count() < layout.parts[i].len()
    }
    /// Whether the limb still works: it is there past its middle and doesn't dangle.
    pub fn works(&self, layout: &Layout, i: usize) -> bool {
        let (p, s) = (&layout.parts[i], &self.parts[i]);
        s.hang.is_none() && (0..p.len()).any(|v| p.slice(v) * 2 >= p.slices().min(p.slices() * 2 - 2) && !s.gone.get(v))
    }
    /// Part `i` leaves the body whole.
    #[cfg(test)]
    pub fn lose(&mut self, layout: &Layout, i: usize) {
        let n = layout.parts[i].len();
        self.parts[i] = PartState {
            gone: Bits::full(n),
            hurt: Bits::new(n),
            hang: None,
        };
    }

    /// The saved and synced form: a format number, the species, then each part's bits.
    pub fn encode(&self, layout: &Layout) -> Vec<u8> {
        let mut out = vec![1];
        out.extend(tag(layout.species).to_le_bytes());
        out.push(layout.vs);
        for (p, s) in layout.parts.iter().zip(&self.parts) {
            let flags = u8::from(s.gone.any())
                | u8::from(s.hurt.any()) << 1
                | u8::from(s.hang.is_some()) << 2;
            out.push(flags);
            if let Some(at) = s.hang {
                out.push(at);
            }
            if flags & 1 != 0 {
                s.gone.put(p.len(), layout.vs, &mut out);
            }
            if flags & 2 != 0 {
                s.hurt.put(p.len(), layout.vs, &mut out);
            }
        }
        out
    }
    /// The state `bytes` holds for species `species`: none when it was written for another one
    /// (a pig struck into a zombified piglin keeps its attachments) or is damaged.
    pub fn decode(species: usize, mut bytes: &[u8]) -> Option<(&'static Layout, Self)> {
        let input = &mut bytes;
        let head = take(input, 4)?;
        let vs = head[3];
        if head[0] != 1 || head[1..3] != tag(species).to_le_bytes() || !SIZES.contains(&vs) {
            return None;
        }
        let layout = Layout::of(species, vs);
        let mut state = Self::whole(layout);
        for (p, s) in layout.parts.iter().zip(&mut state.parts) {
            let flags = take(input, 1)?[0];
            if flags & 4 != 0 {
                let at = take(input, 1)?[0];
                s.hang = (usize::from(at) < p.slices()).then_some(at);
            }
            if flags & 1 != 0 {
                s.gone = Bits::get_from(p.len(), vs, input)?;
            }
            if flags & 2 != 0 {
                s.hurt = Bits::get_from(p.len(), vs, input)?;
            }
        }
        input.is_empty().then_some((layout, state))
    }

    /// Grows back up to `count` voxels next to what is left, inside out, and clears as many
    /// bruises. A part that is gone whole starts again at its joint, when `limbs` allows.
    /// Returns how many voxels came back.
    pub fn heal(&mut self, layout: &Layout, count: usize, limbs: bool) -> usize {
        let mut left = count;
        for (p, s) in layout.parts.iter().zip(&mut self.parts) {
            if s.gone.count() == p.len() {
                if !limbs || left == 0 {
                    continue;
                }
                let joint = s.gone.ones().filter(|&i| p.slice(i) == 0);
                let joint: Vec<_> = joint.take(left).collect();
                left -= joint.len();
                joint.into_iter().for_each(|i| s.gone.set(i, false));
            }
            while left > 0 && s.gone.any() {
                let mut edge: Vec<usize> = s
                    .gone
                    .ones()
                    .filter(|&i| {
                        let g = p.grid_of(i);
                        // An extra box has no voxel neighbour in the first one.
                        i == g.start && g.start != 0
                            || g.neighbours(g.cell(i)).any(|c| !s.gone.get(g.index(c)))
                    })
                    .collect();
                if edge.is_empty() {
                    break;
                }
                edge.sort_by_key(|&i| match p.mats[i] {
                    Mat::Bone => 0,
                    Mat::Organ => 1,
                    Mat::Flesh => 2,
                    Mat::Skin => 3,
                });
                edge.truncate(left);
                left -= edge.len();
                edge.into_iter().for_each(|i| s.gone.set(i, false));
            }
            let bruises: Vec<_> = s.hurt.ones().take(count).collect();
            bruises.into_iter().for_each(|i| s.hurt.set(i, false));
            if s.hang.is_some() && bone_cut(p, &s.gone).is_none() {
                s.hang = None;
            }
        }
        count - left
    }
}

/// A species' stable number in saved wounds, from its model's name.
fn tag(species: usize) -> u16 {
    let hash = SPECIES[species]
        .layer
        .bytes()
        .chain(SPECIES[species].kind.bytes())
        .fold(0x811C_9DC5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
    (hash ^ hash >> 16) as u16
}

/// The pieces the voxels left of a part fall into, biggest first. An extra box belongs to the
/// piece that holds the first box's voxel nearest it.
pub fn pieces(p: &PartLayout, gone: &Bits, vs: u8) -> Vec<Bits> {
    let mut seen = gone.clone();
    let mut out: Vec<Bits> = Vec::new();
    let mut todo = Vec::new();
    let flood = |from: usize, seen: &mut Bits, todo: &mut Vec<usize>| {
        let g = p.grid_of(from);
        let mut piece = Bits::new(p.len());
        seen.set(from, true);
        todo.push(from);
        while let Some(i) = todo.pop() {
            piece.set(i, true);
            for c in g.neighbours(g.cell(i)) {
                let o = g.index(c);
                if !seen.get(o) {
                    seen.set(o, true);
                    todo.push(o);
                }
            }
        }
        piece
    };
    let first = &p.grids[0];
    for i in 0..first.len() {
        if !seen.get(i) {
            out.push(flood(i, &mut seen, &mut todo));
        }
    }
    for g in &p.grids[1..] {
        let mid: V3 =
            std::array::from_fn(|a| f64::from(g.def.min[a]) + f64::from(g.def.size[a]) * 0.5);
        let nearest = (0..first.len())
            .filter(|&i| !gone.get(i))
            .map(|i| {
                let c = first.centre(first.cell(i), vs);
                (i, (0..3).map(|a| (c[a] - mid[a]).powi(2)).sum::<f64>())
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            // Further than this the wall it stood on is gone, and it falls off by itself.
            .filter(|(_, d)| d.sqrt() < longest(g) * 0.5 + 3.0);
        for i in g.start..g.start + g.len() {
            if seen.get(i) {
                continue;
            }
            let piece = flood(i, &mut seen, &mut todo);
            match nearest.and_then(|(at, _)| out.iter_mut().find(|o| o.get(at))) {
                Some(host) => piece.ones().for_each(|v| host.set(v, true)),
                None => out.push(piece),
            }
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.count()));
    out
}
fn longest(g: &Grid) -> f64 {
    f64::from(*g.def.size.iter().max().unwrap_or(&1))
}

/// Bone splinters with fewer voxels than this don't count as the rest of a limb.
const SPLINTER: usize = 4;

/// Where a limb hangs from when its bone is cut through: the first slice of the bone that no
/// longer reaches the joint. None while the bone holds, and for a part with no bone.
pub fn bone_cut(p: &PartLayout, gone: &Bits) -> Option<usize> {
    let g = &p.grids[0];
    let bone = |i: usize| p.mats[i] == Mat::Bone;
    let joint = (0..g.len())
        .filter(|&i| bone(i))
        .map(|i| p.slice(i))
        .min()?;
    let mut held = Bits::new(p.len());
    let mut todo: Vec<usize> = (0..g.len())
        .filter(|&i| bone(i) && p.slice(i) == joint && !gone.get(i))
        .collect();
    todo.iter().for_each(|&i| held.set(i, true));
    while let Some(i) = todo.pop() {
        for c in g.neighbours(g.cell(i)) {
            let o = g.index(c);
            if bone(o) && !gone.get(o) && !held.get(o) {
                held.set(o, true);
                todo.push(o);
            }
        }
    }
    let loose = || (0..g.len()).filter(|&i| bone(i) && !gone.get(i) && !held.get(i));
    let least = if p.vs == 0 { SPLINTER * 8 } else { SPLINTER };
    (loose().count() >= least)
        .then(|| loose().map(|i| p.slice(i)).min())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::species_index;

    fn zombie() -> &'static Layout {
        Layout::of(species_index("minecraft:zombie").unwrap(), 1)
    }
    const ARM: usize = 2;

    #[test]
    fn a_humanoid_has_vanillas_volume_and_every_layer() {
        let z = zombie();
        assert_eq!(z.voxels(), 8 * 8 * 8 + 8 * 12 * 4 + 4 * 4 * 12 * 4);
        for part in &z.parts {
            assert!(part.mats.contains(&Mat::Skin), "{}", part.def.name);
            assert!(part.mats.contains(&Mat::Bone), "{}", part.def.name);
        }
        assert!(z.parts[0].mats.contains(&Mat::Organ));
        assert!(z.parts[1].mats.contains(&Mat::Organ));
        // The joints: a head's at its neck, a limb's at its top.
        assert!(z.parts[1].joint_high && z.parts[1].axis == 1);
        assert!(!z.parts[ARM].joint_high && z.parts[ARM].axis == 1);
        let pig = Layout::of(species_index("minecraft:pig").unwrap(), 1);
        assert_eq!((pig.parts[1].axis, pig.parts[1].joint_high), (2, true));
    }
    #[test]
    fn coarse_voxels_keep_the_size_of_an_odd_box() {
        // A chicken's leg is 3 by 5 by 3.
        let hen = Layout::of(species_index("minecraft:chicken").unwrap(), 2);
        let g = &hen.parts[2].grids[0];
        assert_eq!(g.n, [2, 3, 2]);
        assert_eq!(g.edge(0, 2, 2) - g.edge(0, 0, 2), 3.0);
    }
    #[test]
    fn states_survive_saving_and_refuse_another_species() {
        let z = zombie();
        let mut s = BodyState::whole(z);
        assert!(s.unhurt());
        s.parts[0].gone.set(17, true);
        s.parts[ARM].hurt.set(100, true);
        s.parts[ARM].hang = Some(4);
        s.lose(z, 5);
        let bytes = s.encode(z);
        assert!(bytes.len() < 200, "{}", bytes.len());
        assert_eq!(BodyState::decode(z.species, &bytes).unwrap().1, s);
        let pig = species_index("minecraft:pig").unwrap();
        assert!(BodyState::decode(pig, &bytes).is_none());
        for cut in 0..bytes.len() {
            assert!(BodyState::decode(z.species, &bytes[..cut]).is_none());
        }
    }
    #[test]
    fn a_whole_body_is_small_on_the_wire_however_hurt() {
        for (i, s) in SPECIES.iter().enumerate() {
            let layout = Layout::of(i, s.fineness(1));
            let mut state = BodyState::whole(layout);
            for p in &mut state.parts {
                p.gone.set(0, true);
                p.hurt.set(1, true);
                p.hang = Some(1);
            }
            let size = state.encode(layout).len();
            assert!(size < 2600.max(layout.voxels() / 3), "{}: {size}", s.kind);
        }
    }
    #[test]
    fn half_a_texel_is_the_same_body_finer() {
        for (i, s) in SPECIES.iter().enumerate() {
            let (one, half) = (Layout::of(i, 1), Layout::of(i, 0));
            assert_eq!(half.voxels(), one.voxels() * 8, "{}", s.kind);
            for (a, b) in one.parts.iter().zip(&half.parts) {
                assert_eq!(b.slices(), a.slices() * 2);
                let share = |p: &PartLayout| {
                    let bone = p.mats.iter().filter(|m| **m == Mat::Bone).count();
                    bone as f64 / p.len() as f64
                };
                let (a, b) = (share(a), share(b));
                assert!((a > 0.0) <= (b > 0.0) && (a - b).abs() < 0.35, "{}: {a} {b}", s.kind);
            }
        }
    }
    #[test]
    fn packed_bits_cross_and_are_small() {
        let len = 5000;
        let mut some = Bits::new(len);
        (100..2300).for_each(|i| some.set(i, true));
        let mut noise = Bits::new(len);
        (0..len).filter(|i| i * i % 7 < 3).for_each(|i| noise.set(i, true));
        for (bits, most) in [(Bits::new(len), 12), (Bits::full(len), 14), (some, 20), (noise, 635)]
        {
            let mut out = Vec::new();
            bits.put(len, 0, &mut out);
            assert!(out.len() <= most, "{} bytes", out.len());
            let mut input = out.as_slice();
            assert_eq!(Bits::get_from(len, 0, &mut input), Some(bits));
            assert!(input.is_empty());
            for cut in 0..out.len() {
                assert_eq!(Bits::get_from(len, 0, &mut &out[..cut]), None);
            }
        }
        // More than was asked for is refused, not taken for what follows.
        assert_eq!(Bits::get_from(8, 0, &mut [255, 0].as_slice()), None);
    }
    #[test]
    fn cutting_a_slice_makes_two_pieces() {
        let z = zombie();
        let p = &z.parts[ARM];
        let mut gone = Bits::new(p.len());
        assert_eq!(pieces(p, &gone, 1).len(), 1);
        (0..p.len())
            .filter(|&i| p.slice(i) == 5)
            .for_each(|i| gone.set(i, true));
        let cut = pieces(p, &gone, 1);
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[0].count() + cut[1].count(), 11 * 16);
        assert_eq!(bone_cut(p, &gone), Some(6));
    }
    #[test]
    fn bone_can_be_cut_with_the_flesh_still_holding() {
        let z = zombie();
        let p = &z.parts[ARM];
        let mut gone = Bits::new(p.len());
        (0..p.len())
            .filter(|&i| p.slice(i) == 6 && p.mats[i] == Mat::Bone)
            .for_each(|i| gone.set(i, true));
        assert_eq!(bone_cut(p, &gone), Some(7));
        assert_eq!(pieces(p, &gone, 1).len(), 1);
        assert_eq!(bone_cut(p, &Bits::new(p.len())), None);
    }
    #[test]
    fn a_snout_stays_with_its_head() {
        let pig = Layout::of(species_index("minecraft:pig").unwrap(), 1);
        let head = &pig.parts[1];
        assert_eq!(pieces(head, &Bits::new(head.len()), 1).len(), 1);
    }
    #[test]
    fn healing_brings_back_what_was_lost_and_no_more() {
        let z = zombie();
        let mut s = BodyState::whole(z);
        (0..60).for_each(|i| s.parts[0].gone.set(i, true));
        assert_eq!(s.heal(z, 20, false), 20);
        assert_eq!(s.gone(), 40);
        assert_eq!(s.heal(z, 1000, false), 40);
        assert!(s.unhurt());
        s.lose(z, ARM);
        assert_eq!(s.heal(z, 1000, false), 0);
        assert!(!s.has(z, ARM));
        assert_eq!(s.heal(z, 1000, true), 192);
        assert!(s.unhurt());
        assert!(s.works(z, ARM));
    }
}
