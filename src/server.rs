//! The server's half: hears hits and deaths, carves bodies, and runs the ragdolls.
//!
//! A damage hook runs in the middle of the hit, with no way to write to the entity. So the hooks
//! only note what happened, and the end of the same tick does the work.
use crate::carve::{self, Fragment, Hit, Limits, Outcome};
use crate::config::{Ragdolls, Server as Config};
use crate::damage::{Class, HitInfo, Wound};
use crate::math::{Rng, V3, add, finite, len, mul, norm_or, sub};
use crate::model::{Role, SPECIES, category, species_index};
use crate::ragdoll::{Assembly, Ragdoll, Stand, assemble};
use crate::state::{
    MOTION, Motion, Phase, REMAINS, REMAINS_KIND, Remains, SINK_TICKS, Splash, WOUNDS,
};
use crate::voxel::{BodyState, Layout};
use mod_api::{
    AttributeModifier, AttributeOperation, EntityRef, EntitySpawn, Hand, Holder, HurtSource,
    Identifier, ItemStack, LevelRandomHost, LevelRef, LivingDamagePostEvent, LivingDeathEvent,
    MainHand, MobCategory, ModifierLifetime, Pose as Stance, ServerHost, SoundSource, SpawnBody,
    ToClient,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub static SPLASH: OnceLock<ToClient<Splash>> = OnceLock::new();

/// The most hits and deaths kept for one tick's end. Past it they do their damage unmarked.
const QUEUE: usize = 512;
/// Ticks between key frames of a moving ragdoll.
const KEY_FRAME: u32 = 10;
/// Ticks between looks at wounded entities' health.
const HEAL_EVERY: u64 = 10;
/// How far blood is told of. Clients draw less by their own distance.
const NEAR: f64 = 96.0;

struct NotedHit {
    entity: u32,
    kind: String,
    damage_type: String,
    causing: u32,
    direct: u32,
    from: Option<V3>,
    weapon: Option<ItemStack>,
    damage: f32,
    max_health: f32,
    impact: Option<Impact>,
}
struct NotedDeath {
    entity: u32,
    kind: String,
    damage_type: String,
}
/// Where a projectile met what it hit.
#[derive(Clone)]
struct Impact {
    at: V3,
    vel: V3,
    kind: String,
}

struct Wounded {
    entity: EntityRef,
    layout: &'static Layout,
    state: BodyState,
    health: f32,
    /// The parts whose loss already had its effect.
    lame: Vec<bool>,
    /// The last hit that marked it: the tick, where from its feet, and the push it gave, blocks a
    /// second.
    blow: Option<(u64, V3, V3)>,
}
struct Lying {
    entity: EntityRef,
    level: LevelRef,
    origin: V3,
    doll: Ragdoll,
    phase: Phase,
    /// Ticks since it settled, then since it began to sink.
    age: u32,
}

#[derive(Default)]
struct World {
    tick: u64,
    wounded: HashMap<u32, Wounded>,
    lying: Vec<Lying>,
    waiting: Vec<NotedHit>,
}
#[derive(Default)]
struct Noted {
    hits: Vec<NotedHit>,
    deaths: Vec<NotedDeath>,
    impacts: HashMap<u32, Impact>,
    joined: Vec<u32>,
}

#[derive(Default)]
pub struct Server {
    config: Mutex<Option<Arc<Config>>>,
    noted: Mutex<Noted>,
    world: Mutex<World>,
}
/// A poisoned lock only means a hook panicked; what it holds is still whole enough to go on with.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Server {
    pub fn config(&self) -> Arc<Config> {
        lock(&self.config)
            .get_or_insert_with(|| Arc::new(Config::parse(crate::config::DEFAULT_TEXT).0))
            .clone()
    }
    pub fn set_config(&self, text: &str) -> Vec<String> {
        let (config, problems) = Config::parse(text);
        *lock(&self.config) = Some(Arc::new(config));
        problems
    }
    /// The world closes: nothing of it is kept.
    pub fn clear(&self) {
        *lock(&self.world) = World::default();
        *lock(&self.noted) = Noted::default();
    }

    pub fn impact(&self, host: &dyn ServerHost, e: &mod_api::ProjectileImpactEvent<'_>) {
        if e.entity.is_none() {
            return;
        }
        let vel = host.entity(e.projectile).and_then(|p| p.velocity(host));
        let mut noted = lock(&self.noted);
        if noted.impacts.len() < QUEUE {
            let kind = e.kind.to_owned();
            let vel = vel.unwrap_or_default();
            noted.impacts.insert(
                e.projectile,
                Impact {
                    at: e.at,
                    vel,
                    kind,
                },
            );
        }
    }

    pub fn hurt(&self, level: &mut dyn LevelRandomHost, e: &LivingDamagePostEvent<'_>) {
        let damage = e.container.health_damage();
        let HurtSource {
            damage_type,
            causing,
            direct,
            position,
        } = *e.source;
        if damage.is_nan() || damage <= 0.0 || e.entity < 0 {
            return;
        }
        let live = level.hit();
        let weapon = live
            .and_then(|h| h.causing())
            .and_then(|v| v.with_hand_item(Hand::Main, |s| s.cloned()));
        let max_health = live
            .and_then(|h| h.victim())
            .and_then(|v| v.max_health())
            .unwrap_or(20.0);
        let mut noted = lock(&self.noted);
        if noted.hits.len() >= QUEUE {
            return;
        }
        let direct = direct.max(0) as u32;
        let impact = noted.impacts.get(&direct).cloned();
        noted.hits.push(NotedHit {
            entity: e.entity as u32,
            kind: e.kind.to_owned(),
            damage_type: damage_type.to_owned(),
            causing: causing.max(0) as u32,
            direct,
            from: position,
            weapon,
            damage,
            max_health,
            impact,
        });
    }

    pub fn died(&self, e: &LivingDeathEvent<'_>) {
        let mut noted = lock(&self.noted);
        if noted.deaths.len() < QUEUE {
            noted.deaths.push(NotedDeath {
                entity: e.entity,
                kind: e.kind.to_owned(),
                damage_type: e.source.damage_type.to_owned(),
            });
        }
    }

    /// An entity or player came into the world: it may bring saved wounds.
    pub fn joined(&self, id: u32) {
        lock(&self.noted).joined.push(id);
    }

    pub fn tick(&self, host: &mut dyn ServerHost) {
        let noted = std::mem::take(&mut *lock(&self.noted));
        let config = self.config();
        // Taken out, so a hook that one of our own writes fires finds no lock held.
        let mut world = std::mem::take(&mut *lock(&self.world));
        world.tick += 1;
        for id in noted.joined {
            world.meet(host, id);
        }
        let mut hits = std::mem::take(&mut world.waiting);
        hits.extend(noted.hits);
        world.hits(host, &config, hits, &noted.deaths);
        for death in noted.deaths {
            world.death(host, &config, &death);
        }
        world.move_remains(host, &config);
        if world.tick.is_multiple_of(HEAL_EVERY) {
            world.heal(host, &config);
        }
        *lock(&self.world) = world;
    }
}

fn holder(host: &dyn ServerHost, e: EntityRef) -> Holder {
    let player = host.living(e).and_then(|l| l.player(host));
    match player {
        Some(p) => Holder::Player(p.uuid()),
        None => Holder::Entity(e.id()),
    }
}
fn hostile(host: &dyn ServerHost, e: EntityRef) -> bool {
    e.classification(host) == Some(MobCategory::Monster)
}
fn stand(host: &dyn ServerHost, e: EntityRef, species: usize) -> Stand {
    let scale = host
        .living(e)
        .and_then(|l| l.attribute_value(host, "minecraft:scale"))
        .unwrap_or(1.0);
    Stand {
        yaw: f64::from(e.body_yaw(host).unwrap_or_default()),
        scale: SPECIES[species].scale * scale.clamp(0.06, 16.0),
        vel: mul(e.velocity(host).unwrap_or_default(), 20.0),
    }
}
/// A body the voxel model fits: a known species, and grown up (a baby has a model of its own).
fn species_of(host: &dyn ServerHost, e: EntityRef, kind: &str) -> Option<usize> {
    let grown = host.living(e)?.baby(host) != Some(true);
    species_index(kind).filter(|_| grown)
}

/// A hit's line through the world.
struct Line {
    from: V3,
    dir: V3,
    /// The hit went exactly along it, so what it passes by it isn't pulled far to.
    sure: bool,
    /// The parts this kind of hit lands on.
    parts: fn(Role) -> bool,
}
fn line(host: &dyn ServerHost, hit: &NotedHit, feet: V3, height: f64, class: Class) -> Line {
    let any: fn(Role) -> bool = |_| true;
    let middle = add(feet, [0.0, height * 0.6, 0.0]);
    let towards = |from: V3, parts| Line {
        from,
        dir: norm_or(sub(middle, from), [0.0, -1.0, 0.0]),
        sure: false,
        parts,
    };
    match hit.damage_type.as_str() {
        "minecraft:fall" => {
            return Line {
                from: sub(feet, [0.0, 2.0, 0.0]),
                dir: [0.0, 1.0, 0.0],
                sure: false,
                parts: |r| matches!(r, Role::Leg(_)),
            };
        }
        "minecraft:falling_anvil" | "minecraft:falling_block" | "minecraft:falling_stalactite" => {
            return towards(add(feet, [0.0, height + 2.0, 0.0]), |r| r == Role::Head);
        }
        _ => {}
    }
    if let Some(i) = &hit.impact {
        let shooter = host.entity(hit.causing).and_then(|e| e.eye_position(host));
        let back = shooter.map_or([0.0; 3], |eye| sub(i.at, eye));
        let dir = norm_or(i.vel, norm_or(back, [0.0, -1.0, 0.0]));
        return Line {
            from: sub(i.at, mul(dir, 2.0)),
            dir,
            sure: true,
            parts: any,
        };
    }
    let attacker = host.entity(hit.causing).filter(|a| a.id() != hit.entity);
    if class != Class::Blast
        && let Some(a) = attacker
        && let Some(eye) = a.eye_position(host)
    {
        // A player strikes, and a gun shoots, where it looks. A mob only faces its prey.
        let looks = a.view_vector(host).filter(|_| {
            let player = host.living(a).and_then(|l| l.player(host)).is_some();
            player || class == Class::Ballistic
        });
        return match looks {
            Some(dir) => Line {
                from: eye,
                dir,
                sure: true,
                parts: any,
            },
            None => towards(eye, any),
        };
    }
    let from = hit
        .from
        .or_else(|| host.entity(hit.direct).and_then(|d| d.position(host)))
        .or_else(|| attacker.and_then(|a| a.position(host)));
    match from.filter(|f| finite(*f) && len(sub(*f, middle)) > 0.05) {
        Some(from) => towards(from, any),
        None => {
            let mut rng = Rng(u64::from(hit.entity) ^ u64::from(hit.damage.to_bits()));
            towards(add(middle, mul(rng.dir(), 3.0)), any)
        }
    }
}

impl World {
    /// Starts to follow `id` if it has wounds saved.
    fn meet(&mut self, host: &mut dyn ServerHost, id: u32) {
        let Some(e) = host.entity(id) else { return };
        let Some(kind) = e.kind(host).map(|k| k.id(host)) else {
            return;
        };
        let Some(species) = species_of(host, e, &kind) else {
            return;
        };
        let at = holder(host, e);
        let Ok(Some(bytes)) = WOUNDS.get_existing(host, at) else {
            return;
        };
        let Some((layout, state)) = BodyState::decode(species, &bytes) else {
            // Another kind's, as a struck pig's are to the zombified piglin it became.
            let _ = WOUNDS.remove(host, at);
            return;
        };
        let health = host.living(e).and_then(|l| l.health(host)).unwrap_or(0.0);
        let lame = vec![false; layout.parts.len()];
        let mut w = Wounded {
            entity: e,
            layout,
            state,
            health,
            lame,
            blow: None,
        };
        // The item was dropped when the arm was lost; only the slowing comes back.
        w.limbs(host, true, false);
        self.wounded.insert(id, w);
    }

    fn hits(
        &mut self,
        host: &mut dyn ServerHost,
        config: &Config,
        hits: Vec<NotedHit>,
        deaths: &[NotedDeath],
    ) {
        let mut left = config.voxels_per_tick;
        for hit in hits {
            let lethal = deaths.iter().any(|d| d.entity == hit.entity);
            if left == 0 && !lethal && self.waiting.len() < QUEUE {
                self.waiting.push(hit);
                continue;
            }
            if let Some(done) = self.hit(host, config, &hit, lethal, left) {
                left = left.saturating_sub(done);
            }
        }
    }

    /// Carves one hit. Returns how many voxels it took.
    fn hit(
        &mut self,
        host: &mut dyn ServerHost,
        config: &Config,
        hit: &NotedHit,
        lethal: bool,
        budget: usize,
    ) -> Option<usize> {
        let e = host.entity(hit.entity)?;
        let health = host.living(e).and_then(|l| l.health(host));
        let lethal = lethal || health.is_some_and(|h| h <= 0.0);
        let monster = hostile(host, e);
        if !config.on(category(&hit.kind, monster)) {
            return None;
        }
        let weapon = hit.weapon.as_ref().map(|w| w.item().id(host));
        let weapon = weapon.unwrap_or_default();
        let wound = config.hits.classify(&HitInfo {
            damage_type: &hit.damage_type,
            weapon: &weapon,
            direct_kind: hit.impact.as_ref().map_or("", |i| &i.kind),
            has_attacker: hit.causing != 0,
            has_direct: hit.direct != 0,
            damage: hit.damage,
        });
        if wound.class == Class::None {
            return None;
        }
        let ratio = f64::from(hit.damage) / f64::from(hit.max_health.max(1.0)) * config.severity;
        let feet = e.position(host)?;
        let height = e.dimensions(host).map_or(1.8, |d| d[1]);
        let level = e.level(host)?;
        if !watched(host, level, feet) {
            return None;
        }
        let line = line(host, hit, feet, height, wound.class);
        let seed = self.tick.wrapping_mul(0x9E37_79B9)
            ^ u64::from(hit.entity) << 32
            ^ u64::from(hit.damage.to_bits());
        let mut splash = Splash {
            x: feet[0],
            y: feet[1] + height * 0.6,
            z: feet[2],
            dx: line.dir[0] as f32,
            dy: line.dir[1] as f32,
            dz: line.dir[2] as f32,
            ratio: ratio.min(4.0) as f32,
            class: wound.class as u8,
            kind: hit.kind.clone(),
            hostile: monster,
        };
        let Some(species) = species_of(host, e, &hit.kind) else {
            // No voxel body: it bleeds where it was hit, and that is all.
            if let Some(i) = &hit.impact {
                (splash.x, splash.y, splash.z) = (i.at[0], i.at[1], i.at[2]);
            }
            tell(host, level, &splash);
            return None;
        };
        let stand = stand(host, e, species);
        let w = self.wounded.entry(hit.entity).or_insert_with(|| {
            let layout = Layout::of(species, config.voxel_size);
            Wounded {
                entity: e,
                layout,
                state: BodyState::whole(layout),
                health: 0.0,
                lame: vec![false; layout.parts.len()],
                blow: None,
            }
        });
        let outcome = w.carve(
            &stand, feet, &line, wound, ratio, seed, lethal, config, budget,
        );
        w.health = health.unwrap_or(0.0);
        let Some(outcome) = outcome else {
            tell(host, level, &splash);
            return None;
        };
        let at = add(feet, stand.place(outcome.at));
        (splash.x, splash.y, splash.z) = (at[0], at[1], at[2]);
        tell(host, level, &splash);
        let push = mul(
            line.dir,
            wound.impulse * config.impulse * ratio.clamp(0.2, 1.2),
        );
        w.blow = Some((self.tick, sub(at, feet), push));
        w.save(host);
        if !lethal {
            w.limbs(host, config.leg_loss, config.arm_loss);
        }
        if outcome.hung || !outcome.off.is_empty() {
            let sound = "minecraft:entity.turtle.egg_break";
            level.play_sound(host, sound, at, SoundSource::Neutral, 0.8, 0.6);
        }
        let layout = w.layout;
        for f in outcome.off {
            self.chunk(host, config, e, level, layout, f, stand, feet, push);
        }
        Some(outcome.removed)
    }

    /// A piece that came off a living body, as an entity of its own.
    #[allow(clippy::too_many_arguments)]
    fn chunk(
        &mut self,
        host: &mut dyn ServerHost,
        config: &Config,
        of: EntityRef,
        level: LevelRef,
        layout: &'static Layout,
        f: Fragment,
        stand: Stand,
        feet: V3,
        push: V3,
    ) {
        let at = stand.place(carve::centre_of(layout, &f));
        let remains = Remains {
            layout,
            victim: 0,
            skin: skin(host, of),
            hostile: hostile(host, of),
            origin: feet,
            stand,
            parts: Assembly {
                pieces: vec![f],
                joints: Vec::new(),
            },
        };
        let up = add(mul(push, 0.6), [0.0, 2.0, 0.0]);
        self.lay(host, config, level, remains, |d| {
            d.strike(add(at, [0.05, 0.1, 0.0]), up, 0.0);
        });
    }

    fn death(&mut self, host: &mut dyn ServerHost, config: &Config, death: &NotedDeath) {
        let wounded = self.wounded.remove(&death.entity);
        let Some(e) = host.entity(death.entity) else {
            return;
        };
        let monster = hostile(host, e);
        if config.ragdolls == Ragdolls::Off || !config.on(category(&death.kind, monster)) {
            return;
        }
        // Healed or kept alive by another mod after all.
        if host
            .living(e)
            .and_then(|l| l.health(host))
            .is_some_and(|h| h > 0.0)
        {
            return;
        }
        let Some(species) = species_of(host, e, &death.kind) else {
            return;
        };
        let (Some(level), Some(feet)) = (e.level(host), e.position(host)) else {
            return;
        };
        if !watched(host, level, feet) {
            return;
        }
        let stand = stand(host, e, species);
        let (layout, state, blow) = match wounded {
            // A player's death can come some ticks after the blow; a fire's long after the last one.
            Some(w) => {
                let fresh = w.blow.filter(|b| self.tick - b.0 <= 5);
                (w.layout, w.state, fresh.map(|b| (b.1, b.2)))
            }
            None => {
                let layout = Layout::of(species, config.voxel_size);
                (layout, BodyState::whole(layout), None)
            }
        };
        let parts = assemble(layout, &state, config.ragdolls == Ragdolls::Jointed);
        if parts.pieces.is_empty() {
            return;
        }
        let remains = Remains {
            layout,
            victim: death.entity,
            skin: skin(host, e),
            hostile: monster,
            origin: feet,
            stand,
            parts,
        };
        let blast = death.damage_type.contains("explosion");
        self.lay(host, config, level, remains, |d| match blow {
            Some((at, push)) => d.strike(at, push, if blast { 5.0 } else { 0.0 }),
            // Nothing struck it: it drops where it stands, a little off balance.
            None => d.strike([0.05, 1.0, 0.03], [0.3, 0.0, 0.4], 0.0),
        });
    }

    /// Puts remains into the level, in the oldest ones' place when there are too many.
    fn lay(
        &mut self,
        host: &mut dyn ServerHost,
        config: &Config,
        level: LevelRef,
        remains: Remains,
        start: impl FnOnce(&mut Ragdoll),
    ) {
        if config.max_bodies == 0 || config.chunk_seconds == 0 {
            return;
        }
        while self.lying.len() >= config.max_bodies {
            let old = self.lying.remove(0);
            old.entity.discard(host);
        }
        let mut doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
        start(&mut doll);
        let at = remains.origin;
        let spawn = EntitySpawn::new(SpawnBody::General);
        let Some(entity) = level.spawn_entity(host, REMAINS_KIND, at, &spawn) else {
            return;
        };
        entity.set_saved(host, false);
        entity.set_render_bounding_box(host, Some([[-4.0; 3], [4.0; 3]]));
        let holder = Holder::Entity(entity.id());
        let sent = REMAINS.set(host, holder, remains.encode()).is_ok()
            && MOTION
                .set(host, holder, Motion::of(Phase::Moving, &doll).encode())
                .is_ok();
        if !sent {
            entity.discard(host);
            return;
        }
        self.lying.push(Lying {
            entity,
            level,
            origin: at,
            doll,
            phase: Phase::Moving,
            age: 0,
        });
    }

    fn move_remains(&mut self, host: &mut dyn ServerHost, config: &Config) {
        self.lying.retain_mut(|l| {
            // Its chunk went, or something took it away.
            if l.entity.position(host).is_none() {
                return false;
            }
            l.age += 1;
            match l.phase {
                Phase::Moving => {
                    if !step(host, l.level, l.origin, &mut l.doll) {
                        // The ground isn't loaded: wait for it.
                        l.age = 0;
                    }
                    let asleep = l.doll.asleep;
                    if asleep {
                        (l.phase, l.age) = (Phase::Settled, 0);
                    }
                    if asleep || l.doll.ticks.is_multiple_of(KEY_FRAME) {
                        l.tell(host);
                    }
                }
                Phase::Settled if l.age >= config.chunk_seconds.saturating_mul(20) => {
                    (l.phase, l.age) = (Phase::Sinking, 0);
                    l.tell(host);
                }
                Phase::Sinking if l.age > SINK_TICKS => {
                    l.entity.discard(host);
                    return false;
                }
                _ => {}
            }
            true
        });
    }

    fn heal(&mut self, host: &mut dyn ServerHost, config: &Config) {
        self.wounded.retain(|_, w| {
            let Some(living) = host.living(w.entity) else {
                return false;
            };
            let (Some(health), Some(max)) = (living.health(host), living.max_health(host)) else {
                return false;
            };
            let before = std::mem::replace(&mut w.health, health);
            if !config.heal || health <= before || health <= 0.0 {
                return true;
            }
            let full = health >= max - 0.01;
            let share = f64::from((health - before) / (max - before).max(0.01)).min(1.0);
            let count = if full {
                usize::MAX
            } else {
                (w.state.gone() as f64 * share).ceil() as usize
            };
            w.state.heal(w.layout, count, full && config.regrow_limbs);
            w.limbs(host, config.leg_loss, false);
            if w.state.unhurt() {
                let at = holder(host, w.entity);
                let _ = WOUNDS.remove(host, at);
                return false;
            }
            w.save(host);
            true
        });
    }
}

fn skin(host: &dyn ServerHost, e: EntityRef) -> Option<u128> {
    host.living(e)
        .and_then(|l| l.player(host))
        .map(|p| p.uuid())
}
/// Whether a player is near enough to see `at`. Nobody's bodies are neither carved nor simulated.
fn watched(host: &dyn ServerHost, level: LevelRef, at: V3) -> bool {
    host.players().server_players().into_iter().any(|p| {
        p.level(host) == Some(level)
            && p.entity()
                .position(host)
                .is_some_and(|p| len(sub(p, at)) <= NEAR)
    })
}
fn tell(host: &mut dyn ServerHost, level: LevelRef, splash: &Splash) {
    if let Some(token) = SPLASH.get() {
        let at = [splash.x, splash.y, splash.z];
        // A player without the mod is simply not sent it.
        let _ = token.send_near(host, level, at, NEAR, None, splash);
    }
}

/// One tick of `doll` against the level's blocks. False, with nothing moved, where they aren't
/// loaded. Both sides use it.
pub fn step(host: &dyn mod_api::Host, level: LevelRef, origin: V3, doll: &mut Ragdoll) -> bool {
    let reach = doll.reach();
    let there = std::array::from_fn(|i| reach[i] + origin[i % 3]);
    let Some(mut solids) = level.collision_boxes(host, there) else {
        return false;
    };
    for s in &mut solids {
        for (i, v) in s.iter_mut().enumerate() {
            *v -= origin[i % 3];
        }
    }
    doll.tick(&solids, |p| {
        let p = add(p, origin);
        let cell = p.map(|v| v.floor() as i32);
        let height = level.fluid_height(host, cell).unwrap_or(0.0);
        p[1] - f64::from(cell[1]) < f64::from(height)
    });
    true
}

impl Lying {
    fn tell(&self, host: &mut dyn ServerHost) {
        let frame = Motion::of(self.phase, &self.doll).encode();
        let _ = MOTION.set(host, Holder::Entity(self.entity.id()), frame);
        // The entity goes with its pieces, so it is tracked, lit and culled where they are.
        if let Some(b) = self.doll.bodies.first() {
            let at = add(self.origin, b.pose.p);
            self.entity.teleport_to(host, at, None);
        }
    }
}

impl Wounded {
    #[allow(clippy::too_many_arguments)]
    fn carve(
        &mut self,
        stand: &Stand,
        feet: V3,
        line: &Line,
        wound: Wound,
        ratio: f64,
        seed: u64,
        lethal: bool,
        config: &Config,
        budget: usize,
    ) -> Option<Outcome> {
        let from = stand.unplace(sub(line.from, feet));
        let mut dir = stand.undir(line.dir);
        let met = carve::trace(self.layout, &self.state, from, dir);
        let right = met.is_some_and(|(p, _)| (line.parts)(self.layout.parts[p].def.role));
        if !right {
            let along = line.sure.then_some(dir);
            dir = carve::aim(self.layout, &self.state, from, along, seed, line.parts)?;
        }
        let hit = Hit {
            wound,
            from,
            dir,
            ratio,
            seed,
            lethal,
        };
        let limits = Limits {
            dismember: config.dismember,
            hang_chance: config.hang_chance,
            max_voxels: budget.max(64),
        };
        carve::carve(self.layout, &mut self.state, &hit, &limits)
    }
    fn save(&self, host: &mut dyn ServerHost) {
        let at = holder(host, self.entity);
        let _ = WOUNDS.set(host, at, self.state.encode(self.layout));
    }

    /// What lost limbs do: legs slow, the main arm drops what it held and strikes weaker.
    fn limbs(&mut self, host: &mut dyn ServerHost, legs: bool, drop: bool) {
        let now: Vec<bool> = (0..self.lame.len())
            .map(|i| !self.state.works(self.layout, i))
            .collect();
        if now == self.lame {
            return;
        }
        let was = std::mem::replace(&mut self.lame, now);
        let parts = &self.layout.parts;
        let count = |lame: &[bool], f: fn(Role) -> bool| {
            let these = (0..parts.len()).filter(|&i| f(parts[i].def.role));
            these.fold((0, 0), |(lost, all), i| {
                (lost + usize::from(lame[i]), all + 1)
            })
        };
        let leg: fn(Role) -> bool = |r| matches!(r, Role::Leg(_));
        let (lost, all) = count(&self.lame, leg);
        let (had_lost, _) = count(&was, leg);
        let Some(living) = host.living(self.entity) else {
            return;
        };
        if legs && lost != had_lost {
            let share = lost as f64 / all.max(1) as f64;
            modifier(
                host,
                living,
                "minecraft:movement_speed",
                "legs",
                -0.85 * share,
            );
            modifier(host, living, "minecraft:jump_strength", "legs", -share);
            // On no legs a player crawls. A mob's own poses don't include one.
            if living.player(host).is_some() && (lost == all) != (had_lost == all) {
                let stance = if lost == all {
                    Stance::Swimming
                } else {
                    Stance::Standing
                };
                self.entity.set_pose(host, stance, lost == all);
            }
        }
        let right = self.entity.main_arm(host) != Some(MainHand::Left);
        let main = (0..parts.len()).find(|&i| parts[i].def.role == Role::Arm(right));
        let Some(arm) = main.filter(|&i| self.lame[i] != was[i]) else {
            return;
        };
        let lame = self.lame[arm];
        let weaker = if lame { -0.5 } else { 0.0 };
        modifier(host, living, "minecraft:attack_damage", "arm", weaker);
        if drop
            && lame
            && let Some(item) = living.hand_item(host, Hand::Main)
            && let (Some(level), Some(at)) = (self.entity.level(host), self.entity.position(host))
            && living
                .set_hand_item(host, Hand::Main, None)
                .is_ok_and(|b| b)
        {
            let _ = level.spawn_item(host, at[0], at[1] + 1.0, at[2], item, 40);
        }
    }
}

/// Sets this mod's own share of an attribute, or takes it off at 0.
fn modifier(
    host: &mut dyn ServerHost,
    living: mod_api::LivingRef,
    attribute: &str,
    name: &str,
    amount: f64,
) {
    let Ok(id) = Identifier::parse(&format!("voxel_gore:{name}")) else {
        return;
    };
    if amount == 0.0 {
        living.remove_attribute_modifier(host, attribute, &id);
    } else {
        let m = AttributeModifier::new(id, amount, AttributeOperation::AddMultipliedTotal);
        living.replace_attribute_modifier(host, attribute, m, ModifierLifetime::Transient);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::testing::FakeHost;

    #[test]
    fn wounds_are_kept_on_their_holder() {
        let mut fake = FakeHost::new();
        let host: &mut dyn ServerHost = &mut fake;
        let layout = Layout::of(species_index("minecraft:zombie").unwrap(), 1);
        let mut state = BodyState::whole(layout);
        state.parts[2].hang = Some(5);
        let at = Holder::Entity(7);
        WOUNDS.set(host, at, state.encode(layout)).unwrap();
        let bytes = WOUNDS.get_existing(host, at).unwrap().unwrap();
        assert_eq!(BodyState::decode(layout.species, &bytes).unwrap().1, state);
        WOUNDS.remove(host, at).unwrap();
        assert_eq!(WOUNDS.get_existing(host, at), Ok(None));
    }
    #[test]
    fn what_is_gone_by_the_ticks_end_is_let_go() {
        // The entity a hit or death names can be removed in the same tick.
        let server = Server::default();
        let mut host = FakeHost::new();
        {
            let mut noted = lock(&server.noted);
            noted.joined.push(3);
            noted.deaths.push(NotedDeath {
                entity: 3,
                kind: "minecraft:zombie".into(),
                damage_type: "minecraft:arrow".into(),
            });
            noted.hits.push(NotedHit {
                entity: 3,
                kind: "minecraft:zombie".into(),
                damage_type: "minecraft:arrow".into(),
                causing: 4,
                direct: 5,
                from: None,
                weapon: None,
                damage: 5.0,
                max_health: 20.0,
                impact: None,
            });
        }
        for _ in 0..12 {
            server.tick(&mut host);
        }
        let world = lock(&server.world);
        assert!(world.wounded.is_empty() && world.lying.is_empty() && world.waiting.is_empty());
        assert_eq!(world.tick, 12);
    }
    #[test]
    fn a_config_is_taken_and_its_mistakes_named() {
        let server = Server::default();
        assert_eq!(server.config().max_bodies, 32);
        assert_eq!(server.set_config("max_bodies = 5\nwhat = 1").len(), 1);
        assert_eq!(server.config().max_bodies, 5);
    }
}
