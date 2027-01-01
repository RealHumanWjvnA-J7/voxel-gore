//! The server's half: hears hits and deaths, carves bodies, and runs the ragdolls.
//!
//! A damage hook runs in the middle of the hit, with no way to write to the entity. So the hooks
//! only note what happened, and the end of the same tick does the work.
use crate::carve::{self, Fragment, Hit, Limits, Outcome};
use crate::coat::coat;
use crate::config::{FOREVER, Preset, Ragdolls, Server as Config};
use crate::cut::{Blow, Body, cut};
use crate::damage::{Class, HitInfo, Wound};
use crate::dress::{Worn, worn};
use crate::math::{Rng, V3, add, finite, len, looking, mul, norm_or, sub};
use crate::model::{Role, SPECIES, Tissue, category, species_index};
use crate::nerve::Life;
use crate::ragdoll::{Assembly, Ragdoll, Stand, Walker, assemble};
use crate::state::{
    MOTION, Motion, Phase, REMAINS, REMAINS_KIND, Remains, SINK_TICKS, Splash, WORN, WOUNDS,
};
use crate::voxel::{BodyState, Layout};
use mod_api::{
    AttributeModifier, AttributeOperation, EntityRef, EntitySpawn, Hand, Holder, HurtSource,
    Identifier, ItemStack, LevelRandomHost, LevelRef, LivingDamagePostEvent, LivingDeathEvent,
    ClipBlock, ClipFluid, MainHand, MobCategory, ModifierLifetime, PlayerRef, Pose as Stance, ServerHost,
    ServiceKey, SoundSource, SpawnBody, ToClient,
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

mod doing;
mod life;
pub use life::CHART;
pub static SPLASH: OnceLock<ToClient<Splash>> = OnceLock::new();

/// The most hits and deaths kept for one tick's end. Past it they do their damage unmarked.
const QUEUE: usize = 512;
/// Ticks between key frames of a moving ragdoll.
const KEY_FRAME: u32 = 10;
/// Ticks between looks at wounded entities' health.
const HEAL_EVERY: u64 = 10;
/// How far blood is told of. Clients draw less by their own distance.
const NEAR: f64 = 96.0;
/// Ticks between two of a player's blows at bodies.
const STRIKE_EVERY: u64 = 4;
/// Blasts and blows are measured against this health where nothing living takes them.
const HEALTH: f64 = 20.0;
/// How far before their eyes a player carries a body, and how far it may lag before it slips away.
const CARRIED: f64 = 1.5;
const SLIPS: f64 = 3.5;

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
    /// It would have killed, and was kept from it: what it did to the body decides.
    spared: bool,
}
struct NotedDeath {
    entity: u32,
    kind: String,
    damage_type: String,
    /// What it wore: its things are gone from it once they have dropped.
    worn: Vec<Worn>,
}
/// Where a projectile met what it hit.
#[derive(Clone)]
struct Impact {
    at: V3,
    vel: V3,
    kind: String,
}
/// A round's way through the world in one tick, as a gun mod tells of it.
struct Round {
    dimension: String,
    from: V3,
    to: V3,
    damage: f64,
}
struct Blast {
    dimension: String,
    at: V3,
    radius: f64,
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
    /// What clients were told it wears.
    clothes: Option<Vec<u8>>,
}
struct Lying {
    entity: EntityRef,
    level: LevelRef,
    remains: Remains,
    doll: Ragdoll,
    phase: Phase,
    /// Ticks since it settled, then since it began to sink.
    age: u32,
    /// Who carries it.
    held: Option<EntityRef>,
    /// Someone walks into it.
    shoved: bool,
    /// How charred it is, 255 at most.
    burnt: u8,
    /// Whose body it is, as long as that one lives.
    living: Option<life::Down>,
}

#[derive(Default)]
struct World {
    tick: u64,
    tracked: HashMap<u32, life::Tracked>,
    seen_at: u64,
    wounded: HashMap<u32, Wounded>,
    lying: Vec<Lying>,
    waiting: Vec<NotedHit>,
    /// When each player last struck a body.
    struck: HashMap<u128, u64>,
    /// Arrows and the bodies they went through already.
    pierced: VecDeque<(u32, u32)>,
}
#[derive(Default)]
struct Noted {
    hits: Vec<NotedHit>,
    deaths: Vec<NotedDeath>,
    impacts: HashMap<u32, Impact>,
    joined: Vec<u32>,
    strikes: Vec<u128>,
    carries: Vec<u128>,
    rounds: Vec<Round>,
    blasts: Vec<Blast>,
    /// The blast about to go off, whose radius only its start tells.
    fuse: Option<(V3, f64)>,
    /// Where a gun mod's round met whom.
    shot: HashMap<u32, Impact>,
    /// What hits would have done that were kept from killing, by whom they hit.
    spared: HashMap<u32, f32>,
    /// Who wants to know of whose vitals.
    looks: Vec<(u128, u32)>,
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

    /// A player struck at a body on the ground.
    pub fn strike(&self, player: u128) {
        let mut noted = lock(&self.noted);
        if noted.strikes.len() < QUEUE && !noted.strikes.contains(&player) {
            noted.strikes.push(player);
        }
    }
    /// A player pressed the key to pick a body up, or to put it down.
    pub fn carry(&self, player: u128) {
        let mut noted = lock(&self.noted);
        if noted.carries.len() < QUEUE && !noted.carries.contains(&player) {
            noted.carries.push(player);
        }
    }
    pub fn fuse(&self, at: V3, radius: f64) {
        lock(&self.noted).fuse = Some((at, radius));
    }
    pub fn blast(&self, dimension: &str, at: V3) {
        let mut noted = lock(&self.noted);
        let radius = noted.fuse.take().filter(|f| len(sub(f.0, at)) < 0.01);
        if noted.blasts.len() < QUEUE {
            noted.blasts.push(Blast {
                dimension: dimension.to_owned(),
                at,
                radius: radius.map_or(4.0, |f| f.1),
            });
        }
    }
    fn round(&self, round: Round) {
        let mut noted = lock(&self.noted);
        if noted.rounds.len() < QUEUE && finite(round.from) && finite(round.to) {
            noted.rounds.push(round);
        }
    }
    fn shot(&self, victim: u32, at: V3, vel: V3) {
        let mut noted = lock(&self.noted);
        if noted.shot.len() < QUEUE && finite(at) && finite(vel) {
            let kind = String::new();
            noted.shot.insert(victim, Impact { at, vel, kind });
        }
    }

    /// A hit is about to take health. One that would kill by itself is kept from it, where the
    /// vitals are to decide.
    pub fn softened(&self, level: &dyn LevelRandomHost, e: &mut mod_api::LivingDamagePreEvent<'_>) {
        let Some(health) = level.hit().and_then(|h| h.victim()?.health()) else { return };
        if let Some(raw) = life::soften(&self.config(), e, health) {
            lock(&self.noted).spared.insert(e.entity.max(0) as u32, raw);
        }
    }
    pub fn look(&self, player: u128, id: u32) {
        let mut noted = lock(&self.noted);
        if noted.looks.len() < QUEUE && !noted.looks.iter().any(|l| l.0 == player) {
            noted.looks.push((player, id));
        }
    }

    pub fn hurt(&self, level: &mut dyn LevelRandomHost, e: &LivingDamagePostEvent<'_>) {
        if life::doomed(e.entity) {
            // This mod's own last word to one that its wounds killed.
            return;
        }
        let raw = lock(&self.noted).spared.remove(&(e.entity.max(0) as u32));
        let damage = raw.unwrap_or_else(|| e.container.health_damage());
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
        // Kept for this tick: one round may hurt twice, past the armour and against it.
        let shot = noted.shot.get(&(e.entity as u32)).cloned();
        let impact = noted.impacts.get(&direct).cloned().or(shot);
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
            spared: raw.is_some(),
        });
    }

    pub fn died(&self, host: &mut dyn ServerHost, e: &LivingDeathEvent<'_>) {
        if species_index(e.kind).is_none() || self.config().preset == Preset::Off {
            return;
        }
        let worn = host.entity(e.entity).map_or(Vec::new(), |of| worn(host, of));
        let mut noted = lock(&self.noted);
        if noted.deaths.len() < QUEUE {
            noted.deaths.push(NotedDeath {
                entity: e.entity,
                kind: e.kind.to_owned(),
                damage_type: e.source.damage_type.to_owned(),
                worn,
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
            if let Some(e) = host.entity(death.entity) {
                world.mourned(host, e, &death.kind);
            }
            world.death(host, &config, &death);
        }
        // Those that gave no sign of a hit after all.
        drop(noted.spared);
        if config.cut_bodies {
            world.strikes(host, &config, noted.strikes);
            world.rounds(host, &config, &noted.rounds);
            world.arrows(host, &config);
            world.blasts(host, &config, &noted.blasts);
        }
        world.carry(host, &config, noted.carries);
        if config.push_bodies {
            world.shove(host);
        }
        world.move_remains(host, &config);
        world.watch(host, &config);
        world.charts(host, noted.looks);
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
    let grown = if baby(host, e) { 0.5 } else { 1.0 };
    // A jelly's size shows in nothing but how wide it is.
    let size = match SPECIES[species].wide() {
        Some(wide) => e.dimensions(host).map_or(1.0, |d| d[0] / wide) / scale.max(0.06),
        None => 1.0,
    };
    Stand {
        yaw: f64::from(e.body_yaw(host).unwrap_or_default()),
        scale: SPECIES[species].scale * scale.clamp(0.06, 16.0) * grown * size,
        vel: mul(e.velocity(host).unwrap_or_default(), 20.0),
    }
}
fn baby(host: &dyn ServerHost, e: EntityRef) -> bool {
    host.living(e).and_then(|l| l.baby(host)) == Some(true)
}

/// The parts of a body that are no limbs.
fn layout_of_trunk(species: usize) -> impl Iterator<Item = usize> {
    let parts = SPECIES[species].body.parts.iter().enumerate();
    parts.filter(|(_, p)| p.role.vital()).map(|(i, _)| i)
}
/// Ratio from which a deadly fall bursts the body, and a blunt blow crushes what it meets.
const BURSTS: f64 = 1.5;
const CRUSHES: f64 = 0.8;
/// What a deadly hit far harder than it had to be does.
fn overkill(wound: Wound, ratio: f64, damage_type: &str) -> (Wound, f64) {
    let falls = matches!(damage_type, "minecraft:fall" | "minecraft:fly_into_wall");
    let heavy = matches!(damage_type, "minecraft:falling_anvil" | "minecraft:falling_block");
    if falls && ratio >= BURSTS {
        // As from a blast under it that doesn't throw it far. The longer the fall the less holds.
        return (Wound { impulse: 3.0, ..Wound::new(Class::Blast) }, (ratio / 3.0).min(1.5));
    }
    if wound.class == Class::Blunt && !falls && (heavy || ratio >= CRUSHES) {
        return (Wound { depth: wound.depth * 1.8, ..wound }, ratio.max(CRUSHES));
    }
    (wound, ratio)
}
/// How charred a body is that died of this, 255 being black all over.
fn charred(damage_type: &str) -> u8 {
    match damage_type.trim_start_matches("minecraft:") {
        "lava" => 220,
        "in_fire" | "on_fire" | "fireball" | "unattributed_fireball" => 170,
        "lightning_bolt" => 150,
        "hot_floor" | "campfire" => 110,
        t if t.contains("explosion") || t == "fireworks" => 50,
        _ => 0,
    }
}
/// What fire does nothing to.
fn fireproof(species: usize) -> bool {
    let s = &SPECIES[species];
    let nether = [
        "zombified_piglin", "wither_skeleton", "zoglin", "magma_cube", "blaze", "strider", "ghast", "wither", "warden", "shulker", "vex",
    ];
    s.tissue == Tissue::Metal || nether.iter().any(|n| s.kind.trim_start_matches("minecraft:") == *n)
}
/// Ticks between two looks at whether a body burns, and how much it chars by then.
const SINGE_EVERY: u64 = 10;
const SINGES: u8 = 14;
const MELTS: u8 = 50;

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
        // It was saved as it lay. Its body isn't kept: it stands, and has its mind again.
        if self.down(id).is_none() && host.mob(e).and_then(|m| m.ai_paused(host)) == Some(true) {
            life::wake(host, e);
        }
        let Some(kind) = e.kind(host).map(|k| k.id(host)) else {
            return;
        };
        let Some(species) = species_index(&kind) else {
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
            clothes: None,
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
            match self.hit(host, config, &hit, lethal || hit.spared, left) {
                Some(done) => left = left.saturating_sub(done),
                None => Self::unspared(host, &hit),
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
        let (wound, ratio) = match lethal && config.burst {
            true => overkill(wound, ratio, &hit.damage_type),
            false => (wound, ratio),
        };
        let feet = e.position(host)?;
        let height = e.dimensions(host).map_or(1.8, |d| d[1]);
        let level = e.level(host)?;
        if !watched(host, level, feet) {
            return None;
        }
        let line = line(host, hit, feet, height, wound.class);
        if let Some(i) = self.down(hit.entity) {
            self.hit_down(host, config, i, hit, wound, line.from, line.dir, ratio);
            return Some(0);
        }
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
            victim: hit.entity as i32,
            flesh: 0,
            bone: 0,
            brain: 0,
            guts: 0,
        };
        let Some(species) = species_index(&hit.kind) else {
            // No voxel body: it bleeds where it was hit, and that is all.
            if let Some(i) = &hit.impact {
                (splash.x, splash.y, splash.z) = (i.at[0], i.at[1], i.at[2]);
            }
            tell(host, level, &splash);
            self.suffers_plain(host, e, hit, ratio);
            return None;
        };
        let stand = stand(host, e, species);
        // While it lives the game draws it whole, so nothing of it may come off yet.
        let whole = SPECIES[species].loose || baby(host, e);
        let w = self.wounded.entry(hit.entity).or_insert_with(|| {
            let layout = Layout::of(species, SPECIES[species].fineness(config.voxels()));
            Wounded {
                entity: e,
                layout,
                state: BodyState::whole(layout),
                health: 0.0,
                lame: vec![false; layout.parts.len()],
                blow: None,
                clothes: None,
            }
        });
        let trunk = |s: &BodyState| -> usize {
            let vital = layout_of_trunk(species);
            vital.map(|i| s.parts[i].gone.count() + s.parts[i].hurt.count()).sum()
        };
        let before = trunk(&w.state);
        let outcome = w.carve(
            &stand,
            feet,
            &line,
            wound,
            ratio,
            seed,
            lethal,
            config.dismember && (lethal || !whole),
            config,
            budget,
        );
        w.health = health.unwrap_or(0.0);
        let Some(outcome) = outcome else {
            tell(host, level, &splash);
            let left = crate::vitals::Parts::of(w.layout, &w.state);
            self.suffers(host, config, e, hit, ratio, 0.0, left, false);
            return Some(0);
        };
        let at = add(feet, stand.place(outcome.at));
        (splash.x, splash.y, splash.z) = (at[0], at[1], at[2]);
        splash.spill(&outcome.spill, w.layout.fineness());
        tell(host, level, &splash);
        let push = mul(
            line.dir,
            wound.impulse * config.impulse * ratio.clamp(0.2, 1.2),
        );
        w.blow = Some((self.tick, sub(at, feet), push));
        w.clothe(host);
        w.save(host);
        if !lethal {
            w.limbs(host, config.leg_loss, config.arm_loss);
        }
        if outcome.hung || !outcome.off.is_empty() {
            let sound = "minecraft:entity.turtle.egg_break";
            level.play_sound(host, sound, at, SoundSource::Neutral, 0.8, 0.6);
        }
        let layout = w.layout;
        // Neither the trunk nor the head was touched.
        let limb = trunk(&w.state) == before;
        let left = crate::vitals::Parts::of(layout, &w.state);
        for f in outcome.off {
            self.chunk(host, config, e, level, layout, f, stand, feet, push);
        }
        let torn = outcome.removed as f64 / layout.fineness();
        self.suffers(host, config, e, hit, ratio, torn, left, limb);
        // The budget counts voxels of a texel.
        Some((outcome.removed as f64 / layout.fineness()).ceil() as usize)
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
            coat: coat_of(host, of),
            baby: baby(host, of),
            hostile: hostile(host, of),
            origin: feet,
            stand,
            parts: Assembly {
                pieces: vec![f],
                joints: Vec::new(),
            },
            life: Life::default(),
            worn: worn(host, of),
        };
        let up = add(mul(push, 0.6), [0.0, 2.0, 0.0]);
        let burns = of.is_on_fire(host) == Some(true) && !fireproof(layout.species);
        let burnt = if burns && config.burn_bodies { 90 } else { 0 };
        let _ = self.lay(host, config, level, remains, burnt, None, |d| {
            d.strike(add(at, [0.05, 0.1, 0.0]), up, 0.0);
        });
    }

    fn death(&mut self, host: &mut dyn ServerHost, config: &Config, death: &NotedDeath) {
        let wounded = self.wounded.remove(&death.entity);
        let Some(e) = host.entity(death.entity) else {
            return;
        };
        let monster = hostile(host, e);
        let burns = if config.burn_bodies { charred(&death.damage_type) } else { 0 };
        if self.died_down(host, config, death.entity, burns) {
            return;
        }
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
        let Some(species) = species_index(&death.kind) else {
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
                let layout = Layout::of(species, SPECIES[species].fineness(config.voxels()));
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
            coat: coat_of(host, e),
            baby: baby(host, e),
            hostile: monster,
            origin: feet,
            stand,
            parts,
            life: Life {
                seconds: config.struggles(),
                seed: death.entity ^ (self.tick as u32).rotate_left(16),
                wound: blow.map(|(at, _)| stand.unplace(at)),
                hard: blow.map_or(0.0, |(_, push)| len(push)),
                ..Life::default()
            },
            worn: death.worn.clone(),
        };
        let blast = death.damage_type.contains("explosion");
        let burns = e.is_on_fire(host) == Some(true);
        let burnt = match config.burn_bodies && !fireproof(species) {
            true => charred(&death.damage_type).max(if burns { 90 } else { 0 }),
            false => 0,
        };
        let _ = self.lay(host, config, level, remains, burnt, None, |d| match blow {
            Some((at, push)) => d.strike(at, push, if blast { 5.0 } else { 0.0 }),
            // Nothing struck it: it drops where it stands, a little off balance.
            None => d.strike([0.05, 1.0, 0.03], [0.3, 0.0, 0.4], 0.0),
        });
    }

    /// Puts remains into the level, in the oldest ones' place when there are too many.
    #[allow(clippy::too_many_arguments)]
    fn lay(
        &mut self,
        host: &mut dyn ServerHost,
        config: &Config,
        level: LevelRef,
        remains: Remains,
        burnt: u8,
        living: Option<life::Down>,
        start: impl FnOnce(&mut Ragdoll),
    ) -> Option<()> {
        if config.max_bodies == 0 || config.chunk_seconds == 0 {
            return None;
        }
        while self.lying.len() >= config.max_bodies {
            // Not one out of somebody's hands, while there is another.
            // Nor one that is still alive.
            let free = |l: &Lying| l.held.is_none() && l.living.is_none();
            // Bits that lie about before bodies.
            let bit = |l: &Lying| free(l) && l.remains.victim == 0 && l.phase != Phase::Moving;
            let old = self.lying.iter().position(bit).or_else(|| self.lying.iter().position(free));
            let old = self.lying.remove(old.unwrap_or(0));
            old.let_up(host);
            old.entity.discard(host);
        }
        let mut doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
        doll.enliven(remains.nerves(&doll), 0);
        start(&mut doll);
        let at = remains.origin;
        let spawn = EntitySpawn::new(SpawnBody::General);
        let entity = level.spawn_entity(host, REMAINS_KIND, at, &spawn)?;
        entity.set_saved(host, false);
        entity.set_render_bounding_box(host, Some([[-4.0; 3], [4.0; 3]]));
        let holder = Holder::Entity(entity.id());
        let first = Motion { burnt, living: living.is_some(), ..Motion::of(Phase::Moving, &doll) };
        let sent = REMAINS.set(host, holder, remains.encode()).is_ok()
            && MOTION.set(host, holder, first.encode()).is_ok();
        if !sent {
            entity.discard(host);
            return None;
        }
        self.lying.push(Lying {
            entity,
            level,
            remains,
            doll,
            phase: Phase::Moving,
            age: 0,
            held: None,
            shoved: false,
            burnt,
            living,
        });
        Some(())
    }

    /// The body or chunk a line meets first, and where from its origin.
    fn first(
        &self,
        level: LevelRef,
        from: V3,
        dir: V3,
        reach: f64,
        only: Option<u32>,
    ) -> Option<(usize, V3)> {
        self.lying
            .iter()
            .enumerate()
            .filter(|(_, l)| l.level == level && l.phase != Phase::Sinking)
            .filter(|(_, l)| only.is_none_or(|id| l.entity.id() == id))
            .filter_map(|(i, l)| {
                let (far, at) = l.body().meet(sub(from, l.remains.origin), dir, reach)?;
                Some((far, i, at))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i, at)| (i, at))
    }
    /// Players take hold of what they look at, or let go; and what is held goes with its holder.
    fn carry(&mut self, host: &mut dyn ServerHost, config: &Config, players: Vec<u128>) {
        for uuid in players {
            let Some(player) = host.player(uuid) else {
                continue;
            };
            let e = player.entity();
            if let Some(l) = self.lying.iter_mut().find(|l| l.held == Some(e)) {
                l.let_go(host);
                continue;
            }
            if !config.carry_bodies || !can_carry(host, e) {
                continue;
            }
            let (Some(level), Some(eye), Some(dir)) =
                (e.level(host), e.eye_position(host), e.view_vector(host))
            else {
                continue;
            };
            let reach = host
                .living(e)
                .and_then(|l| l.attribute_value(host, "minecraft:entity_interaction_range"))
                .unwrap_or(3.0);
            let reach = open_way(host, level, eye, dir, reach + 0.5);
            let Some((i, at)) = self.first(level, eye, dir, reach, None) else {
                continue;
            };
            let l = &mut self.lying[i];
            if l.held.is_none() {
                l.doll.grip(at);
                (l.held, l.phase, l.age) = (Some(e), Phase::Moving, 0);
                l.tell(host);
            }
        }
        for l in &mut self.lying {
            let Some(e) = l.held else { continue };
            let hand = in_hand(host, e).map(|h| sub(h, l.remains.origin));
            let there = config.carry_bodies && e.level(host) == Some(l.level) && can_carry(host, e);
            match (hand.filter(|_| there), l.doll.held_at(), &mut l.doll.hold) {
                // Caught behind something, it slips out of the hand.
                (Some(hand), Some(at), Some(hold)) if len(sub(hand, at)) < SLIPS => hold.to = hand,
                _ => l.let_go(host),
            }
        }
    }
    /// Players on foot take along the bodies in their way.
    fn shove(&mut self, host: &dyn ServerHost) {
        if self.lying.is_empty() {
            return;
        }
        for p in host.players().server_players() {
            let e = p.entity();
            let (Some(level), Some(who)) = (e.level(host), walker(host, e, p)) else {
                continue;
            };
            for l in &mut self.lying {
                l.shoved |= l.level == level && l.held != Some(e) && l.shove(&who);
            }
        }
    }

    /// Carves the body or chunk a line meets first. Returns whether it met one.
    fn meet_lying(
        &mut self,
        host: &mut dyn ServerHost,
        config: &Config,
        level: LevelRef,
        blow: &Blow,
        only: Option<u32>,
        (how, by): (&str, Option<EntityRef>),
    ) -> bool {
        let first = self.first(level, blow.from, blow.dir, blow.reach, only);
        let Some((i, _)) = first else { return false };
        if self.lying[i].living.as_ref().is_some_and(|d| d.hit_at == self.tick) {
            // The mob itself was hit by the same thing: it is carved already.
            return true;
        }
        if !self.lying[i].cut(host, config, blow) {
            // Nothing is left of it.
            let gone = self.lying.remove(i);
            gone.entity.discard(host);
            if let Some(d) = &gone.living {
                life::kill(host, d.entity, "", by);
            }
        } else if self.lying[i].living.is_some() {
            self.hurt_down(host, i, blow.ratio, how, by);
        }
        true
    }
    fn strikes(&mut self, host: &mut dyn ServerHost, config: &Config, players: Vec<u128>) {
        let now = self.tick;
        self.struck.retain(|_, at| now - *at < STRIKE_EVERY);
        for uuid in players {
            let Some(player) = host.player(uuid) else {
                continue;
            };
            let e = player.entity();
            if self.struck.contains_key(&uuid) || player.is_spectator(host) == Some(true) {
                continue;
            }
            let (Some(level), Some(eye), Some(dir)) =
                (e.level(host), e.eye_position(host), e.view_vector(host))
            else {
                continue;
            };
            let Some(living) = host.living(e) else {
                continue;
            };
            let read = |name: &str| living.attribute_value(host, name);
            let reach = read("minecraft:entity_interaction_range").unwrap_or(3.0);
            let damage = read("minecraft:attack_damage").unwrap_or(1.0);
            let weapon = living.hand_item(host, Hand::Main);
            let weapon = weapon.map(|w| w.item().id(host)).unwrap_or_default();
            let wound = config.hits.classify(&HitInfo {
                damage_type: "minecraft:player_attack",
                weapon: &weapon,
                direct_kind: "",
                has_attacker: true,
                has_direct: true,
                damage: damage as f32,
            });
            let reach = open_way(host, level, eye, dir, reach + 0.5);
            let blow = Blow {
                wound,
                from: eye,
                dir,
                reach,
                // A body doesn't defend itself: a blow goes deeper than into a living one.
                ratio: (damage / HEALTH * 1.5 + 0.1) * config.severity,
                seed: now.wrapping_mul(0x9E37_79B9) ^ uuid as u64,
                dismember: config.dismember,
            };
            if self.meet_lying(host, config, level, &blow, None, ("minecraft:player_attack", Some(e))) {
                self.struck.insert(uuid, now);
            }
        }
    }
    fn rounds(&mut self, host: &mut dyn ServerHost, config: &Config, rounds: &[Round]) {
        if self.lying.is_empty() {
            return;
        }
        for (n, r) in rounds.iter().enumerate() {
            let Some(level) = host.level(&r.dimension) else {
                continue;
            };
            let way = sub(r.to, r.from);
            let blow = Blow {
                wound: crate::damage::round(r.damage as f32),
                from: r.from,
                dir: norm_or(way, [0.0, -1.0, 0.0]),
                reach: len(way),
                ratio: (r.damage / HEALTH).min(1.5) * config.severity,
                seed: self.tick.wrapping_mul(0x9E37_79B9) ^ n as u64,
                dismember: config.dismember,
            };
            self.meet_lying(host, config, level, &blow, None, ("", None));
        }
    }
    /// Arrows fly through bodies: the game knows nothing of these.
    fn arrows(&mut self, host: &mut dyn ServerHost, config: &Config) {
        let mut hits = Vec::new();
        for l in self.lying.iter().filter(|l| l.phase != Phase::Sinking) {
            let r = l.doll.reach();
            let o = l.remains.origin;
            let low = std::array::from_fn(|a| r[a] + o[a] - 3.0);
            let high = std::array::from_fn(|a| r[a + 3] + o[a] + 3.0);
            for e in l.level.entities_in(host, low, high).unwrap_or_default() {
                let kind = e.kind(host).map(|k| k.id(host)).unwrap_or_default();
                if !(kind.ends_with("arrow") || kind.ends_with("trident")) {
                    continue;
                }
                let pair = (e.id(), l.entity.id());
                let vel = e.velocity(host).unwrap_or_default();
                if len(vel) < 0.3 || self.pierced.contains(&pair) {
                    continue;
                }
                if let Some(at) = e.position(host) {
                    hits.push((pair, l.level, at, vel, kind));
                }
            }
        }
        for (pair, level, at, vel, kind) in hits {
            let speed = len(vel);
            // Vanilla's arrow does two hearts for every block a tick.
            let damage = 2.0 * speed;
            let wound = config.hits.classify(&HitInfo {
                damage_type: "minecraft:arrow",
                weapon: "",
                direct_kind: &kind,
                has_attacker: true,
                has_direct: true,
                damage: damage as f32,
            });
            let dir = mul(vel, 1.0 / speed);
            let blow = Blow {
                wound,
                from: sub(at, mul(dir, speed)),
                dir,
                reach: speed * 2.0,
                ratio: damage / HEALTH * config.severity,
                seed: self.tick ^ u64::from(pair.0) << 20,
                dismember: config.dismember,
            };
            if self.meet_lying(host, config, level, &blow, Some(pair.1), ("", None)) {
                self.pierced.push_back(pair);
                if self.pierced.len() > 64 {
                    self.pierced.pop_front();
                }
            }
        }
    }
    fn blasts(&mut self, host: &mut dyn ServerHost, config: &Config, blasts: &[Blast]) {
        for b in blasts {
            let Some(level) = host.level(&b.dimension) else {
                continue;
            };
            let near: Vec<(u32, V3)> = self
                .lying
                .iter()
                .filter(|l| l.level == level)
                .filter_map(|l| Some((l.entity.id(), l.place()?)))
                .filter(|(_, at)| len(sub(*at, b.at)) < b.radius * 2.0)
                .collect();
            for (id, at) in near {
                let way = sub(at, b.at);
                let far = len(way);
                let dir = norm_or(way, [0.0, 1.0, 0.0]);
                // What stands between shields it, as it does the living.
                if open_way(host, level, b.at, dir, far) + 0.6 < far {
                    continue;
                }
                let blow = Blow {
                    wound: Wound::new(Class::Blast),
                    from: b.at,
                    dir,
                    reach: far + 1.5,
                    ratio: (1.0 - far / (b.radius * 2.0)) * 1.4 * config.severity,
                    seed: self.tick ^ u64::from(id) << 24,
                    dismember: config.dismember,
                };
                self.meet_lying(host, config, level, &blow, Some(id), ("", None));
            }
        }
    }

    fn move_remains(&mut self, host: &mut dyn ServerHost, config: &Config) {
        let now = self.tick;
        self.lying.retain_mut(|l| {
            // Its chunk went, or something took it away.
            if l.entity.position(host).is_none() {
                l.let_up(host);
                return false;
            }
            l.age += 1;
            if config.burn_bodies && (now + u64::from(l.entity.id())).is_multiple_of(SINGE_EVERY) {
                l.singe(host);
            }
            match l.phase {
                Phase::Moving => {
                    if !step(host, l.level, l.remains.origin, &mut l.doll) {
                        // The ground isn't loaded: wait for it.
                        l.age = 0;
                    }
                    let asleep = l.doll.asleep;
                    if asleep {
                        (l.phase, l.age) = (Phase::Settled, 0);
                    }
                    // One that moves of itself strays sooner from what clients work out.
                    // So does one that is carried or walked into, which their own players do.
                    let every = match std::mem::take(&mut l.shoved) {
                        true => 3,
                        false if l.doll.alive() || l.held.is_some() => KEY_FRAME / 2,
                        false => KEY_FRAME,
                    };
                    if asleep || l.doll.ticks.is_multiple_of(every) {
                        l.tell(host);
                    }
                }
                Phase::Settled if config.chunk_seconds != FOREVER && l.age >= config.chunk_seconds.saturating_mul(20) => {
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
        let down: Vec<u32> = self.lying.iter().filter_map(|l| Some(l.living.as_ref()?.entity.id())).collect();
        let (mut mended, now) = (Vec::new(), self.tick);
        self.wounded.retain(|id, w| {
            if down.contains(id) {
                return true;
            }
            let Some(living) = host.living(w.entity) else {
                return false;
            };
            let (Some(health), Some(max)) = (living.health(host), living.max_health(host)) else {
                return false;
            };
            let before = std::mem::replace(&mut w.health, health);
            if (now / HEAL_EVERY + u64::from(*id)).is_multiple_of(4) {
                // It may have put something on or off.
                w.clothe(host);
            }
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
            mended.push((*id, crate::vitals::Parts::of(w.layout, &w.state), if full { 1.0 } else { share }));
            if w.state.unhurt() {
                let at = holder(host, w.entity);
                let _ = WOUNDS.remove(host, at);
                let _ = WORN.remove(host, at);
                return false;
            }
            w.save(host);
            true
        });
        for (id, left, share) in mended {
            self.mended(id, left, share);
        }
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

/// What someone who walks shoves bodies with. None for those who don't touch the ground they are over.
/// Both sides use it.
pub fn walker(host: &dyn mod_api::Host, e: EntityRef, p: PlayerRef) -> Option<Walker> {
    let flies = p.abilities(host).is_some_and(|a| a.flying);
    let on_foot = !flies
        && e.is_alive(host) != Some(false)
        && e.is_passenger(host) != Some(true)
        && p.is_spectator(host) != Some(true);
    let [lo, hi] = e.bounding_box(host).filter(|_| on_foot)?;
    let vel = mul(e.velocity(host)?, 20.0);
    Some(Walker { lo, hi, vel })
}
/// Where someone holds what they carry: before their chest. Both sides use it.
pub fn in_hand(host: &dyn mod_api::Host, e: EntityRef) -> Option<V3> {
    let dir = looking(e.rotation(host)?);
    let scale = e.dimensions(host).map_or(1.0, |d| (d[1] / 1.8).clamp(0.3, 4.0));
    let hand = add(mul(dir, CARRIED), [0.0, -0.35, 0.0]);
    Some(add(e.eye_position(host)?, mul(hand, scale)))
}
fn can_carry(host: &dyn ServerHost, e: EntityRef) -> bool {
    let player = host.living(e).and_then(|l| l.player(host));
    e.is_alive(host) == Some(true) && player.is_some_and(|p| p.is_spectator(host) != Some(true))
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

/// How far a line of length `reach` gets before a block stops it.
fn open_way(host: &dyn ServerHost, level: LevelRef, from: V3, dir: V3, reach: f64) -> f64 {
    let to = add(from, mul(dir, reach));
    level
        .clip(host, from, to, ClipBlock::Collider, ClipFluid::None)
        .filter(|h| !h.miss)
        .map_or(reach, |h| len(sub(h.location, from)))
}
fn coat_of(host: &mut dyn ServerHost, e: EntityRef) -> Option<String> {
    let kind = e.kind(host)?.id(host);
    coat(&kind, &e.nbt(host)?)
}

/// What a gun mod tells of its rounds, which are no entities the game could tell of. A mod that
/// shoots declares the same trait, asks for `voxel_gore:rounds`, and does without when it isn't
/// there.
#[mod_api::extension]
pub trait Rounds: Send + Sync {
    /// A round flew this way in this tick, open air from end to end, and would do `damage`.
    fn flew(
        &self,
        host: &mut dyn ServerHost,
        dimension: &str,
        from: [f64; 3],
        to: [f64; 3],
        damage: f64,
    );
    /// A round is about to hurt `victim`: where it meets them, and how it flies.
    fn meets(&self, host: &mut dyn ServerHost, victim: u32, at: [f64; 3], velocity: [f64; 3]);
    /// Something of the gun mod's own went off here, which the game's explosions don't tell of.
    fn burst(&self, host: &mut dyn ServerHost, dimension: &str, at: [f64; 3], radius: f64);
}
pub const ROUNDS: ServiceKey<dyn Rounds> = ServiceKey::new("voxel_gore:rounds");
pub struct Told(pub Arc<Server>);
impl Rounds for Told {
    fn flew(&self, _: &mut dyn ServerHost, dimension: &str, from: V3, to: V3, damage: f64) {
        self.0.round(Round {
            dimension: dimension.to_owned(),
            from,
            to,
            damage,
        });
    }
    fn meets(&self, _: &mut dyn ServerHost, victim: u32, at: V3, velocity: V3) {
        self.0.shot(victim, at, velocity);
    }
    fn burst(&self, _: &mut dyn ServerHost, dimension: &str, at: V3, radius: f64) {
        if finite(at) && radius.is_finite() {
            self.0.fuse(at, radius.clamp(0.5, 32.0));
            self.0.blast(dimension, at);
        }
    }
}

impl Lying {
    fn body(&self) -> Body<'_> {
        Body {
            layout: self.remains.layout,
            stand: &self.remains.stand,
            parts: &self.remains.parts,
            doll: &self.doll,
        }
    }
    fn place(&self) -> Option<V3> {
        let first = self.doll.bodies.first()?;
        Some(add(self.remains.origin, first.pose.p))
    }
    /// Chars it where it lies in fire or lava, which takes it once nothing is left to char.
    fn singe(&mut self, host: &mut dyn ServerHost) {
        if self.phase == Phase::Sinking || fireproof(self.remains.layout.species) {
            return;
        }
        let bodies = &self.doll.bodies;
        let (mut fire, mut lava) = (false, false);
        // Its first, middle and last piece stand for all of it.
        for b in [0, bodies.len() / 2, bodies.len().saturating_sub(1)].iter().filter_map(|i| bodies.get(*i)) {
            let at = add(self.remains.origin, b.pose.p).map(|v| v.floor() as i32);
            match self.level.block(host, at).map(|k| k.id(host)).as_deref() {
                Some("minecraft:fire" | "minecraft:soul_fire") => fire = true,
                Some("minecraft:lava") => lava = true,
                _ => {}
            }
        }
        if !(fire || lava) {
            return;
        }
        if self.burnt < 255 {
            self.burnt = self.burnt.saturating_add(if lava { MELTS } else { SINGES });
        } else if lava {
            (self.held, self.doll.hold) = (None, None);
            (self.phase, self.age) = (Phase::Sinking, 0);
        } else {
            return;
        }
        self.tell(host);
    }
    fn let_go(&mut self, host: &mut dyn ServerHost) {
        (self.held, self.doll.hold) = (None, None);
        self.tell(host);
    }
    /// `who`, in the level's own coordinates, walks. Whether this was in their way.
    fn shove(&mut self, who: &Walker) -> bool {
        let far = self.place().is_none_or(|p| len(sub(p, who.lo)) > 6.0);
        if far || self.phase == Phase::Sinking || !self.doll.shove(&who.from(self.remains.origin)) {
            return false;
        }
        if self.phase == Phase::Settled {
            (self.phase, self.age) = (Phase::Moving, 0);
        }
        true
    }
    /// Takes a blow. False when nothing is left of it after.
    fn cut(&mut self, host: &mut dyn ServerHost, config: &Config, blow: &Blow) -> bool {
        let origin = self.remains.origin;
        let here = Blow {
            from: sub(blow.from, origin),
            ..*blow
        };
        let Some(out) = cut(&self.body(), &here) else {
            return true;
        };
        let more = out.parts.pieces.len() > self.remains.parts.pieces.len();
        let (layout, stand) = (self.remains.layout, self.remains.stand);
        let lived = self.doll.lived;
        self.doll = self.doll.recut(layout, &out.parts, &stand, &out.from);
        self.remains.parts = out.parts;
        // It struggles on, if the blow left it the brain to.
        self.doll.enliven(self.remains.nerves(&self.doll), lived);
        let kind = SPECIES[layout.species].kind;
        let at = add(origin, out.at);
        let mut splash = Splash {
            x: at[0],
            y: at[1],
            z: at[2],
            dx: blow.dir[0] as f32,
            dy: blow.dir[1] as f32,
            dz: blow.dir[2] as f32,
            // The dead don't spray as the living do.
            ratio: (blow.ratio * 0.5).min(4.0) as f32,
            class: blow.wound.class as u8,
            kind: kind.to_owned(),
            hostile: self.remains.hostile,
            victim: self.entity.id() as i32,
            flesh: 0,
            bone: 0,
            brain: 0,
            guts: 0,
        };
        splash.spill(&out.spill, layout.fineness());
        tell(host, self.level, &splash);
        if more {
            let sound = "minecraft:entity.turtle.egg_break";
            let to = SoundSource::Neutral;
            self.level.play_sound(host, sound, at, to, 0.8, 0.6);
        }
        if self.remains.parts.pieces.is_empty() {
            return false;
        }
        let push = blow.wound.impulse * config.impulse * blow.ratio.clamp(0.15, 1.2);
        if blow.wound.class == Class::Blast {
            self.doll
                .strike(out.at, add(mul(blow.dir, push * 0.7), [0.0, 2.0, 0.0]), 5.0);
        } else {
            let lift = add(mul(blow.dir, push * 0.6), [0.0, 0.5, 0.0]);
            self.doll.nudge(out.at, lift);
        }
        (self.phase, self.age) = (Phase::Moving, 0);
        let holder = Holder::Entity(self.entity.id());
        let _ = REMAINS.set(host, holder, self.remains.encode());
        self.tell(host);
        true
    }
    fn tell(&self, host: &mut dyn ServerHost) {
        let mut frame = Motion { burnt: self.burnt, living: self.living.is_some(), ..Motion::of(self.phase, &self.doll) };
        if let (Some(e), Some(h)) = (self.held, self.doll.hold) {
            frame.held = Some((e.id(), h.piece as u8, h.at));
        }
        let _ = MOTION.set(host, Holder::Entity(self.entity.id()), frame.encode());
        // The entity goes with its pieces, so it is tracked, lit and culled where they are.
        if let Some(b) = self.doll.bodies.first() {
            let at = add(self.remains.origin, b.pose.p);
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
        dismember: bool,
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
            dismember,
            hang_chance: config.hang_chance,
            max_voxels: (budget.max(64) as f64 * self.layout.fineness()) as usize,
        };
        carve::carve(self.layout, &mut self.state, &hit, &limits)
    }
    /// Tells what it wears, when that isn't known yet.
    fn clothe(&mut self, host: &mut dyn ServerHost) {
        if !self.state.parts.iter().any(|p| p.gone.any()) {
            return;
        }
        let mut all = worn(host, self.entity);
        all.retain(|w| matches!(w, Worn::Layer { .. } | Worn::Gear { .. }));
        if let Some(texture) = coat_of(host, self.entity) {
            all.push(Worn::Layer { layer: crate::dress::COAT.into(), texture, tint: 0xFF_FFFF });
        }
        let bytes = crate::state::encode_worn(&all);
        if self.clothes.as_ref() != Some(&bytes) {
            let at = holder(host, self.entity);
            let _ = WORN.set(host, at, bytes.clone());
            self.clothes = Some(bytes);
        }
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
    fn only_what_was_far_harder_than_it_had_to_be_bursts_or_crushes() {
        let blunt = Wound::new(Class::Blunt);
        // A fist, a fall that only just kills, and a sword stay what they are.
        assert_eq!(overkill(blunt, 0.05, "minecraft:player_attack"), (blunt, 0.05));
        assert_eq!(overkill(blunt, 1.1, "minecraft:fall"), (blunt, 1.1));
        let blade = Wound::new(Class::Blade);
        assert_eq!(overkill(blade, 3.0, "minecraft:player_attack"), (blade, 3.0));
        let (fell, ratio) = overkill(blunt, 3.0, "minecraft:fall");
        assert_eq!((fell.class, ratio), (Class::Blast, 1.0));
        assert!(fell.impulse < 5.0);
        assert!(overkill(blunt, 0.4, "minecraft:falling_anvil").0.depth > blunt.depth);
        assert!(overkill(blunt, 1.0, "minecraft:mob_attack").0.depth > blunt.depth);
    }
    #[test]
    fn a_very_long_fall_tears_a_body_apart_and_an_anvil_crushes_its_head() {
        let layout = Layout::of(species_index("minecraft:player").unwrap(), 1);
        let limits = Limits { dismember: true, hang_chance: 0.0, max_voxels: 100_000 };
        let hit = |ratio: f64, kind: &str, from: V3, dir: V3| {
            let (wound, ratio) = overkill(Wound::new(Class::Blunt), ratio, kind);
            let mut state = BodyState::whole(layout);
            let hit = Hit { wound, from, dir, ratio, seed: 5, lethal: true };
            carve::carve(layout, &mut state, &hit, &limits).unwrap();
            state
        };
        // A model's y goes down.
        let limbs = |s: &BodyState| (2..6).filter(|i| !s.works(layout, *i)).count();
        let fell = hit(4.5, "minecraft:fall", [1.0, 60.0, 0.5], [0.0, -1.0, 0.0]);
        assert!(limbs(&fell) >= 3, "{}", limbs(&fell));
        let short = hit(1.1, "minecraft:fall", [1.0, 60.0, 0.5], [0.0, -1.0, 0.0]);
        assert!(short.gone() * 3 < fell.gone(), "{} {}", short.gone(), fell.gone());
        let down = |kind| hit(0.8, kind, [0.5, -40.0, 0.5], [0.0, 1.0, 0.0]).parts[1].gone.count();
        assert!(down("minecraft:falling_anvil") > 60, "{}", down("minecraft:falling_anvil"));
    }
    #[test]
    fn what_burns_to_death_is_charred_and_what_is_fireproof_is_not() {
        assert!(charred("minecraft:lava") > charred("minecraft:on_fire"));
        assert_eq!(charred("minecraft:arrow"), 0);
        assert!(charred("minecraft:player_explosion") > 0);
        let proof = |kind: &str| fireproof(species_index(kind).unwrap());
        assert!(proof("minecraft:iron_golem") && proof("minecraft:zombified_piglin"));
        assert!(!proof("minecraft:cow") && !proof("minecraft:zombie"));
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
                worn: Vec::new(),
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
                spared: false,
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
    fn a_gun_mod_is_heard_through_the_service() {
        use mod_api::testing::{FakeHost, with_mods};
        struct Gore(Arc<Server>);
        #[mod_api::__subscriptions]
        impl mod_api::Hooks for Gore {
            fn register(
                &self,
                r: &mut dyn mod_api::Registrar,
                _: &mod_api::RegistrationContext,
            ) {
                let server = self.0.clone();
                r.declare_service(&ROUNDS);
                r.provide_service(&ROUNDS, move || Box::new(Told(server.clone())));
            }
        }
        let server = Arc::new(Server::default());
        let told = Told(server.clone());
        let mods = vec![mod_api::ModEntry::new(
            "voxel_gore",
            Box::new(Gore(server.clone())),
        )];
        with_mods(mods.into(), || {
            let mut host = FakeHost::new();
            told.flew(&mut host, "minecraft:overworld", [0.0; 3], [9.0, 0.0, 0.0], 8.0);
            told.meets(&mut host, 5, [1.0; 3], [10.0, 0.0, 0.0]);
            told.meets(&mut host, 5, [f64::NAN; 3], [10.0, 0.0, 0.0]);
            told.burst(&mut host, "minecraft:overworld", [2.0; 3], 3.0);
        });
        let noted = lock(&server.noted);
        assert_eq!((noted.rounds.len(), noted.shot.len()), (1, 1));
        assert_eq!(noted.shot[&5].at, [1.0; 3]);
        assert_eq!(noted.blasts[0].radius, 3.0);
    }
    #[test]
    fn a_config_is_taken_and_its_mistakes_named() {
        let server = Server::default();
        assert_eq!(server.config().max_bodies, 48);
        assert_eq!(server.set_config("max_bodies = 5\nwhat = 1").len(), 1);
        assert_eq!(server.config().max_bodies, 5);
    }
}
