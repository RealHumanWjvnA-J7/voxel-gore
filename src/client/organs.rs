//! Organs that come loose: once a wound has taken most of what held one, it falls out whole, and from
//! then on it is a thing of its own that slaps down, rolls and lies. Guts have `gibs`' strands.
use super::{Scene, soft, times};
use crate::blood::shade;
use crate::gibs::{Hook, Kind};
use crate::math::{Rng, V3, add, mul, norm_or};
use crate::model::{SPECIES, Tissue};
use crate::voxel::{Layout, Mat, Organ, organ};
use mod_api::ClientHost;

/// Ticks one has to find the place it falls from.
const WAIT: u32 = 14;

/// One to come: out of whom, and where in which part.
pub struct Falls {
    pub of: u32,
    part: usize,
    at: V3,
    size: V3,
    kind: Kind,
    wait: u32,
}

/// The organs of a part that `before` held and `after` doesn't: what, its middle and its edges, in
/// texels.
pub fn loose(layout: &Layout, part: usize, before: impl Fn(usize) -> bool, after: impl Fn(usize) -> bool) -> Vec<(Kind, V3, V3)> {
    struct Sum {
        which: (Organ, bool),
        all: usize,
        had: usize,
        has: usize,
        lo: V3,
        hi: V3,
    }
    let p = &layout.parts[part];
    let mut sums: Vec<Sum> = Vec::new();
    for i in (0..p.len()).filter(|i| p.mats[*i] == Mat::Organ) {
        let g = p.grid_of(i);
        let cell = g.cell(i);
        let what = organ(p.def.role, g, cell);
        // There are two lungs.
        let which = (what, what == Organ::Lung && cell[0] * 2 >= g.n[0]);
        let at = sums.iter().position(|s| s.which == which).unwrap_or_else(|| {
            sums.push(Sum { which, all: 0, had: 0, has: 0, lo: [f64::INFINITY; 3], hi: [f64::NEG_INFINITY; 3] });
            sums.len() - 1
        });
        let (s, c) = (&mut sums[at], g.centre(cell, layout.vs));
        s.all += 1;
        s.had += usize::from(before(i));
        s.has += usize::from(after(i));
        for (a, c) in c.into_iter().enumerate() {
            (s.lo[a], s.hi[a]) = (s.lo[a].min(c - 0.5), s.hi[a].max(c + 0.5));
        }
    }
    let gone = sums.into_iter().filter(|s| s.had * 2 >= s.all && s.has * 2 < s.all);
    gone.filter_map(|s| {
        let kind = match s.which.0 {
            Organ::Heart => Kind::Heart,
            Organ::Lung => Kind::Lung,
            Organ::Liver => Kind::Liver,
            Organ::Brain => Kind::Brain,
            Organ::Gut | Organ::Other => return None,
        };
        let size = std::array::from_fn(|a| (s.hi[a] - s.lo[a]).clamp(1.5, 4.5) * 0.9);
        Some((kind, mul(add(s.lo, s.hi), 0.5), size))
    })
    .collect()
}
fn color(kind: Kind, tissue: Tissue) -> u32 {
    let own = match kind {
        Kind::Heart => 0x96_2226,
        Kind::Lung => 0xDE_9490,
        Kind::Liver => 0x74_2A22,
        _ => return soft(tissue).0,
    };
    match tissue {
        Tissue::Flesh => own,
        Tissue::Rotten => times(own, 0xB4_B890),
        _ => shade(soft(tissue).0, 0.85),
    }
}

impl Scene {
    /// Notes what falls out of `part` of `of`.
    pub fn falls_out(&mut self, of: u32, layout: &'static Layout, part: usize, before: impl Fn(usize) -> bool, after: impl Fn(usize) -> bool) {
        if layout.tissue.bleeds() && self.looks.is_some_and(|l| l.guts && l.gibs > 0.0) {
            let all = loose(layout, part, before, after);
            self.falls.extend(all.into_iter().map(|(kind, at, size)| Falls { of, part, at, size, kind, wait: WAIT }));
        }
    }
    /// Lets them go, once it is known where they were.
    pub fn let_fall(&mut self, host: &dyn ClientHost, ground: &super::Here, rng: &mut Rng) {
        for mut f in std::mem::take(&mut self.falls) {
            let Some(at) = self.hook_place(host, &Hook { id: f.of, part: f.part, at: f.at }) else {
                f.wait -= 1;
                if f.wait > 0 {
                    self.falls.push(f);
                }
                continue;
            };
            let lies = self.lying.get(&f.of).or_else(|| self.lying.values().find(|l| l.remains.victim == f.of));
            let found = match (lies, self.wounds.get(&f.of)) {
                (Some(l), _) => (l.remains.layout, l.remains.stand.scale, l.burnt),
                (_, Some(w)) => (w.layout, SPECIES[w.species].scale, 0),
                _ => continue,
            };
            let (layout, scale, burnt) = found;
            let blow = self.struck.get(&f.of).map_or([0.0; 3], |s| norm_or(s.1, [0.0; 3]));
            let v = add(mul(blow, 0.1 + 0.08 * rng.unit()), add(mul(rng.dir(), 0.045), [0.0, 0.05, 0.0]));
            let blood = self.looks.filter(|_| burnt < super::SEARED).map(|l| l.color(layout.tissue));
            self.gibs.drop(f.kind, at, mul(f.size, scale / 16.0), v, color(f.kind, layout.tissue), blood, ground, rng);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Role, species_index};

    #[test]
    fn a_heart_falls_out_of_an_open_chest_and_only_once() {
        let layout = Layout::of(species_index("minecraft:villager").unwrap(), 1);
        let trunk = layout.parts.iter().position(|p| p.def.role == Role::Torso).unwrap();
        let heart = &layout.anatomy().heart;
        let gone = |i: usize| heart.contains(&(trunk as u8, i as u32));
        let out = loose(layout, trunk, |_| true, |i| !gone(i));
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].0 == Kind::Heart && out[0].2.iter().all(|s| (1.0..5.0).contains(s)), "{out:?}");
        assert!(loose(layout, trunk, |i| !gone(i), |i| !gone(i)).is_empty());
        assert!(loose(layout, trunk, |_| true, |_| true).is_empty());
        // Two lungs, a heart and a liver in all.
        let all: Vec<Kind> = loose(layout, trunk, |_| true, |_| false).iter().map(|o| o.0).collect();
        assert_eq!(all.iter().filter(|k| **k == Kind::Lung).count(), 2, "{all:?}");
        assert!(all.contains(&Kind::Liver) && all.len() == 4, "{all:?}");
    }
}
