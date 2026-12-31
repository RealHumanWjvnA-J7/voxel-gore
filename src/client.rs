//! The client's half: draws what the server decided, as far as this player's settings allow.
//!
//! A wounded part is hidden in the game's own model, and its voxels are drawn in its place by an
//! entity layer. Bodies and chunks are entities whose drawing is replaced; between the server's
//! key frames the same solver runs here.
use crate::config::Client as Looks;
use crate::damage::Class;
use crate::math::{Pose, Quat, Rng, V3, add, any_perp, cross, len, mul, norm_or, sub};
use crate::mesh::{Paint, Quad, Skin, build, skin_of};
use crate::model::{
    Category, Gait, PartDef, Role, SPECIES, Species, Tissue, category, species_index,
};
use crate::ragdoll::Ragdoll;
use crate::state::{MOTION, Motion, Phase, REMAINS, Remains, SINK_TICKS, Splash, WOUNDS};
use crate::voxel::{Bits, BodyState, Layout};
use mod_api::{
    BlockEntityDrawContext, ClientHost, EntityRenderLayer, EntityRenderState, EquipmentRender,
    EquipmentRenderPart, EquipmentRenderSlot, HiddenParts, Holder, HumanoidPart, MobCategory,
    MobRender, ParticleKey, ParticleOptions, PosedParts,
};
use std::collections::{HashMap, hash_map::Entry};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Bodies meshed in one tick at most. The rest follow in the next ones.
const MESHES_PER_TICK: usize = 6;
/// Blood particles one hit makes at most, whatever the settings multiply to.
const PARTICLES_MAX: f64 = 400.0;
/// Pool cells to a block.
const CELLS: f64 = 8.0;

struct PartMesh {
    part: usize,
    quads: Vec<Quad>,
    /// The half that hangs, and where it turns, in the part's frame.
    hanging: Vec<Quad>,
    hinge: V3,
    down: V3,
}
/// A living body's wounds, ready to draw.
struct Wounds {
    species: usize,
    texture: String,
    parts: Vec<PartMesh>,
    /// By part: nothing of it is left past its middle.
    lost: Vec<bool>,
    dangling: bool,
    category: Category,
    /// Drawn at all, by this player's settings and distance. Worked out once a tick, so that
    /// hiding the game's part and drawing this one always agree.
    shown: bool,
}
struct Lying {
    remains: Remains,
    doll: Ragdoll,
    before: Vec<Pose>,
    phase: Phase,
    age: u32,
    texture: String,
    meshes: Option<Vec<Vec<Quad>>>,
    /// Rings of the pool, each the rectangles its growth adds: x0, z0, x1, z1.
    pool: Vec<Vec<[f64; 4]>>,
    ground: f64,
    shown: bool,
}

#[derive(Default)]
struct Scene {
    looks: Option<Looks>,
    skins: HashMap<(usize, bool), Option<Arc<Skin>>>,
    /// Holders whose wounds changed, and entities whose make-up or motion did.
    dirty: Vec<Holder>,
    wounds: HashMap<u32, Wounds>,
    /// Which entity a wounded player is now: a respawn gives a new one.
    players: HashMap<u128, u32>,
    lying: HashMap<u32, Lying>,
    eye: V3,
    rng: u64,
}
#[derive(Default)]
pub struct Client {
    scene: Mutex<Scene>,
    pub dust: OnceLock<ParticleKey>,
}

impl Client {
    fn scene(&self) -> MutexGuard<'_, Scene> {
        self.scene.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The settings changed: they are read again on the next tick, and everything drawn again.
    pub fn reread(&self) {
        let mut s = self.scene();
        s.looks = None;
    }
    /// The resources changed, and the models with them.
    pub fn reload(&self) {
        let mut s = self.scene();
        s.skins.clear();
        s.lying.values_mut().for_each(|l| l.meshes = None);
        let again: Vec<Holder> = s.wounds.keys().map(|id| Holder::Entity(*id)).collect();
        let players: HashMap<u32, u128> = s.players.iter().map(|(u, id)| (*id, *u)).collect();
        s.dirty.extend(again.into_iter().map(|h| match h {
            Holder::Entity(id) if players.contains_key(&id) => Holder::Player(players[&id]),
            other => other,
        }));
    }
    pub fn clear(&self) {
        let mut s = self.scene();
        let (skins, looks) = (std::mem::take(&mut s.skins), s.looks);
        *s = Scene {
            skins,
            looks,
            ..Scene::default()
        };
    }
    pub fn changed(&self, holder: Holder) {
        let mut s = self.scene();
        if !s.dirty.contains(&holder) {
            s.dirty.push(holder);
        }
    }
    pub fn left(&self, id: u32) {
        let mut s = self.scene();
        s.wounds.remove(&id);
        s.lying.remove(&id);
    }

    pub fn tick(&self, host: &mut dyn ClientHost) {
        let mut s = std::mem::take(&mut *self.scene());
        let looks = *s.looks.get_or_insert_with(|| {
            let host: &dyn ClientHost = host;
            Looks::read(|key| host.setting("voxel_gore", key))
        });
        if let Some(player) = host.local_player() {
            if let Some(eye) = player.entity().eye_position(host) {
                s.eye = eye;
            }
            s.update(host);
            s.choose(host, &looks);
            if !host.is_paused() {
                s.advance(host, &looks, self.dust.get().copied());
            }
        }
        // What the hooks noted meanwhile stays noted.
        let mut now = self.scene();
        s.dirty.append(&mut now.dirty);
        *now = s;
    }

    pub fn splash(&self, host: &mut dyn ClientHost, e: &Splash) {
        let mut s = self.scene();
        let Some(looks) = s.looks else { return };
        let Some(dust) = self.dust.get().copied() else {
            return;
        };
        if !looks.on(category(&e.kind, e.hostile)) {
            return;
        }
        let at = [e.x, e.y, e.z];
        if !crate::math::finite(at) || len(sub(at, s.eye)) > looks.distance {
            return;
        }
        s.rng = s.rng.wrapping_add(0x9E37_79B9);
        let mut rng = Rng(s.rng);
        drop(s);
        let tissue = species_index(&e.kind).map_or(Tissue::Flesh, |i| SPECIES[i].tissue);
        let dir = norm_or(
            [f64::from(e.dx), f64::from(e.dy), f64::from(e.dz)],
            [0.0, 1.0, 0.0],
        );
        let share = f64::from(e.ratio.clamp(0.0, 1.5));
        let count = (looks.particles * (0.15 + share)).min(PARTICLES_MAX) as usize;
        let class = Class::from_u8(e.class);
        let drop = ParticleOptions::dust(dust, rgb(looks.color(tissue)), looks.particle_size);
        for _ in 0..count {
            // Out along the blow for a round, back towards the blade for a cut, all ways for a
            // blast.
            let (along, wide, far) = match class {
                Class::Ballistic => (if rng.unit() < 0.8 { 1.0 } else { -0.5 }, 0.35, 1.6),
                Class::Pierce => (-0.6, 0.35, 0.5),
                Class::Blast => (0.3, 1.0, 1.4),
                _ => (-0.3, 0.7, 0.8),
            };
            let d = add(mul(dir, along), mul(rng.dir(), wide));
            let p = add(at, mul(d, rng.unit() * far * (0.4 + share)));
            host.add_particle(&drop, p, mul(d, 0.15));
        }
    }

    /// Hides what the wounds are drawn in place of. True hides the whole entity.
    pub fn before(&self, e: &MobRender<'_>, hidden: &mut HiddenParts) -> bool {
        let s = self.scene();
        let Some(looks) = s.looks else { return false };
        if e.death_time > 0 {
            let lies = |l: &Lying| l.shown && l.remains.victim == e.id;
            if s.lying.values().any(lies) {
                return true;
            }
        }
        if let Some(w) = s.wounds.get(&e.id).filter(|w| w.shown && !e.baby) {
            for p in &w.parts {
                if looks.dismember || !w.lost[p.part] {
                    let _ = hidden.hide_named(SPECIES[w.species].body.parts[p.part].name);
                }
            }
        }
        false
    }
    /// Armour and items go with the limb that wore them.
    pub fn worn(&self, e: &MobRender<'_>, equipment: &mut EquipmentRender) {
        let s = self.scene();
        if !s.looks.is_some_and(|l| l.dismember) {
            return;
        }
        let Some(w) = s.wounds.get(&e.id).filter(|w| w.shown && !e.baby) else {
            return;
        };
        for (def, lost) in SPECIES[w.species].body.parts.iter().zip(&w.lost) {
            use EquipmentRenderSlot as S;
            let slots: &[S] = match def.role {
                Role::Arm(true) => &[S::MainHand, S::Chest],
                Role::Arm(false) => &[S::OffHand, S::Chest],
                Role::Leg(_) => &[S::Legs, S::Feet],
                _ => &[],
            };
            if *lost {
                slots
                    .iter()
                    .for_each(|s| equipment.hide(*s, EquipmentRenderPart::Base));
            }
        }
    }

    /// Draws a living body's wounded parts, in its own model's frame.
    fn layer(&self, e: &Frame, posed: Option<&PosedParts>, draw: &mut dyn BlockEntityDrawContext) {
        let s = self.scene();
        let Some(looks) = s.looks else { return };
        let Some(w) = s.wounds.get(&e.id) else { return };
        if e.baby || !w.shown {
            return;
        }
        let species = &SPECIES[w.species];
        let red = e.red;
        draw.push();
        draw.model_frame();
        for m in &w.parts {
            if w.lost[m.part] && !looks.dismember {
                continue;
            }
            let def = &species.body.parts[m.part];
            let pose = posed
                .and_then(|p| posed_part(p, def))
                .unwrap_or_else(|| gait(species.body.gait, def, e));
            let put = |pose: Pose, v: V3| pose.apply(v).map(|x| (x / 16.0) as f32);
            for q in &m.quads {
                paint(draw, q, &w.texture, species.tissue, red, |v| put(pose, v));
            }
            if !m.hanging.is_empty() {
                // It hangs the way the ground is, and swings a little.
                let ground = pose.q.unrotate([0.0, 1.0, 0.0]);
                let sway = (e.age * 0.12).sin() * 0.12 * (1.0 + e.speed * 3.0);
                let q = Quat::axis_angle(any_perp(ground), sway)
                    .then_local(Quat::between(m.down, ground));
                for quad in &m.hanging {
                    paint(draw, quad, &w.texture, species.tissue, red, |v| {
                        put(pose, add(m.hinge, q.rotate(sub(v, m.hinge))))
                    });
                }
            }
        }
        draw.pop();
    }

    /// Draws a body or chunk.
    pub fn remains(&self, id: u32, partial: f32, draw: &mut dyn BlockEntityDrawContext) {
        let s = self.scene();
        let Some(looks) = s.looks else { return };
        let Some(at) = draw.entity_transform().map(|t| t.position_at(partial)) else {
            return;
        };
        let Some(l) = s.lying.get(&id).filter(|l| l.shown) else {
            return;
        };
        let Some(meshes) = &l.meshes else { return };
        let species = &SPECIES[l.remains.layout.species];
        let from = sub(l.remains.origin, at);
        let partial = f64::from(partial);
        let sink = if l.phase == Phase::Sinking {
            (f64::from(l.age) + partial) / f64::from(SINK_TICKS) * 0.6
        } else {
            0.0
        };
        let from = sub(from, [0.0, sink, 0.0]);
        let texel = l.remains.stand.scale / 16.0;
        for ((b, before), quads) in l.doll.bodies.iter().zip(&l.before).zip(meshes) {
            let pose = before.lerp(&b.pose, partial);
            for q in quads {
                paint(draw, q, &l.texture, species.tissue, false, |v| {
                    add(from, pose.apply(mul(sub(v, b.com), texel))).map(|x| x as f32)
                });
            }
        }
        if looks.pools && species.tissue.bleeds() && l.phase != Phase::Moving {
            let color = looks.color(species.tissue);
            let rings = if l.phase == Phase::Sinking {
                l.pool.len()
            } else {
                1 + l.age as usize / 15
            };
            // A little apart, so that pools that cross don't flicker.
            let y = (from[1] + l.ground + 0.004 + f64::from(id % 8) * 0.0008) as f32;
            for r in l.pool.iter().take(rings).flatten() {
                let [x0, z0, x1, z1] = [
                    r[0] + from[0],
                    r[1] + from[2],
                    r[2] + from[0],
                    r[3] + from[2],
                ]
                .map(|v| v as f32);
                let corners = [[x0, y, z0], [x0, y, z1], [x1, y, z1], [x1, y, z0]];
                draw.quad(
                    "voxel_gore:entity/fluid",
                    corners,
                    [0.0, 0.0, 16.0, 16.0],
                    color,
                );
            }
        }
    }
}

/// What drawing needs of a living entity's frame.
struct Frame {
    id: u32,
    age: f64,
    baby: bool,
    red: bool,
    /// How far the walk has come, and how fast it goes.
    walk: f64,
    speed: f64,
    /// The head's pitch, and its turn from the body, in degrees.
    head: [f64; 2],
}

/// The layer added to every species with a body.
pub struct Layer(pub Arc<Client>);
impl EntityRenderLayer for Layer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        parts: Option<&PosedParts>,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        if let Some(l) = &entity.living {
            let frame = Frame {
                id: entity.id,
                age: entity.age.into(),
                baby: l.is_baby,
                red: l.has_red_overlay,
                walk: l.walk_animation_pos.into(),
                speed: l.walk_animation_speed.into(),
                head: [l.x_rot, l.y_rot].map(f64::from),
            };
            self.0.layer(&frame, parts, draw);
        }
        Ok(())
    }
}

fn rgb(c: u32) -> [f32; 3] {
    [c >> 16, c >> 8, c].map(|v| (v & 255) as f32 / 255.0)
}
fn times(a: u32, b: u32) -> u32 {
    [16, 8, 0]
        .into_iter()
        .map(|s| ((a >> s & 255) * (b >> s & 255) / 255) << s)
        .sum()
}
/// What a cut shows, as a colour over the mod's grey textures.
fn inside(tissue: Tissue, paint: Paint) -> u32 {
    match (tissue, paint) {
        (_, Paint::Skin) => 0xFF_FFFF,
        (Tissue::Metal, _) => 0xB4_AEA4,
        (Tissue::Bone, _) => 0xE4_DDC6,
        (Tissue::Plant, Paint::Bone) => 0xA9_BC7E,
        (Tissue::Plant, _) => 0x4E_8A36,
        (Tissue::Ender, Paint::Bone) => 0xCF_B8DC,
        (Tissue::Ender, _) => 0x4A_1C63,
        (_, Paint::Bone) => 0xEC_E3CB,
        (_, Paint::Organ) => 0x8C_1F3A,
        (Tissue::Rotten, Paint::Flesh) => 0x74_3A2C,
        (Tissue::Flesh, Paint::Flesh) => 0xB4_2C26,
    }
}
fn paint(
    draw: &mut dyn BlockEntityDrawContext,
    q: &Quad,
    texture: &str,
    tissue: Tissue,
    red: bool,
    put: impl Fn(V3) -> [f32; 3],
) {
    let sprite = match q.paint {
        Paint::Skin => texture,
        Paint::Bone => "voxel_gore:entity/bone",
        Paint::Flesh | Paint::Organ => "voxel_gore:entity/flesh",
    };
    let mut tint = inside(tissue, q.paint);
    if q.hurt {
        tint = times(tint, 0xB4_7C8C);
    }
    if red {
        tint = times(tint, 0xFF_8080);
    }
    draw.quad(sprite, q.corners.map(put), q.uv, tint);
}

fn posed_part(parts: &PosedParts, def: &PartDef) -> Option<Pose> {
    let part = match def.name {
        "head" => HumanoidPart::Head,
        "body" => HumanoidPart::Body,
        "right_arm" => HumanoidPart::RightArm,
        "left_arm" => HumanoidPart::LeftArm,
        "right_leg" => HumanoidPart::RightLeg,
        "left_leg" => HumanoidPart::LeftLeg,
        _ => return None,
    };
    let p = parts.get(part)?.pose;
    Some(Pose {
        p: [p.x, p.y, p.z].map(f64::from),
        q: Quat::euler_zyx(p.x_rot.into(), p.y_rot.into(), p.z_rot.into()),
    })
}

/// Vanilla's walk, for the bodies the game gives no posed parts of.
fn gait(gait: Gait, def: &PartDef, e: &Frame) -> Pose {
    let mut pose = def.rest();
    let (at, speed) = (e.walk * 0.6662, e.speed);
    let swing = |half: bool| {
        let phase = if half { std::f64::consts::PI } else { 0.0 };
        (at + phase).cos() * 1.4 * speed
    };
    let x_rot = match (def.role, gait) {
        (Role::Head, _) => {
            pose.q = Quat::euler_zyx(e.head[0].to_radians(), e.head[1].to_radians(), 0.0);
            return pose;
        }
        // Diagonal legs go together.
        (Role::Leg(right), Gait::Quadruped) => swing(right != def.name.contains("hind")),
        (Role::Leg(right), Gait::Villager) => swing(!right) * 0.5,
        (Role::Leg(right), _) => swing(!right),
        _ => return pose,
    };
    pose.q = Quat::euler_zyx(x_rot, 0.0, 0.0);
    pose
}

impl Scene {
    /// Picks what is drawn until the next tick: what the settings show, in their distance, and of
    /// the bodies the nearest ones up to their most.
    fn choose(&mut self, host: &dyn ClientHost, looks: &Looks) {
        let eye = self.eye;
        for (id, w) in &mut self.wounds {
            let at = host.entity(*id).and_then(|e| e.position(host));
            w.shown = looks.wounds
                && looks.on(w.category)
                && at.is_some_and(|p| len(sub(p, eye)) <= looks.distance);
        }
        let mut near: Vec<(f64, u32)> = Vec::with_capacity(self.lying.len());
        for (id, l) in &mut self.lying {
            l.shown = false;
            let kind = SPECIES[l.remains.layout.species].kind;
            let wanted = if l.remains.victim == 0 {
                looks.dismember
            } else {
                looks.ragdolls
            };
            let far = l.place().map_or(f64::INFINITY, |p| len(sub(p, eye)));
            if wanted
                && l.meshes.is_some()
                && far <= looks.distance
                && looks.on(category(kind, l.remains.hostile))
            {
                near.push((far, *id));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, id) in near.iter().take(looks.max_bodies) {
            if let Some(l) = self.lying.get_mut(id) {
                l.shown = true;
            }
        }
    }

    /// Takes in what the server sent since the last tick.
    fn update(&mut self, host: &mut dyn ClientHost) {
        let mut later = Vec::new();
        let mut left = MESHES_PER_TICK;
        for holder in std::mem::take(&mut self.dirty) {
            if let Holder::Entity(id) = holder
                && REMAINS.has(host, holder).unwrap_or(false)
            {
                // A key frame costs next to nothing; its meshes are made below.
                self.lie(host, id);
                continue;
            }
            if left == 0 {
                later.push(holder);
                continue;
            }
            left -= 1;
            match holder {
                Holder::Player(uuid) => {
                    if !self.wounds_of(host, holder, Some(uuid)) {
                        later.push(holder);
                    }
                }
                Holder::Entity(_) => {
                    self.wounds_of(host, holder, None);
                }
                _ => {}
            }
        }
        self.dirty.extend(later);
        // A wounded player's entity can change under the same player.
        let moved: Vec<u128> = self
            .players
            .iter()
            .filter(|(uuid, id)| host.player(**uuid).is_some_and(|p| p.entity().id() != **id))
            .map(|(uuid, _)| *uuid)
            .collect();
        for uuid in moved {
            if let Some(old) = self.players.remove(&uuid) {
                self.wounds.remove(&old);
            }
            self.dirty.push(Holder::Player(uuid));
        }
        let unmeshed: Vec<u32> = self
            .lying
            .iter()
            .filter(|(_, l)| l.meshes.is_none())
            .map(|(id, _)| *id)
            .take(left)
            .collect();
        for id in unmeshed {
            self.mesh_lying(host, id);
        }
    }

    fn skin(
        &mut self,
        host: &dyn ClientHost,
        species: usize,
        player: Option<u128>,
    ) -> (String, Option<Arc<Skin>>) {
        let s: &Species = &SPECIES[species];
        let (mut texture, mut slim) = (s.texture.to_owned(), false);
        if let Some(uuid) = player
            && let Some(skins) = host.client_session().client_player_skins()
            && let Some(skin) = skins.entries.iter().find(|e| e.uuid == uuid)
        {
            (texture, slim) = (skin.skin.clone(), skin.slim);
        }
        let skin = self.skins.entry((species, slim)).or_insert_with(|| {
            let layer = if slim {
                "minecraft:player_slim#main"
            } else {
                s.layer
            };
            let skin = host.bake_layer(layer).and_then(|t| skin_of(&t, s.body));
            if skin.is_none() {
                crate::note(&format!(
                    "{layer} is not the model expected of {}: its wounds are not drawn",
                    s.kind
                ));
            }
            skin.map(Arc::new)
        });
        (texture, skin.clone())
    }

    /// Meshes a living body's wounds. False when its entity isn't here yet.
    fn wounds_of(
        &mut self,
        host: &mut dyn ClientHost,
        holder: Holder,
        player: Option<u128>,
    ) -> bool {
        let entity = match (holder, player) {
            (_, Some(uuid)) => host.player(uuid).map(|p| p.entity()),
            (Holder::Entity(id), _) => host.entity(id),
            _ => None,
        };
        let Some(entity) = entity else {
            // An entity's changes come after it; a player may be listed before they are seen.
            return player.is_none();
        };
        let id = entity.id();
        self.wounds.remove(&id);
        let Ok(Some(bytes)) = WOUNDS.get_existing(host, holder) else {
            if let Some(uuid) = player {
                self.players.remove(&uuid);
            }
            return true;
        };
        let Some(key) = entity.kind(host) else {
            return player.is_none();
        };
        let kind = key.id(host);
        let hostile = key.category(host) == Some(MobCategory::Monster);
        let Some(species) = species_index(&kind) else {
            return true;
        };
        let Some((layout, state)) = BodyState::decode(species, &bytes) else {
            return true;
        };
        let (texture, skin) = self.skin(host, species, player);
        if let Some(skin) = skin {
            let mut w = wounds(layout, &state, species, texture, &skin);
            w.category = category(&kind, hostile);
            self.wounds.insert(id, w);
        }
        if let Some(uuid) = player {
            self.players.insert(uuid, id);
        }
        true
    }

    fn lie(&mut self, host: &mut dyn ClientHost, id: u32) {
        let holder = Holder::Entity(id);
        if let Entry::Vacant(free) = self.lying.entry(id) {
            let Ok(Some(bytes)) = REMAINS.get_existing(host, holder) else {
                return;
            };
            let Some(remains) = Remains::decode(&bytes) else {
                crate::note(&format!("remains {id} could not be read"));
                return;
            };
            let doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
            let before = doll.bodies.iter().map(|b| b.pose).collect();
            free.insert(Lying {
                remains,
                doll,
                before,
                phase: Phase::Moving,
                age: 0,
                texture: String::new(),
                meshes: None,
                pool: Vec::new(),
                ground: 0.0,
                shown: false,
            });
        }
        let motion = MOTION.get_existing(host, holder).ok().flatten();
        let (Some(l), Some(m)) = (
            self.lying.get_mut(&id),
            motion.and_then(|b| Motion::decode(&b)),
        ) else {
            return;
        };
        if !l.doll.restore(&m.pieces) {
            return;
        }
        l.doll.asleep = m.phase != Phase::Moving;
        if m.phase != l.phase {
            (l.phase, l.age) = (m.phase, 0);
            if m.phase != Phase::Moving && l.pool.is_empty() {
                l.spread(host, id);
            }
        }
    }

    fn mesh_lying(&mut self, host: &dyn ClientHost, id: u32) {
        let Some(l) = self.lying.get(&id) else { return };
        let (species, player) = (l.remains.layout.species, l.remains.skin);
        let (texture, skin) = self.skin(host, species, player);
        let Some(l) = self.lying.get_mut(&id) else {
            return;
        };
        let layout = l.remains.layout;
        let mesh = |f: &crate::carve::Fragment| {
            let mut out = Vec::new();
            let part = usize::from(f.part);
            build(layout, part, &f.keep, &f.hurt, skin.as_deref(), &mut out);
            if skin.is_none() {
                // The texture isn't laid out as this body is.
                out.iter_mut()
                    .filter(|q| q.paint == Paint::Skin)
                    .for_each(|q| q.paint = Paint::Flesh);
            }
            out
        };
        l.meshes = Some(l.remains.parts.pieces.iter().map(mesh).collect());
        l.texture = texture;
    }

    /// One tick of what moves and bleeds.
    fn advance(&mut self, host: &mut dyn ClientHost, looks: &Looks, dust: Option<ParticleKey>) {
        let level = host.local_player().and_then(|p| p.level(host));
        self.rng = self.rng.wrapping_add(1);
        let mut rng = Rng(self.rng);
        let mut drops: Vec<(V3, Tissue)> = Vec::new();
        for l in self.lying.values_mut() {
            l.age = l.age.saturating_add(1);
            for (b, now) in l.before.iter_mut().zip(&l.doll.bodies) {
                *b = now.pose;
            }
            let Some(at) = l.place() else { continue };
            if l.phase != Phase::Moving || len(sub(at, self.eye)) > looks.distance {
                continue;
            }
            if let Some(level) = level {
                crate::server::step(host, level, l.remains.origin, &mut l.doll);
            }
            if l.shown && rng.unit() < 0.5 {
                drops.push((at, l.remains.layout.tissue));
            }
        }
        for (id, w) in &self.wounds {
            // A stump or a hanging limb drips.
            if w.shown
                && (w.dangling || w.lost.contains(&true))
                && rng.unit() < 0.12
                && let Some(e) = host.entity(*id)
                && let (Some(p), Some(d)) = (e.position(host), e.dimensions(host))
            {
                let side = [
                    rng.signed() * d[0] * 0.4,
                    d[1] * 0.55,
                    rng.signed() * d[0] * 0.4,
                ];
                drops.push((add(p, side), SPECIES[w.species].tissue));
            }
        }
        let Some(dust) = dust.filter(|_| looks.particles > 0.0) else {
            return;
        };
        for (at, tissue) in drops.into_iter().filter(|(_, t)| t.bleeds()).take(32) {
            let drop = ParticleOptions::dust(dust, rgb(looks.color(tissue)), looks.particle_size);
            host.add_particle(&drop, at, [0.0, -0.05, 0.0]);
        }
    }
}

fn wounds(
    layout: &Layout,
    state: &BodyState,
    species: usize,
    texture: String,
    skin: &Skin,
) -> Wounds {
    let mut out = Wounds {
        species,
        texture,
        parts: Vec::new(),
        lost: Vec::new(),
        dangling: false,
        category: Category::Passive,
        shown: false,
    };
    for (pi, (p, s)) in layout.parts.iter().zip(&state.parts).enumerate() {
        out.lost
            .push(s.hang.is_none() && !state.works(layout, pi) && !p.def.role.vital());
        if !s.gone.any() && !s.hurt.any() {
            continue;
        }
        let mut near = Bits::new(p.len());
        let mut far = Bits::new(p.len());
        let cut = s.hang.map_or(usize::MAX, usize::from);
        for i in (0..p.len()).filter(|&i| !s.gone.get(i)) {
            let side = if p.slice(i) >= cut {
                &mut far
            } else {
                &mut near
            };
            side.set(i, true);
        }
        let mut m = PartMesh {
            part: pi,
            quads: Vec::new(),
            hanging: Vec::new(),
            hinge: [0.0; 3],
            down: [0.0; 3],
        };
        build(layout, pi, &near, &s.hurt, Some(skin), &mut m.quads);
        if cut != usize::MAX {
            build(layout, pi, &far, &s.hurt, Some(skin), &mut m.hanging);
            // It turns about what flesh is left at the cut.
            let bridge = far.ones().filter(|&i| p.slice(i) == cut);
            let (sum, n) = bridge.fold(([0.0; 3], 0.0), |(sum, n), i| {
                (add(sum, p.centre(i, layout.vs)), n + 1.0)
            });
            m.hinge = mul(sum, 1.0 / f64::max(n, 1.0));
            m.hinge[p.axis] = p.slice_edge(cut, layout.vs);
            m.down[p.axis] = if p.joint_high { -1.0 } else { 1.0 };
            tendon(&mut m.quads, m.hinge, m.down);
            out.dangling = true;
        }
        out.parts.push(m);
    }
    out
}

/// A strand one texel wide from the stump to the hanging half.
fn tendon(out: &mut Vec<Quad>, at: V3, down: V3) {
    let side = any_perp(down);
    let other = cross(down, side);
    for (a, b) in [(side, other), (other, mul(side, -1.0))] {
        for a in [a, mul(a, -1.0)] {
            let b = mul(b, if a == side || a == other { 0.5 } else { -0.5 });
            let face = add(at, mul(a, 0.5));
            let (top, low) = (mul(down, -1.2), mul(down, 1.2));
            out.push(Quad {
                corners: [
                    add(face, add(top, b)),
                    add(face, add(low, b)),
                    add(face, sub(low, b)),
                    add(face, sub(top, b)),
                ],
                uv: [0.0, 0.0, 1.0, 3.0],
                paint: Paint::Bone,
                hurt: false,
            });
        }
    }
}

impl Lying {
    /// Where it is: its first piece.
    fn place(&self) -> Option<V3> {
        let first = self.doll.bodies.first()?;
        Some(add(self.remains.origin, first.pose.p))
    }
    /// Works out the pool under the body once it lies: cells of the block tops it lies on, in
    /// rings that show one after the other.
    fn spread(&mut self, host: &dyn ClientHost, id: u32) {
        let Some(level) = host.local_player().and_then(|p| p.level(host)) else {
            return;
        };
        let bodies = &self.doll.bodies;
        let Some(first) = bodies.first() else { return };
        let mid = first.pose.p;
        let origin = self.remains.origin;
        let voxels: usize = self
            .remains
            .parts
            .pieces
            .iter()
            .map(|p| p.keep.count())
            .sum();
        let texel = self.remains.stand.scale / 16.0;
        let most = ((voxels as f64).sqrt() * texel * 0.45).clamp(0.12, 1.4);
        let around = add(mid, origin);
        let there = [
            around[0] - most,
            around[1] - 1.5,
            around[2] - most,
            around[0] + most,
            around[1] + 0.5,
            around[2] + most,
        ];
        let Some(boxes) = level.collision_boxes(host, there) else {
            return;
        };
        self.pool = pool(&boxes, around, most, u64::from(id), &mut self.ground);
        self.ground -= origin[1];
        for r in self.pool.iter_mut().flatten() {
            *r = [
                r[0] - origin[0],
                r[1] - origin[2],
                r[2] - origin[0],
                r[3] - origin[2],
            ];
        }
    }
}

/// The pool's rings around `at` on the highest block top under it, in the boxes' coordinates.
fn pool(boxes: &[[f64; 6]], at: V3, most: f64, seed: u64, ground: &mut f64) -> Vec<Vec<[f64; 4]>> {
    let over = |b: &[f64; 6], x: f64, z: f64| x >= b[0] && x < b[3] && z >= b[2] && z < b[5];
    let top = boxes
        .iter()
        .filter(|b| over(b, at[0], at[2]) && b[4] <= at[1] + 0.05)
        .map(|b| b[4])
        .fold(f64::NEG_INFINITY, f64::max);
    if !top.is_finite() {
        return Vec::new();
    }
    *ground = top;
    let n = (most * CELLS).ceil() as i32;
    let (cx, cz) = ((at[0] * CELLS).floor(), (at[2] * CELLS).floor());
    let mut rng = Rng(seed);
    // A few bulges make the edge uneven.
    let waves: [f64; 3] = std::array::from_fn(|_| rng.unit() * std::f64::consts::TAU);
    const RINGS: usize = 6;
    let mut rings = vec![Vec::new(); RINGS];
    for j in -n..=n {
        let mut run: Option<(usize, f64, f64)> = None;
        let z0 = (cz + f64::from(j)) / CELLS;
        for i in -n..=n + 1 {
            let x0 = (cx + f64::from(i)) / CELLS;
            let (x, z) = (x0 + 0.5 / CELLS, z0 + 0.5 / CELLS);
            let (dx, dz) = (x - at[0], z - at[2]);
            let angle = dz.atan2(dx);
            let edge = 0.8
                + 0.1 * (angle * 2.0 + waves[0]).sin()
                + 0.07 * (angle * 3.0 + waves[1]).sin()
                + 0.05 * (angle * 5.0 + waves[2]).sin();
            let far = dx.hypot(dz) / (most * edge);
            let held = far < 1.0
                && i <= n
                && boxes
                    .iter()
                    .any(|b| over(b, x, z) && (b[4] - top).abs() < 0.01)
                && !boxes
                    .iter()
                    .any(|b| over(b, x, z) && b[1] < top + 0.02 && b[4] > top + 0.02);
            let ring = held.then(|| ((far * RINGS as f64) as usize).min(RINGS - 1));
            if let Some((r, start, _)) = run
                && ring != Some(r)
            {
                rings[r].push([start, z0, x0, z0 + 1.0 / CELLS]);
                run = None;
            }
            if let (Some(r), None) = (ring, run) {
                run = Some((r, x0, x0));
            }
        }
    }
    rings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::dot;

    #[test]
    fn a_pool_stays_on_its_floor() {
        // Half a floor, then a drop; and a wall on one side.
        let boxes = [
            [0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [0.0, 1.0, 0.0, 0.2, 2.0, 1.0],
        ];
        let mut ground = 0.0;
        let rings = pool(&boxes, [0.7, 1.1, 0.5], 1.0, 3, &mut ground);
        assert_eq!(ground, 1.0);
        let cells: Vec<_> = rings.iter().flatten().collect();
        assert!(!cells.is_empty());
        for r in cells {
            assert!(r[0] >= 0.2 - 0.07 && r[2] <= 1.0 + 1e-9, "{r:?}");
            assert!(r[1] >= 0.0 && r[3] <= 1.0 + 1e-9, "{r:?}");
            assert!(r[2] > r[0] && r[3] > r[1]);
        }
        let mut none = 0.0;
        assert!(pool(&[], [0.0; 3], 1.0, 1, &mut none).is_empty());
    }
    #[test]
    fn a_pools_rings_grow_without_covering_each_other() {
        let boxes = [[-8.0, 0.0, -8.0, 8.0, 1.0, 8.0]];
        let mut ground = 0.0;
        let rings = pool(&boxes, [0.1, 1.2, 0.1], 1.0, 9, &mut ground);
        let area = |r: &[f64; 4]| (r[2] - r[0]) * (r[3] - r[1]);
        let total: f64 = rings.iter().flatten().map(area).sum();
        assert!((1.0..3.2).contains(&total), "{total}");
        assert!(rings.iter().all(|r| !r.is_empty()));
        let quads: usize = rings.iter().map(Vec::len).sum();
        assert!(quads < 250, "{quads}");
    }
    #[test]
    fn a_hanging_limb_is_split_at_its_cut() {
        let i = species_index("minecraft:zombie").unwrap();
        let l = Layout::of(i, 1);
        let mut s = BodyState::whole(l);
        let p = &l.parts[2];
        for v in (0..p.len()).filter(|&v| p.slice(v) == 5) {
            s.parts[2].gone.set(v, p.mats[v] == crate::voxel::Mat::Bone);
        }
        s.parts[2].hang = Some(6);
        let skin = skin_of(
            &crate::mesh::tests::tree(SPECIES[l.species].body, false),
            SPECIES[l.species].body,
        )
        .unwrap();
        let w = wounds(l, &s, i, String::new(), &skin);
        assert_eq!(w.parts.len(), 1);
        let m = &w.parts[0];
        assert!(w.dangling && !w.lost[2]);
        assert!(!m.quads.is_empty() && !m.hanging.is_empty());
        // Everything of the hanging half is past the hinge.
        for c in m.hanging.iter().flat_map(|q| q.corners) {
            assert!(dot(sub(c, m.hinge), m.down) >= -1e-6);
        }
    }
    /// What a draw context is asked to draw, and where the entity drawn stands.
    #[derive(Default)]
    struct Paper {
        at: V3,
        quads: Vec<(String, [[f32; 3]; 4], u32)>,
        framed: bool,
        depth: i32,
    }
    impl BlockEntityDrawContext for Paper {
        fn push(&mut self) {
            self.depth += 1;
        }
        fn pop(&mut self) {
            self.depth -= 1;
        }
        fn model_frame(&mut self) -> bool {
            self.framed = true;
            true
        }
        fn entity_transform(&self) -> Option<mod_api::EntityTransform> {
            let t = mod_api::EntityTransform::new(self.at, self.at, [0.0; 2], None);
            Some(t)
        }
        fn quad(&mut self, s: &str, c: [[f32; 3]; 4], uv: [f32; 4], tint: u32) -> bool {
            assert!(uv.iter().all(|v| (0.0..=16.0).contains(v)), "{uv:?}");
            assert!(c.iter().flatten().all(|v| v.is_finite()));
            self.quads.push((s.to_owned(), c, tint));
            true
        }
    }
    impl Paper {
        /// The lowest and highest corner along `a`.
        fn span(&self, a: usize) -> (f32, f32) {
            let all = self.quads.iter().flat_map(|q| q.1.map(|c| c[a]));
            all.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)))
        }
    }
    fn still(id: u32) -> Frame {
        Frame {
            id,
            age: 0.0,
            baby: false,
            red: false,
            walk: 0.0,
            speed: 0.0,
            head: [0.0; 2],
        }
    }
    fn hurt(kind: &str, part: usize, hang: Option<u8>) -> (Client, usize) {
        let i = species_index(kind).unwrap();
        let l = Layout::of(i, 1);
        let mut s = BodyState::whole(l);
        s.parts[part].gone.set(0, true);
        s.parts[part].hang = hang;
        let skin = skin_of(
            &crate::mesh::tests::tree(SPECIES[i].body, false),
            SPECIES[i].body,
        );
        let mut w = wounds(l, &s, i, "skin".into(), &skin.unwrap());
        w.shown = true;
        let client = Client::default();
        {
            let mut scene = client.scene();
            scene.looks = Some(Looks::read(|_| None));
            scene.wounds.insert(4, w);
        }
        (client, i)
    }

    #[test]
    fn a_wounded_part_is_drawn_where_the_model_has_it() {
        let (client, _) = hurt("minecraft:pig", 1, None);
        let mut paper = Paper::default();
        client.layer(&still(4), None, &mut paper);
        assert!(paper.framed && paper.depth == 0 && !paper.quads.is_empty());
        // The pig's head: y 8 to 16 and z -15 (its snout) to -6, in texels.
        assert_eq!(paper.span(1), (0.5, 1.0));
        assert_eq!(paper.span(2), (-15.0 / 16.0, -6.0 / 16.0));
        assert!(paper.quads.iter().any(|q| q.0 == "skin"));
        // Turned to its left, and no longer drawn once out of sight or grown small.
        let mut turned = Paper::default();
        let mut frame = still(4);
        frame.head[1] = 90.0;
        client.layer(&frame, None, &mut turned);
        assert!(turned.span(0) != paper.span(0));
        frame.baby = true;
        let mut none = Paper::default();
        client.layer(&frame, None, &mut none);
        assert!(none.quads.is_empty());
    }
    #[test]
    fn a_dangling_leg_hangs_down_whichever_way_the_leg_points() {
        // A walking cow's leg, cut half way down.
        let (client, _) = hurt("minecraft:cow", 2, Some(6));
        let mut frame = still(4);
        (frame.walk, frame.speed) = (0.0, 1.0);
        let mut paper = Paper::default();
        client.layer(&frame, None, &mut paper);
        // The leg swung forwards by 80 degrees reaches 12 texels ahead when whole. Its lower half
        // hangs instead, so it reaches lower than the upper half alone could.
        let (_, low) = paper.span(1);
        assert!(low > (12.0 + 5.0) / 16.0, "{low}");
    }
    #[test]
    fn a_body_is_drawn_where_it_stood_as_it_died() {
        let i = species_index("minecraft:zombie").unwrap();
        let layout = Layout::of(i, 1);
        let body = BodyState::whole(layout);
        let stand = crate::ragdoll::Stand {
            yaw: 30.0,
            scale: 1.0,
            vel: [0.0; 3],
        };
        let parts = crate::ragdoll::assemble(layout, &body, true);
        let doll = Ragdoll::new(layout, &parts, &stand);
        let origin = [100.5, 64.0, -7.5];
        let remains = Remains {
            layout,
            victim: 9,
            skin: None,
            hostile: true,
            origin,
            stand,
            parts,
        };
        let mesh = |f: &crate::carve::Fragment| {
            let mut out = Vec::new();
            build(layout, f.part.into(), &f.keep, &f.hurt, None, &mut out);
            out
        };
        let meshes = remains.parts.pieces.iter().map(mesh).collect();
        let client = Client::default();
        let lying = Lying {
            before: doll.bodies.iter().map(|b| b.pose).collect(),
            meshes: Some(meshes),
            remains,
            doll,
            phase: Phase::Settled,
            age: 100,
            texture: "skin".into(),
            pool: vec![vec![[-0.5, -0.5, 0.5, 0.5]]],
            ground: 0.0,
            shown: true,
        };
        {
            let mut scene = client.scene();
            scene.looks = Some(Looks::read(|_| None));
            scene.lying.insert(5, lying);
        }
        // The entity itself has moved on: what is drawn stays where it is in the world.
        let mut paper = Paper {
            at: [100.0, 65.0, -7.5],
            ..Paper::default()
        };
        client.remains(5, 0.5, &mut paper);
        let (low, high) = paper.span(1);
        assert!((low + 1.0).abs() < 0.01, "feet at {low}");
        assert!((high - 1.0).abs() < 0.01, "head at {high}");
        let (left, right) = paper.span(0);
        assert!(((left + right) * 0.5 - 0.5).abs() < 0.1, "{left} {right}");
        let pool = paper.quads.iter().filter(|q| q.0.ends_with("fluid"));
        assert_eq!(pool.map(|q| q.2).collect::<Vec<_>>(), [0x4A_0F0C]);
        // With ragdolls off nothing is drawn, and the game's own death shows.
        client.scene().lying.get_mut(&5).unwrap().shown = false;
        let mut none = Paper::default();
        client.remains(5, 0.5, &mut none);
        assert!(none.quads.is_empty());
    }
    #[test]
    fn colours() {
        assert_eq!(times(0xFF_8040, 0xFF_FFFF), 0xFF_8040);
        assert_eq!(times(0xFF_FFFF, 0x12_3456), 0x12_3456);
        assert_eq!(rgb(0xFF_0000), [1.0, 0.0, 0.0]);
    }
}
