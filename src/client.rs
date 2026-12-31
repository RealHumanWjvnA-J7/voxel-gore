//! The client's half: draws what the server decided, as far as this player's settings allow.
//!
//! A wounded part is hidden in the game's own model, and its voxels are drawn in its place by an
//! entity layer. Bodies and chunks are entities whose drawing is replaced; between the server's
//! key frames the same solver runs here.
use crate::blood::{Blood, Ground, Jet, Spot, Wet, bright};
use crate::config::{Client as Looks, HOST_DOUBLE};
use crate::damage::Class;
use crate::math::{Pose, Quat, Rng, V3, add, any_perp, cross, len, mul, norm_or, sub};
use crate::mesh::{Paint, Quad, Skin, build, painted, skin_near, skin_of};
use crate::model::{
    Category, Gait, PartDef, Role, SPECIES, Species, Tissue, category, species_index,
};
use crate::ragdoll::{Ragdoll, Stand};
use crate::state::{MOTION, Motion, Phase, REMAINS, Remains, SINK_TICKS, Splash, WOUNDS};
use crate::voxel::{Bits, BodyState, Layout};
use mod_api::{
    BiomePrecipitation,
    BlockEntityDrawContext, BlockFace, ClientHost, ClipBlock, ClipFluid, EntityRenderLayer,
    EntityRenderState, EntityRenderer, EquipmentRender, EquipmentRenderPart, EquipmentRenderSlot,
    HiddenParts, Holder, HumanoidPart, Identifier, LightLayer, MobCategory, MobRender, PackType,
    ParticleKey, ParticleOptions, PosedParts, WorldDepth, WorldQuad,
};
use std::collections::{HashMap, hash_map::Entry};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Bodies meshed in one tick at most. The rest follow in the next ones.
const MESHES_PER_TICK: usize = 6;
/// Drops one hit makes at most, whatever the settings multiply to.
const DROPS_MAX: f64 = 600.0;
/// The most rectangles of blood in a frame, the nearest first. The game takes 4096 from all mods.
const BLOOD_QUADS: usize = 3400;
/// The most places a body bleeds from.
const MOUTHS: usize = 16;
/// Volume a body lets out where it lies, for each of its voxels, and at most: blood's own measure,
/// texels of a floor one deep. And the share of what is left that comes in a tick.
const OWED: f64 = 0.3;
const OWED_MOST: f64 = 520.0;
const SEEPS: f64 = 0.012;

/// Where a wound opens: in its part's frame, in texels, and the way out.
#[derive(Clone, Copy)]
struct Mouth {
    piece: usize,
    at: V3,
    out: V3,
}
struct PartMesh {
    part: usize,
    /// Drawn over the game's own part, which then stays.
    over: bool,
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
    mouths: Vec<Mouth>,
    /// Voxels gone, counted in ones of a texel, by which the next hit's own share is told.
    gone: usize,
    /// How hard it bleeds: up with each hit, down as it runs out.
    pressure: f64,
    /// How the body stood when it was last drawn, and its parts.
    seen: Option<(Stand, Vec<Pose>)>,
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
    /// Its make-up as the server sent it, by which a cut one is told.
    sent: Vec<u8>,
    /// The blood still in it that the ground will get.
    owed: f64,
    mouths: Vec<Mouth>,
    pressure: f64,
    shown: bool,
}

#[derive(Default)]
struct Scene {
    looks: Option<Looks>,
    skins: HashMap<(usize, bool, bool), Option<Arc<Skin>>>,
    /// Species whose model a resource pack replaces.
    reshaped: HashMap<usize, bool>,
    blood: Blood,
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
        s.reshaped.clear();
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
        HOST_DOUBLE.store(looks.double, Ordering::Relaxed);
        if let Some(player) = host.local_player() {
            if let Some(eye) = player.entity().eye_position(host) {
                s.eye = eye;
            }
            s.update(host);
            s.choose(host, &looks);
            if !host.is_paused() {
                s.advance(host, &looks);
            }
        }
        // What the hooks noted meanwhile stays noted.
        let mut now = self.scene();
        s.dirty.append(&mut now.dirty);
        *now = s;
    }

    /// The burst of a hit. What leaks and sprays after it comes from the wounds themselves.
    pub fn splash(&self, host: &mut dyn ClientHost, e: &Splash) {
        let mut s = self.scene();
        let s = &mut *s;
        let Some(looks) = s.looks else { return };
        let at = [e.x, e.y, e.z];
        if !looks.on(category(&e.kind, e.hostile))
            || !crate::math::finite(at)
            || len(sub(at, s.eye)) > looks.distance
        {
            return;
        }
        s.rng = s.rng.wrapping_add(0x9E37_79B9);
        let mut rng = Rng(s.rng);
        let tissue = species_index(&e.kind).map_or(Tissue::Flesh, |i| SPECIES[i].tissue);
        let dir = norm_or(
            [f64::from(e.dx), f64::from(e.dy), f64::from(e.dz)],
            [0.0, 1.0, 0.0],
        );
        let share = f64::from(e.ratio.clamp(0.0, 1.5));
        let count = (looks.particles * (0.25 + share)).min(DROPS_MAX);
        // Along the blow, and back out of where it went in: a round mostly leaves behind the
        // body, a blade throws blood back and to the sides, a blast all ways.
        // The harder the blow the finer the drops, as the more energy tears them smaller.
        let (ahead, spread, speed, size) = match Class::from_u8(e.class) {
            Class::Ballistic => (0.75, 0.28, 0.62, 0.045),
            Class::Pierce => (0.2, 0.35, 0.22, 0.065),
            Class::Blast => (0.5, 0.85, 0.7, 0.055),
            Class::Blade => (0.35, 0.5, 0.32, 0.07),
            _ => (0.35, 0.6, 0.24, 0.08),
        };
        let light = brightness(host, at);
        let dust = self.dust.get().copied();
        for (way, share) in [(1.0, ahead), (-1.0, 1.0 - ahead)] {
            let dir = norm_or(add(mul(dir, way), [0.0, 0.25, 0.0]), dir);
            let jet = Jet {
                // Outside the body, so that it isn't hidden in it.
                at: add(at, mul(dir, if way > 0.0 { 0.45 } else { 0.1 })),
                dir,
                speed,
                spread,
                count: (count * share) as usize,
                size: size * f64::from(looks.particle_size),
                color: looks.color(tissue),
                stains: tissue.bleeds(),
            };
            s.blood.jet(&jet, light, &mut rng);
            // A little mist of the game's own particles in it.
            let Some(dust) = dust else { continue };
            let mist = ParticleOptions::dust(dust, rgb(jet.color), looks.particle_size * 1.2);
            for _ in 0..(count * share * 0.15) as usize {
                let p = add(jet.at, mul(rng.dir(), 0.25));
                host.add_particle(&mist, p, [0.0; 3]);
            }
        }
    }

    /// The drops and stains, for the world's own drawing.
    pub fn blood(&self, eye: V3, partial: f32, draw: &mut dyn mod_api::WorldDrawContext) {
        let s = self.scene();
        let Some(looks) = s.looks else { return };
        let mut quads = Vec::new();
        s.blood
            .draw(eye, f64::from(partial), looks.distance * 1.5, |q, argb| {
                quads.push((q, argb));
            });
        if quads.len() > BLOOD_QUADS {
            let far = |q: &([V3; 4], u32)| len(sub(q.0[0], eye));
            quads.sort_by(|a, b| far(a).total_cmp(&far(b)));
            quads.truncate(BLOOD_QUADS);
        }
        let quads: Vec<WorldQuad> = quads
            .into_iter()
            .map(|(q, argb)| WorldQuad::new(q, argb, WorldDepth::Tested))
            .collect();
        // A refused batch draws nothing; smaller ones let what fits through.
        for some in quads.chunks(256) {
            if draw.quads(some).is_err() {
                break;
            }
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
            for p in w.parts.iter().filter(|p| !p.over) {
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
        let mut s = self.scene();
        let Some(looks) = s.looks else { return };
        let Some(w) = s.wounds.get_mut(&e.id) else {
            return;
        };
        if e.baby || !w.shown {
            return;
        }
        let species = &SPECIES[w.species];
        let red = e.red;
        let pose_of = |def: &PartDef| {
            posed
                .and_then(|p| posed_part(p, def))
                .unwrap_or_else(|| gait(species.body.gait, def, e))
        };
        // Where the wounds are now, for the blood that leaves them.
        w.seen = Some((
            Stand {
                yaw: e.yaw,
                scale: species.scale * e.scale,
                vel: [0.0; 3],
            },
            species.body.parts.iter().map(pose_of).collect(),
        ));
        draw.push();
        draw.model_frame();
        for m in &w.parts {
            if w.lost[m.part] && !looks.dismember {
                continue;
            }
            let pose = pose_of(&species.body.parts[m.part]);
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
    }

    /// The nearest body or chunk in a player's reach that nothing stands before.
    pub fn struck(&self, host: &dyn ClientHost) -> Option<u32> {
        let player = host.local_player()?;
        let (eye, level) = (player.entity().eye_position(host)?, player.level(host)?);
        let [yaw, pitch] = player.entity().rotation(host)?.map(|d| f64::from(d).to_radians());
        let dir = [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        let living = host.living(player.entity());
        let reach = living
            .and_then(|l| l.attribute_value(host, "minecraft:entity_interaction_range"))
            .unwrap_or(3.0);
        let to = add(eye, mul(dir, reach));
        let wall = level
            .clip(host, eye, to, ClipBlock::Outline, ClipFluid::None)
            .filter(|h| !h.miss)
            .map_or(reach, |h| len(sub(h.location, eye)) + 0.1);
        let s = self.scene();
        s.lying
            .iter()
            .filter(|(_, l)| l.shown && l.phase != Phase::Sinking)
            .filter_map(|(id, l)| {
                let body = crate::cut::Body {
                    layout: l.remains.layout,
                    stand: &l.remains.stand,
                    parts: &l.remains.parts,
                    doll: &l.doll,
                };
                let from = sub(eye, l.remains.origin);
                Some((body.meet(from, dir, wall)?.0, *id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }
}

/// Draws bodies and chunks. The game draws a mod's own entity only through a registered renderer.
pub struct Bodies(pub Arc<Client>);
impl EntityRenderer for Bodies {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        self.0.remains(entity.id, entity.partial, draw);
        Ok(())
    }
}

/// How bright `at` looks on this client, 0 to 1.
fn brightness(host: &dyn ClientHost, at: V3) -> f32 {
    let level = host.local_player().and_then(|p| p.level(host));
    level.map_or(1.0, |level| light_at(host, level, at))
}
fn light_at(host: &dyn mod_api::Host, level: mod_api::LevelRef, at: V3) -> f32 {
    let cell = at.map(|v| v.floor() as i32);
    let read = |layer| level.brightness(host, layer, cell).unwrap_or(0);
    let dark = level.get_sky_darken(host).unwrap_or(0);
    bright(read(LightLayer::Block).max(read(LightLayer::Sky) - dark))
}
fn way_out(face: BlockFace) -> V3 {
    match face {
        BlockFace::Down => [0.0, -1.0, 0.0],
        BlockFace::North => [0.0, 0.0, -1.0],
        BlockFace::South => [0.0, 0.0, 1.0],
        BlockFace::West => [-1.0, 0.0, 0.0],
        BlockFace::East => [1.0, 0.0, 0.0],
        _ => [0.0, 1.0, 0.0],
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
    /// The way the body faces, in degrees, and the entity's own scale.
    yaw: f64,
    scale: f64,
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
                yaw: l.body_rot.into(),
                scale: l.scale.into(),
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
        coat: Option<&str>,
        baby: bool,
    ) -> (String, Option<Arc<Skin>>) {
        let s: &Species = &SPECIES[species];
        let (mut texture, mut slim) = (coat.unwrap_or(s.texture).to_owned(), false);
        if baby {
            texture.push_str("_baby");
        }
        if let Some(uuid) = player
            && let Some(skins) = host.client_session().client_player_skins()
            && let Some(skin) = skins.entries.iter().find(|e| e.uuid == uuid)
        {
            (texture, slim) = (skin.skin.clone(), skin.slim);
        }
        let skin = self.skins.entry((species, slim, baby)).or_insert_with(|| {
            let layer = if slim {
                "minecraft:player_slim#main"
            } else {
                s.layer
            };
            if baby || s.loose {
                let own = baby.then(|| layer.replace("#main", "_baby#main"));
                let tree = own
                    .and_then(|l| host.bake_layer(&l))
                    .or_else(|| host.bake_layer(layer));
                return tree.map(|t| Arc::new(skin_near(&t, s.body)));
            }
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

    /// Whether a resource pack gives the species a model of its own.
    fn reshaped(&mut self, host: &dyn ClientHost, species: usize) -> bool {
        *self.reshaped.entry(species).or_insert_with(|| {
            let name = SPECIES[species].kind.trim_start_matches("minecraft:");
            ["emf/cem", "optifine/cem"].iter().any(|base| {
                [
                    format!("{base}/{name}.jem"),
                    format!("{base}/{name}/{name}.jem"),
                ]
                .iter()
                .filter_map(|p| Identifier::parse(&format!("minecraft:{p}")).ok())
                .any(|id| host.resource(PackType::ClientResources, &id).is_some())
            })
        })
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
        let old = self.wounds.remove(&id);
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
        let (texture, skin) = self.skin(host, species, player, None, false);
        if let Some(skin) = skin {
            let reshaped = self.reshaped(host, species);
            let mut w = wounds(layout, &state, species, texture, &skin, reshaped);
            w.category = category(&kind, hostile);
            // What was already gone when it came into view has bled.
            let before = old.as_ref().map_or(0, |o| o.gone);
            let fresh = w.gone.saturating_sub(before) as f64;
            if old.is_some() || fresh < 60.0 {
                let still = old.as_ref().map_or(0.0, |o| o.pressure);
                w.pressure = (still + fresh * 0.8 + 4.0).min(90.0);
            }
            if w.gone < before {
                w.pressure = 0.0;
            }
            (w.seen, w.shown) = old.map_or((None, false), |o| (o.seen, o.shown));
            self.wounds.insert(id, w);
        }
        if let Some(uuid) = player {
            self.players.insert(uuid, id);
        }
        true
    }

    fn lie(&mut self, host: &mut dyn ClientHost, id: u32) {
        let holder = Holder::Entity(id);
        let sent = REMAINS.get_existing(host, holder).ok().flatten();
        let Some(bytes) = sent else { return };
        if let Some(l) = self.lying.get_mut(&id)
            && l.sent != bytes
            && let Some(remains) = Remains::decode(&bytes)
        {
            // It was cut. Its poses follow below, in the key frame sent with it.
            l.doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
            l.before = l.doll.bodies.iter().map(|b| b.pose).collect();
            (l.remains, l.sent, l.meshes) = (remains, bytes.clone(), None);
            l.mouths.clear();
            l.pressure = 0.0;
        }
        if let Entry::Vacant(free) = self.lying.entry(id) {
            let Some(remains) = Remains::decode(&bytes) else {
                crate::note(&format!("remains {id} could not be read"));
                return;
            };
            let doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
            let before = doll.bodies.iter().map(|b| b.pose).collect();
            let voxels: usize = remains.parts.pieces.iter().map(|p| p.keep.count()).sum();
            let small = remains.stand.scale.powi(2);
            let fine = remains.layout.fineness();
            free.insert(Lying {
                remains,
                doll,
                before,
                phase: Phase::Moving,
                age: 0,
                texture: String::new(),
                meshes: None,
                sent: bytes,
                owed: (voxels as f64 / fine * OWED * small).min(OWED_MOST),
                mouths: Vec::new(),
                pressure: 0.0,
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
        if l.meshes.is_none() {
            // New here: it has no place before this one to come from.
            l.before = l.doll.bodies.iter().map(|b| b.pose).collect();
        }
        l.doll.asleep = m.phase != Phase::Moving;
        if m.phase != l.phase {
            (l.phase, l.age) = (m.phase, 0);
        }
    }

    fn mesh_lying(&mut self, host: &dyn ClientHost, id: u32) {
        let Some(l) = self.lying.get(&id) else { return };
        let (species, player) = (l.remains.layout.species, l.remains.skin);
        let (coat, baby) = (l.remains.coat.clone(), l.remains.baby);
        let (texture, skin) = self.skin(host, species, player, coat.as_deref(), baby);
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
        let meshes: Vec<Vec<Quad>> = l.remains.parts.pieces.iter().map(mesh).collect();
        if l.mouths.is_empty() {
            l.mouths = mouths(meshes.iter().enumerate().map(|(i, q)| (i, q.as_slice())));
            // One already lying when it came into view has bled out.
            if l.phase == Phase::Moving && l.age < 5 && !l.mouths.is_empty() {
                // One that is cut again has little left to press it out.
                let fresh = if l.owed > 0.0 { 1.0 } else { 0.25 };
                l.pressure = (20.0 + l.mouths.len() as f64 * 5.0).min(90.0) * fresh;
            }
        }
        l.meshes = Some(meshes);
        l.texture = texture;
    }

    /// One tick of what moves and bleeds.
    fn advance(&mut self, host: &mut dyn ClientHost, looks: &Looks) {
        let level = host.local_player().and_then(|p| p.level(host));
        self.rng = self.rng.wrapping_add(1);
        let mut rng = Rng(self.rng);
        self.blood.most = looks.drops;
        self.blood.set_fine(looks.double);
        let mut jets: Vec<Jet> = Vec::new();
        let mut seeps: Vec<(V3, f64, u32)> = Vec::new();
        let size = 0.065 * f64::from(looks.particle_size);
        for l in self.lying.values_mut() {
            l.age = l.age.saturating_add(1);
            for (b, now) in l.before.iter_mut().zip(&l.doll.bodies) {
                *b = now.pose;
            }
            let Some(at) = l.place() else { continue };
            if len(sub(at, self.eye)) > looks.distance {
                continue;
            }
            if l.phase == Phase::Moving
                && let Some(level) = level
            {
                crate::server::step(host, level, l.remains.origin, &mut l.doll);
            }
            let tissue = l.remains.layout.tissue;
            if !l.shown || !tissue.bleeds() {
                continue;
            }
            let texel = l.remains.stand.scale / 16.0;
            // What the heart no longer pushes out, its own weight does, from the lowest wound.
            if l.phase == Phase::Settled && l.owed > 0.5 && looks.pools {
                let low = l
                    .mouths
                    .iter()
                    .filter_map(|m| {
                        let b = l.doll.bodies.get(m.piece)?;
                        Some(b.pose.apply(mul(sub(m.at, b.com), texel)))
                    })
                    .chain(l.doll.bodies.first().map(|b| b.pose.p))
                    .min_by(|a, b| a[1].total_cmp(&b[1]));
                if let Some(at) = low {
                    let out = (l.owed * SEEPS).max(0.4).min(l.owed);
                    l.owed -= out;
                    seeps.push((add(l.remains.origin, at), out, looks.color(tissue)));
                }
            }
            let bleed = leak(&mut l.pressure, false, looks, &mut rng);
            for (count, speed) in bleed {
                let Some(m) = pick(&l.mouths, &mut rng) else {
                    break;
                };
                let Some(b) = l.doll.bodies.get(m.piece) else {
                    break;
                };
                jets.push(Jet {
                    at: add(l.remains.origin, b.pose.apply(mul(sub(m.at, b.com), texel))),
                    dir: b.pose.q.rotate(m.out),
                    speed,
                    spread: 0.2,
                    count,
                    size,
                    color: looks.color(tissue),
                    stains: true,
                });
            }
        }
        for (id, w) in &mut self.wounds {
            let tissue = SPECIES[w.species].tissue;
            if !w.shown || !tissue.bleeds() {
                continue;
            }
            // A stump, a hanging limb or a big hole never quite stops.
            let open = w.dangling || w.lost.contains(&true) || w.gone > 40;
            let bleed = leak(&mut w.pressure, open, looks, &mut rng);
            let Some((stand, poses)) = &w.seen else {
                continue;
            };
            let Some(feet) = host.entity(*id).and_then(|e| e.position(host)) else {
                continue;
            };
            for (count, speed) in bleed {
                let Some(m) = pick(&w.mouths, &mut rng) else {
                    break;
                };
                let pose = poses[m.piece];
                let from = stand.place(pose.apply(m.at));
                let to = stand.place(pose.apply(add(m.at, m.out)));
                jets.push(Jet {
                    at: add(feet, from),
                    dir: norm_or(sub(to, from), [0.0, 1.0, 0.0]),
                    speed,
                    spread: 0.18,
                    count,
                    size,
                    color: looks.color(tissue),
                    stains: true,
                });
            }
        }
        let host: &dyn ClientHost = host;
        for jet in jets {
            let light = brightness(host, jet.at);
            self.blood.jet(&jet, light, &mut rng);
        }
        let Some(level) = level else { return };
        let raining = looks.wash && level.weather(host).is_some_and(|(rain, _)| rain > 0.2);
        let ground = Here {
            host,
            level,
            raining,
            wash: looks.wash,
        };
        for (at, volume, color) in seeps {
            self.blood.seep(at, volume, color, &ground);
        }
        self.blood.tick(looks.pools, &ground, &mut rng);
    }
}

/// The client's level, as blood meets it.
struct Here<'a> {
    host: &'a dyn ClientHost,
    level: mod_api::LevelRef,
    raining: bool,
    wash: bool,
}
impl Ground for Here<'_> {
    fn meets(&self, from: V3, to: V3) -> Option<(V3, V3)> {
        self.level
            .clip(self.host, from, to, ClipBlock::Collider, ClipFluid::None)
            .filter(|h| !h.miss && !h.inside)
            .map(|h| (h.location, way_out(h.face)))
    }
    fn spot(&self, at: V3, n: V3) -> Spot {
        let (from, to) = (add(at, mul(n, 0.05)), sub(at, mul(n, 0.05)));
        let axis = (0..3).find(|&a| n[a].abs() > 0.5).unwrap_or(1);
        let hit = self
            .level
            .clip(self.host, from, to, ClipBlock::Collider, ClipFluid::None);
        match hit {
            Some(h) if h.inside => Spot::Blocked,
            Some(h) if !h.miss => Spot::On(h.location[axis]),
            _ => Spot::Edge,
        }
    }
    fn light(&self, at: V3) -> f32 {
        light_at(self.host, self.level, at)
    }
    fn wet(&self, at: V3) -> Wet {
        if !self.wash {
            return Wet::Dry;
        }
        let cell = at.map(|v| v.floor() as i32);
        let deep = self.level.fluid_height(self.host, cell).unwrap_or(0.0);
        if at[1] - f64::from(cell[1]) < f64::from(deep) {
            return Wet::Water;
        }
        let falls = self.raining
            && self.level.can_see_sky(self.host, cell) == Some(true)
            && self.level.precipitation_at(self.host, cell) == Some(BiomePrecipitation::Rain);
        if falls { Wet::Rain } else { Wet::Dry }
    }
}

/// What leaves a wound this tick: drops and their speed, up to two jets. Hard at first and in
/// beats, then a trickle, and with `open` a drip that stays.
fn leak(
    pressure: &mut f64,
    open: bool,
    looks: &Looks,
    rng: &mut Rng,
) -> impl Iterator<Item = (usize, f64)> + use<> {
    let much = looks.particles / 70.0;
    let mut out = [None, None];
    if much > 0.0 {
        if *pressure > 1.0 {
            // A beat every 8 ticks or so, by where the pressure is on its way down.
            let beat = 0.35 + 0.65 * ((pressure.ln() * 14.0).sin() * 0.5 + 0.5);
            let count = ((0.8 + *pressure * 0.09 * beat) * much + rng.unit()) as usize;
            let speed = 0.05 + 0.0038 * *pressure * beat;
            out[0] = Some((count, speed));
            if *pressure > 35.0 {
                out[1] = Some((count / 2, speed * 0.8));
            }
        } else if open && rng.unit() < 0.22 * much.min(2.0) {
            out[0] = Some((1, 0.02));
        }
    }
    *pressure *= 0.955;
    out.into_iter().flatten().filter(|(n, _)| *n > 0)
}
fn pick(mouths: &[Mouth], rng: &mut Rng) -> Option<Mouth> {
    let at = (rng.unit() * mouths.len() as f64) as usize;
    mouths.get(at).copied()
}
/// Up to [`MOUTHS`] places where the insides show, spread over the pieces' wounds.
fn mouths<'a>(pieces: impl Iterator<Item = (usize, &'a [Quad])>) -> Vec<Mouth> {
    let mut all: Vec<Mouth> = Vec::new();
    for (piece, quads) in pieces {
        for q in quads.iter().filter(|q| q.paint != Paint::Skin) {
            let across = sub(q.corners[2], q.corners[1]);
            let out = cross(sub(q.corners[1], q.corners[0]), across);
            all.push(Mouth {
                piece,
                at: mul(add(q.corners[0], q.corners[2]), 0.5),
                out: norm_or(out, [0.0, -1.0, 0.0]),
            });
        }
    }
    let step = all.len().div_ceil(MOUTHS).max(1);
    all.into_iter().step_by(step).collect()
}

/// Places a wounded body bleeds from when its wounds themselves aren't drawn.
fn open_at(layout: &Layout, state: &BodyState) -> Vec<Mouth> {
    let mut all = Vec::new();
    for (piece, (p, s)) in layout.parts.iter().zip(&state.parts).enumerate() {
        let g = &p.grids[0].def;
        let mid: V3 = std::array::from_fn(|a| f64::from(g.min[a]) + f64::from(g.size[a]) * 0.5);
        for i in s.gone.ones().filter(|&i| p.mats[i] == crate::voxel::Mat::Skin) {
            let at = p.centre(i, layout.vs);
            let out = norm_or(sub(at, mid), [0.0, -1.0, 0.0]);
            all.push(Mouth { piece, at, out });
        }
    }
    let step = all.len().div_ceil(MOUTHS).max(1);
    all.into_iter().step_by(step).collect()
}

fn wounds(
    layout: &Layout,
    state: &BodyState,
    species: usize,
    texture: String,
    skin: &Skin,
    reshaped: bool,
) -> Wounds {
    let mut out = Wounds {
        species,
        texture,
        parts: Vec::new(),
        lost: Vec::new(),
        dangling: false,
        mouths: Vec::new(),
        gone: (state.gone() as f64 / layout.fineness()).ceil() as usize,
        pressure: 0.0,
        seen: None,
        category: Category::Passive,
        shown: false,
    };
    for (pi, (p, s)) in layout.parts.iter().zip(&state.parts).enumerate() {
        out.lost
            .push(s.hang.is_none() && !state.works(layout, pi) && !p.def.role.vital());
        if SPECIES[species].loose || !s.gone.any() && !s.hurt.any() {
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
            over: reshaped && p.def.role == Role::Head,
            quads: Vec::new(),
            hanging: Vec::new(),
            hinge: [0.0; 3],
            down: [0.0; 3],
        };
        if m.over {
            painted(layout, pi, &s.gone, &s.hurt, Some(skin), &mut m.quads);
            out.parts.push(m);
            continue;
        }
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
    out.mouths = mouths(out.parts.iter().map(|m| (m.part, m.quads.as_slice())));
    if SPECIES[species].loose {
        // Nothing of it is drawn anew, but it bleeds from where it was hit.
        out.mouths = open_at(layout, state);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::dot;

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
        let w = wounds(l, &s, i, String::new(), &skin, false);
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
            yaw: 0.0,
            scale: 1.0,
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
        let mut w = wounds(l, &s, i, "skin".into(), &skin.unwrap(), false);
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
    fn a_wound_bleeds_hard_then_less_then_drips() {
        let looks = Looks::read(|_| None);
        let mut rng = Rng(2);
        let mut run = |mut pressure: f64, open: bool, ticks: usize| -> Vec<usize> {
            (0..ticks)
                .map(|_| {
                    leak(&mut pressure, open, &looks, &mut rng)
                        .map(|j| j.0)
                        .sum()
                })
                .collect()
        };
        let hard = run(60.0, true, 400);
        let sum = |v: &[usize]| v.iter().sum::<usize>();
        assert!(sum(&hard[..20]) > 40, "{:?}", &hard[..20]);
        assert!(sum(&hard[..20]) > 3 * sum(&hard[60..80]));
        let late = sum(&hard[200..]);
        assert!((10..100).contains(&late), "{late}");
        // A closed scratch stops for good.
        assert_eq!(sum(&run(10.0, false, 400)[200..]), 0);
    }
    #[test]
    fn blood_leaves_through_the_wound() {
        let (client, _) = hurt("minecraft:zombie", 0, None);
        let scene = client.scene();
        let w = &scene.wounds[&4];
        assert!(!w.mouths.is_empty() && w.mouths.len() <= MOUTHS);
        for m in &w.mouths {
            assert_eq!(m.piece, 0);
            assert!((len(m.out) - 1.0).abs() < 1e-9);
            // Voxel 0 is the shoulder's corner, at -4, 0, -2.
            assert!(len(sub(m.at, [-3.5, 0.5, -1.5])) < 1.0, "{:?}", m.at);
        }
    }
    #[test]
    fn a_reshaped_head_stays_and_has_its_wounds_painted_on() {
        let i = species_index("minecraft:zombie").unwrap();
        let l = Layout::of(i, 1);
        let mut s = BodyState::whole(l);
        s.parts[1].gone.set(0, true);
        s.parts[2].gone.set(0, true);
        let body = SPECIES[i].body;
        let skin = skin_of(&crate::mesh::tests::tree(body, false), body).unwrap();
        let over = |reshaped| {
            let w = wounds(l, &s, i, String::new(), &skin, reshaped);
            w.parts.iter().map(|p| (p.part, p.over)).collect::<Vec<_>>()
        };
        assert_eq!(over(true), [(1, true), (2, false)]);
        assert_eq!(over(false), [(1, false), (2, false)]);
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
            coat: None,
            baby: false,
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
            sent: Vec::new(),
            owed: 0.0,
            mouths: Vec::new(),
            pressure: 0.0,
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
