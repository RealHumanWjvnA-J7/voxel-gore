//! Hats that come off: a knock on the head or a fall throws them, and they tumble and come to rest
//! like any loose thing. The game lets a mod draw a textured model only along with an entity, so a
//! hat is drawn with whoever lost it.
use super::{Here, Scene, place};
use crate::dress::{Outfit, hatted};
use crate::gibs::{Kind, Loose};
use crate::math::{Pose, Quat, Rng, V3, add, mul, norm_or, sub};
use crate::model::SPECIES;
use crate::ragdoll::Stand;
use mod_api::{BlockEntityDrawContext, ClientHost};

/// Voxels of a texel a head has to lose for its hat to go.
const KNOCKED: f64 = 10.0;
/// Ticks a blow is remembered for.
const LATELY: u32 = 12;

pub struct Hat {
    outfit: Outfit,
    species: usize,
    head: usize,
    /// Its middle in the head's frame, in texels, and how large the head was.
    middle: V3,
    scale: f64,
    body: Loose,
}
impl Hat {
    /// Takes `outfit` off a head whose frame is at `at` in the world.
    pub fn off(outfit: Outfit, species: usize, head: usize, at: Pose, scale: f64, v: V3, rng: &mut Rng) -> Self {
        let (lo, hi) = outfit.span(&SPECIES[species].body.parts[head]);
        let texel = scale / 16.0;
        let middle = mul(add(lo, hi), 0.5);
        let pose = Pose { p: at.apply(mul(middle, texel)), q: at.q };
        let size = mul(sub(hi, lo), texel);
        let spin = mul(rng.dir(), 0.12 + 0.25 * rng.unit());
        Self { outfit, species, head, middle, scale, body: Loose::new(Kind::Hat, pose, size, v, spin) }
    }
    pub fn kick(&mut self, low: V3, high: V3, vel: V3) {
        self.body.kick(low, high, vel);
    }
    fn draw(&self, from: V3, turn: Quat, partial: f64, seed: i32, draw: &mut dyn BlockEntityDrawContext) {
        let pose = self.body.at(partial);
        draw.push();
        place(draw, turn.unrotate(sub(pose.p, from)), turn.conj().then_local(pose.q));
        draw.scale([self.scale as f32; 3]);
        draw.translate(self.middle.map(|v| (-v / 16.0) as f32));
        self.outfit.draw(&SPECIES[self.species].body.parts[self.head], seed, 0xFF_FFFF, draw);
        draw.pop();
    }
}

/// Whether a hat leaves a head of its own as its wearer falls for good: most do, helmets sit tighter.
fn falls_off(of: u32, helmet: bool) -> bool {
    let dice = of.wrapping_mul(0x9E37_79B9) >> 16 & 0xFF;
    dice < if helmet { 115 } else { 200 }
}

impl Scene {
    /// Whether the hat of `of` goes now. `missing` is what its head lost.
    pub fn loses_hat(&self, of: u32, species: usize, missing: f64, living: bool, helmet: bool) -> bool {
        match living {
            // The living keep what the game itself draws on them.
            true => missing >= KNOCKED && !helmet && hatted(SPECIES[species].kind),
            false => missing >= KNOCKED || falls_off(of, helmet),
        }
    }
    /// How a hat flies that leaves now: along with the blow, and up.
    pub fn thrown(&self, of: u32, rng: &mut Rng) -> V3 {
        let blow = self.struck.get(&of).filter(|s| self.now.wrapping_sub(s.0) < LATELY).map_or([0.0; 3], |s| s.1);
        add(mul(norm_or(blow, [0.0; 3]), 0.16), add(mul(rng.dir(), 0.05), [0.0, 0.17, 0.0]))
    }
    /// Where the frame of a head that isn't a ragdoll's is, about.
    pub fn head_of(&self, host: &dyn ClientHost, id: u32, species: usize, head: usize) -> Option<(Pose, f64)> {
        let e = host.entity(id)?;
        let feet = e.position(host)?;
        let seen = self.wounds.get(&id).and_then(|w| w.seen.as_ref());
        let (stand, pose) = match seen {
            Some((stand, poses)) => (*stand, *poses.get(head)?),
            None => {
                let yaw = e.rotation(host)?[0].into();
                (Stand { yaw, scale: SPECIES[species].scale, vel: [0.0; 3] }, SPECIES[species].body.parts[head].rest())
            }
        };
        Some((Pose { p: add(feet, stand.place(pose.p)), q: stand.turn().then_local(pose.q) }, stand.scale))
    }
    /// One tick of them all.
    pub fn hats_tick(&mut self, host: &dyn ClientHost, ground: &Here, rng: &mut Rng) {
        let now = self.now;
        self.struck.retain(|_, s| now.wrapping_sub(s.0) < LATELY);
        let mut hats = std::mem::take(&mut self.hats);
        hats.retain(|of, _| {
            self.lying.contains_key(of) || self.lying.values().any(|l| l.remains.victim == *of) || host.entity(*of).is_some()
        });
        for h in hats.values_mut() {
            h.body.tick(ground, rng, now);
        }
        self.hats = hats;
        if now.is_multiple_of(200) {
            let mut bare = std::mem::take(&mut self.bare);
            bare.retain(|of| self.lying.contains_key(of) || self.lying.values().any(|l| l.remains.victim == *of) || host.entity(*of).is_some());
            self.bare = bare;
        }
    }
    /// Draws the hat of `of`. `from` is where what is drawn now stands in the world, and `turn` how it
    /// is turned.
    pub fn hat(&self, of: u32, from: V3, turn: Quat, partial: f64, draw: &mut dyn BlockEntityDrawContext) {
        if let Some(h) = self.hats.get(&of) {
            h.draw(from, turn, partial, of as i32, draw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::len;

    #[test]
    fn most_hats_fall_and_fewer_helmets() {
        let off = |helmet| (1..400).filter(|i| falls_off(*i, helmet)).count();
        assert!((250..370).contains(&off(false)), "{}", off(false));
        assert!((130..230).contains(&off(true)), "{}", off(true));
    }
    #[test]
    fn a_hat_is_where_it_was_worn_as_it_comes_off() {
        let villager = crate::model::species_index("minecraft:villager").unwrap();
        let head = SPECIES[villager].body.parts.iter().position(|p| p.role == crate::model::Role::Head).unwrap();
        let stand = Stand { yaw: 70.0, scale: 0.9375, vel: [0.0; 3] };
        let rest = SPECIES[villager].body.parts[head].rest();
        let at = Pose { p: stand.place(rest.p), q: stand.turn().then_local(rest.q) };
        // Any place on the head is where the body itself has it.
        let v = [2.0, -7.0, -3.0];
        let own = stand.place(rest.apply(v));
        assert!(len(sub(at.apply(mul(v, stand.scale / 16.0)), own)) < 1e-9);
    }
}
