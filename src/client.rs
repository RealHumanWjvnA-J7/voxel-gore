//! The client's half: draws what the server decided, as far as this player's settings allow.
//!
//! A wounded part is hidden in the game's own model, and its voxels are drawn in its place by an
//! entity layer. Bodies and chunks are entities whose drawing is replaced; between the server's
//! key frames the same solver runs here.
use crate::artery::{self, Artery, Mouth};
use crate::blood::{Blood, Jet, bright, shade};
use crate::config::{Client as Looks, HOST_DOUBLE, HOST_LIMP};
use crate::damage::Class;
use crate::dress::{Outfit, Side, Wardrobe, Wearer, Which, Worn, ends, hatted};
use crate::gibs::{Block, Burst, Cord, Gibs, Hook, Kind, Mark, Spill, along};
use crate::math::{Pose, Quat, Rng, V3, add, any_perp, cross, len, looking, mul, norm_or, sub};
use crate::mesh::{Paint, Quad, Skin, build, painted, skin_near, skin_of};
use crate::model::{
    Category, Gait, PartDef, Role, SPECIES, Species, Tissue, category, species_index,
};
use crate::ragdoll::{Hold, Ragdoll, Stand};
use crate::stain::{Ground, Spot, Wet};
use crate::state::{MOTION, Motion, Phase, REMAINS, Remains, SINK_TICKS, Splash, WORN, WOUNDS, decode_worn};
use crate::rig::{Placed, drawn};
use crate::soil::{Grime, Soil};
use crate::tread::Treads;
use crate::voxel::{Bits, BodyState, Layout};
use mod_api::{
    BiomePrecipitation,
    BlockEntityDrawContext, BlockFace, ClientHost, ClipBlock, ClipFluid, EntityRenderLayer,
    EntityRenderState, EntityRenderer, EquipmentRender, EquipmentRenderPart, EquipmentRenderSlot,
    HiddenParts, Holder, HumanoidPart, Identifier, InstanceError, LightCoords, LightLayer, MobCategory, MobRender,
    ModelInstance, ModelPart, ModelPolygon, ModelRef, ModelVertex, Overlay, PackType, PartPose,
    ParticleKey, ParticleOptions, PipelineDrawError, PipelineQuad, PosedParts, RenderPipelineRef, SoundPlay, SoundSource, WorldDepth,
    WorldQuad,
};
use std::collections::{HashMap, hash_map::Entry};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

mod hats;
mod jelly;
mod organs;
mod panel;
mod pictures;
mod rigs;
mod soiling;
mod xray;
use rigs::{Live, Rig, into_part, kept, middle, there};
use soiling::{Spray, films_of};

/// Bodies meshed in one tick at most. The rest follow in the next ones.
const MESHES_PER_TICK: usize = 6;
/// Drops one hit makes at most, whatever the settings multiply to.
const DROPS_MAX: f64 = 600.0;
/// The most rectangles of blood in a frame, the nearest first. The game takes 4096 from all mods.
const BLOOD_QUADS: usize = 3400;
/// The bytes the game keeps of blood's colours, a word for each cell, and the faces whose colours
/// are sent to it in one frame.
pub const SHEET_BYTES: u32 = 16 << 20;
const SHEETS_A_FRAME: usize = 160;
/// Ticks guts have to find the wound they come out of, which is told apart from the hit.
const GUTS_WAIT: u32 = 14;
/// The strands of gut there are at most.
const STRANDS: usize = 24;
/// The models of the bits, and of a drop.
pub const MODELS: [&str; 6] = [
    "voxel_gore:bit/flesh",
    "voxel_gore:bit/bone",
    "voxel_gore:bit/brain",
    "voxel_gore:bit/gut",
    "voxel_gore:bit/drop",
    "voxel_gore:bit/cloth",
];
const DROP: usize = 4;
const CLOTH: usize = 5;
/// The most places a body bleeds from.
const MOUTHS: usize = 16;
/// Volume a body lets out where it lies, for each of its voxels, and at most: blood's own measure,
/// texels of a floor one deep. And the share of what is left that comes in a tick.
const OWED: f64 = 0.55;
const OWED_MOST: f64 = 1100.0;
const SEEPS: f64 = 0.007;
/// What a wound leaves of it on the ground at each mark as it slides.
const DRAGS: f64 = 1.3;
/// Charred past this a body bleeds no more.
const SEARED: u8 = 140;
/// How far off feet leave prints, in blocks.
const TREADS: f64 = 24.0;
/// The share of a piece's drift that is left after a tick.
const DRIFTS: f64 = 0.6;

/// Quads of one look, as the game takes them: in one go.
struct Batch {
    paint: Paint,
    hurt: bool,
    part: ModelPart,
}
struct PartMesh {
    part: usize,
    /// Drawn over the game's own part, which then stays.
    over: bool,
    quads: Vec<Quad>,
    /// The half that hangs, and where it turns, in the part's frame.
    hanging: Vec<Quad>,
    /// Both, ready to draw.
    ready: [Vec<Batch>; 2],
    hinge: V3,
    down: V3,
}
/// A living body's wounds, ready to draw.
struct Wounds {
    species: usize,
    layout: &'static Layout,
    state: BodyState,
    /// The model they were made for, by its place among the species'.
    rig: usize,
    strange: bool,
    /// The bones of that model that aren't drawn by the game, and what hangs on them: which
    /// bone, and its faces and texture.
    hides: Vec<String>,
    extras: Vec<(usize, ModelPart, String)>,
    /// Clothes painted on the skin of the parts drawn here, and the armour this mod draws in place of
    /// the game's, with the slots it was in.
    clothes: Vec<(usize, Outfit)>,
    gear: Vec<(usize, Outfit)>,
    clothed: Vec<EquipmentRenderSlot>,
    inner: Option<Arc<xray::Inner>>,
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
    /// Limbs lost of late.
    arteries: Vec<Artery>,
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
    meshes: Option<Vec<Vec<Batch>>>,
    /// A slime's pieces as quads, for its clear jelly.
    jelly: Vec<Vec<Quad>>,
    /// The blood on its skin, and that on each piece ready to draw.
    soil: Option<Soil>,
    films: Vec<Vec<(u32, ModelPart)>>,
    inner: Option<xray::Inner>,
    /// What each piece wears, as long as it is meshed.
    worn: Vec<Outfit>,
    /// How far each piece was off where the server's last key frame has it. It is drawn that far
    /// off still, less and less, so that it doesn't jump.
    drift: Vec<(V3, Quat)>,
    /// The entity that carries it.
    held: Option<u32>,
    /// Its make-up as the server sent it, by which a cut one is told.
    sent: Vec<u8>,
    /// The blood still in it that the ground will get, and how much that was.
    owed: f64,
    full: f64,
    mouths: Vec<Mouth>,
    pressure: f64,
    arteries: Vec<Artery>,
    /// Where each piece last left its mark as it slid.
    trail: Vec<V3>,
    /// Its owner isn't dead: it lies, and may get up.
    living: bool,
    /// How charred it is, 255 at most, and the ticks it still smokes.
    burnt: u8,
    smokes: u32,
    shown: bool,
}

#[derive(Default)]
struct Scene {
    looks: Option<Looks>,
    skins: HashMap<(usize, bool, bool), Option<Arc<Skin>>>,
    wardrobe: Wardrobe,
    /// Species whose model a resource pack replaces.
    reshaped: HashMap<usize, bool>,
    blood: Blood,
    treads: Treads,
    panel: panel::Panel,
    /// A slime's eyes and mouth, and where they are.
    eyes: Option<Arc<jelly::Eyes>>,
    /// The models the species are drawn with, those wanted, and those told to be unreadable.
    rigs: HashMap<usize, Arc<Vec<Rig>>>,
    wish: Vec<usize>,
    told: std::collections::HashSet<usize>,
    /// How creatures something is drawn on were last posed.
    live: HashMap<u32, Live>,
    /// Blood on bodies, with their species, and on what hands hold, by its name.
    soiled: HashMap<u32, (usize, Soil)>,
    grime: HashMap<(u32, String), Grime>,
    xray: xray::Xray,
    /// Who is near enough for it. Worked out once a tick.
    xray_near: std::collections::HashSet<u32>,
    inner: HashMap<usize, Arc<xray::Inner>>,
    /// Ticks until the next hit is heard.
    quiet: u32,
    now: u32,
    gibs: Gibs,
    /// Organs about to fall out.
    falls: Vec<organs::Falls>,
    /// Hats that came off, by whose they were, and who goes without one.
    hats: HashMap<u32, hats::Hat>,
    bare: std::collections::HashSet<u32>,
    /// Who was struck of late: when, and which way.
    struck: HashMap<u32, (u32, V3)>,
    /// Guts to come: whose, where they were hit, how many strands, and the ticks left to find them.
    guts: Vec<(u32, V3, usize, u32)>,
    /// Trunks in two halves, by their remains, with a wound on each.
    halves: Vec<(u32, [Hook; 2])>,
    /// What the game draws blood and bits with, where it can.
    tools: Tools,
    /// Holders whose wounds changed, and entities whose make-up or motion did.
    dirty: Vec<Holder>,
    wounds: HashMap<u32, Wounds>,
    /// Which entity a wounded player is now: a respawn gives a new one.
    players: HashMap<u128, u32>,
    lying: HashMap<u32, Lying>,
    eye: V3,
    rng: u64,
    /// The last frame's share of a tick, how much the sky is darkened, and what other cameras' pictures
    /// have of the blood.
    partial: f64,
    dark: i32,
    sent: pictures::Sent,
}
/// Handles into the game's resources, good until they are loaded anew.
#[derive(Clone, Copy, Default)]
struct Tools {
    sheet: Option<RenderPipelineRef>,
    models: Option<[ModelRef; 6]>,
    jelly: Option<mod_api::RenderTypeRef>,
}

#[derive(Default)]
pub struct Client {
    scene: Mutex<Scene>,
    pub dust: OnceLock<ParticleKey>,
    pub smoke: OnceLock<ParticleKey>,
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
    /// Finds what blood and bits are drawn with: at the start, and when the resources changed.
    pub fn equip(&self, host: &dyn ClientHost) {
        let assets = host.render_assets();
        let id = |name: &str| Identifier::parse(name).ok();
        let model = |name: &str| assets.model(&id(name)?).ok();
        let models: Vec<ModelRef> = MODELS.iter().filter_map(|m| model(m)).collect();
        let tools = Tools {
            sheet: id("voxel_gore:stain").and_then(|p| assets.render_pipeline(&p).ok()),
            models: models.try_into().ok(),
            jelly: None,
        };
        if tools.sheet.is_none() || tools.models.is_none() {
            crate::note("blood is drawn the slow way: the game didn't take its shader or models");
        }
        let mut s = self.scene();
        s.tools = tools;
        s.blood.films.untake();
    }
    /// The resources changed, and the models with them.
    pub fn reload(&self) {
        let mut s = self.scene();
        s.skins.clear();
        s.wardrobe.clear();
        s.reshaped.clear();
        s.panel.forget_words();
        s.rigs.clear();
        s.eyes = None;
        s.live.clear();
        s.told.clear();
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
        let (skins, looks, tools) = (std::mem::take(&mut s.skins), s.looks, s.tools);
        let (rigs, xray) = (std::mem::take(&mut s.rigs), s.xray);
        let mut panel = panel::Panel::default();
        panel.off = s.panel.off;
        *s = Scene {
            panel,
            skins,
            rigs,
            xray,
            looks,
            tools,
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
        if let Some(l) = s.lying.remove(&id)
            && l.living
            && let Some(mut soil) = l.soil
        {
            // It stood up: the blood on it goes on with it.
            soil.stale = true;
            s.soiled.insert(l.remains.victim, (l.remains.layout.species, soil));
        }
        s.live.remove(&id);
        s.soiled.remove(&id);
        s.grime.retain(|k, _| k.0 != id);
    }
    /// The server told of somebody's vitals.
    pub fn chart(&self, chart: crate::vitals::Chart) {
        self.scene().panel.told(chart);
    }
    /// The key of the panel of vitals.
    pub fn panel_key(&self) {
        let mut s = self.scene();
        s.panel.off = !s.panel.off;
    }
    /// Whom the server is to be asked about now.
    pub fn look(&self, host: &dyn ClientHost) -> Option<u32> {
        self.scene().look(host)
    }
    pub fn panel(&self, draw: &mut dyn mod_api::DrawContext) {
        self.scene().panel.draw(draw);
    }
    /// The X-ray key, or the one that picks what it shows.
    pub fn xray(&self, next: bool) {
        let mut s = self.scene();
        if next {
            s.xray.next();
        } else {
            s.xray.on = !s.xray.on;
        }
    }
    /// A creature's model was posed, by the game and by any resource pack.
    pub fn posed(&self, id: u32, dying: bool, layer: &str, model: &mod_api::FrameModelPoseEdit) {
        self.scene().posed(id, dying, layer, model);
    }
    /// The colour of a creature's own model: nearly clear under the X-ray.
    pub fn shell(&self, host: &dyn ClientHost, e: &MobRender<'_>) -> Option<u32> {
        let s = self.scene();
        (s.xrayed(host, e) && !xray::covered(e.kind)).then_some(xray::SHELL)
    }

    pub fn tick(&self, host: &mut dyn ClientHost) {
        let mut s = std::mem::take(&mut *self.scene());
        let looks = *s.looks.get_or_insert_with(|| {
            let host: &dyn ClientHost = host;
            Looks::read(|key| host.setting("voxel_gore", key))
        });
        HOST_DOUBLE.store(looks.double, Ordering::Relaxed);
        HOST_LIMP.store(!looks.struggle, Ordering::Relaxed);
        if let Some(player) = host.local_player() {
            if let Some(eye) = player.entity().eye_position(host) {
                s.eye = eye;
            }
            for l in s.lying.values_mut() {
                for (p, q) in &mut l.drift {
                    (*p, *q) = (mul(*p, DRIFTS), Quat::IDENTITY.lerp(*q, DRIFTS));
                }
            }
            s.jelly_ready(host);
            for species in std::mem::take(&mut s.wish) {
                s.rigs_of(host, species);
            }
            s.update(host);
            s.choose(host, &looks);
            if !host.is_paused() {
                s.advance(host, &looks);
                if let Some(smoke) = self.smoke.get() {
                    s.smoke(host, *smoke);
                }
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
            || len(sub(at, s.eye)) > looks.blood_distance()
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
        let class = Class::from_u8(e.class);
        let now = s.now;
        s.struck.insert(e.victim as u32, (now, dir));
        let count = (looks.particles * sprays(class, share, e.broke())).min(DROPS_MAX);
        // Along the blow, and back out of where it went in: a round mostly leaves behind the
        // body, a blade throws blood back and to the sides, a blast all ways.
        // The harder the blow the finer the drops, as the more energy tears them smaller.
        let (ahead, spread, speed, size) = match class {
            Class::Ballistic => (0.75, 0.28, 0.62, 0.045),
            Class::Pierce => (0.2, 0.35, 0.22, 0.065),
            Class::Blast => (0.5, 0.85, 0.7, 0.055),
            Class::Blade => (0.35, 0.5, 0.32, 0.07),
            _ => (0.35, 0.6, 0.24, 0.06),
        };
        let Some(level) = host.local_player().and_then(|p| p.level(host)) else {
            return;
        };
        if s.quiet == 0 && looks.sounds > 0.0 {
            for (name, volume, pitch) in heard(tissue, class, e).into_iter().flatten() {
                let wobble = 0.9 + 0.2 * rng.unit() as f32;
                let play = SoundPlay::at(name, SoundSource::Neutral, at);
                let play = play.with_volume(volume * looks.sounds).with_pitch(pitch * wobble);
                let _ = host.play_local_sound(&play, 0);
                s.quiet = 2;
            }
        }
        let dust = self.dust.get().copied();
        let mut mist: Vec<(ParticleOptions, V3)> = Vec::new();
        {
            let ground = Here::new(host, level, &looks);
            for (way, share) in [(1.0, ahead), (-1.0, 1.0 - ahead)] {
                let dir = norm_or(add(mul(dir, way), [0.0, 0.25, 0.0]), dir);
                let jet = Jet {
                    from: at,
                    // Outside the body, so that it isn't hidden in it.
                    at: add(at, mul(dir, if way > 0.0 { 0.45 } else { 0.1 })),
                    dir,
                    speed,
                    spread,
                    count: (count * share + rng.unit()) as usize,
                    size: size * f64::from(looks.particle_size),
                    color: looks.color(tissue),
                    stains: tissue.bleeds(),
                };
                s.blood.jet(&jet, &ground, &mut rng);
                // A little mist of the game's own particles in it.
                let Some(dust) = dust else { continue };
                let puff = ParticleOptions::dust(dust, rgb(jet.color), looks.particle_size * 1.2);
                for _ in 0..(count * share * 0.12) as usize {
                    mist.push((puff.clone(), add(jet.at, mul(rng.dir(), 0.25))));
                }
                let spill = Spill {
                    flesh: f64::from(e.flesh) * share,
                    bone: f64::from(e.bone) * share,
                    brain: f64::from(e.brain) * share,
                };
                let burst = Burst {
                    from: at,
                    at: jet.at,
                    dir,
                    speed: speed * 0.8,
                    spread: (spread + 0.15).min(1.0),
                    much: looks.gibs,
                    colors: [Paint::Flesh, Paint::Bone, Paint::Organ].map(|p| match p {
                        Paint::Organ => soft(tissue).0,
                        p => inside(tissue, p),
                    }),
                    blood: tissue.bleeds().then(|| looks.color(tissue)),
                };
                s.gibs.burst(&spill, &burst, &ground, &mut rng);
            }
        }
        if looks.soiled && tissue.bleeds() && (e.broke() || class == Class::Ballistic || species_index(&e.kind).is_none()) {
            let ground = Here::new(host, level, &looks);
            let color = looks.color(tissue);
            let much = share.min(1.0);
            s.bloody(host, level, e.victim as u32, at, dir, much, color, &mut rng);
            for (way, part) in [(1.0, ahead), (-1.0, 1.0 - ahead)] {
                let drops = (4.0 + 26.0 * much) * part * (looks.particles / 70.0).min(2.0);
                let spray = Spray {
                    from: at,
                    dir: norm_or(add(mul(dir, way), [0.0, 0.1, 0.0]), dir),
                    spread: (spread + 0.1).min(1.0),
                    drops: drops as usize,
                    wide: 1.5 + 1.6 * much,
                    color,
                };
                s.spray(host, level, &ground, &spray, soiling::SPLASHES, &mut rng);
            }
            if matches!(class, Class::Blade | Class::Blunt) {
                s.bloody_hands(host, level, e.victim as u32, at, much, color);
            }
        }
        for (puff, at) in mist {
            host.add_particle(&puff, at, [0.0; 3]);
        }
        // Scraps of what it wore.
        let cuts = matches!(class, Class::Blade | Class::Ballistic | Class::Blast | Class::Pierce);
        if e.broke() && e.brain == 0 && cuts && looks.gibs > 0.0 && let Some(color) = garment(&e.kind) {
            let ground = Here::new(host, level, &looks);
            for _ in 0..((0.6 + 3.0 * share) * looks.gibs.min(2.0) + rng.unit()) as usize {
                let size = [0.05 + 0.07 * rng.unit(), 0.008, 0.04 + 0.06 * rng.unit()];
                let v = add(mul(dir, 0.08 + 0.12 * rng.unit()), add(mul(rng.dir(), 0.09), [0.0, 0.07, 0.0]));
                let from = add(at, mul(dir, -0.35));
                s.gibs.drop(Kind::Cloth, from, size, v, crate::blood::shade(color, 0.8 + 0.35 * rng.unit() as f32), None, &ground, &mut rng);
            }
        }
        // An opened belly lets its guts out, where the wound turns out to be.
        if e.guts >= 6 && looks.guts && looks.gibs > 0.0 && tissue.bleeds() {
            let strands = (f64::from(e.guts) / 22.0).ceil().min(3.0) as usize;
            s.guts.push((e.victim as u32, at, strands, GUTS_WAIT));
        }
    }

    /// The drops, stains and bits, for the world's own drawing.
    pub fn blood(&self, eye: V3, partial: f32, draw: &mut dyn mod_api::WorldDrawContext) {
        let mut s = self.scene();
        let s = &mut *s;
        let Some(looks) = s.looks else { return };
        let (far, partial) = (looks.blood_distance(), f64::from(partial));
        s.partial = partial;
        let mut quads: Vec<WorldQuad> = Vec::new();
        let flat = |q: [V3; 4], argb: u32| WorldQuad::new(q, argb, WorldDepth::Tested);

        let films = &mut s.blood.films;
        let seen = films.seen(eye, far, BLOOD_QUADS);
        let mut whole = false;
        if let Some(sheet) = s.tools.sheet {
            let mut sheets: Vec<PipelineQuad> = Vec::with_capacity(seen.len());
            let room = SHEET_BYTES as usize / (films.side() * films.side() * 4);
            let mut sent = 0;
            whole = true;
            for slot in seen.iter().copied().filter(|s| *s < room) {
                if sent < SHEETS_A_FRAME
                    && let Some(looks) = films.changed(slot)
                {
                    let words: Vec<u8> = looks.iter().flat_map(|l| word(*l).to_le_bytes()).collect();
                    let from = (slot * words.len()) as u32;
                    match draw.write_pipeline_buffer(sheet, 0, from, &words) {
                        Ok(()) => films.took(slot),
                        // This view has had its fill: the rest is sent in the next ones.
                        Err(PipelineDrawError::CapacityExceeded) => sent = SHEETS_A_FRAME,
                        Err(_) => {
                            whole = false;
                            break;
                        }
                    }
                    sent += 1;
                }
                if films.taken(slot)
                    && let Some((corners, uv)) = films.sheet(slot)
                {
                    let uv = uv.map(|at| sheet_uv(slot, films.side(), at));
                    sheets.push(PipelineQuad::new(corners, uv, 0xFFFF_FFFF));
                }
            }
            for some in sheets.chunks(256) {
                match draw.pipeline_quads(sheet, some) {
                    Ok(()) => {}
                    // Other mods draw too.
                    Err(PipelineDrawError::CapacityExceeded) => break,
                    Err(_) => {
                        whole = false;
                        break;
                    }
                }
            }
            if !whole {
                // Not again until the resources are loaded anew: this frame is drawn the other way.
                s.tools.sheet = None;
                films.untake();
            }
        }
        if !whole {
            // Nearest first, as many as there is room for.
            let mut near: Vec<(f64, usize)> = seen
                .into_iter()
                .filter_map(|slot| Some((len(sub(films.sheet(slot)?.0[0], eye)), slot)))
                .collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, slot) in near {
                quads.extend(films.patches(slot).iter().map(|(q, argb)| flat(*q, *argb)));
                if quads.len() >= BLOOD_QUADS {
                    quads.truncate(BLOOD_QUADS);
                    break;
                }
            }
        }

        let mut boxes: [Vec<ModelInstance>; 6] = Default::default();
        let models = s.tools.models;
        s.blood.streaks(eye, partial, far, |d| {
            if models.is_none() || d.alpha < 0xFF {
                quads.push(flat(d.quad(eye), d.alpha << 24 | shade(d.color, d.light)));
                return;
            }
            let block = Block {
                kind: Kind::Flesh,
                at: d.at,
                q: along(d.way),
                size: [d.wide, d.long * 2.0, d.wide],
                color: d.color,
                lamps: d.lamps,
            };
            boxes[DROP].push(instance(&block));
        });
        s.gibs.blocks(eye, partial, far, |b| {
            if models.is_none() {
                let light = f32::from(b.lamps[0].max(b.lamps[1])) / 15.0;
                b.faces(eye, |q, side| {
                    quads.push(flat(q, 0xFF00_0000 | shade(b.color, side * light.max(0.15))));
                });
                return;
            }
            let kind = match b.kind {
                Kind::Flesh => 0,
                Kind::Bone => 1,
                Kind::Brain => 2,
                Kind::Gut => 3,
                Kind::Cloth => CLOTH,
                Kind::Heart | Kind::Lung | Kind::Liver | Kind::Hat => 0,
            };
            boxes[kind].push(instance(&b));
        });
        // A refused batch draws nothing; smaller ones let what fits through.
        for some in quads.chunks(256) {
            if draw.quads(some).is_err() {
                break;
            }
        }
        for (model, boxes) in models.iter().flatten().zip(&boxes) {
            if !boxes.is_empty()
                && let Err(InstanceError::Model(_)) = draw.draw_model_instances(*model, boxes)
            {
                s.tools.models = None;
            }
        }
    }

    /// Hides what the wounds are drawn in place of. True hides the whole entity.
    pub fn before(
        &self,
        host: &dyn ClientHost,
        e: &MobRender<'_>,
        hidden: &mut HiddenParts,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> bool {
        let mut s = self.scene();
        let Some(looks) = s.looks else { return false };
        let lies = |l: &Lying| l.shown && l.remains.victim == e.id && (l.living || e.death_time > 0);
        if s.lying.values().any(lies) {
            return true;
        }
        if s.hats.contains_key(&e.id) {
            let at = draw.entity_transform().map(|t| t.position_at(e.partial));
            if let Some(at) = at.or_else(|| host.entity(e.id)?.position(host)) {
                s.hat(e.id, at, crate::model::yaw_turn(e.body_yaw.into()), e.partial.into(), draw);
            }
        }
        if s.xrayed(host, e) {
            let Some(species) = species_index(e.kind) else { return false };
            let scale = host.entity(e.id).and_then(|e| host.living(e)?.attribute_value(host, "minecraft:scale"));
            let frame = Frame {
                id: e.id,
                age: e.age.into(),
                baby: false,
                red: false,
                walk: e.walk_position.into(),
                speed: e.walk_speed.into(),
                head: [e.pitch, e.head_yaw].map(f64::from),
                yaw: e.body_yaw.into(),
                scale: scale.unwrap_or(1.0),
            };
            let covered = xray::covered(e.kind);
            s.insides_first(&frame, species, covered, draw);
            // Clothes can't be made clear: then the insides stand alone.
            return covered;
        }
        if s.jelly_lives(host, e, draw) {
            return true;
        }
        if let Some(w) = s.wounds.get(&e.id).filter(|w| w.shown && !e.baby && s.fits(e.id, w)) {
            for name in &w.hides {
                let _ = hidden.hide_named(name);
            }
            for p in w.parts.iter().filter(|p| !p.over && w.hides.is_empty()) {
                if looks.dismember || !w.lost[p.part] {
                    let _ = hidden.hide_named(SPECIES[w.species].body.parts[p.part].name);
                }
            }
        }
        false
    }
    /// Armour and items go with the limb that wore them.
    pub fn worn(&self, host: &dyn ClientHost, e: &MobRender<'_>, equipment: &mut EquipmentRender) {
        let s = self.scene();
        if s.xrayed(host, e) {
            use EquipmentRenderSlot as S;
            for slot in [S::Head, S::Chest, S::Legs, S::Feet, S::Body, S::Elytra] {
                equipment.hide(slot, EquipmentRenderPart::Base);
            }
            return;
        }
        if let Some(w) = s.wounds.get(&e.id).filter(|w| w.shown && !e.baby && s.fits(e.id, w)) {
            // Torn, it is drawn with the wounds.
            w.clothed.iter().for_each(|slot| equipment.hide(*slot, EquipmentRenderPart::Base));
        }
        if let Some(g) = s.grime_of(host, e.id) {
            equipment.tint(EquipmentRenderSlot::MainHand, g.tint());
        }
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

    /// Draws a living body's wounded parts, in its own model's frame, and the blood on it.
    fn layer(&self, e: &Frame, posed: Option<&PosedParts>, draw: &mut dyn BlockEntityDrawContext) {
        let mut s = self.scene();
        let s = &mut *s;
        let Some(looks) = s.looks else { return };
        let species = match (s.wounds.get(&e.id), s.soiled.get(&e.id)) {
            (Some(w), _) => w.species,
            (_, Some(soil)) => soil.0,
            _ => match s.live.get(&e.id) {
                Some(l) if s.xray.on => l.species,
                _ => return,
            },
        };
        if e.baby {
            return;
        }
        let places = s.places(e, species, posed);
        let near = s.xray.on && s.xray_near.contains(&e.id);
        let tissue = SPECIES[species].tissue;
        if let Some(w) = s.wounds.get_mut(&e.id) {
            // Where the wounds are now, for the blood that leaves them.
            let stand = Stand { yaw: e.yaw, scale: SPECIES[species].scale * e.scale, vel: [0.0; 3] };
            let rest = SPECIES[species].body.parts.iter().map(PartDef::rest);
            w.seen = Some((stand, places.iter().zip(rest).map(|(p, rest)| p.map_or(rest, |p| p.pose)).collect()));
        }
        draw.push();
        draw.model_frame();
        if near {
            // Its insides were drawn before it.
            draw.pop();
            return;
        }
        let w = s.wounds.get(&e.id).filter(|w| w.shown && s.fits(e.id, w));
        for m in w.iter().flat_map(|w| w.parts.iter().map(move |m| (w, m))) {
            let (w, m) = m;
            let Some(at) = places[m.part].filter(|p| !p.gone()) else { continue };
            if w.lost[m.part] && !looks.dismember {
                continue;
            }
            let look = Look { texture: &w.texture, plain: SPECIES[species].texture, tissue, red: e.red, aged: Aged::default() };
            draw.push();
            place_scaled(draw, &at);
            batches(draw, &m.ready[0], &look);
            if !m.hanging.is_empty() {
                // It hangs the way the ground is, and swings a little.
                let ground = at.pose.q.unrotate([0.0, 1.0, 0.0]);
                let sway = (e.age * 0.12).sin() * 0.12 * (1.0 + e.speed * 3.0);
                let q = Quat::axis_angle(any_perp(ground), sway)
                    .then_local(Quat::between(m.down, ground));
                let hinge = mul(m.hinge, 1.0 / 16.0);
                place(draw, hinge, q);
                draw.translate(hinge.map(|v| -v as f32));
                batches(draw, &m.ready[1], &look);
            }
            draw.pop();
        }
        for w in w.iter() {
            let all = w.clothes.iter().map(|c| (c, e.red)).chain(w.gear.iter().map(|g| (g, false)));
            for ((part, outfit), red) in all {
                let Some(at) = places[*part].filter(|p| !p.gone()) else { continue };
                draw.push();
                place_scaled(draw, &at);
                let tint = if red { 0xFF_8080 } else { 0xFF_FFFF };
                outfit.draw(&SPECIES[species].body.parts[*part], e.id as i32, tint, draw);
                draw.pop();
            }
        }
        for (bone, part, texture) in w.iter().flat_map(|w| &w.extras) {
            let Some(at) = s.bone(e.id, *bone).filter(|a| !a.gone()) else { continue };
            draw.push();
            place_scaled(draw, &at);
            let tint = if e.red { 0xFF_8080 } else { 0xFF_FFFF };
            if !draw.model_part(part, texture, tint) {
                draw.model_part(part, SPECIES[species].texture, tint);
            }
            draw.pop();
        }
        if looks.soiled {
            s.spots(e.id, species, &places, draw);
        }
        draw.pop();
    }

    /// The blood on this player's own bare arm, before the eye.
    pub fn arm(&self, id: u32, left: bool, draw: &mut dyn BlockEntityDrawContext) {
        let s = self.scene();
        let Some((species, soil)) = s.soiled.get(&id).filter(|_| s.looks.is_some_and(|l| l.soiled)) else { return };
        let parts = SPECIES[*species].body.parts;
        let Some(i) = parts.iter().position(|p| p.role == Role::Arm(!left)) else { return };
        let Some(films) = soil.ready.get(i).filter(|f| !f.is_empty()) else { return };
        // The game holds the arm out a little.
        let out = if left { -0.1 } else { 0.1 };
        draw.push();
        place(draw, mul(parts[i].pivot.map(f64::from), 1.0 / 16.0), Quat::axis_angle([0.0, 0.0, 1.0], out));
        films_of(draw, films, 0xFF_FFFF);
        draw.pop();
    }
    /// Draws the thing in this player's hand with the blood on it. True when it did.
    pub fn hand(&self, host: &dyn ClientHost, r: &mod_api::HandRender<'_>, draw: &mut dyn BlockEntityDrawContext) -> bool {
        let Some(stack) = r.stack.filter(|_| r.hand == mod_api::Hand::Main) else { return false };
        let id = r.player_entity_id as u32;
        let item = stack.item().id(host);
        let grime = {
            let s = self.scene();
            s.grime.get(&(id, item.clone())).copied().filter(|g| g.much > 0.05)
        };
        let Some(grime) = grime.filter(|_| crate::soil::is_tool(&item)) else { return false };
        let left = host.entity(id).and_then(|e| e.main_arm(host)) == Some(mod_api::MainHand::Left);
        let (at, turn) = crate::soil::held(left, r.equip.into(), r.swing.clamp(0.0, 1.0).into());
        use mod_api::ItemDisplayContext as D;
        let display = if left { D::FirstPersonLeftHand } else { D::FirstPersonRightHand };
        draw.push();
        // As another mod may have moved it.
        draw.translate(r.translation);
        for (axis, by) in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].into_iter().zip(r.rotation) {
            if by != 0.0 {
                draw.rotate_about(axis, by, [0.0; 3]);
            }
        }
        draw.scale([r.scale; 3]);
        place(draw, at, turn);
        let did = draw.item_tinted(stack, display, None, r.player_entity_id + 4, 0xFF00_0000 | grime.tint());
        draw.pop();
        did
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
        let scale = l.remains.stand.scale;
        let aged = l.aged();
        let look = Look { texture: &l.texture, plain: species.texture, tissue: species.tissue, red: false, aged };
        let xray = s.xray.on.then_some(l.inner.as_ref()).flatten();
        s.hat(l.key(id), add(at, [0.0, sink, 0.0]), Quat::IDENTITY, partial, draw);
        for (i, (b, mesh)) in l.doll.bodies.iter().zip(meshes).enumerate() {
            let mut pose = l.before[i].lerp(&b.pose, partial);
            if let Some((p, q)) = l.drift.get(i) {
                // Between this tick's share of what is left to make up, and the next one's.
                let left = 1.0 - partial * (1.0 - DRIFTS);
                pose.p = add(pose.p, mul(*p, left));
                pose.q = Quat::IDENTITY.lerp(*q, left).then_local(pose.q);
            }
            draw.push();
            place(draw, add(from, pose.p), pose.q);
            draw.scale([scale as f32; 3]);
            draw.translate(b.com.map(|v| (-v / 16.0) as f32));
            if let Some(inner) = xray.and_then(|x| x.get(i)) {
                xray::draw(draw, inner, l.remains.layout.species, s.xray);
                draw.pop();
                continue;
            }
            if let Some(quads) = l.jelly.get(i) {
                let keep = l.remains.parts.pieces.get(i).map(|f| &f.keep);
                s.jelly(draw, quads, mesh, l.remains.layout, |v| keep.is_some_and(|k| k.get(v)), &look);
                draw.pop();
                continue;
            }
            batches(draw, mesh, &look);
            if let Some(films) = l.films.get(i) {
                films_of(draw, films, aged.cloth());
            }
            if let (Some(o), Some(f)) = (l.worn.get(i), l.remains.parts.pieces.get(i)) {
                o.draw(&species.body.parts[usize::from(f.part)], id as i32, aged.cloth(), draw);
            }
            draw.pop();
        }
    }

    /// The body this player carries.
    pub fn carried(&self, host: &dyn ClientHost) -> Option<u32> {
        let me = host.local_player()?.entity().id();
        let s = self.scene();
        s.lying.iter().find(|(_, l)| l.held == Some(me)).map(|(id, _)| *id)
    }
    /// The nearest body or chunk in a player's reach that nothing stands before.
    pub fn struck(&self, host: &dyn ClientHost) -> Option<u32> {
        let player = host.local_player()?;
        let (eye, level) = (player.entity().eye_position(host)?, player.level(host)?);
        let dir = looking(player.entity().rotation(host)?);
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

/// Whether it is a creature. A client's `living` knows nobody but its own player, so this goes by
/// the kind.
fn lives(host: &dyn ClientHost, e: mod_api::EntityRef) -> bool {
    /// Those the game counts among the things.
    const MORE: [&str; 5] = ["player", "villager", "iron_golem", "snow_golem", "copper_golem"];
    let Some(kind) = e.kind(host) else { return false };
    let id = kind.id(host);
    species_index(&id).is_some()
        || MORE.contains(&id.trim_start_matches("minecraft:"))
        || kind.category(host).is_some_and(|c| c != MobCategory::Misc)
}

fn rgb(c: u32) -> [f32; 3] {
    [c >> 16, c >> 8, c].map(|v| (v & 255) as f32 / 255.0)
}
pub(crate) fn times(a: u32, b: u32) -> u32 {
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
        (Tissue::Slime, Paint::Organ) => 0x3C_7C2A,
        (Tissue::Slime, _) => 0x86_C86A,
        (Tissue::Magma, Paint::Organ) => 0xFF_B838,
        (Tissue::Magma, _) => 0xC0_4410,
        (Tissue::Sulfur, Paint::Organ) => 0xFF_F08A,
        (Tissue::Sulfur, _) => 0xCE_B62C,
        (Tissue::Fire, Paint::Bone) => 0x8A_4A10,
        (Tissue::Fire, Paint::Organ) => 0xFF_E070,
        (Tissue::Fire, _) => 0xF0_8A18,
        (Tissue::Snow, _) => 0xE6_F0F6,
        (Tissue::Spirit, Paint::Bone) => 0xD8_F0FA,
        (Tissue::Spirit, Paint::Organ) => 0xFF_FFFF,
        (Tissue::Spirit, _) => 0x74_BEE0,
        (Tissue::Sculk, Paint::Bone) => 0xC8_C4A8,
        (Tissue::Sculk, Paint::Organ) => 0x2A_C8C4,
        (Tissue::Sculk, _) => 0x0E_3A44,
        (Tissue::Insect, Paint::Bone) => 0x4A_3B30,
        (Tissue::Insect, Paint::Organ) => 0x8E_8A3C,
        (Tissue::Insect, _) => 0x77_6A32,
        (_, Paint::Bone) => 0xEC_E3CB,
        (_, Paint::Brain) => soft(tissue).0,
        (_, Paint::Gut) => soft(tissue).1,
        (Tissue::Rotten, Paint::Heart) => 0x5C_1A18,
        (Tissue::Rotten, Paint::Lung) => 0x8A_5E50,
        (Tissue::Rotten, Paint::Liver) => 0x45_2018,
        (_, Paint::Heart) => 0xA4_1420,
        (_, Paint::Lung) => 0xD8_8480,
        (_, Paint::Liver) => 0x70_241E,
        (_, Paint::Organ) => 0x8C_1F3A,
        (Tissue::Rotten, Paint::Flesh) => 0x74_3A2C,
        (Tissue::Flesh, Paint::Flesh) => 0xB4_2C26,
    }
}
/// What fire and the loss of blood did to a body.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Aged {
    /// 0 to 1 each.
    burnt: f32,
    pale: f32,
}
impl Aged {
    fn tint(self, paint: Paint) -> u32 {
        let (black, pale) = match paint {
            Paint::Skin => (0x30_2622, 0xCC_D4D8),
            Paint::Bone => (0x70_6252, 0xFF_FFFF),
            _ => (0x46_2A22, 0xD8_CCCC),
        };
        times(towards(black, self.burnt), towards(pale, self.pale))
    }
    fn cloth(self) -> u32 {
        towards(0x38_302C, self.burnt)
    }
}
/// White on the way to `c`, all the way at 1.
fn towards(c: u32, by: f32) -> u32 {
    let part = |s: u32| (255.0 + ((c >> s & 255) as f32 - 255.0) * by.clamp(0.0, 1.0)) as u32;
    part(16) << 16 | part(8) << 8 | part(0)
}
/// What a hit sounds like: flesh, and bone. A sound, how loud and how high.
fn heard(tissue: Tissue, class: Class, e: &Splash) -> [Option<(&'static str, f32, f32)>; 2] {
    let wet = e.flesh + e.brain + e.guts;
    let torn = wet >= 60 || class == Class::Blast && wet > 0;
    let flesh = match tissue.bleeds() {
        true if torn => Some(("minecraft:entity.slime.squish", 0.8, 0.55)),
        true if wet >= 4 => Some(("minecraft:entity.slime.squish_small", 0.45, 0.75)),
        _ => None,
    };
    let bone = (e.bone >= 2 && !matches!(tissue, Tissue::Metal | Tissue::Snow)).then_some(("minecraft:block.bone_block.break", 0.5, 1.3));
    [flesh, bone]
}
/// The colours of brain and of guts.
fn soft(tissue: Tissue) -> (u32, u32) {
    match tissue {
        Tissue::Rotten => (0x9A_8468, 0x86_6A52),
        Tissue::Plant => (0x86_B05C, 0x6E_9A48),
        Tissue::Ender => (0xB6_8CD8, 0x8A_54AE),
        Tissue::Insect => (0xB8_B872, 0xA0_9A4C),
        Tissue::Slime => (0x7C_C05E, 0x6A_B04E),
        Tissue::Magma => (0xE0_6818, 0xD0_5810),
        Tissue::Sulfur => (0xE8_DC60, 0xCE_B62C),
        Tissue::Fire => (0xFF_D860, 0xF0_8A18),
        Tissue::Spirit => (0xDA_F2FC, 0x8E_D4EE),
        Tissue::Sculk => (0x2A_C8C4, 0x14_7078),
        _ => (0xDC_A7A4, 0xCB_8078),
    }
}
/// The colour of the clothes, or the wool, a kind is dressed in by nature.
fn garment(kind: &str) -> Option<u32> {
    Some(match kind.trim_start_matches("minecraft:") {
        "villager" | "wandering_trader" => 0x6E_4E3C,
        "zombie_villager" => 0x54_5A3C,
        "witch" => 0x46_3256,
        "pillager" | "vindicator" => 0x50_5456,
        "evoker" | "illusioner" => 0x36_3446,
        "zombie" => 0x2E_8C8C,
        "drowned" => 0x46_7A74,
        "husk" => 0x9C_8A5E,
        "stray" | "bogged" => 0x6A_7470,
        "sheep" => 0xE4_E4E0,
        _ => return None,
    })
}
/// How much blood a hit worth `share` of a full health throws, for one that is worth all of it.
/// A fist or a fall that doesn't break the skin draws none.
fn sprays(class: Class, share: f64, broke: bool) -> f64 {
    match class {
        Class::Blunt if !broke => 0.0,
        Class::Blunt => (share - 0.1).max(0.02),
        Class::Blade | Class::Pierce => 0.1 + share,
        _ => 0.22 + share,
    }
}

/// Moves what is drawn next to `p` and turns it by `q`.
pub fn place(draw: &mut dyn BlockEntityDrawContext, p: V3, q: Quat) {
    draw.translate(p.map(|v| v as f32));
    let turn = q.to_vec();
    let angle = len(turn);
    if angle > 1e-5 {
        let axis = mul(turn, 1.0 / angle).map(|v| v as f32);
        draw.rotate_about(axis, angle.to_degrees() as f32, [0.0; 3]);
    }
}
/// Moves what is drawn next to `at`, whose place is in texels, and draws it out as that is.
fn place_scaled(draw: &mut dyn BlockEntityDrawContext, at: &Placed) {
    place(draw, mul(at.pose.p, 1.0 / 16.0), at.pose.q);
    if at.scale.iter().any(|s| (s - 1.0).abs() > 1e-4) {
        draw.scale(at.scale.map(|s| s as f32));
    }
}
fn main_layer(species: usize, slim: bool) -> &'static str {
    if SPECIES[species].tissue == Tissue::Slime {
        // Its own model is the core; the jelly around it is a layer.
        return "minecraft:slime#outer";
    }
    if slim { "minecraft:player_slim#main" } else { SPECIES[species].layer }
}
/// A piece's own skin a hair outside itself, for what is painted over it.
fn film(quads: &[Quad]) -> Vec<Side> {
    let side = |q: &Quad| {
        let n = cross(sub(q.corners[1], q.corners[0]), sub(q.corners[2], q.corners[1]));
        let n = mul(norm_or(n, [0.0; 3]), 0.03);
        let [u0, v0, u1, v1] = q.uv.map(|t| t / 16.0);
        (q.corners.map(|c| add(c, n)), [[u0, v0], [u0, v1], [u1, v1], [u1, v0]])
    };
    quads.iter().filter(|q| q.paint == Paint::Skin).map(side).collect()
}
/// What a body has of each part, over all the pieces that part is in.
fn held_by(parts: &crate::ragdoll::Assembly) -> Vec<(usize, Bits)> {
    let mut out: Vec<(usize, Bits)> = Vec::new();
    for f in &parts.pieces {
        let part = usize::from(f.part);
        match out.iter_mut().find(|o| o.0 == part) {
            Some((_, all)) => f.keep.ones().for_each(|i| all.set(i, true)),
            None => out.push((part, f.keep.clone())),
        }
    }
    out
}
/// Sorts quads by their look, so that each is drawn in one go.
fn ready(quads: &[Quad]) -> Vec<Batch> {
    let mut sorted: Vec<((Paint, bool), Vec<ModelPolygon>)> = Vec::new();
    for q in quads {
        let look = (q.paint, q.hurt);
        let at = sorted.iter().position(|s| s.0 == look).unwrap_or_else(|| {
            sorted.push((look, Vec::new()));
            sorted.len() - 1
        });
        let [u0, v0, u1, v1] = q.uv.map(|t| t / 16.0);
        let uv = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
        let c = q.corners.map(|c| c.map(|v| v as f32));
        let n = cross(sub(q.corners[1], q.corners[0]), sub(q.corners[2], q.corners[1]));
        let n = norm_or(n, [0.0, 1.0, 0.0]).map(|v| v as f32);
        let corners = std::array::from_fn(|i| ModelVertex::new(c[i], uv[i][0], uv[i][1]));
        sorted[at].1.push(ModelPolygon::new(corners, n));
    }
    sorted
        .into_iter()
        .map(|((paint, hurt), polygons)| Batch {
            paint,
            hurt,
            part: ModelPart::new(polygons, Vec::new(), PartPose::ZERO),
        })
        .collect()
}
/// How a body's surfaces are to look.
struct Look<'a> {
    texture: &'a str,
    /// The game's own, where a pack's isn't to be had.
    plain: &'a str,
    tissue: Tissue,
    red: bool,
    aged: Aged,
}
fn batches(draw: &mut dyn BlockEntityDrawContext, all: &[Batch], look: &Look<'_>) {
    for b in all {
        let mut tint = times(inside(look.tissue, b.paint), look.aged.tint(b.paint));
        if b.hurt {
            tint = times(tint, 0xB4_7C8C);
        }
        if look.red {
            tint = times(tint, 0xFF_8080);
        }
        let drawn = draw.model_part(&b.part, sprite(b.paint, look.texture), tint);
        if !drawn && b.paint == Paint::Skin {
            draw.model_part(&b.part, look.plain, tint);
        }
    }
}
/// The same with the colours of what is inside times `tint`.
fn batches_of(draw: &mut dyn BlockEntityDrawContext, all: &[Batch], tissue: Tissue, tint: impl Fn(Paint) -> u32) {
    for b in all {
        draw.model_part(&b.part, sprite(b.paint, ""), times(inside(tissue, b.paint), tint(b.paint)));
    }
}
fn sprite(paint: Paint, skin: &str) -> &str {
    match paint {
        Paint::Skin => skin,
        Paint::Bone => "voxel_gore:entity/bone",
        Paint::Brain => "voxel_gore:entity/brain",
        Paint::Gut => "voxel_gore:entity/gut",
        _ => "voxel_gore:entity/flesh",
    }
}

/// A cell's colour as the stain shader reads it: seven bits for each colour and six for how thick
/// it is, with the highest bits set so that the word is never a number the graphics card would
/// tidy away on its way through as a float.
fn word(argb: u32) -> u32 {
    let [a, r, g, b] = [24, 16, 8, 0].map(|s| argb >> s & 255);
    0x4000_0000 | (a >> 2) << 21 | (r >> 1) << 14 | (g >> 1) << 7 | b >> 1
}
/// Where on its sheet a corner of a face is, with the sheet and its fineness in the whole numbers.
fn sheet_uv(slot: usize, side: usize, at: [f32; 2]) -> [f32; 2] {
    let fine = (side / 8).trailing_zeros();
    [(slot * 2) as f32 + at[0], (fine * 2) as f32 + at[1]]
}
fn instance(b: &Block) -> ModelInstance {
    let light = LightCoords::new(b.lamps[0], b.lamps[1]).unwrap_or(LightCoords::FULL_BRIGHT);
    ModelInstance::new(b.at, b.matrix(), 0xFF00_0000 | b.color, light, Overlay::NONE)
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
        (Role::Leg(right), Gait::Spider) => {
            // `SpiderModel.setupAnim`: each pair a quarter of a step or a half after the other.
            let late = match (def.name.contains("middle"), def.name.contains("hind")) {
                (false, true) => 0.0,
                (true, true) => 1.0,
                (true, false) => 0.5,
                (false, false) => 1.5,
            } * std::f64::consts::PI;
            let side = if right { 1.0 } else { -1.0 };
            let y = -((at * 2.0 + late).cos() * 0.4) * speed * side;
            let z = ((at + late).sin() * 0.4).abs() * speed * side;
            let [ry, rz] = def.yz_rot.map(f64::from);
            pose.q = Quat::euler_zyx(0.0, ry + y, rz + z);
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
    /// Whether the model a body's wounds were made for is the one it is drawn with.
    fn fits(&self, id: u32, w: &Wounds) -> bool {
        match self.live.get(&id) {
            // On bones it can't read nothing is drawn or hidden: their joints are anywhere.
            Some(l) => !l.strange && !w.strange && l.rig == w.rig,
            None => w.rig == 0 && !w.strange && self.rigs.get(&w.species).is_none_or(|r| r.len() < 2),
        }
    }
    /// Whether the X-ray is on a creature.
    fn xrayed(&self, _: &dyn ClientHost, e: &MobRender<'_>) -> bool {
        self.xray.on && !e.baby && e.death_time == 0 && self.xray_near.contains(&e.id)
    }
    /// Picks what is drawn until the next tick: what the settings show, in their distance, and of
    /// the bodies the nearest ones up to their most.
    fn choose(&mut self, host: &dyn ClientHost, looks: &Looks) {
        let eye = self.eye;
        self.xray_near.clear();
        if self.xray.on
            && let Some(level) = host.local_player().and_then(|p| p.level(host))
        {
            let (low, high) = (eye.map(|v| v - xray::REACH), eye.map(|v| v + xray::REACH));
            for e in level.entities_in(host, low, high).unwrap_or_default() {
                let species = e.kind(host).and_then(|k| species_index(&k.id(host)));
                let Some(species) = species else { continue };
                self.rigs_of(host, species);
                self.xray_near.insert(e.id());
            }
            for l in self.lying.values_mut().filter(|l| l.inner.is_none()) {
                let pieces = l.remains.parts.pieces.iter();
                l.inner = Some(pieces.map(|f| xray::inner(l.remains.layout, f.part.into(), |v| f.keep.get(v))).collect());
            }
        }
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
    ) -> (String, Option<Arc<Skin>>, &'static str) {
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
        let layer = main_layer(species, slim);
        if !self.skins.contains_key(&(species, slim, baby)) && host.bake_layer(layer).is_none() {
            // Not there yet: it is asked for again.
            return (texture, None, layer);
        }
        let skin = self.skins.entry((species, slim, baby)).or_insert_with(|| {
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
        (texture, skin.clone(), main_layer(species, slim))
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
        let clothes = WORN.get_existing(host, holder).ok().flatten().and_then(|b| decode_worn(&b)).unwrap_or_default();
        let coat = clothes.iter().find_map(|w| match w {
            Worn::Layer { layer, texture, .. } if layer == crate::dress::COAT => Some(texture.as_str()),
            _ => None,
        });
        let (mut texture, mut skin, main) = self.skin(host, species, player, coat, false);
        let rigs = self.rigs_of(host, species);
        let (rig, strange) = self.rig_of(id, species);
        let pack = rigs.get(rig).filter(|r| r.fit.is_some() && !SPECIES[species].loose);
        if let Some((r, fit)) = pack.and_then(|r| Some((r, r.fit.as_ref()?))) {
            skin = Some(Arc::new(fit.skin.clone()));
            if let Some(own) = &r.model.texture {
                texture.clone_from(own);
            }
        }
        if let Some(skin) = skin {
            let reshaped = pack.is_none() && self.reshaped(host, species);
            let mut w = wounds(layout, &state, species, texture, &skin, reshaped, pack);
            if SPECIES[species].loose
                && let Some(model) = rigs.get(rig)
            {
                paint_near(&mut w, model);
            }
            (w.rig, w.strange) = (rig, strange);
            self.fall_out_of(id, old.as_ref(), &w);
            self.uncover(host, id, &w, main, &clothes);
            let bare = self.bare.contains(&id);
            if pack.is_none() {
                // A wounded part keeps the hat, the horns or the sleeve that is a part of its model.
                for m in w.parts.iter_mut().filter(|m| !m.over && m.hanging.is_empty()) {
                    let on = Wearer::left(layout, m.part, &state.parts[m.part].gone);
                    let more = self.wardrobe.extras(host, species, main, &on, bare);
                    m.ready[0].extend(more.map(|part| Batch { paint: Paint::Skin, hurt: false, part }));
                }
                self.clothe(host, &mut w, main, &clothes, bare);
            }
            w.category = category(&kind, hostile);
            // What was already gone when it came into view has bled. A bruise doesn't bleed.
            let before = old.as_ref().map_or(0, |o| o.gone);
            let fresh = w.gone.saturating_sub(before) as f64;
            if old.is_some() || fresh < 60.0 {
                let still = old.as_ref().map_or(0.0, |o| o.pressure);
                let opens = if fresh > 1.0 { 3.0 } else { 0.0 };
                w.pressure = (still + fresh * 0.8 + opens).min(90.0);
            }
            if w.gone < before {
                w.pressure = 0.0;
            }
            if let Some(old) = &old {
                // Those it had go on, and a limb lost just now begins.
                w.arteries = old.arteries.clone();
                let new = artery::living(layout, &state);
                w.arteries.retain(|a| new.iter().any(|m| m.piece == a.mouth.piece));
                let new = new.into_iter().filter(|m| old.lost.get(m.piece) == Some(&false));
                w.arteries.extend(new.filter(|_| !SPECIES[species].loose).map(|m| Artery::new(m, 0.9)));
            }
            (w.seen, w.shown) = old.map_or((None, false), |o| (o.seen, o.shown));
            if let Some((_, soil)) = self.soiled.get_mut(&id) {
                // What is cut away takes its blood along.
                soil.stale = true;
            }
            self.wounds.insert(id, w);
        }
        if let Some(uuid) = player {
            self.players.insert(uuid, id);
        }
        true
    }

    /// Organs the newest wounds of a living body let out.
    fn fall_out_of(&mut self, id: u32, old: Option<&Wounds>, w: &Wounds) {
        if !self.struck.contains_key(&id) {
            return;
        }
        for (i, p) in w.state.parts.iter().enumerate().filter(|(i, _)| !w.lost[*i]) {
            let had = |v: usize| old.is_none_or(|o| o.layout.vs != w.layout.vs || !o.state.parts[i].gone.get(v));
            self.falls_out(id, w.layout, i, had, |v| !p.gone.get(v));
        }
    }
    /// A knock on a living head throws the hat that is its own.
    fn uncover(&mut self, host: &dyn ClientHost, id: u32, w: &Wounds, main: &str, worn: &[Worn]) {
        let species = w.species;
        let head = SPECIES[species].body.parts.iter().position(|p| p.role == Role::Head);
        let Some(head) = head.filter(|h| hatted(SPECIES[species].kind) && !w.lost[*h] && !self.bare.contains(&id)) else { return };
        let on = Wearer::left(w.layout, head, &w.state.parts[head].gone);
        if !self.loses_hat(id, species, on.missing(), true, false) {
            return;
        }
        self.bare.insert(id);
        let Some((at, scale)) = self.head_of(host, id, species, head).filter(|_| self.struck.contains_key(&id)) else { return };
        self.throw_hat(host, id, (species, main, &w.texture, worn), on, at, scale);
    }
    fn throw_hat(&mut self, host: &dyn ClientHost, key: u32, of: (usize, &str, &str, &[Worn]), on: Wearer, at: Pose, scale: f64) {
        let (species, main, texture, worn) = of;
        let head = on.part;
        let outfit = self.wardrobe.dress(host, species, main, texture, worn, &[on], |_| Vec::new(), true, Which::Hat).pop();
        let Some(outfit) = outfit.filter(|o| !o.is_empty()) else { return };
        let mut rng = Rng(self.rng ^ u64::from(key).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let v = self.thrown(key, &mut rng);
        self.hats.insert(key, hats::Hat::off(outfit, species, head, at, scale, v, &mut rng));
    }
    /// Puts on a living body what the game no longer draws where its wounds are: the clothes painted on
    /// a part this mod draws, and armour with a hole in it.
    fn clothe(&mut self, host: &dyn ClientHost, w: &mut Wounds, main: &str, worn: &[Worn], bare: bool) {
        use EquipmentRenderSlot as S;
        let (species, layout) = (w.species, w.layout);
        let left = |i: usize| Wearer::left(layout, i, &w.state.parts[i].gone);
        let own: Vec<Worn> = worn.iter().filter(|l| matches!(l, Worn::Layer { layer, .. } if layer == SPECIES[species].layer)).cloned().collect();
        let mut clothes = Vec::new();
        if !own.is_empty() {
            let parts: Vec<&PartMesh> = w.parts.iter().filter(|m| !m.over && m.hanging.is_empty()).collect();
            let on: Vec<Wearer> = parts.iter().map(|m| left(m.part)).collect();
            let which = if bare { Which::Bare } else { Which::All };
            let all = self.wardrobe.dress(host, species, main, &w.texture, &own, &on, |i| film(&parts[i].quads), true, which);
            clothes = parts.iter().map(|m| m.part).zip(all).collect();
            for (_, o) in &mut clothes {
                // The body's own are drawn with it, and the game draws what grows on it.
                o.cloths.retain(|c| c.texture != w.texture);
                o.blocks.clear();
            }
        }
        let parts = SPECIES[species].body.parts;
        let holed = |is: fn(Role) -> bool| (0..parts.len()).any(|i| is(parts[i].role) && w.state.parts[i].gone.any());
        let (head, trunk, arms, legs) = (
            holed(|r| r == Role::Head),
            holed(|r| r == Role::Torso),
            holed(|r| matches!(r, Role::Arm(_))),
            holed(|r| matches!(r, Role::Leg(_))),
        );
        let slots = [("helmet", S::Head, head), ("chestplate", S::Chest, trunk || arms), ("leggings", S::Legs, trunk || legs), ("boots", S::Feet, legs)];
        let (mut gear, mut clothed) = (Vec::new(), Vec::new());
        let whole: Vec<usize> = (0..parts.len()).filter(|i| !w.lost[*i] && w.state.parts[*i].hang.is_none()).collect();
        for (name, slot, _) in slots.into_iter().filter(|s| s.2) {
            let layer = format!("minecraft:player#{name}");
            let piece: Vec<Worn> = worn.iter().filter(|g| matches!(g, Worn::Gear { layer: l, .. } if *l == layer)).cloned().collect();
            if piece.is_empty() {
                continue;
            }
            let on: Vec<Wearer> = whole.iter().map(|i| left(*i)).collect();
            let all = self.wardrobe.dress(host, species, main, "", &piece, &on, |_| Vec::new(), false, Which::All);
            if all.iter().any(|o| !o.cloths.is_empty()) {
                clothed.push(slot);
                gear.extend(whole.iter().copied().zip(all).filter(|(_, o)| !o.cloths.is_empty()));
            }
        }
        (w.clothes, w.gear, w.clothed) = (clothes, gear, clothed);
    }

    fn lie(&mut self, host: &mut dyn ClientHost, id: u32) {
        let holder = Holder::Entity(id);
        let sent = REMAINS.get_existing(host, holder).ok().flatten();
        let Some(bytes) = sent else { return };
        if let Some(l) = self.lying.get_mut(&id)
            && l.sent != bytes
            && let Some(remains) = Remains::decode(&bytes)
            && remains.parts == l.remains.parts
        {
            // Only what moves it changed: it got weaker, or died.
            l.remains.life = remains.life;
            let lived = if remains.life.living { l.doll.lived } else { 0 };
            l.doll.enliven(l.remains.nerves(&l.doll), lived);
            l.sent.clone_from(&bytes);
        }
        let mut fallen = None;
        if let Some(l) = self.lying.get_mut(&id)
            && l.sent != bytes
            && let Some(remains) = Remains::decode(&bytes)
        {
            // It was cut. Its poses follow below, in the key frame sent with it.
            let had = held_by(&l.remains.parts);
            fallen = Some((had, held_by(&remains.parts), remains.layout));
            l.doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
            l.doll.enliven(remains.nerves(&l.doll), 0);
            l.drift.clear();
            l.before = l.doll.bodies.iter().map(|b| b.pose).collect();
            (l.remains, l.sent, l.meshes) = (remains, bytes.clone(), None);
            l.mouths.clear();
            l.inner = None;
            l.arteries.clear();
            l.trail.clear();
            l.pressure = 0.0;
        }
        if !self.lying.contains_key(&id)
            && let Some(remains) = Remains::decode(&bytes)
            && self.struck.contains_key(&remains.victim)
        {
            // What the last blow let out.
            let layout = remains.layout;
            let old = self.wounds.get(&remains.victim).filter(|w| std::ptr::eq(w.layout, layout));
            let had = |i: usize| match old {
                Some(w) => Wearer::left(layout, i, &w.state.parts[i].gone).keep.into_owned(),
                None => Bits::full(layout.parts[i].len()),
            };
            let now = held_by(&remains.parts);
            // One whose head went flying took its brain along.
            let had = now.iter().map(|(part, _)| (*part, had(*part))).collect();
            fallen = Some((had, now, layout));
        }
        for (part, had) in fallen.iter().flat_map(|f| &f.0) {
            let (_, has, layout) = fallen.as_ref().expect("it is what is gone through");
            if let Some((_, has)) = has.iter().find(|h| h.0 == *part) {
                self.falls_out(id, layout, *part, |v| had.get(v), |v| has.get(v));
            }
        }
        if let Entry::Vacant(free) = self.lying.entry(id) {
            let Some(remains) = Remains::decode(&bytes) else {
                crate::note(&format!("remains {id} could not be read"));
                return;
            };
            let mut doll = Ragdoll::new(remains.layout, &remains.parts, &remains.stand);
            doll.enliven(remains.nerves(&doll), 0);
            let before = doll.bodies.iter().map(|b| b.pose).collect();
            let voxels: usize = remains.parts.pieces.iter().map(|p| p.keep.count()).sum();
            let small = remains.stand.scale.powi(2);
            let fine = remains.layout.fineness();
            let owed = (voxels as f64 / fine * OWED * small).min(OWED_MOST);
            // The blood that was on it stays.
            let soil = self.soiled.remove(&remains.victim).filter(|s| s.0 == remains.layout.species).map(|s| s.1);
            free.insert(Lying {
                remains,
                doll,
                before,
                phase: Phase::Moving,
                age: 0,
                texture: String::new(),
                meshes: None,
                jelly: Vec::new(),
                soil,
                films: Vec::new(),
                inner: None,
                worn: Vec::new(),
                drift: Vec::new(),
                held: None,
                sent: bytes,
                owed,
                full: owed,
                mouths: Vec::new(),
                pressure: 0.0,
                arteries: Vec::new(),
                trail: Vec::new(),
                living: false,
                burnt: 0,
                smokes: 0,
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
        let was: Vec<Pose> = l.doll.bodies.iter().map(|b| b.pose).collect();
        if !l.doll.restore(&m.pieces) {
            return;
        }
        if l.living && !m.living {
            // It died: its last struggle is counted from here.
            l.doll.lived = m.lived;
            // The dead lose hats that the downed keep.
            l.meshes = None;
        }
        l.living = m.living;
        l.doll.lived = l.doll.lived.max(m.lived);
        l.held = m.held.map(|h| h.0);
        if m.burnt > l.burnt {
            // It comes smoking out of the fire it died in, and a while after any other.
            l.smokes = l.smokes.max(if m.burnt > 80 { 160 } else { 40 });
            l.burnt = m.burnt;
        }
        l.doll.hold = m.held.map(|(_, piece, at)| {
            let piece = usize::from(piece);
            Hold { piece, at, to: l.doll.bodies[piece].pose.apply(at) }
        });
        if l.meshes.is_some() {
            let old = std::mem::take(&mut l.drift);
            let off = |i: usize| {
                let (was, now) = (was[i], l.doll.bodies[i].pose);
                let (p, q) = old.get(i).copied().unwrap_or(([0.0; 3], Quat::IDENTITY));
                (add(sub(was.p, now.p), p), q.then_local(was.q).then_local(now.q.conj()))
            };
            let all: Vec<(V3, Quat)> = (0..was.len()).map(off).collect();
            // Far off, it is better there at once.
            if all.iter().all(|(p, _)| len(*p) < 1.5) {
                l.drift = all;
            }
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
        let (mut texture, mut skin, main) = self.skin(host, species, player, coat.as_deref(), baby);
        let Some(victim) = self.lying.get(&id).map(|l| l.remains.victim) else { return };
        let rigs = self.rigs_of(host, species);
        let (rig, _) = self.rig_of(victim, species);
        let pack = rigs.get(rig).filter(|_| !baby && !SPECIES[species].loose);
        let pack = pack.and_then(|r| Some((&r.model, r.fit.as_ref()?)));
        let bones = pack.map(|(m, _)| self.last_pose(victim, species, rig).map_or_else(|| m.resting(), <[Placed]>::to_vec));
        if let Some((model, fit)) = pack {
            skin = Some(Arc::new(fit.skin.clone()));
            if let Some(own) = &model.texture {
                texture.clone_from(own);
            }
        }
        if matches!(SPECIES[species].tissue, Tissue::Magma | Tissue::Sulfur) {
            // Its shell is made of slices that no cube's skin fits.
            skin = None;
        } else if skin.is_none() {
            // Another shape than expected still has a skin, which is stretched over this one.
            skin = host.bake_layer(main).map(|t| Arc::new(skin_near(&t, SPECIES[species].body)));
        }
        let now = self.now;
        let (which, hat) = self.hat_of(id, baby);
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
            // One already lying when it came into view has bled out. When many die at once some wait
            // a while for their mesh.
            if l.phase == Phase::Moving && l.age < 40 && !l.mouths.is_empty() {
                // One that is cut again has little left to press it out.
                let fresh = if l.owed > 0.0 { 1.0 } else { 0.25 };
                l.pressure = (20.0 + l.mouths.len() as f64 * 5.0).min(90.0) * fresh;
                // Only what died bleeds so, not the pieces off it.
                if l.remains.victim != 0 {
                    let stumps = artery::dead(layout, &l.remains.parts.pieces);
                    let strong = if l.owed > l.full * 0.6 { 1.0 } else { 0.4 };
                    l.arteries = stumps.into_iter().take(4).map(|m| Artery::new(m, strong)).collect();
                }
            }
        }
        l.worn.clear();
        // A small one's clothes are made for another shape.
        if !baby && skin.is_some() {
            let pieces = &l.remains.parts.pieces;
            let cut: Vec<Wearer> = pieces
                .iter()
                .map(|f| Wearer::new(layout, f.part.into(), std::borrow::Cow::Borrowed(&f.keep)))
                .collect();
            let film = |i: usize| film(&meshes[i]);
            let worn = &l.remains.worn;
            l.worn = self.wardrobe.dress(host, species, main, &texture, worn, &cut, film, pack.is_none(), which);
            if let (Some((model, fit)), Some(bones)) = (pack, &bones) {
                for (o, f) in l.worn.iter_mut().zip(pieces) {
                    o.cloths.extend(trimmings(layout, f, model, fit, bones, &texture));
                }
            }
        }
        l.films.clear();
        if let Some(soil) = &l.soil {
            let film = |f: &crate::carve::Fragment| soil.film(layout, f.part.into(), 0.0, |v| f.keep.get(v), now);
            l.films = l.remains.parts.pieces.iter().map(film).collect();
        }
        l.meshes = Some(meshes.iter().map(|q| ready(q)).collect());
        l.jelly = if layout.tissue == Tissue::Slime { meshes.clone() } else { Vec::new() };
        l.texture = texture;
        // Halves of a trunk that came apart hang together by the guts a while.
        let torn = l.torn();
        if let Some(ends) = torn {
            self.halves.push((id, ends));
        }
        if let Some((piece, at, scale)) = hat
            && let Some(l) = self.lying.get(&id)
        {
            let (key, worn, texture) = (l.key(id), l.remains.worn.clone(), l.texture.clone());
            let f = l.remains.parts.pieces[piece].clone();
            let on = Wearer::new(layout, f.part.into(), std::borrow::Cow::Owned(f.keep));
            self.throw_hat(host, key, (species, main, &texture, &worn), on, at, scale);
        }
    }
    /// What a body still wears on its head, and when its hat leaves it now, which piece it leaves and
    /// where that is.
    fn hat_of(&mut self, id: u32, baby: bool) -> (Which, Option<(usize, Pose, f64)>) {
        let Some(l) = self.lying.get(&id) else { return (Which::All, None) };
        let (layout, key) = (l.remains.layout, l.key(id));
        if self.bare.contains(&key) {
            return (Which::Bare, None);
        }
        let pieces = &l.remains.parts.pieces;
        let head = pieces.iter().position(|f| SPECIES[layout.species].body.parts[usize::from(f.part)].role == Role::Head);
        let Some(i) = head.filter(|_| !baby) else { return (Which::All, None) };
        let on = Wearer::new(layout, pieces[i].part.into(), std::borrow::Cow::Borrowed(&pieces[i].keep));
        let helmet = l.remains.worn.iter().any(|w| match w {
            Worn::Gear { layer, .. } => layer.ends_with("#helmet"),
            Worn::Item { place, .. } => *place == crate::dress::Place::Head,
            _ => false,
        });
        if !self.loses_hat(key, layout.species, on.missing(), l.living, helmet) {
            return (Which::All, None);
        }
        // One that lay there before it came into view lost it long ago.
        let fresh = l.phase == Phase::Moving && (l.age < 40 || self.struck.contains_key(&key));
        let (b, scale) = (&l.doll.bodies[i], l.remains.stand.scale);
        let at = Pose { p: add(l.remains.origin, b.pose.apply(mul(b.com, -scale / 16.0))), q: b.pose.q };
        self.bare.insert(key);
        (Which::Bare, fresh.then_some((i, at, scale)))
    }

    /// One tick of what moves and bleeds.
    fn advance(&mut self, host: &mut dyn ClientHost, looks: &Looks) {
        let level = host.local_player().and_then(|p| p.level(host));
        // What this player walks into goes at once, not when the server has said so.
        let me = host.local_player();
        let my_id = me.map(|p| p.entity().id());
        let me = me.and_then(|p| crate::server::walker(host, p.entity(), p));
        self.rng = self.rng.wrapping_add(1);
        let mut rng = Rng(self.rng);
        self.blood.most = looks.drops;
        self.blood.films.set_side(looks.cells);
        // As many as there is room for in what the game keeps of them.
        let room = SHEET_BYTES as usize / (looks.cells * looks.cells * 4) as usize;
        self.blood.films.most = looks.faces.min(room);
        (self.blood.films.life, self.blood.films.every) = (looks.stays, looks.every);
        (self.gibs.most, self.gibs.life) = (looks.most_gibs, looks.gibs_stay);
        self.gibs.most_strands = if looks.guts { STRANDS } else { 0 };
        let mut jets: Vec<Jet> = Vec::new();
        let mut seeps: Vec<(V3, f64, u32)> = Vec::new();
        let mut drags: Vec<(V3, V3, u32)> = Vec::new();
        let size = 0.065 * f64::from(looks.particle_size);
        let much = looks.particles / 70.0;
        self.now = self.now.wrapping_add(1);
        self.quiet = self.quiet.saturating_sub(1);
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
                let origin = l.remains.origin;
                let by = l.held.and_then(|id| host.entity(id));
                if let (Some(hold), Some(e)) = (&mut l.doll.hold, by)
                    && let Some(hand) = crate::server::in_hand(host, e)
                {
                    hold.to = sub(hand, origin);
                }
                if let Some(me) = &me
                    && l.held != my_id
                {
                    l.doll.shove(&me.from(origin));
                }
                crate::server::step(host, level, l.remains.origin, &mut l.doll);
            }
            let tissue = l.remains.layout.tissue;
            if !l.shown || !tissue.bleeds() {
                continue;
            }
            // Burnt shut.
            if l.burnt > SEARED {
                l.arteries.clear();
                continue;
            }
            let texel = l.remains.stand.scale / 16.0;
            if looks.prints && looks.pools && l.phase == Phase::Moving && l.owed > l.full * 0.1 {
                let marks = l.slides(texel);
                l.owed -= marks.len() as f64 * DRAGS;
                drags.extend(marks.into_iter().map(|(at, along)| (at, along, looks.color(tissue))));
            }
            for a in l.arteries.iter_mut().filter(|_| looks.arteries) {
                let (count, speed) = a.spurt(much, &mut rng);
                let Some(b) = l.doll.bodies.get(a.mouth.piece).filter(|_| count > 0) else {
                    continue;
                };
                l.owed = (l.owed - count as f64 * 0.5).max(0.0);
                jets.push(Jet {
                    from: add(l.remains.origin, b.pose.p),
                    at: add(l.remains.origin, b.pose.apply(mul(sub(a.mouth.at, b.com), texel))),
                    dir: b.pose.q.rotate(a.mouth.out),
                    speed,
                    spread: 0.07,
                    count,
                    size,
                    color: looks.color(tissue),
                    stains: true,
                });
            }
            l.arteries.retain(|a| !a.dry());
            // What the heart no longer pushes out, its own weight does, from the lowest wound.
            // A body with no wound has nothing to let it out by.
            let bleeds = (l.phase == Phase::Settled || l.age > 60) && !l.mouths.is_empty();
            if bleeds && l.owed > 0.5 && looks.pools {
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
                    let slow = if l.living { 0.35 } else { 1.0 };
                    let out = (l.owed * SEEPS * slow).max(0.5 * slow).min(l.owed);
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
                    from: add(l.remains.origin, b.pose.p),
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
            // Only a scratch ever stops.
            let open = w.dangling || w.lost.contains(&true) || w.gone > 5;
            // It keeps until the body has been drawn, and it is known where its wounds are.
            let Some((stand, poses)) = &w.seen else {
                continue;
            };
            let bleed = leak(&mut w.pressure, open, looks, &mut rng);
            let Some(feet) = host.entity(*id).and_then(|e| e.position(host)) else {
                continue;
            };
            let sprays = w.arteries.iter_mut().filter(|_| looks.arteries).map(|a| {
                let (count, speed) = a.spurt(much, &mut rng);
                (count, speed, 0.07, a.mouth)
            });
            let mut out: Vec<(usize, f64, f64, Mouth)> = sprays.filter(|s| s.0 > 0).collect();
            w.arteries.retain(|a| !a.dry());
            out.extend(bleed.filter_map(|(n, v)| Some((n, v, 0.18, pick(&w.mouths, &mut rng)?))));
            for (count, speed, spread, m) in out {
                let pose = poses[m.piece];
                let from = stand.place(pose.apply(m.at));
                let to = stand.place(pose.apply(add(m.at, m.out)));
                let dir = norm_or(sub(to, from), [0.0, 1.0, 0.0]);
                jets.push(Jet {
                    // From within the body.
                    from: add(feet, sub(from, mul(dir, 0.15))),
                    at: add(feet, from),
                    dir,
                    speed,
                    spread,
                    count,
                    size,
                    color: looks.color(tissue),
                    stains: true,
                });
            }
        }
        let host: &dyn ClientHost = host;
        let Some(level) = level else { return };
        let ground = Here::new(host, level, looks);
        self.dark = ground.dark;
        self.hang_guts(host, &ground, looks, &mut rng);
        self.let_fall(host, &ground, &mut rng);
        self.hats_tick(host, &ground, &mut rng);
        if let Some(w) = &me {
            let vel = mul(w.vel, 0.05);
            self.gibs.kick(w.lo, w.hi, vel);
            self.hats.values_mut().for_each(|h| h.kick(w.lo, w.hi, vel));
        }
        let mut marks: Vec<Mark> = Vec::new();
        if !self.gibs.is_empty() {
            let mut gibs = std::mem::take(&mut self.gibs);
            let find = |h: &Hook| self.hook_place(host, h);
            gibs.tick(&ground, &mut rng, find, &mut marks, &mut jets);
            self.gibs = gibs;
        }
        if looks.soiled {
            self.soil_by(host, level, &ground, &jets, &mut rng);
            self.tend(host, &ground, &mut rng);
        } else {
            self.soiled.clear();
            self.grime.clear();
        }
        for jet in jets {
            self.blood.jet(&jet, &ground, &mut rng);
        }
        for (at, volume, color) in seeps {
            self.blood.seep(at, volume, color, &ground);
        }
        for (at, along, color) in drags {
            let down = sub(at, [0.0, 0.3, 0.0]);
            if let Some((p, n)) = ground.meets(add(at, [0.0, 0.05, 0.0]), down)
                && n[1] > 0.5
            {
                self.blood.streak(p, n, along, 3.0, DRAGS, color, &ground);
            }
        }
        if looks.prints && looks.pools {
            self.tread(host, level, &ground);
        }
        if looks.pools {
            for m in marks {
                self.blood.smear(m.at, m.n, m.wide, m.volume, m.color, &ground);
            }
        }
        self.blood.tick(looks.pools, &ground, &mut rng);
    }

    /// Who walks near through blood, and with it.
    fn tread(&mut self, host: &dyn ClientHost, level: mod_api::LevelRef, ground: &Here) {
        if !self.now.is_multiple_of(2) {
            return;
        }
        if self.blood.films.is_empty() && self.treads.clean() {
            self.treads.clear();
            return;
        }
        let (low, high) = (self.eye.map(|v| v - TREADS), self.eye.map(|v| v + TREADS));
        for e in level.entities_in(host, low, high).unwrap_or_default() {
            if !lives(host, e) || self.lying.contains_key(&e.id()) {
                continue;
            }
            if let (Some(at), Some([wide, _])) = (e.position(host), e.dimensions(host)) {
                let (id, now) = (e.id(), self.now);
                let waded = self.treads.walk(id, at, wide.clamp(0.2, 2.5), now, &mut self.blood, ground);
                let species = e.kind(host).and_then(|k| species_index(&k.id(host))).filter(|s| !SPECIES[*s].loose);
                if let (Some((share, color)), Some(species), true) = (waded, species, self.looks.is_some_and(|l| l.soiled)) {
                    let mut rng = Rng(self.rng ^ u64::from(id));
                    let soil = self.soiled.entry(id).or_insert_with(|| (species, Soil::default()));
                    soil.1.wade(Layout::of(species, 1), share, color, now, &mut rng);
                }
            }
        }
        if self.now.is_multiple_of(100) {
            self.treads.forget(self.now);
        }
    }
    /// Smoke off what burnt of late.
    fn smoke(&mut self, host: &mut dyn ClientHost, key: ParticleKey) {
        let mut rng = Rng(self.rng ^ 0x51);
        let puff = ParticleOptions::simple(key);
        for l in self.lying.values_mut().filter(|l| l.smokes > 0) {
            l.smokes -= 1;
            let bodies = &l.doll.bodies;
            if !l.shown || bodies.is_empty() || rng.unit() > 0.3 {
                continue;
            }
            let b = &bodies[(rng.unit() * bodies.len() as f64) as usize % bodies.len()];
            let at = add(add(l.remains.origin, b.pose.p), mul(rng.dir(), 0.12));
            host.add_particle(&puff, at, [0.0, 0.03, 0.0]);
        }
    }

    /// Where a hook on a body is now: on its remains, or on it as it lives.
    fn hook_place(&self, host: &dyn ClientHost, h: &Hook) -> Option<V3> {
        let remains = self.lying.get(&h.id).or_else(|| {
            self.lying.values().find(|l| l.remains.victim == h.id && h.id != 0)
        });
        if let Some(l) = remains {
            let pieces = l.remains.parts.pieces.iter().zip(&l.doll.bodies);
            let own = pieces.filter(|(f, _)| usize::from(f.part) == h.part).map(|p| p.1);
            let off = |b: &crate::ragdoll::Body| len(sub(b.com, h.at));
            let b = own.min_by(|a, b| off(a).total_cmp(&off(b)))?;
            let texel = l.remains.stand.scale / 16.0;
            let at = b.pose.apply(mul(sub(h.at, b.com), texel));
            return (l.phase != Phase::Sinking).then(|| add(l.remains.origin, at));
        }
        let w = self.wounds.get(&h.id)?;
        let (stand, poses) = w.seen.as_ref()?;
        let feet = host.entity(h.id)?.position(host)?;
        Some(add(feet, stand.place(poses.get(h.part)?.apply(h.at))))
    }
    /// The open wounds of a body's trunk.
    fn belly(&self, id: u32) -> Vec<Hook> {
        let trunk = |species: usize, part: usize| SPECIES[species].body.parts[part].role == Role::Torso;
        let remains = self.lying.iter().find(|(k, l)| **k == id || l.remains.victim == id);
        if let Some((_, l)) = remains {
            let part = |m: &Mouth| usize::from(l.remains.parts.pieces[m.piece].part);
            let open = l.mouths.iter().filter(|m| trunk(l.remains.layout.species, part(m)));
            return open.map(|m| Hook { id, part: part(m), at: m.at }).collect();
        }
        let Some(w) = self.wounds.get(&id) else {
            return Vec::new();
        };
        let open = w.mouths.iter().filter(|m| trunk(w.species, m.piece));
        open.map(|m| Hook { id, part: m.piece, at: m.at }).collect()
    }
    /// Hangs guts out of the bellies that were opened, once it is known where.
    fn hang_guts(&mut self, host: &dyn ClientHost, ground: &Here, looks: &Looks, rng: &mut Rng) {
        let tissue_of = |s: &Self, id: u32| {
            let l = s.lying.iter().find(|(k, l)| **k == id || l.remains.victim == id);
            let species = l.map(|(_, l)| l.remains.layout.species);
            species.or_else(|| Some(s.wounds.get(&id)?.species)).map(|i| SPECIES[i].tissue)
        };
        for (id, at, strands, left) in std::mem::take(&mut self.guts) {
            let places: Vec<(Hook, V3)> = self
                .belly(id)
                .into_iter()
                .filter_map(|h| Some((h, self.hook_place(host, &h)?)))
                .collect();
            let near = places.iter().min_by(|a, b| {
                len(sub(a.1, at)).total_cmp(&len(sub(b.1, at)))
            });
            let (Some((hook, p)), Some(tissue)) = (near, tissue_of(self, id)) else {
                if left > 0 {
                    self.guts.push((id, at, strands, left - 1));
                }
                continue;
            };
            for _ in self.gibs.hooked(id)..strands.min(4) {
                let cord = Cord {
                    at: [*p, add(*p, [rng.signed() * 0.15, -0.1, rng.signed() * 0.15])],
                    ends: [Some(*hook), None],
                    links: 7 + (rng.unit() * 9.0) as usize,
                    color: soft(tissue).1,
                    blood: Some(looks.color(tissue)),
                };
                self.gibs.string(&cord, ground, rng);
            }
        }
        for (id, ends) in std::mem::take(&mut self.halves) {
            let at = [self.hook_place(host, &ends[0]), self.hook_place(host, &ends[1])];
            let ([Some(a), Some(b)], Some(tissue)) = (at, tissue_of(self, id)) else {
                continue;
            };
            if looks.guts && tissue.bleeds() {
                let cord = Cord {
                    at: [a, b],
                    ends: ends.map(Some),
                    links: 12,
                    color: soft(tissue).1,
                    blood: Some(looks.color(tissue)),
                };
                self.gibs.string(&cord, ground, rng);
            }
        }
    }
}

/// The client's level, as blood meets it.
struct Here<'a> {
    host: &'a dyn ClientHost,
    level: mod_api::LevelRef,
    raining: bool,
    wash: bool,
    dark: i32,
}
impl<'a> Here<'a> {
    fn new(host: &'a dyn ClientHost, level: mod_api::LevelRef, looks: &Looks) -> Self {
        Self {
            host,
            level,
            raining: looks.wash && level.weather(host).is_some_and(|(rain, _)| rain > 0.2),
            wash: looks.wash,
            dark: level.get_sky_darken(host).unwrap_or(0),
        }
    }
}
impl Ground for Here<'_> {
    fn buried(&self, at: V3) -> bool {
        let to = add(at, [0.0, 0.001, 0.0]);
        self.level
            .clip(self.host, at, to, ClipBlock::Collider, ClipFluid::None)
            .is_some_and(|h| h.inside && !h.miss)
    }
    fn lamps(&self, at: V3) -> [u8; 2] {
        let cell = at.map(|v| v.floor() as i32);
        [LightLayer::Block, LightLayer::Sky]
            .map(|l| self.level.brightness(self.host, l, cell).unwrap_or(0).clamp(0, 15) as u8)
    }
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
        let [block, sky] = self.lamps(at).map(i32::from);
        bright(block.max(sky - self.dark))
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
/// Paints the wounds of a living creature on the game's own model, where its body is only near that one.
fn paint_near(w: &mut Wounds, rig: &Rig) {
    let s = &SPECIES[w.species];
    // These mostly have their arms crossed, which is another part, and the ones that hang are hidden.
    let crossed = ["vindicator", "evoker", "illusioner"].contains(&s.kind.trim_start_matches("minecraft:"));
    for (part, p) in w.state.parts.iter().enumerate().filter(|(_, p)| p.gone.any()) {
        let arm = matches!(s.body.parts[part].role, Role::Arm(_));
        let Some(slot) = rig.near.get(part).and_then(Option::as_ref).filter(|_| !(crossed && arm)) else { continue };
        let mut quads = Vec::new();
        crate::mesh::painted_near(w.layout, part, &p.gone, |at, way| rig.model.surface(slot, at, way, 3.0), &mut quads);
        if !quads.is_empty() {
            let ready = [ready(&quads), Vec::new()];
            w.parts.push(PartMesh { part, over: true, quads, hanging: Vec::new(), ready, hinge: [0.0; 3], down: [0.0; 3] });
        }
    }
}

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
    pack: Option<&Rig>,
) -> Wounds {
    let fit = pack.and_then(|p| Some((&p.model, p.fit.as_ref()?)));
    let mut out = Wounds {
        species,
        layout: Layout::of(species, layout.vs),
        state: state.clone(),
        rig: 0,
        strange: false,
        hides: Vec::new(),
        extras: Vec::new(),
        clothes: Vec::new(),
        gear: Vec::new(),
        clothed: Vec::new(),
        inner: None,
        texture,
        parts: Vec::new(),
        lost: Vec::new(),
        dangling: false,
        mouths: Vec::new(),
        gone: (state.gone() as f64 / layout.fineness()).ceil() as usize,
        pressure: 0.0,
        arteries: Vec::new(),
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
        let slot = fit.map(|(_, f)| f.slots[pi].as_ref());
        // A box that the pack's bone doesn't have hangs on it as the pack has it.
        let apart = |i: usize| {
            let boxes = slot.flatten().map_or(&[][..], |s| &s.missing);
            boxes.iter().filter_map(|n| p.grids.get(*n)).any(|g| (g.start..g.start + g.len()).contains(&i))
        };
        for i in (0..p.len()).filter(|&i| !s.gone.get(i) && !apart(i)) {
            let side = if p.slice(i) >= cut {
                &mut far
            } else {
                &mut near
            };
            side.set(i, true);
        }
        let mut m = PartMesh {
            part: pi,
            over: slot.map_or(reshaped && p.def.role == Role::Head, |s| s.is_none()),
            quads: Vec::new(),
            hanging: Vec::new(),
            ready: Default::default(),
            hinge: [0.0; 3],
            down: [0.0; 3],
        };
        if m.over {
            painted(layout, pi, &s.gone, &s.hurt, Some(skin), &mut m.quads);
            m.ready[0] = ready(&m.quads);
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
        m.ready = [ready(&m.quads), ready(&m.hanging)];
        out.parts.push(m);
    }
    if let Some((model, fit)) = fit {
        hang_on(&mut out, model, fit);
    }
    out.mouths = mouths(out.parts.iter().map(|m| (m.part, m.quads.as_slice())));
    if SPECIES[species].loose {
        // Nothing of it is drawn anew, but it bleeds from where it was hit.
        out.mouths = open_at(layout, state);
    }
    out
}

/// Hides the bones of a pack's model that the wounds are drawn in place of, and takes over what
/// hangs on them: eyes, ears, a hat, or all of a body that hangs on its trunk.
fn hang_on(w: &mut Wounds, model: &crate::rig::Model, fit: &crate::rig::Fit) {
    let (layout, drawn_anew) = (w.layout, |w: &Wounds, i: usize| w.parts.iter().any(|m| m.part == i && !m.over));
    let bones: Vec<usize> = (0..fit.slots.len())
        .filter(|i| drawn_anew(w, *i))
        .filter_map(|i| Some(fit.slots[i].as_ref()?.bone))
        .collect();
    w.hides = bones.iter().map(|b| model.bones[*b].name.clone()).collect();
    // What hangs elsewhere in the model but covers a part, as vines on an arm do, goes with that part.
    let goes = |e: &crate::rig::Extra| {
        e.is.is_none() && e.on.is_some_and(|(part, at)| drawn_anew(w, part) && !there(layout, part, at, kept(&w.state.parts[part].gone)))
    };
    let stays: Vec<&crate::rig::Extra> = fit.extras.iter().filter(|e| !goes(e)).collect();
    let mut off: Vec<usize> = Vec::new();
    for e in fit.extras.iter().filter(|e| !model.under(e.bone, &bones) && goes(e)) {
        let free = |b: &usize| !stays.iter().any(|s| model.under(s.bone, &[*b])) && !bones.iter().any(|s| model.under(*s, &[*b]));
        // As high up as nothing else is lost by it.
        if let Some(b) = model.up(e.bone).take_while(|b| model.bones[*b].is_packed() && free(b)).last()
            && !off.contains(&b)
        {
            off.push(b);
        }
    }
    w.hides.extend(off.iter().map(|b| model.bones[*b].name.clone()));
    for e in fit.extras.iter().filter(|e| model.under(e.bone, &bones)) {
        if e.is.is_some_and(|i| drawn_anew(w, i)) {
            continue;
        }
        let texture = model.texture_of(e.bone).unwrap_or(&w.texture).to_owned();
        if let Some((part, at)) = e.on.filter(|(i, _)| e.is != Some(*i) && drawn_anew(w, *i)) {
            let gone = &w.state.parts[part].gone;
            let slot = fit.slots[part].as_ref();
            if e.coat && texture == w.texture && slot.is_some_and(|s| s.bone == e.bone) {
                // Cut where the part it covers is cut.
                let left = (0..layout.parts[part].len()).filter(|i| !gone.get(*i));
                let sides = e.sides.iter().map(|s| s.at.map(|v| slot.map_or(v, |s| s.to.unapply(v)))).zip(e.sides.iter().map(|s| s.uv));
                if let Some(cloth) = crate::dress::trimmed(sides, &ends(layout, part, left))
                    && let Some(m) = w.parts.iter_mut().find(|m| m.part == part)
                {
                    m.ready[0].push(Batch { paint: Paint::Skin, hurt: false, part: cloth });
                }
                continue;
            }
            if !there(layout, part, at, kept(gone)) {
                continue;
            }
        }
        w.extras.push((e.bone, drawn(&e.sides), texture));
    }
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

/// What hangs on a piece of a dead body by a pack's model, as it was when the body was last seen
/// alive: its eyes, ears and hair.
fn trimmings(
    layout: &Layout,
    f: &crate::carve::Fragment,
    model: &crate::rig::Model,
    fit: &crate::rig::Fit,
    bones: &[Placed],
    texture: &str,
) -> Vec<crate::dress::Cloth> {
    let part = usize::from(f.part);
    let Some(slot) = fit.slots[part].as_ref() else { return Vec::new() };
    let host = model.place(slot.bone, bones);
    let end = ends(layout, part, f.keep.ones());
    let hangs = fit.extras.iter().filter(|e| e.is.is_none() && e.on.is_some_and(|o| o.0 == part));
    hangs
        .filter_map(|e| {
            let here = model.place(e.bone, bones);
            if here.gone() {
                return None;
            }
            let into = |v: V3| into_part(&host, &slot.to, &here, v);
            let sides = || e.sides.iter().map(|s| (s.at.map(into), s.uv));
            let cloth = if e.coat {
                crate::dress::trimmed(sides(), &end)?
            } else {
                let at = into(middle(&e.sides));
                if !there(layout, part, at, |v| f.keep.get(v)) {
                    return None;
                }
                drawn(&sides().map(|(at, uv)| crate::rig::Side { at, uv }).collect::<Vec<_>>())
            };
            let texture = model.texture_of(e.bone).unwrap_or(texture).to_owned();
            Some(crate::dress::Cloth { part: cloth, texture, tint: 0xFF_FFFF, foil: false })
        })
        .collect()
}

impl Lying {
    /// By what its hat is known: whose body it is, or its own entity `id`.
    fn key(&self, id: u32) -> u32 {
        if self.remains.victim == 0 { id } else { self.remains.victim }
    }
    fn aged(&self) -> Aged {
        let bled = if self.full > 0.0 { 1.0 - self.owed / self.full } else { 0.0 };
        let pale = self.remains.layout.tissue == Tissue::Flesh;
        Aged { burnt: f32::from(self.burnt) / 255.0, pale: if pale { bled as f32 } else { 0.0 } }
    }
    /// The open wounds that slid along since they last left a mark: where, and which way.
    fn slides(&mut self, texel: f64) -> Vec<(V3, V3)> {
        let bodies = &self.doll.bodies;
        let mut lowest: Vec<Option<V3>> = vec![None; bodies.len()];
        for m in &self.mouths {
            let Some(b) = bodies.get(m.piece) else { continue };
            let at = add(self.remains.origin, b.pose.apply(mul(sub(m.at, b.com), texel)));
            let low = &mut lowest[m.piece];
            if low.is_none_or(|l| at[1] < l[1]) {
                *low = Some(at);
            }
        }
        if self.trail.len() != bodies.len() {
            // It starts where it is.
            self.trail = (0..bodies.len()).map(|i| lowest[i].unwrap_or_default()).collect();
        }
        let mut out = Vec::new();
        for (last, at) in self.trail.iter_mut().zip(&lowest) {
            let Some(at) = at else { continue };
            let way = [at[0] - last[0], 0.0, at[2] - last[2]];
            let far = len(way);
            if far < 0.2 {
                continue;
            }
            *last = *at;
            if far < 1.5 && out.len() < 3 {
                out.push((*at, mul(way, 1.0 / far)));
            }
        }
        out
    }
    /// Where it is: its first piece.
    fn place(&self) -> Option<V3> {
        let first = self.doll.bodies.first()?;
        Some(add(self.remains.origin, first.pose.p))
    }
    /// A wound on each half of a trunk that no joint holds together, facing each other.
    fn torn(&self) -> Option<[Hook; 2]> {
        let (parts, species) = (&self.remains.parts, self.remains.layout.species);
        if self.remains.victim == 0 || self.phase != Phase::Moving {
            return None;
        }
        let mut group: Vec<usize> = (0..parts.pieces.len()).collect();
        for _ in 0..parts.joints.len() {
            for j in &parts.joints {
                let (a, b) = (usize::from(j.a), usize::from(j.b));
                let low = group[a].min(group[b]);
                (group[a], group[b]) = (low, low);
            }
        }
        let part = |m: &Mouth| usize::from(parts.pieces[m.piece].part);
        let trunk = |m: &&Mouth| SPECIES[species].body.parts[part(m)].role == Role::Torso;
        let open: Vec<&Mouth> = self.mouths.iter().filter(trunk).collect();
        let pairs = open.iter().flat_map(|a| open.iter().map(move |b| (*a, *b)));
        let apart = pairs.filter(|(a, b)| group[a.piece] < group[b.piece] && part(a) == part(b));
        let (a, b) = apart.min_by(|x, y| {
            len(sub(x.0.at, x.1.at)).total_cmp(&len(sub(y.0.at, y.1.at)))
        })?;
        let hook = |m: &Mouth| Hook { id: self.remains.victim, part: part(m), at: m.at };
        Some([hook(a), hook(b)])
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
        let w = wounds(l, &s, i, String::new(), &skin, false, None);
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
        /// Where it has been moved, turned and scaled to: what a point is under it.
        poses: Vec<(V3, Quat, f64)>,
        now: Option<(V3, Quat, f64)>,
    }
    impl Paper {
        fn at(&self) -> (V3, Quat, f64) {
            self.now.unwrap_or(([0.0; 3], Quat::IDENTITY, 1.0))
        }
    }
    impl BlockEntityDrawContext for Paper {
        fn push(&mut self) {
            self.poses.push(self.at());
        }
        fn pop(&mut self) {
            self.now = Some(self.poses.pop().expect("popped more than pushed"));
        }
        fn translate(&mut self, by: [f32; 3]) {
            let (p, q, s) = self.at();
            self.now = Some((add(p, q.rotate(mul(by.map(f64::from), s))), q, s));
        }
        fn rotate_about(&mut self, axis: [f32; 3], degrees: f32, pivot: [f32; 3]) {
            assert_eq!(pivot, [0.0; 3]);
            let (p, q, s) = self.at();
            let turn = Quat::axis_angle(axis.map(f64::from), f64::from(degrees).to_radians());
            self.now = Some((p, q.then_local(turn), s));
        }
        fn scale(&mut self, by: [f32; 3]) {
            let (p, q, s) = self.at();
            self.now = Some((p, q, s * f64::from(by[0])));
        }
        fn model_part(&mut self, part: &ModelPart, sprite: &str, tint: u32) -> bool {
            let (p, q, s) = self.at();
            for face in &part.polygons {
                let put = |v: ModelVertex| {
                    add(p, q.rotate(mul(v.pos.map(f64::from), s / 16.0))).map(|x| x as f32)
                };
                let [a, .., d] = face.vertices;
                self.quad(sprite, face.vertices.map(put), [a.u * 16.0, a.v * 16.0, d.u * 16.0, d.v * 16.0], tint);
            }
            true
        }
        fn unlit(&mut self, _: bool) {}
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
        let mut w = wounds(l, &s, i, "skin".into(), &skin.unwrap(), false, None);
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
        assert!(paper.framed && paper.poses.is_empty() && !paper.quads.is_empty());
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
            let w = wounds(l, &s, i, String::new(), &skin, reshaped, None);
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
            life: crate::nerve::Life::default(),
            worn: Vec::new(),
        };
        let mesh = |f: &crate::carve::Fragment| {
            let mut out = Vec::new();
            build(layout, f.part.into(), &f.keep, &f.hurt, None, &mut out);
            ready(&out)
        };
        let meshes = remains.parts.pieces.iter().map(mesh).collect();
        let client = Client::default();
        let lying = Lying {
            before: doll.bodies.iter().map(|b| b.pose).collect(),
            meshes: Some(meshes),
            remains,
            doll,
            worn: Vec::new(),
            drift: Vec::new(),
            held: None,
            phase: Phase::Settled,
            age: 100,
            texture: "skin".into(),
            sent: Vec::new(),
            owed: 0.0,
            full: 0.0,
            arteries: Vec::new(),
            jelly: Vec::new(),
            soil: None,
            films: Vec::new(),
            inner: None,
            trail: Vec::new(),
            living: false,
            burnt: 0,
            smokes: 0,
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
    fn fists_draw_no_blood_until_the_skin_breaks() {
        assert_eq!(sprays(Class::Blunt, 0.05, false), 0.0);
        assert_eq!(sprays(Class::Blunt, 0.4, false), 0.0);
        assert!(sprays(Class::Blunt, 0.1, true) < 0.05);
        assert!(sprays(Class::Blunt, 1.0, true) < sprays(Class::Blade, 1.0, true));
        // A round that finds no body of voxels still bleeds.
        assert!(sprays(Class::Ballistic, 0.3, false) > 0.4);
        // And a bruised body doesn't leak.
        let looks = Looks::read(|_| None);
        let mut nothing = 0.0;
        let bled: usize = (0..200).flat_map(|_| leak(&mut nothing, false, &looks, &mut Rng(1))).map(|j| j.0).sum();
        assert_eq!(bled, 0);
    }
    #[test]
    fn a_word_keeps_a_colour_and_is_an_ordinary_float() {
        for argb in [0xF08A_0303, 0x0400_0000, 0xF0FF_FFFF, 0x7812_34FF_u32] {
            let w = word(argb);
            assert!(f32::from_bits(w).is_normal(), "{argb:x}");
            let [a, r, g, b] = [(w >> 21 & 63) << 2, (w >> 14 & 127) << 1, (w >> 7 & 127) << 1, (w & 127) << 1];
            for (got, want) in [a, r, g, b].into_iter().zip([24, 16, 8, 0].map(|s| argb >> s & 255)) {
                assert!(want - got < 4, "{argb:x}");
            }
        }
    }
    #[test]
    fn every_cell_is_found_on_its_sheet() {
        // As the shader does it, in its own numbers.
        for side in [8usize, 16, 32, 64] {
            let slots = SHEET_BYTES as usize / (side * side * 4);
            for slot in [0, 1, slots / 3, slots - 1] {
                for cell in [0, 1, side / 2, side - 1] {
                    let at = (cell as f32 + 0.5) / side as f32;
                    let [u, v] = sheet_uv(slot, side, [at, 0.0]);
                    let (sheet, fine) = ((u * 0.5).floor(), (v * 0.5).floor());
                    assert_eq!((sheet as usize, 8 << fine as usize), (slot, side));
                    let found = ((u - sheet * 2.0).clamp(0.0, 0.99999) * side as f32) as usize;
                    assert_eq!(found, cell, "side {side} slot {slot}");
                }
                // The far edge belongs to the last cell, not to the next sheet.
                let [u, _] = sheet_uv(slot, side, [1.0, 0.0]);
                assert_eq!((u * 0.5).floor() as usize, slot);
            }
        }
    }
    const SKIN: &str = "entity/zombie/zombie";
    /// A zombie drawn with a resource pack's model, with `gone` of its head taken away.
    fn packed(gone: impl Fn([usize; 3]) -> bool) -> (Client, Arc<Vec<Rig>>, usize) {
        let i = species_index("minecraft:zombie").unwrap();
        let body = SPECIES[i].body;
        let tree = crate::mesh::tests::tree(body, false);
        let plain = crate::rig::Model::vanilla(&tree);
        let model = plain.packed("minecraft:zombie", "optifine/cem", crate::rig::tests::LIVELY, &mut |_| None).unwrap();
        let fit = Some(model.fit(body.parts, skin_of(&tree, body).as_ref()));
        let rigs = Arc::new(vec![Rig { model: plain, fit: None, near: Vec::new() }, Rig { model, fit, near: Vec::new() }]);
        let l = Layout::of(i, 1);
        let mut state = BodyState::whole(l);
        let g = &l.parts[1].grids[0];
        (0..g.len()).filter(|v| gone(g.cell(*v))).for_each(|v| state.parts[1].gone.set(v, true));
        let fit = rigs[1].fit.as_ref().unwrap();
        let mut w = wounds(l, &state, i, SKIN.into(), &fit.skin, false, Some(&rigs[1]));
        (w.rig, w.shown) = (1, true);
        let client = Client::default();
        {
            let mut s = client.scene();
            s.looks = Some(Looks::read(|_| None));
            s.rigs.insert(i, rigs.clone());
            s.wounds.insert(4, w);
        }
        (client, rigs, i)
    }
    /// The game poses it: `bow` turns the trunk about the waist, in radians.
    fn pose(client: &Client, rig: &Rig, bow: f32) {
        let all = crate::rig::tests::rests(&rig.model).into_iter().map(|(name, id, rest)| {
            let mut now = rest;
            if id == "body2" {
                now.x_rot = bow;
            }
            (name, now, rest)
        });
        client.posed(4, false, "minecraft:zombie#main", &mod_api::FrameModelPoseEdit::new(all.collect()));
    }
    #[test]
    fn wounds_follow_a_resource_packs_model_and_its_eyes_stay() {
        let (client, rigs, _) = packed(|c| c[1] == 0);
        let frame = still(4);
        let mut paper = Paper::default();
        client.layer(&frame, None, &mut paper);
        assert!(paper.quads.is_empty(), "nothing before it is known how the game draws it");
        pose(&client, &rigs[1], 0.0);
        client.layer(&frame, None, &mut paper);
        let has = |p: &Paper, texture: &str| p.quads.iter().filter(|q| q.0 == texture).count();
        // The voxels of the head in the pack's own texture, the hair without its crown, and the
        // one open eye: the lid is shrunk away.
        assert!(has(&paper, "voxel_gore:entity/bone") > 0);
        assert!(has(&paper, SKIN) > 10, "{}", has(&paper, SKIN));
        let (low, high) = paper.span(1);
        assert!((low + 7.0 / 16.0).abs() < 0.04 && high < 0.6 / 16.0, "{low} {high}");
        // It bows, and the head goes ahead and down with it.
        pose(&client, &rigs[1], std::f32::consts::FRAC_PI_2);
        let mut bowed = Paper::default();
        client.layer(&frame, None, &mut bowed);
        assert!(bowed.span(1).0 > 0.4 && bowed.span(2).1 < -0.7, "{:?} {:?}", bowed.span(1), bowed.span(2));
    }
    #[test]
    fn a_face_that_is_gone_takes_its_eyes() {
        let (client, rigs, _) = packed(|c| c[2] < 2);
        pose(&client, &rigs[1], 0.0);
        let s = client.scene();
        let w = &s.wounds[&4];
        assert_eq!(w.hides.len(), 1);
        assert!(w.hides[0].starts_with("cem#"));
        let eyes = w.extras.iter().filter(|e| e.1.polygons.len() == 1).count();
        assert_eq!(eyes, 0);
    }
    #[test]
    fn a_golem_that_lost_an_arm_loses_the_vines_on_it() {
        let i = species_index("minecraft:iron_golem").unwrap();
        let body = SPECIES[i].body;
        let tree = crate::mesh::tests::tree(body, false);
        let own = crate::rig::Model::vanilla(&tree);
        let m = own.packed("minecraft:iron_golem", "optifine/cem", crate::rig::tests::OVERGROWN, &mut |_| None).unwrap();
        let fit = m.fit(body.parts, skin_of(&tree, body).as_ref());
        let rig = Rig { model: m, fit: Some(fit), near: Vec::new() };
        let l = Layout::of(i, 1);
        let lost = |name: &str| {
            let part = body.parts.iter().position(|p| p.name == name).unwrap();
            let mut state = BodyState::whole(l);
            (0..l.parts[part].len()).for_each(|v| state.parts[part].gone.set(v, true));
            wounds(l, &state, i, "x".into(), &rig.fit.as_ref().unwrap().skin, false, Some(&rig))
        };
        let hides = |w: &Wounds| -> Vec<String> {
            let id = |n: &String| rig.model.bones.iter().find(|b| b.name == *n).unwrap().id().to_owned();
            w.hides.iter().map(id).collect()
        };
        // The vine on the trunk's bone goes as well, and the trunk stays the game's.
        let w = lost("left_arm");
        assert_eq!((hides(&w), w.extras.len()), (vec!["left_arm".to_owned(), "arm_vine".to_owned()], 0));
        let w = lost("right_arm");
        assert_eq!(hides(&w), ["right_arm", "far_vine"]);
        // Without its trunk the head keeps its vine, and the arm its own.
        let w = lost("body");
        assert_eq!((hides(&w), w.extras.len()), (vec!["body".to_owned()], 2));
    }
    #[test]
    fn a_creature_may_change_its_model() {
        let (client, rigs, _) = packed(|c| c[1] == 0);
        let drawn = |client: &Client| {
            let s = client.scene();
            (s.live[&4].rig, s.fits(4, &s.wounds[&4]))
        };
        pose(&client, &rigs[1], 0.0);
        assert_eq!(drawn(&client), (1, true));
        // Now the game draws its own: none of the pack's bones may be hidden, or it would draw nothing.
        pose(&client, &rigs[0], 0.0);
        assert_eq!(drawn(&client), (0, false));
        assert_eq!(client.scene().dirty, [Holder::Entity(4)]);
        pose(&client, &rigs[1], 0.0);
        assert_eq!(drawn(&client), (1, true));
    }
    #[test]
    fn a_model_that_is_not_the_one_read_is_left_to_the_game() {
        let (client, rigs, i) = packed(|c| c[1] == 0);
        let odd = vec![("cem#0".to_owned(), mod_api::PartPose::offset(9.0, 9.0, 9.0), mod_api::PartPose::offset(9.0, 9.0, 9.0))];
        client.posed(4, false, "minecraft:zombie#main", &mod_api::FrameModelPoseEdit::new(odd));
        let s = client.scene();
        assert!(s.live[&4].strange && s.live[&4].rig == 0 && !s.fits(4, &s.wounds[&4]));
        assert_eq!(s.dirty, [Holder::Entity(4)]);
        drop((s, rigs));
        assert_eq!(rigs::drawn_by("minecraft:cold_cow#main"), species_index("minecraft:cow"));
        assert_eq!((rigs::drawn_by("minecraft:zombie#main"), rigs::drawn_by("minecraft:zombie#helmet")), (Some(i), None));
    }
    #[test]
    fn blood_goes_with_the_body_and_the_sight_goes_through_it() {
        let (client, rigs, i) = packed(|c| c[1] == 0);
        pose(&client, &rigs[1], std::f32::consts::FRAC_PI_2);
        {
            let mut s = client.scene();
            s.wounds.clear();
            let mut soil = Soil::default();
            let l = Layout::of(i, 1);
            soil.hit(l, 1, [0.0, -4.0, -4.0], 3.0, 0x8A_0303, 0, &mut Rng(3));
            soil.draw_anew(l, |_| false, &[], 0);
            s.soiled.insert(4, (i, soil));
        }
        let mut paper = Paper::default();
        client.layer(&still(4), None, &mut paper);
        assert!(!paper.quads.is_empty() && paper.quads.iter().all(|q| q.0 == "voxel_gore:entity/fluid"));
        // The face of a head that bows looks down: it is the lowest of it.
        assert!(paper.span(1).0 > (12.0 + 3.9) / 16.0, "{:?}", paper.span(1));
        {
            let mut s = client.scene();
            s.xray.on = true;
            s.xray_near.insert(4);
        }
        let mut inside = Paper::default();
        client.layer(&still(4), None, &mut inside);
        assert!(inside.quads.is_empty(), "the clear skin would hide them");
        client.scene().insides_first(&still(4), i, false, &mut inside);
        // Its head hangs ahead of its belt: 1.501 blocks less 12 to 20 texels up, and ahead.
        let (low, high) = inside.span(1);
        assert!(low < 0.1 && (0.7..1.6).contains(&high), "{low} {high}");
        assert!(inside.span(2).1 > 0.7, "{:?}", inside.span(2));
        let of = |p: &Paper, t: &str| p.quads.iter().any(|q| q.0 == t);
        assert!(of(&inside, "voxel_gore:entity/bone") && of(&inside, "voxel_gore:entity/brain"));
        assert!(!of(&inside, "voxel_gore:entity/fluid") && !of(&inside, SKIN));
        client.xray(true);
        let mut bones = Paper::default();
        client.scene().insides_first(&still(4), i, false, &mut bones);
        assert!(of(&bones, "voxel_gore:entity/bone") && !of(&bones, "voxel_gore:entity/brain"));
    }
    /// Writes every kind's boxes to a file, to be looked at: `<kind> <part's role> <8 corners>`, in blocks.
    #[test]
    fn shapes() {
        let Some(file) = std::env::var_os("VOXEL_GORE_SHAPES") else { return };
        let mut out = String::new();
        for s in SPECIES {
            for p in s.body.parts {
                for b in p.boxes {
                    let corner = |i: usize| std::array::from_fn(|a| f64::from(b.min[a]) + if i >> a & 1 == 1 { f64::from(b.size[a]) } else { 0.0 });
                    let at: Vec<String> = (0..8).flat_map(|i| crate::model::model_to_entity(p.rest().apply(corner(i)), s.scale)).map(|v| format!("{v:.3}")).collect();
                    out.push_str(&format!("{} {:?} {}\n", &s.kind[10..], p.role, at.join(" ")));
                }
            }
        }
        std::fs::write(file, out).unwrap();
    }
    /// Writes bodies to a file as quads, to be looked at: where, which texture, what colour.
    #[test]
    fn pictures() {
        let Some(file) = std::env::var_os("VOXEL_GORE_PICTURES") else { return };
        let mut out = String::new();
        for (n, kind) in ["minecraft:zombie", "minecraft:cow"].into_iter().enumerate() {
            let (client, i) = hurt(kind, 1, None);
            let l = Layout::of(i, 1);
            let mut rng = Rng(8);
            {
                let mut s = client.scene();
                let whole = BodyState::whole(l);
                let w = s.wounds.get_mut(&4).unwrap();
                let hit = crate::carve::Hit {
                    wound: crate::damage::Wound::new(Class::Blade),
                    from: [3.0, 6.0, -60.0], dir: [0.0, 0.0, 1.0], ratio: 0.5, seed: 4, lethal: false,
                };
                let limits = crate::carve::Limits { dismember: true, hang_chance: 0.0, max_voxels: 9999 };
                let mut state = whole.clone();
                crate::carve::carve(l, &mut state, &hit, &limits);
                let body = SPECIES[i].body;
                let skin = skin_of(&crate::mesh::tests::tree(body, false), body).unwrap();
                *w = wounds(l, &state, i, "skin".into(), &skin, false, None);
                w.shown = true;
                let mut soil = Soil::default();
                for _ in 0..14 {
                    let from = [rng.signed() * 7.0, 4.0 + rng.signed() * 9.0, -60.0];
                    if let Some((part, at)) = crate::soil::meets(l, &whole, from, [0.0, 0.0, 1.0]) {
                        soil.hit(l, part, at, 1.5 + 2.0 * rng.unit(), 0x8A_0303, 0, &mut rng);
                    }
                }
                let gone: Vec<_> = state.parts.iter().map(|p| Some(&p.gone)).collect();
                soil.draw_anew(l, |_| false, &gone, 0);
                s.soiled.insert(4, (i, soil));
            }
            let mut skin = Paper::default();
            let wounded: Vec<usize> = client.scene().wounds[&4].parts.iter().map(|m| m.part).collect();
            for (k, p) in l.parts.iter().enumerate().filter(|p| !wounded.contains(&p.0)) {
                let mut quads = Vec::new();
                build(l, k, &Bits::full(p.len()), &Bits::new(p.len()), None, &mut quads);
                skin.push();
                place_scaled(&mut skin, &Placed::rigid(p.def.rest()));
                let look = Look { texture: "skin", plain: "skin", tissue: l.tissue, red: false, aged: Aged::default() };
                batches(&mut skin, &ready(&quads), &look);
                skin.pop();
            }
            client.layer(&still(4), None, &mut skin);
            let mut inside = Paper::default();
            client.scene().insides_first(&still(4), i, true, &mut inside);
            for (k, paper) in [(n * 2, &skin), (n * 2 + 1, &inside)] {
                for (sprite, c, tint) in &paper.quads {
                    let at: Vec<String> = c.iter().flatten().map(f32::to_string).collect();
                    out.push_str(&format!("{k} {sprite} {tint:06x} {}\n", at.join(" ")));
                }
            }
        }
        std::fs::write(file, out).unwrap();
    }
    /// A zombie cut in two, as its remains reach a client.
    fn halved() -> Lying {
        let layout = Layout::of(species_index("minecraft:zombie").unwrap(), 1);
        let mut body = BodyState::whole(layout);
        let p = &layout.parts[0];
        (0..p.len()).filter(|&i| p.slice(i) == 6).for_each(|i| body.parts[0].gone.set(i, true));
        let stand = Stand { yaw: 0.0, scale: 1.0, vel: [0.0; 3] };
        let parts = crate::ragdoll::assemble(layout, &body, true);
        let doll = Ragdoll::new(layout, &parts, &stand);
        let quads = |f: &crate::carve::Fragment| {
            let mut out = Vec::new();
            build(layout, f.part.into(), &f.keep, &f.hurt, None, &mut out);
            out
        };
        let all: Vec<Vec<Quad>> = parts.pieces.iter().map(quads).collect();
        Lying {
            mouths: mouths(all.iter().enumerate().map(|(i, q)| (i, q.as_slice()))),
            before: doll.bodies.iter().map(|b| b.pose).collect(),
            meshes: Some(all.iter().map(|q| ready(q)).collect()),
            remains: Remains {
                layout,
                victim: 9,
                skin: None,
                coat: None,
                baby: false,
                hostile: true,
                origin: [10.0, 64.0, 10.0],
                stand,
                parts,
                life: crate::nerve::Life::default(),
                worn: Vec::new(),
            },
            doll,
            worn: Vec::new(),
            drift: Vec::new(),
            held: None,
            phase: Phase::Moving,
            age: 0,
            texture: String::new(),
            sent: Vec::new(),
            owed: 0.0,
            full: 0.0,
            arteries: Vec::new(),
            jelly: Vec::new(),
            soil: None,
            films: Vec::new(),
            inner: None,
            trail: Vec::new(),
            living: false,
            burnt: 0,
            smokes: 0,
            pressure: 0.0,
            shown: true,
        }
    }
    #[test]
    fn an_open_body_that_slides_leaves_marks_along_its_way() {
        let mut l = halved();
        assert!(l.slides(1.0 / 16.0).is_empty(), "it starts where it is");
        let mut marks = Vec::new();
        for _ in 0..20 {
            l.doll.bodies.iter_mut().for_each(|b| b.pose.p[0] += 0.1);
            marks.extend(l.slides(1.0 / 16.0));
        }
        assert!((8..=40).contains(&marks.len()), "{}", marks.len());
        assert!(marks.iter().all(|m| m.1[0] > 0.99 && m.0[0] > 9.0));
        // One flung or picked up leaves none.
        l.doll.bodies.iter_mut().for_each(|b| b.pose.p[0] += 5.0);
        assert!(l.slides(1.0 / 16.0).is_empty());
    }
    #[test]
    fn fire_blackens_and_bleeding_pales() {
        let mut l = halved();
        assert_eq!(l.aged().tint(Paint::Skin), 0xFF_FFFF);
        l.burnt = 255;
        assert_eq!(l.aged().tint(Paint::Skin), 0x30_2622);
        assert_eq!(l.aged().cloth(), 0x38_302C);
        let pale = Aged { burnt: 0.0, pale: 1.0 };
        assert_eq!(pale.tint(Paint::Skin), 0xCC_D4D8);
        // A zombie has little colour to lose.
        (l.burnt, l.full) = (0, 100.0);
        assert_eq!(l.aged(), Aged::default());
    }
    #[test]
    fn a_punch_is_silent_and_torn_flesh_and_bone_are_not() {
        let mut e = Splash {
            x: 0.0, y: 0.0, z: 0.0, dx: 0.0, dy: 0.0, dz: 0.0,
            ratio: 0.1, class: 1, kind: String::new(), hostile: false, victim: 0,
            flesh: 0, bone: 0, brain: 0, guts: 0,
        };
        assert_eq!(heard(Tissue::Flesh, Class::Blunt, &e), [None, None]);
        (e.flesh, e.bone) = (20, 4);
        assert!(heard(Tissue::Flesh, Class::Blade, &e).iter().all(Option::is_some));
        assert!(heard(Tissue::Bone, Class::Blade, &e)[0].is_none());
        assert_eq!(heard(Tissue::Metal, Class::Blade, &e), [None, None]);
    }
    #[test]
    fn a_body_in_two_halves_is_joined_by_its_guts() {
        let l = halved();
        let ends = l.torn().expect("two halves");
        assert!(ends[0].at != ends[1].at && ends.iter().all(|h| h.part == 0 && h.id == 9));
        let whole = {
            let mut l = halved();
            let body = BodyState::whole(l.remains.layout);
            l.remains.parts = crate::ragdoll::assemble(l.remains.layout, &body, true);
            l.mouths.clear();
            l
        };
        assert!(whole.torn().is_none());
    }
    #[test]
    fn a_key_frame_never_makes_a_body_jump() {
        // Drawn half a tick on, a body that a key frame moved by a little is still near where it was.
        let client = Client::default();
        let mut l = halved();
        l.drift = vec![([0.0, 0.5, 0.0], Quat::IDENTITY); l.doll.bodies.len()];
        {
            let mut s = client.scene();
            s.looks = Some(Looks::read(|_| None));
            s.lying.insert(5, l);
        }
        let high = |partial: f32| {
            let mut paper = Paper { at: [10.0, 64.0, 10.0], ..Paper::default() };
            client.remains(5, partial, &mut paper);
            assert!(paper.poses.is_empty());
            f64::from(paper.span(1).1)
        };
        let (start, end) = (high(0.0), high(1.0));
        assert!((start - 2.5).abs() < 0.02, "{start}");
        assert!((end - (2.0 + 0.5 * DRIFTS)).abs() < 0.02, "{end}");
    }
    #[test]
    fn colours() {
        assert_eq!(times(0xFF_8040, 0xFF_FFFF), 0xFF_8040);
        assert_eq!(times(0xFF_FFFF, 0x12_3456), 0x12_3456);
        assert_eq!(rgb(0xFF_0000), [1.0, 0.0, 0.0]);
    }
}
