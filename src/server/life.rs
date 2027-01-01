//! Who lives on, who goes down, who gets up again and who dies: by their vitals, and not by the
//! game's health alone.
//!
//! A weapon's hit never kills by itself. It is kept from taking the last of a mob's health, the
//! body is carved, and what is left of it decides. A mob that can't stay up becomes a ragdoll
//! while it lives: its own mind rests, its body lies, and it may stand up again as what it was.
use super::{Config, Lying, NotedHit, Ragdoll, World, hostile, lock, stand, watched};
use crate::cut::Blow;
use crate::damage::{Class, HitInfo, Wound};
use crate::dress::worn;
use crate::math::{V3, len, mul, norm_or, sub};
use crate::model::{Role, SPECIES, species_index};
use crate::nerve::Life;
use crate::ragdoll::{Assembly, assemble};
use crate::state::{Phase, REMAINS, Remains};
use crate::vitals::{Act, Chart, Doing, FINISHED, Fate, LIMBS, Parts, Sort, Vitals};
use crate::voxel::{Bits, BodyState, Layout};
use mod_api::{EntityRef, Holder, HurtSource, ServerHost, ToClient};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, OnceLock};

pub static CHART: OnceLock<ToClient<Chart>> = OnceLock::new();
/// Mobs this mod kills this moment: their last hit is let through.
static DOOMED: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(Mutex::default);

/// Ticks between two looks at everybody's vitals.
const LOOK: u64 = 10;
/// The most creatures whose vitals are kept.
const MOST: usize = 600;
/// How long one lies that won't get up, in seconds, before it gives in.
const GIVES_IN: f64 = 32.0;
/// One lower than this dies of a hit that takes its health, as the game has it.
const TINY: f64 = 0.55;
/// How far off others see what happens, in blocks.
const SEES: f64 = 9.0;
/// The share of its health one has that stood up again.
const STOOD: f32 = 0.35;

/// What is known of one creature.
pub struct Tracked {
    entity: EntityRef,
    pub vitals: Vitals,
    /// What it was slowed by last.
    slowed: f64,
    /// Who hurt it last, and how.
    by: Option<EntityRef>,
    how: String,
}
/// A body that lies and isn't dead.
pub struct Down {
    pub entity: EntityRef,
    ticks: u64,
    /// What it took since it went down.
    taken: f64,
    /// The tick the game last told of a hit on it.
    pub hit_at: u64,
}

/// What no body is carved by: these kill as they always did, so that what people built to kill
/// mobs goes on working.
fn bodily(config: &Config, damage_type: &str) -> bool {
    let plain = ["minecraft:fall", "minecraft:cramming", "minecraft:in_wall", "minecraft:fly_into_wall"];
    let wound = config.hits.classify(&HitInfo { damage_type, has_attacker: true, has_direct: true, ..HitInfo::default() });
    wound.class != Class::None && !plain.contains(&damage_type)
}
/// Whether this kind lives by its vitals.
fn lives_by_them(config: &Config, kind: &str) -> bool {
    config.vitals && kind != "minecraft:player" && species_index(kind).is_some_and(|s| SPECIES[s].vital())
}

/// Whether this mod is killing it this moment.
pub fn doomed(id: i32) -> bool {
    lock(&DOOMED).contains(&(id.max(0) as u32))
}
/// Keeps a weapon's hit from killing by itself. Gives what the hit would have done, if it had.
pub fn soften(config: &Config, e: &mut mod_api::LivingDamagePreEvent<'_>, health: f32) -> Option<f32> {
    let HurtSource { damage_type, causing, .. } = *e.source;
    let (id, raw) = (e.entity.max(0) as u32, e.container.new_damage());
    let spared = raw.is_finite()
        && raw >= health
        && health > 0.0
        && causing != 0
        && lives_by_them(config, e.kind)
        && bodily(config, damage_type)
        && !lock(&DOOMED).contains(&id);
    if !spared {
        return None;
    }
    // A sliver is left, and a sliver taken, so that it still counts as a hit.
    e.container.set_new_damage(if health > 1.0 { health - 0.5 } else { health * 0.5 });
    Some(raw)
}

/// What is left of a body by its pieces: those that hang together with the most of its trunk.
pub fn state_of(layout: &Layout, parts: &Assembly) -> BodyState {
    let n = parts.pieces.len();
    let trunk = (0..n)
        .filter(|&i| layout.parts[usize::from(parts.pieces[i].part)].def.role == Role::Torso)
        .max_by_key(|&i| parts.pieces[i].keep.count());
    let mut with = vec![false; n];
    if let Some(t) = trunk {
        with[t] = true;
    }
    for _ in 0..parts.joints.len() {
        for j in &parts.joints {
            let (a, b) = (usize::from(j.a), usize::from(j.b));
            (with[a], with[b]) = (with[a] | with[b], with[a] | with[b]);
        }
    }
    let mut out = BodyState::whole(layout);
    for (pi, p) in out.parts.iter_mut().enumerate() {
        p.gone = Bits::full(layout.parts[pi].len());
    }
    for f in parts.pieces.iter().zip(&with).filter(|w| *w.1).map(|w| w.0) {
        let p = &mut out.parts[usize::from(f.part)];
        f.keep.ones().for_each(|i| p.gone.set(i, false));
        f.hurt.ones().for_each(|i| p.hurt.set(i, true));
    }
    out
}

impl World {
    fn track(&mut self, host: &dyn ServerHost, e: EntityRef, kind: &str) -> Option<&mut Tracked> {
        if self.tracked.len() >= MOST && !self.tracked.contains_key(&e.id()) {
            return None;
        }
        let new = || Tracked { entity: e, vitals: vitals_of(host, e, kind), slowed: 0.0, by: None, how: String::new() };
        Some(self.tracked.entry(e.id()).or_insert_with(new))
    }
    /// Those around see it.
    fn witness(&mut self, host: &dyn ServerHost, victim: EntityRef, kind: &str, much: f64, died: bool) {
        // Not for every pellet of a shot.
        if !died && self.tick.saturating_sub(self.seen_at) < 6 {
            return;
        }
        self.seen_at = self.tick;
        let (Some(level), Some(at)) = (victim.level(host), victim.position(host)) else { return };
        let near = level.entities_in(host, at.map(|v| v - SEES), at.map(|v| v + SEES)).unwrap_or_default();
        for e in near.into_iter().filter(|e| *e != victim).take(40) {
            let Some(own) = e.kind(host).map(|k| k.id(host)).filter(|_| host.mob(e).is_some()) else { continue };
            if let Some(t) = self.track(host, e, &own) {
                t.vitals.saw(much, died, own == kind);
            }
        }
    }

    /// A living body was hit: `left` is what there is of it and `torn` what the hit took, in
    /// voxels of a texel.
    #[allow(clippy::too_many_arguments)]
    pub fn suffers(&mut self, host: &mut dyn ServerHost, config: &Config, e: EntityRef, hit: &NotedHit, ratio: f64, torn: f64, left: Parts, limb: bool) {
        let by = host.entity(hit.causing);
        let Some(t) = self.track(host, e, &hit.kind) else {
            if hit.spared {
                kill(host, e, &hit.damage_type, by);
            }
            return;
        };
        t.vitals.hit(ratio, torn, left);
        (t.by, t.how) = (by.or(t.by), hit.damage_type.clone());
        let fate = t.vitals.fate();
        let vital = lives_by_them(config, &hit.kind);
        self.witness(host, e, &hit.kind, ratio.min(1.0), false);
        if !vital || e.is_alive(host) != Some(true) {
            return;
        }
        if limb
            && !hit.spared
            && let Some(living) = host.living(e)
            && let Some(health) = living.health(host)
        {
            // An arm isn't the heart.
            living.set_health(host, health + hit.damage * LIMBS as f32);
            if let Some(w) = self.wounded.get_mut(&e.id()) {
                w.health = health + hit.damage * LIMBS as f32;
            }
        }
        // Far more than it could bear; and nobody steps on a silverfish twice.
        let tiny = e.dimensions(host).is_some_and(|d| d[1] < TINY);
        let crushed = hit.spared && (tiny || f64::from(hit.damage) > f64::from(hit.max_health) * 1.6);
        match fate {
            Fate::Dies => kill(host, e, &hit.damage_type, by),
            _ if crushed => kill(host, e, &hit.damage_type, by),
            Fate::Drops => self.knock(host, config, e, &hit.kind, hit.spared),
            Fate::Stands if hit.spared => self.knock(host, config, e, &hit.kind, true),
            Fate::Stands => {}
        }
    }
    /// One without a body of voxels was hit.
    pub fn suffers_plain(&mut self, host: &dyn ServerHost, e: EntityRef, hit: &NotedHit, ratio: f64) {
        let tall = e.dimensions(host).map_or(1.8, |d| d[1]);
        let high = match (&hit.impact, e.position(host)) {
            (Some(i), Some(p)) => ((i.at[1] - p[1]) / tall).clamp(0.0, 1.0),
            _ => 0.3 + 0.5 * f64::from(hit.damage.to_bits() % 97) / 97.0,
        };
        let by = host.entity(hit.causing);
        let Some(t) = self.track(host, e, &hit.kind) else { return };
        let mut left = t.vitals.parts;
        // Nobody knows where its organs are: by how high up it was hit.
        let much = (ratio * 0.5).min(0.6);
        match high {
            h if h > 0.8 => left.brain = (left.brain - much).max(0.0),
            h if h > 0.6 => left.heart = (left.heart - much * 0.6).max(0.0),
            h if h > 0.3 => left.organs = (left.organs - much).max(0.0),
            _ => left.spine = (left.spine - much * 0.3).max(0.0),
        }
        t.vitals.hit(ratio, 30.0 * ratio, left);
        t.by = by.or(t.by);
        self.witness(host, e, &hit.kind, ratio.min(1.0), false);
    }
    /// A hit that was kept from killing found no body to go by: then it kills after all.
    pub fn unspared(host: &mut dyn ServerHost, hit: &NotedHit) {
        if hit.spared
            && let Some(e) = host.entity(hit.entity)
        {
            let by = host.entity(hit.causing);
            kill(host, e, &hit.damage_type, by);
        }
    }

    /// It can't stay up: it falls, alive.
    fn knock(&mut self, host: &mut dyn ServerHost, config: &Config, e: EntityRef, kind: &str, spent: bool) {
        if self.down(e.id()).is_some() {
            return;
        }
        let Some((vitals, by, how)) = self.tracked.get(&e.id()).map(|t| (t.vitals, t.by, t.how.clone())) else { return };
        let falls = config.knockdowns && config.ragdolls == crate::config::Ragdolls::Jointed;
        let laid = falls && self.lay_down(host, config, e, kind, &vitals).is_some();
        if !laid && spent {
            kill(host, e, &how, by);
        }
    }
    fn lay_down(&mut self, host: &mut dyn ServerHost, config: &Config, e: EntityRef, kind: &str, v: &Vitals) -> Option<()> {
        let species = species_index(kind)?;
        let (level, feet, mob) = (e.level(host)?, e.position(host)?, host.mob(e)?);
        if !watched(host, level, feet) {
            return None;
        }
        let stand = stand(host, e, species);
        let (layout, state, blow) = match self.wounded.get(&e.id()) {
            Some(w) => (w.layout, w.state.clone(), w.blow.filter(|b| self.tick - b.0 <= 5).map(|b| (b.1, b.2))),
            None => {
                let layout = Layout::of(species, SPECIES[species].fineness(config.voxels()));
                (layout, BodyState::whole(layout), None)
            }
        };
        let parts = assemble(layout, &state, true);
        if parts.pieces.is_empty() {
            return None;
        }
        let life = Life {
            seconds: GIVES_IN,
            seed: e.id() ^ (self.tick as u32).rotate_left(16),
            wound: blow.map(|(at, _)| stand.unplace(at)),
            hard: blow.map_or(0.0, |(_, push)| len(push)),
            living: true,
            rises: rises(layout, &state, v),
        };
        let remains = Remains {
            layout,
            victim: e.id(),
            skin: super::skin(host, e),
            coat: super::coat_of(host, e),
            baby: super::baby(host, e),
            hostile: hostile(host, e),
            origin: feet,
            stand,
            parts,
            life,
            worn: worn(host, e),
        };
        let down = Down { entity: e, ticks: 0, taken: 0.0, hit_at: 0 };
        self.lay(host, config, level, remains, 0, Some(down), |d| match blow {
            Some((at, push)) => d.strike(at, mul(push, 0.8), 0.0),
            None => d.strike([0.05, 1.0, 0.03], [0.3, 0.0, 0.4], 0.0),
        })?;
        // Who rode it, or what it rode, goes on without it.
        if e.is_vehicle(host) == Some(true) {
            e.eject_passengers(host);
        }
        if e.is_passenger(host) == Some(true) {
            e.stop_riding(host);
        }
        mob.stop(host);
        let _ = mob.set_ai_paused(host, true);
        Some(())
    }
    pub fn down(&self, id: u32) -> Option<usize> {
        self.lying.iter().position(|l| l.living.as_ref().is_some_and(|d| d.entity.id() == id))
    }

    /// A hit on a mob that lies lands on its body where that is.
    #[allow(clippy::too_many_arguments)]
    pub fn hit_down(&mut self, host: &mut dyn ServerHost, config: &Config, i: usize, hit: &NotedHit, wound: Wound, from: V3, dir: V3, ratio: f64) {
        let Some(at) = self.lying[i].place() else { return };
        let origin = self.lying[i].remains.origin;
        let met = |dir: V3| self.lying[i].body().meet(sub(from, origin), dir, 64.0).is_some();
        // What was aimed at the mob's upright box meets the body that lies there.
        let dir = if met(dir) { dir } else { norm_or(sub(at, from), dir) };
        let blow = Blow {
            wound,
            from,
            dir,
            reach: len(sub(at, from)) + 3.0,
            ratio,
            seed: self.tick.wrapping_mul(0x9E37_79B9) ^ u64::from(hit.entity),
            dismember: config.dismember,
        };
        let by = host.entity(hit.causing);
        let now = self.tick;
        let Some(d) = &mut self.lying[i].living else { return };
        d.hit_at = now;
        let e = d.entity;
        if !self.lying[i].cut(host, config, &blow) {
            let gone = self.lying.remove(i);
            gone.entity.discard(host);
            kill(host, e, &hit.damage_type, by);
            return;
        }
        self.hurt_down(host, i, ratio, &hit.damage_type, by);
    }
    /// What a cut did to one that lies and lives.
    pub fn hurt_down(&mut self, host: &mut dyn ServerHost, i: usize, ratio: f64, how: &str, by: Option<EntityRef>) {
        let l = &mut self.lying[i];
        let layout = l.remains.layout;
        let Some(d) = &mut l.living else { return };
        d.taken += ratio;
        let (e, taken) = (d.entity, d.taken);
        let state = state_of(layout, &l.remains.parts);
        let left = Parts::of(layout, &state);
        let mut torn = 0.0;
        if let Some(w) = self.wounded.get_mut(&e.id()) {
            torn = state.gone().saturating_sub(w.state.gone()) as f64 / layout.fineness();
            w.state = state.clone();
            w.save(host);
        }
        let Some(t) = self.tracked.get_mut(&e.id()) else {
            kill(host, e, how, by);
            return;
        };
        t.vitals.hit(ratio, torn, left);
        t.by = by.or(t.by);
        if !how.is_empty() {
            how.clone_into(&mut t.how);
        }
        if t.vitals.fate() == Fate::Dies || taken > FINISHED {
            let (how, by) = (t.how.clone(), t.by);
            kill(host, e, &how, by);
            return;
        }
        let chance = rises(layout, &state, &t.vitals);
        let l = &mut self.lying[i];
        l.relive(host, Life { rises: chance, ..l.remains.life });
    }

    /// It died while it lay: it is only a body now. True when there was one.
    pub fn died_down(&mut self, host: &mut dyn ServerHost, config: &Config, id: u32, burnt: u8) -> bool {
        let Some(i) = self.down(id) else { return false };
        let seed = self.tick as u32;
        let l = &mut self.lying[i];
        l.living = None;
        l.burnt = l.burnt.max(burnt);
        let life = Life { seconds: config.struggles() * 0.7, living: false, rises: 0.0, hard: 0.0, seed: l.remains.life.seed ^ seed, ..l.remains.life };
        l.doll.lived = 0;
        l.relive(host, life);
        true
    }

    /// Once a tick: where those that lie are, and whether they stand again.
    pub fn watch(&mut self, host: &mut dyn ServerHost, config: &Config) {
        let now = self.tick;
        let mut up = Vec::new();
        let mut over = Vec::new();
        for (i, l) in self.lying.iter_mut().enumerate() {
            let Some(at) = l.place() else { continue };
            let Some(d) = &mut l.living else { continue };
            d.ticks += 1;
            let e = d.entity;
            if e.is_alive(host) != Some(true) {
                // `death` tells of one that died; one that went otherwise leaves no body.
                if e.position(host).is_none() {
                    over.push(i);
                }
                continue;
            }
            if l.doll.stood || SPECIES[l.remains.layout.species].legless() && comes_round(&l.remains.life, d.ticks) {
                up.push(i);
                continue;
            }
            if d.ticks as f64 > GIVES_IN * 20.0 - 10.0 {
                over.push(i);
                continue;
            }
            // The mob itself is where its body is, so that it is found and hit there.
            if (now + u64::from(e.id())).is_multiple_of(4) {
                let to = [at[0], l.doll.lowest() + l.remains.origin[1] + 0.02, at[2]];
                if e.position(host).is_some_and(|p| len(sub(p, to)) > 0.4) {
                    e.teleport_to(host, to, None);
                    e.set_velocity(host, [0.0; 3]);
                }
            }
        }
        for i in up.into_iter().chain(over.iter().copied()).collect::<std::collections::BTreeSet<_>>().into_iter().rev() {
            if over.contains(&i) {
                let gone = self.lying[i].living.as_ref().map(|d| d.entity);
                match gone {
                    Some(e) if e.is_alive(host) == Some(true) => {
                        let (how, by) = self.tracked.get(&e.id()).map_or((String::new(), None), |t| (t.how.clone(), t.by));
                        kill(host, e, &how, by);
                    }
                    _ => {
                        let l = self.lying.remove(i);
                        l.entity.discard(host);
                    }
                }
            } else {
                self.stand_up(host, config, i);
            }
        }
        if now.is_multiple_of(LOOK) {
            self.look(host, config);
        }
    }
    fn stand_up(&mut self, host: &mut dyn ServerHost, config: &Config, i: usize) {
        let l = self.lying.remove(i);
        let (Some(d), Some(at)) = (&l.living, l.place()) else { return };
        let e = d.entity;
        let low = l.doll.lowest() + l.remains.origin[1];
        let ahead = l.doll.facing();
        let yaw = (-ahead[0]).atan2(ahead[2]).to_degrees() as f32;
        e.teleport_to(host, [at[0], low + 0.02, at[2]], Some([yaw, 0.0]));
        l.entity.discard(host);
        wake(host, e);
        let Some(living) = host.living(e) else { return };
        let max = living.max_health(host).unwrap_or(20.0);
        let health = living.health(host).unwrap_or(0.0).max(max * STOOD);
        living.set_health(host, health);
        if let Some(w) = self.wounded.get_mut(&e.id()) {
            w.state = state_of(l.remains.layout, &l.remains.parts);
            // Its health rose by its own will, and no wound closes by that.
            w.health = health;
            w.blow = None;
            w.save(host);
            w.limbs(host, config.leg_loss, config.arm_loss);
        }
    }

    /// Everybody's vitals, twice a second.
    fn look(&mut self, host: &mut dyn ServerHost, config: &Config) {
        let ids: Vec<u32> = self.tracked.keys().copied().collect();
        for id in ids {
            let Some(t) = self.tracked.get_mut(&id) else { continue };
            let e = t.entity;
            if e.is_alive(host) != Some(true) {
                self.tracked.remove(&id);
                continue;
            }
            t.vitals.step();
            let (fate, slows) = (t.vitals.fate(), t.vitals.slows());
            let (how, by, well) = (t.how.clone(), t.by, t.vitals.well());
            if let Some(living) = host.living(e).filter(|_| (slows - t.slowed).abs() > 0.06 || slows < 0.02 && t.slowed > 0.0)
                && config.vitals
                && living.player(host).is_none()
            {
                t.slowed = if slows < 0.02 { 0.0 } else { slows };
                super::modifier(host, living, "minecraft:movement_speed", "pain", -t.slowed);
            }
            let Some(kind) = e.kind(host).map(|k| k.id(host)) else { continue };
            let lies = self.down(id);
            if lives_by_them(config, &kind) {
                match (fate, lies) {
                    (Fate::Dies, _) => kill(host, e, &how, by),
                    (Fate::Drops, None) => self.knock(host, config, e, &kind, false),
                    (_, Some(i)) => {
                        // It bled on: it may have no strength left to get up.
                        let l = &mut self.lying[i];
                        let chance = self.tracked.get(&id).map_or(0.0, |t| {
                            rises(l.remains.layout, &state_of(l.remains.layout, &l.remains.parts), &t.vitals)
                        });
                        if chance < 0.05 && l.remains.life.rises >= 0.05 {
                            l.relive(host, Life { rises: 0.0, ..l.remains.life });
                        }
                    }
                    _ => {}
                }
            }
            if well && lies.is_none() && !self.wounded.contains_key(&id) {
                self.tracked.remove(&id);
            }
        }
    }
    /// Its wounds close as its health comes back.
    pub fn mended(&mut self, id: u32, left: Parts, share: f64) {
        if let Some(t) = self.tracked.get_mut(&id) {
            t.vitals.mends(left, share);
        }
    }
    /// A death is seen by those around.
    pub fn mourned(&mut self, host: &dyn ServerHost, e: EntityRef, kind: &str) {
        self.witness(host, e, kind, 1.0, true);
        self.tracked.remove(&e.id());
    }

    /// What one that lies is at.
    fn lying_act(&self, i: usize, v: &Vitals) -> Act {
        let l = &self.lying[i];
        let out = v.parts.brain < 0.6 || v.sort == Sort::Alive && v.fate() == Fate::Drops && l.remains.life.rises < 0.05;
        match () {
            () if out => Act::Unconscious,
            () if l.doll.rising() => Act::GettingUp,
            () if v.loss > 0.5 => Act::BleedingOut,
            () => Act::LyingDown,
        }
    }
    /// Players ask how those are that they look at.
    pub fn charts(&mut self, host: &mut dyn ServerHost, asked: Vec<(u128, u32)>) {
        for (uuid, id) in asked {
            let (Some(player), Some(e)) = (host.player(uuid), host.entity(id)) else { continue };
            if host.living(e).is_none() || e.level(host) != player.entity().level(host) {
                continue;
            }
            let Some(kind) = e.kind(host).map(|k| k.id(host)) else { continue };
            let vitals = self.tracked.get(&id).map_or_else(|| vitals_of(host, e, &kind), |t| t.vitals);
            let (living, down) = (host.living(e), self.down(id));
            let doing = Doing {
                hunts: host.mob(e).is_some_and(|m| m.target(host).is_some()),
                tame: living.and_then(|l| l.is_tamed(host)) == Some(true),
                baby: living.and_then(|l| l.baby(host)) == Some(true),
                down: down.is_some(),
                act: match down {
                    Some(i) => self.lying_act(i, &vitals),
                    None => super::doing::act(host, e, &kind),
                },
            };
            if let Some(token) = CHART.get() {
                let _ = token.send(host, player, &vitals.chart(id, doing));
            }
        }
    }
}

/// The vitals of a creature nothing is known of: it is well.
fn vitals_of(host: &dyn ServerHost, e: EntityRef, kind: &str) -> Vitals {
    let [wide, tall] = e.dimensions(host).unwrap_or([0.6, 1.8]);
    let tissue = species_index(kind).map(|s| SPECIES[s].tissue);
    Vitals::new(Sort::of(kind, tissue), wide, tall)
}
/// How likely a try to get up is to end on its feet.
fn rises(layout: &Layout, state: &BodyState, v: &Vitals) -> f64 {
    // The game can't draw one of these without the limb it lost.
    let maimed = SPECIES[layout.species].loose && Parts::of(layout, state).lame > 0.0;
    if maimed { 0.0 } else { v.may_rise() }
}
/// Whether one with no legs to get up on, a bat or a fish, comes round at this tick of lying there.
fn comes_round(life: &Life, ticks: u64) -> bool {
    let dice = life.seed.wrapping_mul(0x9E37_79B9);
    ticks == 100 + u64::from(dice >> 8 & 0xFF) && f64::from(dice >> 20) / 4096.0 < life.rises
}
/// Its mind is its own again.
pub fn wake(host: &mut dyn ServerHost, e: EntityRef) {
    if let Some(mob) = host.mob(e) {
        let _ = mob.set_ai_paused(host, false);
    }
}
/// Ends it as the hit would have, so that it drops what it has and its killer is known.
pub fn kill(host: &mut dyn ServerHost, e: EntityRef, how: &str, by: Option<EntityRef>) {
    wake(host, e);
    lock(&DOOMED).insert(e.id());
    for how in [how, "minecraft:generic_kill"] {
        if !how.is_empty() && e.is_alive(host) == Some(true) {
            e.hurt(host, how, 1.0e6, by, by);
        }
    }
    lock(&DOOMED).remove(&e.id());
}

impl Lying {
    /// Its nerves work by other rules from now on. Everyone who sees it is told.
    fn relive(&mut self, host: &mut dyn ServerHost, life: Life) {
        self.remains.life = life;
        let lived = self.doll.lived;
        self.doll.enliven(self.remains.nerves(&self.doll), lived);
        self.doll.wake();
        if self.phase == Phase::Settled {
            (self.phase, self.age) = (Phase::Moving, 0);
        }
        let _ = REMAINS.set(host, Holder::Entity(self.entity.id()), self.remains.encode());
        self.tell(host);
    }
    /// It is taken away: who lies in it is let go.
    pub fn let_up(&self, host: &mut dyn ServerHost) {
        if let Some(d) = &self.living {
            wake(host, d.entity);
        }
    }
}
impl Ragdoll {
    /// The lowest point of it.
    pub fn lowest(&self) -> f64 {
        self.bodies.iter().map(|b| b.low()).fold(f64::INFINITY, f64::min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::Mat;


    #[test]
    fn weapons_are_softened_and_falls_and_fire_are_not() {
        let config = Config::preset(crate::config::Preset::Medium);
        for (kind, yes) in [
            ("minecraft:player_attack", true),
            ("minecraft:mob_attack", true),
            ("minecraft:arrow", true),
            ("tacz:bullet", true),
            ("minecraft:player_explosion", true),
            ("minecraft:fall", false),
            ("minecraft:cramming", false),
            ("minecraft:on_fire", false),
            ("minecraft:magic", false),
            ("minecraft:starve", false),
            ("minecraft:drown", false),
        ] {
            assert_eq!(bodily(&config, kind), yes, "{kind}");
        }
        assert!(lives_by_them(&config, "minecraft:zombie") && lives_by_them(&config, "minecraft:cow"));
        for no in ["minecraft:player", "minecraft:slime", "minecraft:iron_golem", "minecraft:ender_dragon"] {
            assert!(!lives_by_them(&config, no), "{no}");
        }
    }
    #[test]
    fn a_killing_hit_leaves_a_sliver_and_tells_what_it_was() {
        let config = Config::preset(crate::config::Preset::Medium);
        let try_hit = |kind: &str, how: &str, causing: i32, damage: f32, health: f32| {
            let source = HurtSource { damage_type: how, causing, direct: causing, position: None };
            let mut container = mod_api::DamageContainer::new(damage);
            let mut e = mod_api::LivingDamagePreEvent { entity: 5, kind, source: &source, container: &mut container };
            let raw = soften(&config, &mut e, health);
            (raw, container.new_damage())
        };
        assert_eq!(try_hit("minecraft:zombie", "minecraft:player_attack", 1, 9.0, 6.0), (Some(9.0), 5.5));
        assert_eq!(try_hit("minecraft:zombie", "minecraft:player_attack", 1, 9.0, 0.5), (Some(9.0), 0.25));
        // One it survives, one by nobody, a fall, and one on a player stay what they are.
        for (kind, how, by, damage) in [
            ("minecraft:zombie", "minecraft:player_attack", 1, 3.0),
            ("minecraft:zombie", "minecraft:player_attack", 0, 9.0),
            ("minecraft:zombie", "minecraft:fall", 1, 9.0),
            ("minecraft:player", "minecraft:player_attack", 1, 9.0),
            ("minecraft:slime", "minecraft:player_attack", 1, 9.0),
        ] {
            assert_eq!(try_hit(kind, how, by, damage, 6.0), (None, damage), "{kind} {how}");
        }
        lock(&DOOMED).insert(5);
        assert_eq!(try_hit("minecraft:zombie", "minecraft:player_attack", 1, 9.0, 6.0).0, None);
        assert!(doomed(5) && !doomed(6));
        lock(&DOOMED).remove(&5);
    }
    #[test]
    fn a_body_is_read_off_its_pieces_and_comes_out_the_same() {
        for kind in ["minecraft:zombie", "minecraft:cow", "minecraft:spider"] {
            let layout = Layout::of(species_index(kind).unwrap(), 1);
            let mut state = BodyState::whole(layout);
            assert_eq!(state_of(layout, &assemble(layout, &state, true)), state, "{kind}");
            // Without an arm or a leg, and with a bruise and a hole.
            state.lose(layout, layout.parts.len() - 1);
            state.parts[0].hurt.set(40, true);
            let flesh = (0..layout.parts[0].len()).find(|i| layout.parts[0].mats[*i] == Mat::Flesh);
            state.parts[0].gone.set(flesh.unwrap(), true);
            let got = state_of(layout, &assemble(layout, &state, true));
            let last = layout.parts.len() - 1;
            assert!(!got.has(layout, last) && got.parts[0] == state.parts[0], "{kind}");
        }
    }
    #[test]
    fn a_maimed_horse_stays_down_and_a_man_may_rise() {
        let v = Vitals::new(Sort::Alive, 0.6, 1.95);
        for (kind, part, up) in [("minecraft:horse", 2, false), ("minecraft:villager", 2, true)] {
            let layout = Layout::of(species_index(kind).unwrap(), 1);
            let mut state = BodyState::whole(layout);
            assert!(rises(layout, &state, &v) > 0.5);
            state.lose(layout, part);
            assert_eq!(rises(layout, &state, &v) > 0.0, up, "{kind}");
        }
    }
    #[test]
    fn some_bats_take_off_again() {
        let life = |seed, rises| Life { seed, rises, living: true, ..Life::default() };
        let up = |rises| (0..300).filter(|s| (0..640).any(|t| comes_round(&life(*s, rises), t))).count();
        assert_eq!(up(0.0), 0);
        assert!((120..240).contains(&up(0.6)), "{}", up(0.6));
    }
}
