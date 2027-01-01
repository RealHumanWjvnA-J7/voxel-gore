//! Who gets splashed, and how it is washed off again.
use super::{Here, Scene, place_scaled};
use crate::blood::Jet;
use crate::math::{Rng, V3, add, dot, len, looking, mul, norm_or, ray_box, sub};
use crate::model::{Role, SPECIES, species_index};
use crate::ragdoll::Stand;
use crate::rig::Placed;
use crate::soil::{Grime, Soil, is_tool, meets};
use crate::stain::{Ground, Wet};
use crate::voxel::{BodyState, Layout};
use mod_api::{BlockEntityDrawContext, ClientHost, EquipmentSlot, Hand, LevelRef, ModelPart};

/// Ticks blood stays on a body that nothing washes.
const STAYS: u32 = 6000;
/// How far a splash reaches others, in blocks, and a jet out of a wound.
pub const SPLASHES: f64 = 3.6;
const JETS: f64 = 2.4;
/// Bodies whose spots are drawn anew in one tick.
const ANEW: usize = 8;

/// A body something can splash.
struct Target {
    id: u32,
    species: usize,
    stand: Stand,
    feet: V3,
    low: V3,
    high: V3,
}

/// Drops that fly one way from one place.
pub struct Spray {
    pub from: V3,
    pub dir: V3,
    /// How far they stray: 0 to 1.
    pub spread: f64,
    pub drops: usize,
    pub wide: f64,
    pub color: u32,
}

impl Scene {
    fn targets(&self, host: &dyn ClientHost, level: LevelRef, at: V3, reach: f64) -> Vec<Target> {
        let around = |by: f64| at.map(|v| v + by);
        let near = level.entities_in(host, around(-reach), around(reach)).unwrap_or_default();
        let target = |e: mod_api::EntityRef| {
            let species = species_index(&e.kind(host)?.id(host)).filter(|s| !SPECIES[*s].loose)?;
            let (feet, [low, high]) = (e.position(host)?, e.bounding_box(host)?);
            let seen = self.wounds.get(&e.id()).and_then(|w| w.seen.as_ref()).map(|s| s.0);
            let stand = match seen {
                Some(s) => s,
                None => Stand { yaw: e.rotation(host)?[0].into(), scale: SPECIES[species].scale, vel: [0.0; 3] },
            };
            Some(Target { id: e.id(), species, stand, feet, low, high })
        };
        near.into_iter().filter_map(target).take(24).collect()
    }
    fn wet(&mut self, t: &Target, from: V3, dir: V3, wide: f64, color: u32, rng: &mut Rng) -> bool {
        let layout = Layout::of(t.species, 1);
        let whole = BodyState::whole(layout);
        let (from, dir) = (t.stand.unplace(sub(from, t.feet)), t.stand.undir(dir));
        let Some((part, at)) = meets(layout, &whole, from, dir) else { return false };
        let soil = self.soiled.entry(t.id).or_insert_with(|| (t.species, Soil::default()));
        if soil.0 != t.species {
            *soil = (t.species, Soil::default());
        }
        soil.1.hit(layout, part, at, wide, color, self.now, rng);
        true
    }
    /// Who stands in the way of `s` gets it, but not the one it comes out of.
    pub fn spray(&mut self, host: &dyn ClientHost, level: LevelRef, ground: &dyn Ground, s: &Spray, reach: f64, rng: &mut Rng) {
        let all = self.targets(host, level, s.from, reach);
        let own = |t: &Target| (0..3).all(|a| (t.low[a] - 0.05..=t.high[a] + 0.05).contains(&s.from[a]));
        let others: Vec<&Target> = all.iter().filter(|t| !own(t)).collect();
        if others.is_empty() {
            return;
        }
        for _ in 0..s.drops {
            let dir = norm_or(add(mul(s.dir, 1.0 - s.spread), mul(rng.dir(), s.spread)), s.dir);
            let mut met: Vec<(f64, &Target)> = others
                .iter()
                .filter_map(|t| Some((ray_box(s.from, dir, t.low, t.high)?.0, *t)))
                .filter(|(far, _)| (0.0..reach).contains(far))
                .collect();
            met.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (far, t) in met {
                // Fewer arrive the further off.
                if rng.unit() > 1.15 - far / reach || ground.meets(s.from, add(s.from, mul(dir, far))).is_some() {
                    break;
                }
                if self.wet(t, s.from, dir, s.wide * (0.7 + 0.6 * rng.unit()), s.color, rng) {
                    break;
                }
            }
        }
    }
    /// The one that was hit is bloody around the wound.
    #[allow(clippy::too_many_arguments)]
    pub fn bloody(&mut self, host: &dyn ClientHost, level: LevelRef, id: u32, at: V3, dir: V3, much: f64, color: u32, rng: &mut Rng) {
        let Some(t) = self.targets(host, level, at, 2.5).into_iter().find(|t| t.id == id) else { return };
        for _ in 0..(2.0 + much * 7.0) as usize {
            let off = mul(rng.dir(), 0.05 + 0.2 * much);
            self.wet(&t, sub(add(at, off), mul(dir, 1.2)), dir, 1.6 + 3.0 * much, color, rng);
        }
    }
    /// Whoever struck close by has it on what they hold.
    pub fn bloody_hands(&mut self, host: &dyn ClientHost, level: LevelRef, victim: u32, at: V3, much: f64, color: u32) {
        for t in self.targets(host, level, at, 4.0).iter().filter(|t| t.id != victim) {
            let Some(e) = host.entity(t.id) else { continue };
            let (Some(eye), Some(look)) = (e.eye_position(host), e.rotation(host).map(looking)) else { continue };
            let way = sub(at, eye);
            if len(way) > 4.2 || dot(norm_or(way, look), look) < 0.85 {
                continue;
            }
            let Some(item) = self.held(host, t.id) else { continue };
            if is_tool(&item) {
                self.grime.entry((t.id, item)).or_default().add(0.18 + much * 0.6, color);
            }
        }
    }
    fn held(&self, host: &dyn ClientHost, id: u32) -> Option<String> {
        let living = host.living(host.entity(id)?)?;
        Some(living.hand_item(host, Hand::Main)?.item().id(host))
    }
    pub fn grime_of(&self, host: &dyn ClientHost, id: u32) -> Option<Grime> {
        if self.grime.is_empty() {
            return None;
        }
        self.grime.get(&(id, self.held(host, id)?)).copied().filter(|g| g.much > 0.05)
    }

    /// What leaves wounds lands on who is near, and runs down their own skin.
    pub fn soil_by(&mut self, host: &dyn ClientHost, level: LevelRef, ground: &Here, jets: &[Jet], rng: &mut Rng) {
        for j in jets.iter().filter(|j| j.stains && j.speed > 0.12) {
            if rng.unit() < 0.3 {
                let s = Spray { from: j.at, dir: j.dir, spread: j.spread + 0.1, drops: 1, wide: 1.8, color: j.color };
                self.spray(host, level, ground, &s, JETS, rng);
            }
        }
        if !self.now.is_multiple_of(6) {
            return;
        }
        let looks = self.looks;
        let leaks: Vec<(u32, usize, usize, V3, u32)> = self
            .wounds
            .iter()
            .filter(|(_, w)| w.shown && w.pressure > 2.0 && !SPECIES[w.species].loose && SPECIES[w.species].tissue.bleeds())
            .filter_map(|(id, w)| {
                let m = super::pick(&w.mouths, rng)?;
                Some((*id, w.species, m.piece, m.at, looks?.color(SPECIES[w.species].tissue)))
            })
            .collect();
        for (id, species, part, at, color) in leaks {
            let soil = self.soiled.entry(id).or_insert_with(|| (species, Soil::default()));
            soil.1.hit(Layout::of(species, 1), part, at, 2.2, color, self.now, rng);
        }
    }

    /// Water, rain and time; and spots that changed are made ready to draw.
    pub fn tend(&mut self, host: &dyn ClientHost, ground: &Here, rng: &mut Rng) {
        let now = self.now;
        if now.is_multiple_of(10) {
            let wet = |id: u32| {
                let e = host.entity(id)?;
                let [_, tall] = e.dimensions(host)?;
                Some(ground.wet(add(e.position(host)?, [0.0, tall * 0.5, 0.0])))
            };
            self.soiled.retain(|id, (_, s)| {
                match wet(*id) {
                    // Gone out of sight; `left` tells when for good.
                    None | Some(Wet::Dry) => {}
                    Some(Wet::Rain) => s.wash(0.05, rng),
                    Some(Wet::Water) => s.wash(0.3, rng),
                }
                if now.is_multiple_of(100) {
                    s.fade(now, STAYS, rng);
                }
                !s.clean()
            });
            self.grime.retain(|(id, _), g| {
                g.much -= match wet(*id) {
                    Some(Wet::Rain) => 0.05,
                    Some(Wet::Water) => 0.3,
                    _ => 0.0016,
                };
                g.much > 0.0
            });
        }
        let Self { soiled, wounds, .. } = self;
        for (id, (species, s)) in soiled.iter_mut().filter(|s| s.1.1.stale).take(ANEW) {
            let living = host.entity(*id).and_then(|e| host.living(e));
            // Of others than this player a client knows only what their wounds tell.
            let shown = wounds.get(id).map_or(0, |w| w.clothed.len());
            let has = |slot| shown > 0 || living.is_some_and(|l| l.equipment(host, slot).is_some());
            let [head, chest, legs, feet] =
                [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet].map(has);
            let worn = |r: Role| match r {
                Role::Head => head,
                Role::Torso => chest || legs,
                Role::Arm(_) => chest,
                Role::Leg(_) => legs || feet,
                Role::Extra => false,
            };
            match wounds.get(id).filter(|w| w.species == *species) {
                Some(w) => {
                    let gone: Vec<_> = w.state.parts.iter().map(|p| Some(&p.gone)).collect();
                    s.draw_anew(w.layout, worn, &gone, now);
                }
                None => s.draw_anew(Layout::of(*species, 1), worn, &[], now),
            }
        }
    }
    /// The spots on a living body.
    pub fn spots(&self, id: u32, species: usize, places: &[Option<Placed>], draw: &mut dyn BlockEntityDrawContext) {
        let Some((_, s)) = self.soiled.get(&id).filter(|s| s.0 == species) else { return };
        for (films, at) in s.ready.iter().zip(places) {
            let Some(at) = at.filter(|a| !a.gone() && !films.is_empty()) else { continue };
            draw.push();
            place_scaled(draw, &at);
            films_of(draw, films, 0xFF_FFFF);
            draw.pop();
        }
    }
}
pub fn films_of(draw: &mut dyn BlockEntityDrawContext, films: &[(u32, ModelPart)], tint: u32) {
    for (color, part) in films {
        draw.model_part(part, "voxel_gore:entity/fluid", super::times(*color, tint));
    }
}
