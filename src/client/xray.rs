//! The X-ray: what is inside a body, seen through its skin. Never through walls.
use super::{Batch, Frame, Scene, batches_of, place_scaled, ready};
use crate::mesh::{Paint, build};
use crate::model::SPECIES;
use crate::rig::Placed;
use crate::voxel::{Bits, BodyState, Layout, Mat};
use mod_api::BlockEntityDrawContext;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    All,
    Bones,
    Organs,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Xray {
    pub on: bool,
    pub show: Show,
}
impl Xray {
    /// The next thing to look at. It also switches the sight on.
    pub fn next(&mut self) {
        if self.on {
            self.show = match self.show {
                Show::All => Show::Bones,
                Show::Bones => Show::Organs,
                Show::Organs => Show::All,
            };
        }
        self.on = true;
    }
    fn shows(self, organs: bool) -> bool {
        self.show == Show::All || (self.show == Show::Organs) == organs
    }
}

/// How far off it reaches, in blocks.
pub const REACH: f64 = 48.0;
/// What is left of the skin, and its colour: alpha first.
pub const SHELL: u32 = 0x48_7FB4E6;
const GLOW: u32 = 0xD8_ECFF;

/// By part: its bones, and its organs.
pub type Inner = Vec<[Vec<Batch>; 2]>;

/// The insides of the voxels `has` tells of.
pub fn inner(layout: &Layout, part: usize, has: impl Fn(usize) -> bool) -> [Vec<Batch>; 2] {
    let p = &layout.parts[part];
    let none = Bits::new(p.len());
    [Mat::Bone, Mat::Organ].map(|mat| {
        let mut keep = Bits::new(p.len());
        (0..p.len()).filter(|&i| p.mats[i] == mat && has(i)).for_each(|i| keep.set(i, true));
        let mut out = Vec::new();
        build(layout, part, &keep, &none, None, &mut out);
        ready(&out)
    })
}
fn whole(species: usize) -> Inner {
    let layout = Layout::of(species, 1);
    (0..layout.parts.len()).map(|i| inner(layout, i, |_| true)).collect()
}
pub fn of_state(layout: &Layout, state: &BodyState) -> Inner {
    (0..layout.parts.len()).map(|i| inner(layout, i, |v| !state.parts[i].gone.get(v))).collect()
}

/// Kinds that wear a layer of their own which the game gives no mod to make clear: clothes, wool.
/// For these only the insides are drawn.
const COVERED: [&str; 7] = ["villager", "zombie_villager", "sheep", "drowned", "stray", "bogged", "wolf"];
pub fn covered(kind: &str) -> bool {
    COVERED.contains(&kind.trim_start_matches("minecraft:"))
}

impl Scene {
    fn insides(&mut self, id: u32, species: usize) -> Arc<Inner> {
        if let Some(w) = self.wounds.get_mut(&id).filter(|w| w.species == species) {
            let (layout, state) = (w.layout, &w.state);
            return w.inner.get_or_insert_with(|| Arc::new(of_state(layout, state))).clone();
        }
        self.inner.entry(species).or_insert_with(|| Arc::new(whole(species))).clone()
    }
    /// Draws a living body's insides before the body itself, from its feet: a clear skin hides
    /// what is drawn in it later. They are where the body was a frame ago, or where its walk has
    /// it when the game won't pose it.
    pub fn insides_first(&mut self, e: &Frame, species: usize, covered: bool, draw: &mut dyn BlockEntityDrawContext) {
        let body = SPECIES[species].body;
        let places = if covered {
            body.parts.iter().map(|d| Some(Placed::rigid(super::gait(body.gait, d, e)))).collect()
        } else {
            self.places(e, species, None)
        };
        let scale = SPECIES[species].scale * e.scale;
        draw.push();
        draw.translate([0.0, (1.501 * scale) as f32, 0.0]);
        draw.scale([scale as f32; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], 180.0, [0.0; 3]);
        self.see_through(e, species, &places, draw);
        draw.pop();
    }
    /// Draws a living body's insides at its parts' places.
    fn see_through(&mut self, e: &Frame, species: usize, places: &[Option<Placed>], draw: &mut dyn BlockEntityDrawContext) {
        let inner = self.insides(e.id, species);
        let xray = self.xray;
        for (parts, at) in inner.iter().zip(places) {
            let Some(at) = at.filter(|a| !a.gone()) else { continue };
            draw.push();
            place_scaled(draw, &at);
            self::draw(draw, parts, species, xray);
            draw.pop();
        }
    }
}
pub fn draw(draw: &mut dyn BlockEntityDrawContext, parts: &[Vec<Batch>; 2], species: usize, xray: Xray) {
    draw.unlit(true);
    for (organs, all) in parts.iter().enumerate() {
        if xray.shows(organs == 1) {
            batches_of(draw, all, SPECIES[species].tissue, |p| if p == Paint::Bone { GLOW } else { 0xFF_FFFF });
        }
    }
    draw.unlit(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_goes_round_and_switches_on() {
        let mut x = Xray::default();
        x.next();
        assert!(x.on && x.show == Show::All && x.shows(true) && x.shows(false));
        x.next();
        assert!(x.show == Show::Bones && !x.shows(true) && x.shows(false));
        x.next();
        assert!(x.show == Show::Organs && x.shows(true) && !x.shows(false));
        x.next();
        assert_eq!(x.show, Show::All);
    }
    #[test]
    fn a_body_shows_its_bones_and_organs_and_what_is_gone_is_gone() {
        let at = |k: &str| crate::model::species_index(k).unwrap();
        for kind in ["minecraft:player", "minecraft:pig", "minecraft:horse"] {
            let all = whole(at(kind));
            assert!(all.iter().any(|p| !p[1].is_empty()), "{kind}");
            assert!(all.iter().filter(|p| !p[0].is_empty()).count() >= 5, "{kind}");
        }
        let layout = Layout::of(at("minecraft:player"), 1);
        let mut state = BodyState::whole(layout);
        state.lose(layout, 2);
        let left = of_state(layout, &state);
        assert!(left[2][0].is_empty() && !left[3][0].is_empty());
        assert!(covered("minecraft:sheep") && !covered("minecraft:cow"));
    }
}
