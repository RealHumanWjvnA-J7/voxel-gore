//! What a creature wears over its body: armour, clothes, wool, saddles, horns, hats, and what it
//! holds. The game draws these over a living creature; a body on the ground wears them too, cut
//! where the body is.
//!
//! The server notes what was worn as it died ([`worn`]). The client bakes the game's own models for
//! it and hands each piece of the body its share ([`Wardrobe::dress`]).
use crate::math::{Pose, Quat, V3, add, mul, sub};
use crate::model::{PartDef, Role, SPECIES, Species};
use crate::voxel::{Bits, Layout, texels};
use mod_api::{
    BlockEntityDrawContext, BlockKey, ClientHost, Compound, EntityRef, EquipmentSlot, Identifier,
    ItemDisplayContext, ItemStack, ModelPart,
    ModelPolygon, ModelVertex, PackType, PartPose, ServerHost, Tag,
};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Worn {
    /// A model layer of the creature's own with this texture and tint.
    Layer { layer: String, texture: String, tint: u32 },
    /// A piece of equipment: which model it is worn on, which of the asset's textures, the asset
    /// (`minecraft:iron`), its dye and whether it glints.
    Gear { layer: String, kind: String, asset: String, dye: Option<u32>, foil: bool },
    /// An item in the right or the left hand, or on the head, as the network has it.
    Item { place: Place, stack: Vec<u8> },
    /// It carries chests.
    Chests,
}
/// The name of no layer: the texture told with it is the creature's own.
pub const COAT: &str = "coat";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Right,
    Left,
    Head,
}

/// `DyeColor.getTextureDiffuseColor`.
const DYES: [u32; 16] = [
    0xF9_FFFE, 0xF9_801D, 0xC7_4EBD, 0x3A_B3DA, 0xFE_D83D, 0x80_C71F, 0xF3_8BAA, 0x47_4F52,
    0x9D_9D97, 0x16_9C9C, 0x89_32B8, 0x3C_44AA, 0x83_5432, 0x5E_7C16, 0xB0_2E26, 0x1D_1D21,
];
fn wool(dye: usize) -> u32 {
    let c = DYES[dye & 15];
    let dim = |s: u32| (((c >> s & 255) as f32 * 0.75) as u32) << s;
    if dye == 0 { 0xE6_E6E6 } else { dim(16) | dim(8) | dim(0) }
}

fn text(data: &Compound, key: &str) -> Option<String> {
    match data.get(&key.into()) {
        Some(Tag::String(s)) => s.to_string().ok(),
        _ => None,
    }
}
fn number(data: &Compound, key: &str) -> i64 {
    match data.get(&key.into()) {
        Some(Tag::Byte(n)) => i64::from(*n),
        Some(Tag::Short(n)) => i64::from(*n),
        Some(Tag::Int(n)) => i64::from(*n),
        _ => 0,
    }
}
/// `minecraft:plains` in `dir` is `dir/plains`; another mod's `mymod:marsh` is `mymod:dir/marsh`.
fn texture_in(dir: &str, id: &str) -> String {
    match id.split_once(':') {
        None => format!("{dir}/{id}"),
        Some(("minecraft", name)) => format!("{dir}/{name}"),
        Some((mod_id, name)) => format!("{mod_id}:{dir}/{name}"),
    }
}

/// The layers a creature of `kind` has by its own saved data.
fn own_layers(kind: &str, data: &Compound) -> Vec<Worn> {
    let mut out = Vec::new();
    let name = kind.strip_prefix("minecraft:").unwrap_or(kind);
    let mut put = |layer: String, texture: String, tint: u32| {
        out.push(Worn::Layer { layer: format!("minecraft:{layer}"), texture, tint });
    };
    let white = 0xFF_FFFF;
    let main = || format!("{name}#main");
    match name {
        "sheep" => {
            let dye = number(data, "Color") as usize;
            if dye != 0 {
                let under = "entity/sheep/sheep_wool_undercoat";
                put("sheep#wool_undercoat".into(), under.into(), wool(dye));
            }
            if number(data, "Sheared") == 0 {
                put("sheep#wool".into(), "entity/sheep/sheep_wool".into(), wool(dye));
            }
        }
        "drowned" => put("drowned#outer".into(), "entity/zombie/drowned_outer_layer".into(), white),
        "frostbite" => {
            put("frostbite#outer".into(), "entity/zombie/frostbite_outer_layer".into(), white);
        }
        "stray" => put("stray#outer".into(), "entity/skeleton/stray_overlay".into(), white),
        "bogged" if number(data, "sheared") == 0 => {
            put("bogged#outer".into(), "entity/skeleton/bogged_overlay".into(), white);
        }
        "wolf" if data.contains_key(&"Owner".into()) => {
            let dye = DYES[number(data, "CollarColor") as usize & 15];
            put(main(), "entity/wolf/wolf_collar".into(), dye);
        }
        "cat" if data.contains_key(&"Owner".into()) => {
            let dye = DYES[number(data, "CollarColor") as usize & 15];
            put("cat#collar".into(), "entity/cat/cat_collar".into(), dye);
        }
        "trader_llama" => {
            let texture = "entity/equipment/llama_body/trader_llama";
            put("llama#decor".into(), texture.into(), white);
        }
        "horse" => {
            let marks = (number(data, "Variant") >> 8 & 255) as usize;
            if let Some(m) = marks.checked_sub(1).and_then(|i| MARKS.get(i)) {
                put(main(), format!("entity/horse/horse_markings_{m}"), white);
            }
        }
        "villager" | "zombie_villager" => {
            if let Some(Tag::Compound(v)) = data.get(&"VillagerData".into()) {
                let id = |key| text(v, key);
                let dir = format!("entity/{name}");
                let from = id("type").unwrap_or_else(|| "plains".into());
                put(main(), texture_in(&format!("{dir}/type"), &from), white);
                let job = id("profession").filter(|p| !p.ends_with(":none") && p != "none");
                if let Some(job) = job {
                    put(main(), texture_in(&format!("{dir}/profession"), &job), white);
                    if !job.ends_with("nitwit") {
                        let level = (number(v, "level").max(1) as usize - 1).min(4);
                        let badge = ["stone", "iron", "gold", "emerald", "diamond"][level];
                        put(main(), format!("{dir}/profession_level/{badge}"), white);
                    }
                }
            }
        }
        _ => {}
    }
    if number(data, "ChestedHorse") != 0 {
        out.push(Worn::Chests);
    }
    out
}
const MARKS: [&str; 4] = ["white", "whitefield", "whitedots", "blackdots"];

/// Everything `e` wears and holds this moment.
pub fn worn(host: &mut dyn ServerHost, e: EntityRef) -> Vec<Worn> {
    let Some(kind) = e.kind(host).map(|k| k.id(host)) else {
        return Vec::new();
    };
    let name = kind.strip_prefix("minecraft:").unwrap_or(&kind).to_owned();
    let mut out = e.nbt(host).map_or(Vec::new(), |data| own_layers(&kind, &data));
    let Some(living) = host.living(e) else {
        return out;
    };
    let mut gear = |host: &dyn ServerHost, stack: &ItemStack, layer: String, of: &str| -> bool {
        let Some(asset) = asset_of(host, stack) else {
            return false;
        };
        let dye = part(stack, "minecraft:dyed_color").and_then(|t| match t {
            Tag::Int(n) => Some(n as u32 & 0xFF_FFFF),
            Tag::Compound(c) => Some(number(&c, "rgb") as u32 & 0xFF_FFFF),
            _ => None,
        });
        let foil = !stack.enchantments().is_empty();
        let layer = format!("minecraft:{layer}");
        out.push(Worn::Gear { layer, kind: of.into(), asset, dye, foil });
        true
    };
    let slots = [
        (EquipmentSlot::Legs, "leggings", "humanoid_leggings"),
        (EquipmentSlot::Feet, "boots", "humanoid"),
        (EquipmentSlot::Chest, "chestplate", "humanoid"),
        (EquipmentSlot::Head, "helmet", "humanoid"),
    ];
    let mut items = Vec::new();
    for (slot, model, of) in slots {
        let Some(stack) = living.equipment(host, slot) else {
            continue;
        };
        let wings = slot == EquipmentSlot::Chest && stack.item().id(host) == "minecraft:elytra";
        if wings {
            gear(host, &stack, "elytra#main".into(), "wings");
        } else if !gear(host, &stack, format!("player#{model}"), of) && slot == EquipmentSlot::Head {
            items.push((Place::Head, stack));
        }
    }
    if let Some(stack) = living.equipment(host, EquipmentSlot::Body) {
        let on = match name.as_str() {
            "horse" => Some(("horse_armor#main", "horse_body")),
            "zombie_horse" | "skeleton_horse" => Some(("undead_horse_armor#main", "horse_body")),
            "llama" | "trader_llama" => Some(("llama#decor", "llama_body")),
            "wolf" => Some(("wolf_armor#main", "wolf_body")),
            _ => None,
        };
        if let Some((layer, of)) = on {
            gear(host, &stack, layer.into(), of);
        }
    }
    if living.equipment(host, EquipmentSlot::Saddle).is_some() {
        out.push(Worn::Layer {
            layer: format!("minecraft:{name}#saddle"),
            texture: format!("entity/equipment/{name}_saddle/saddle"),
            tint: 0xFF_FFFF,
        });
    }
    for (slot, place) in [(EquipmentSlot::MainHand, Place::Right), (EquipmentSlot::OffHand, Place::Left)] {
        items.extend(living.equipment(host, slot).map(|s| (place, s)));
    }
    for (place, stack) in items {
        // A gun's own mod draws it, by a way this one can't take.
        let drawn = !stack.item().id(host).starts_with("tacz:");
        let bytes = stack.to_nbt(host).and_then(|n| Tag::Compound(n).to_network_bytes().ok());
        if let Some(stack) = bytes.filter(|b| drawn && b.len() < 4096) {
            out.push(Worn::Item { place, stack });
        }
    }
    out
}
fn part(stack: &ItemStack, key: &str) -> Option<Tag> {
    stack.components()?.as_nbt().get(&key.into()).cloned()
}
/// The equipment asset a worn stack is drawn by, by its own component or its item's.
fn asset_of(host: &dyn ServerHost, stack: &ItemStack) -> Option<String> {
    let key = "minecraft:equippable";
    let Tag::Compound(c) = part(stack, key).or_else(|| host.item_default_component(stack.item(), key))?
    else {
        return None;
    };
    text(&c, "asset_id")
}

// --- The client -------------------------------------------------------------------------------

/// A share of something worn, in its part's frame.
pub struct Cloth {
    pub part: ModelPart,
    pub texture: String,
    pub tint: u32,
    pub foil: bool,
}
/// What one piece of a body wears.
#[derive(Default)]
pub struct Outfit {
    pub cloths: Vec<Cloth>,
    pub items: Vec<(Place, ItemStack)>,
    pub blocks: Vec<(Fix, BlockKey)>,
}
/// How a block sits on a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    /// A mooshroom's: two on its back, one on its head.
    Back,
    Rump,
    Crown,
    /// A head worn as a hat.
    Skull,
}

/// A quad of a baked model: where it is in the model's frame, in texels, and on its texture.
#[derive(Clone, Copy, Debug)]
struct Face {
    at: [V3; 4],
    uv: [[f32; 2]; 4],
}
/// The faces of a model layer by the part they hang on.
struct Baked {
    parts: Vec<Vec<Face>>,
}
/// A texture of an equipment asset, and its colour undyed.
type Sheet = (String, Option<u32>);
#[derive(Default)]
pub struct Wardrobe {
    baked: HashMap<(usize, String, Take), Arc<Baked>>,
    /// By asset and kind of wearer.
    assets: HashMap<(String, String), Vec<Sheet>>,
}

fn pose_of(p: &PartPose) -> Pose {
    let turn = |axis: V3, by: f32| Quat::axis_angle(axis, f64::from(by));
    let q = turn([0.0, 0.0, 1.0], p.z_rot)
        .then_local(turn([0.0, 1.0, 0.0], p.y_rot))
        .then_local(turn([1.0, 0.0, 0.0], p.x_rot));
    Pose { p: [p.x, p.y, p.z].map(f64::from), q }
}

/// Walks a baked tree: `each` gets every box, the names of the parts it is under, and its faces.
fn boxes(tree: &ModelPart, names: &mut Vec<String>, at: Pose, each: &mut impl FnMut(&[String], &[Face])) {
    for faces in tree.polygons.chunks(6) {
        let faces: Vec<Face> = faces
            .iter()
            .map(|f| Face {
                at: f.vertices.map(|v| at.apply(v.pos.map(f64::from))),
                uv: f.vertices.map(|v| [v.u, v.v]),
            })
            .collect();
        each(names, &faces);
    }
    for (name, child) in tree.children() {
        let p = pose_of(&child.initial_pose());
        names.push(name.to_owned());
        let here = Pose { p: at.apply(p.p), q: at.q.then_local(p.q) };
        boxes(child, names, here, each);
        names.pop();
    }
}

/// The part something hangs on: the one it is under by name, or else the nearest.
fn wearer(defs: &[PartDef], names: &[String], middle: V3) -> usize {
    let named = names.iter().rev().find_map(|n| defs.iter().position(|d| d.name == n));
    let alike = || {
        names.iter().rev().find_map(|n| {
            let role = match n.as_str() {
                n if n.contains("head") || n.contains("hat") => Role::Head,
                n if n.contains("body") || n.contains("wing") => Role::Torso,
                _ => return None,
            };
            defs.iter().position(|d| d.role == role)
        })
    };
    let near = || {
        let off = |d: &PartDef| {
            let b = &d.boxes[0];
            let c = std::array::from_fn(|a| f64::from(b.min[a]) + f64::from(b.size[a]) * 0.5);
            crate::math::len(sub(d.rest().apply(c), middle))
        };
        (0..defs.len()).min_by(|a, b| off(&defs[*a]).total_cmp(&off(&defs[*b])))
    };
    named.or_else(alike).or_else(near).unwrap_or(0)
}
fn middle(faces: &[Face]) -> V3 {
    let n = faces.len() as f64 * 4.0;
    let sum = faces.iter().flat_map(|f| f.at).fold([0.0; 3], add);
    mul(sum, 1.0 / n.max(1.0))
}

/// Which of a baked model's boxes are wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Take {
    All,
    /// What the body itself hasn't got a box for, such as horns and hats.
    Extras,
    /// Of these all but the hat, and the hat alone.
    Bare,
    Hat,
    /// The chests a donkey may carry.
    Chests,
}
/// Takes `tree` apart by the parts of `species`' body.
fn take_apart(species: &Species, tree: &ModelPart, take: Take) -> Baked {
    let defs = species.body.parts;
    let mut all: Vec<(usize, Vec<String>, Vec<Face>)> = Vec::new();
    boxes(tree, &mut Vec::new(), Pose { p: [0.0; 3], q: Quat::IDENTITY }, &mut |names, faces| {
        let faces = faces.to_vec();
        all.push((wearer(defs, names, middle(&faces)), names.to_vec(), faces));
    });
    if take == Take::Chests {
        all.retain(|(_, names, _)| names.iter().any(|n| n.contains("chest")));
    }
    if matches!(take, Take::Extras | Take::Bare | Take::Hat) {
        let hidden = |names: &[String]| {
            let word = |w: &str| names.iter().any(|n| n.contains(w));
            // Drawn only when worn, or not at all by the creature as it is.
            word("saddle") || word("bridle") || word("rein") || word("cloak") || word("cape")
                || word("chest") || names.first().is_some_and(|n| n == "arms") && defs.iter().all(|d| d.name != "arms")
        };
        all.retain(|(_, names, _)| !hidden(names));
        // The model's own box for each of the body's.
        for (i, def) in defs.iter().enumerate() {
            for b in def.boxes {
                let rest = def.rest();
                let half = b.size.map(|s| f64::from(s) * 0.5);
                let centre: V3 = std::array::from_fn(|a| f64::from(b.min[a]) + half[a]);
                if species.loose {
                    // Whatever lies within it is part of what it stands for.
                    all.retain(|(w, _, f)| {
                        let out = |p: V3| (0..3).any(|a| (p[a] - centre[a]).abs() > half[a] + 0.4);
                        *w != i || f.iter().flat_map(|f| f.at).any(|p| out(rest.unapply(p)))
                    });
                    continue;
                }
                let off = |(w, _, f): &(usize, Vec<String>, Vec<Face>)| {
                    if *w != i {
                        return f64::INFINITY;
                    }
                    let mut most: f64 = 0.0;
                    for a in 0..3 {
                        let on = f.iter().flat_map(|f| f.at).map(|p| rest.unapply(p)[a] - centre[a]);
                        let far = on.map(f64::abs).fold(0.0, f64::max);
                        most = most.max((far - half[a]).abs());
                    }
                    most
                };
                let own = (0..all.len()).min_by(|a, b| off(&all[*a]).total_cmp(&off(&all[*b])));
                if let Some(own) = own.filter(|o| off(&all[*o]) < 1.1) {
                    all.remove(own);
                }
            }
        }
    }
    if matches!(take, Take::Bare | Take::Hat) && hatted(species.kind) {
        let hat = |names: &[String]| names.iter().any(|n| n.starts_with("hat"));
        all.retain(|(_, names, _)| hat(names) == (take == Take::Hat));
    } else if take == Take::Hat {
        all.clear();
    }
    let mut parts = vec![Vec::new(); defs.len()];
    for (i, _, faces) in all {
        let rest = defs[i].rest();
        parts[i].extend(faces.into_iter().map(|f| Face { at: f.at.map(|p| rest.unapply(p)), ..f }));
    }
    Baked { parts }
}

/// Where a piece of a part ends, in the part's frame: past its own sides nothing is cut.
#[derive(Clone, Copy, Debug)]
pub struct Ends {
    lo: V3,
    hi: V3,
}
/// The ends of the piece of part `part` that `keep` is.
pub fn ends(layout: &Layout, part: usize, keep: impl Iterator<Item = usize>) -> Ends {
    let p = &layout.parts[part];
    let span = |all: &mut dyn Iterator<Item = usize>| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for i in all {
            let c = p.centre(i, layout.vs);
            for a in 0..3 {
                (lo[a], hi[a]) = (lo[a].min(c[a]), hi[a].max(c[a]));
            }
        }
        (lo, hi)
    };
    let (all, has) = (span(&mut (0..p.len())), span(&mut { keep }));
    let half = texels(layout.vs) * 0.5;
    Ends {
        lo: std::array::from_fn(|a| if has.0[a] > all.0[a] + 0.9 { has.0[a] - half } else { f64::NEG_INFINITY }),
        hi: std::array::from_fn(|a| if has.1[a] < all.1[a] - 0.9 { has.1[a] + half } else { f64::INFINITY }),
    }
}
/// What something is worn on: a piece of part `part`, the voxels it has, and where it ends.
pub struct Wearer<'a> {
    pub layout: &'a Layout,
    pub part: usize,
    pub keep: std::borrow::Cow<'a, Bits>,
    pub ends: Ends,
}
impl<'a> Wearer<'a> {
    pub fn new(layout: &'a Layout, part: usize, keep: std::borrow::Cow<'a, Bits>) -> Self {
        let ends = ends(layout, part, keep.ones());
        Self { layout, part, keep, ends }
    }
    /// What the wounds `gone` left of a living body's part.
    pub fn left(layout: &'a Layout, part: usize, gone: &Bits) -> Self {
        let mut keep = Bits::new(layout.parts[part].len());
        (0..layout.parts[part].len()).filter(|i| !gone.get(*i)).for_each(|i| keep.set(i, true));
        Self::new(layout, part, std::borrow::Cow::Owned(keep))
    }
    /// How much of the part is missing, in voxels of a texel.
    pub fn missing(&self) -> f64 {
        (self.layout.parts[self.part].len() - self.keep.count()) as f64 / self.layout.fineness()
    }
    /// Whether the body still is under `at`, on its surface or off it.
    fn under(&self, at: V3) -> bool {
        let p = &self.layout.parts[self.part];
        let off = |g: &crate::voxel::Grid| -> f64 {
            (0..3)
                .map(|a| {
                    let (lo, long) = (f64::from(g.def.min[a]), f64::from(g.def.size[a]));
                    (lo - at[a]).max(at[a] - lo - long).max(0.0).powi(2)
                })
                .sum()
        };
        let Some(g) = p.grids.iter().min_by(|a, b| off(a).total_cmp(&off(b))) else { return true };
        let cell = std::array::from_fn(|a| {
            let along = (at[a] - f64::from(g.def.min[a])) / texels(self.layout.vs);
            (along.max(0.0) as usize).min(g.n[a] - 1)
        });
        self.keep.get(g.index(cell))
    }
    /// What the wounds left of `faces`. Cloth rips about a wound, in rags; metal has the wound's own
    /// hole. What lies over whole skin stays as it is.
    fn tear(&self, faces: &[Face], soft: bool) -> Vec<Face> {
        if self.keep.count() == self.layout.parts[self.part].len() {
            return faces.to_vec();
        }
        let mut out = Vec::with_capacity(faces.len());
        for f in faces {
            self.tear_face(f, soft, &mut out);
        }
        out
    }
    fn tear_face(&self, f: &Face, soft: bool, out: &mut Vec<Face>) {
        let (across, down) = (sub(f.at[3], f.at[0]), sub(f.at[1], f.at[0]));
        let cells = |v: V3| (crate::math::len(v).round() as usize).clamp(1, 32);
        let (nu, nv) = (cells(across), cells(down));
        let on = |u: f64, v: f64| add(f.at[0], add(mul(across, u / nu as f64), mul(down, v / nv as f64)));
        let stays = |u: usize, v: usize| {
            let mid = on(u as f64 + 0.5, v as f64 + 0.5);
            if !self.under(mid) {
                return false;
            }
            if !soft {
                return true;
            }
            // How far it is ripped differs from thread to thread.
            let far = 0.4 + 1.7 * ragged(mid, self.part);
            let ways = [(far, 0.0), (-far, 0.0), (0.0, far), (0.0, -far)];
            let near = |(x, y): (f64, f64)| {
                let (x, y) = (x * nu as f64 / crate::math::len(across).max(0.1), y * nv as f64 / crate::math::len(down).max(0.1));
                on((u as f64 + 0.5 + x).clamp(0.0, nu as f64), (v as f64 + 0.5 + y).clamp(0.0, nv as f64))
            };
            ways.into_iter().all(|w| self.under(near(w)))
        };
        // The runs of cells that stay, a row at a time; rows alike are one.
        let mut open: Vec<(usize, usize, usize)> = Vec::new();
        let mut done: Vec<[usize; 4]> = Vec::new();
        for v in 0..=nv {
            let mut runs: Vec<(usize, usize)> = Vec::new();
            for u in (0..nu).filter(|u| v < nv && stays(*u, v)) {
                match runs.last_mut().filter(|r| r.1 == u) {
                    Some(r) => r.1 += 1,
                    None => runs.push((u, u + 1)),
                }
            }
            open.retain(|&(a, b, from)| {
                let goes_on = runs.contains(&(a, b));
                if !goes_on {
                    done.push([a, from, b, v]);
                }
                goes_on
            });
            for (a, b) in runs {
                if !open.iter().any(|o| (o.0, o.1) == (a, b)) {
                    open.push((a, b, v));
                }
            }
        }
        if done == [[0, 0, nu, nv]] {
            out.push(*f);
            return;
        }
        let uv = |u: f64, v: f64| -> [f32; 2] {
            let (u, v) = ((u / nu as f64) as f32, (v / nv as f64) as f32);
            std::array::from_fn(|k| f.uv[0][k] + (f.uv[3][k] - f.uv[0][k]) * u + (f.uv[1][k] - f.uv[0][k]) * v)
        };
        for [u0, v0, u1, v1] in done {
            let c = [(u0, v0), (u0, v1), (u1, v1), (u1, v0)].map(|(u, v)| (u as f64, v as f64));
            out.push(Face { at: c.map(|(u, v)| on(u, v)), uv: c.map(|(u, v)| uv(u, v)) });
        }
    }
    fn cloth(&self, faces: &[Face], soft: bool) -> Option<ModelPart> {
        model(&self.tear(faces, soft), &self.ends)
    }
}
/// 0 to 1, always the same for one place on a part.
fn ragged(at: V3, part: usize) -> f64 {
    let n = at.iter().fold(part as u64 + 7, |n, v| {
        (n ^ (v * 2.0).round() as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(23)
    });
    (n >> 11) as f64 / (1_u64 << 53) as f64
}
/// Whether what is worn is cloth, leather or wool, and not metal.
fn soft(asset: &str) -> bool {
    ["leather", "wool", "carpet", "turtle", "cloth"].iter().any(|w| asset.contains(w))
}

/// Which of what is worn is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    All,
    /// All but what is on the head and comes off it.
    Bare,
    /// Only that.
    Hat,
}
/// Kinds whose own model wears a hat.
pub fn hatted(kind: &str) -> bool {
    matches!(kind.trim_start_matches("minecraft:"), "villager" | "zombie_villager" | "witch")
}

/// Cuts `f` off at the ends, and gives what is left as quads.
fn cut(f: &Face, ends: &Ends, out: &mut Vec<ModelPolygon>) {
    let mut poly: Vec<(V3, [f32; 2])> = f.at.into_iter().zip(f.uv).collect();
    for a in 0..3 {
        for (end, side) in [(ends.lo[a], 1.0), (ends.hi[a], -1.0)] {
            if !end.is_finite() || poly.is_empty() {
                continue;
            }
            let over = |p: &V3| (p[a] - end) * side;
            let mut left = Vec::with_capacity(6);
            for i in 0..poly.len() {
                let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
                let (x, y) = (over(&p.0), over(&q.0));
                if x >= 0.0 {
                    left.push(p);
                }
                if (x >= 0.0) != (y >= 0.0) {
                    let t = x / (x - y);
                    let uv = std::array::from_fn(|k| p.1[k] + (q.1[k] - p.1[k]) * t as f32);
                    left.push((add(p.0, mul(sub(q.0, p.0), t)), uv));
                }
            }
            poly = left;
        }
    }
    if poly.len() < 3 {
        return;
    }
    let n = crate::math::cross(sub(poly[1].0, poly[0].0), sub(poly[2].0, poly[1].0));
    let n = crate::math::norm_or(n, [0.0, 1.0, 0.0]).map(|v| v as f32);
    let corner = |i: usize| {
        let (p, uv) = poly[i.min(poly.len() - 1)];
        ModelVertex::new(p.map(|v| v as f32), uv[0], uv[1])
    };
    let mut i = 1;
    while i + 1 < poly.len() {
        out.push(ModelPolygon::new([corner(0), corner(i), corner(i + 1), corner(i + 2)], n));
        i += 2;
    }
}
fn model(faces: &[Face], ends: &Ends) -> Option<ModelPart> {
    let mut quads = Vec::with_capacity(faces.len());
    faces.iter().for_each(|f| cut(f, ends, &mut quads));
    (!quads.is_empty()).then(|| ModelPart::new(quads, Vec::new(), PartPose::ZERO))
}

/// Some faces in a part's frame, cut off where the part ends.
pub fn trimmed(sides: impl Iterator<Item = ([V3; 4], [[f32; 2]; 4])>, ends: &Ends) -> Option<ModelPart> {
    let faces: Vec<Face> = sides.map(|(at, uv)| Face { at, uv }).collect();
    model(&faces, ends)
}

/// A face to dress: its corners and where they are on the texture.
pub type Side = ([V3; 4], [[f32; 2]; 4]);
impl Which {
    fn takes(self, hat: bool) -> bool {
        self == Self::All || (self == Self::Hat) == hat
    }
}

impl Outfit {
    pub fn is_empty(&self) -> bool {
        self.cloths.is_empty() && self.items.is_empty() && self.blocks.is_empty()
    }
    /// The box around it, in the frame of the head `def` it is on.
    pub fn span(&self, def: &PartDef) -> (V3, V3) {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let mut take = |p: V3| (0..3).for_each(|a| (lo[a], hi[a]) = (lo[a].min(p[a]), hi[a].max(p[a])));
        for v in self.cloths.iter().flat_map(|c| &c.part.polygons).flat_map(|p| &p.vertices) {
            take(v.pos.map(f64::from));
        }
        if !self.items.is_empty() || !self.blocks.is_empty() {
            let b = &def.boxes[0];
            take(b.min.map(f64::from));
            take(std::array::from_fn(|a| f64::from(b.min[a]) + f64::from(b.size[a])));
        }
        (lo, hi)
    }
    /// Draws it under the pose of its part's own frame, in blocks. `tint` goes over the clothes.
    pub fn draw(&self, def: &PartDef, seed: i32, tint: u32, draw: &mut dyn BlockEntityDrawContext) {
        for c in &self.cloths {
            draw.set_glint(c.foil);
            draw.model_part(&c.part, &c.texture, crate::client::times(c.tint, tint));
            draw.set_glint(false);
        }
        let turn = |draw: &mut dyn BlockEntityDrawContext, axis: [f32; 3], by: f32| {
            draw.rotate_about(axis, by, [0.0; 3]);
        };
        const X: [f32; 3] = [1.0, 0.0, 0.0];
        const Y: [f32; 3] = [0.0, 1.0, 0.0];
        for (place, stack) in &self.items {
            draw.push();
            let how = match place {
                // `CustomHeadLayer`.
                Place::Head => {
                    draw.translate([0.0, -0.25, 0.0]);
                    turn(draw, Y, 180.0);
                    draw.scale([0.625, -0.625, -0.625]);
                    ItemDisplayContext::Head
                }
                // `ItemInHandLayer`.
                hand => {
                    let left = *hand == Place::Left;
                    turn(draw, X, -90.0);
                    turn(draw, Y, 180.0);
                    draw.translate([if left { -0.0625 } else { 0.0625 }, 0.125, -0.625]);
                    if left {
                        ItemDisplayContext::ThirdPersonLeftHand
                    } else {
                        ItemDisplayContext::ThirdPersonRightHand
                    }
                }
            };
            draw.item(stack, how, None, seed);
            draw.pop();
        }
        for (fix, block) in &self.blocks {
            draw.push();
            match fix {
                // `MushroomCowMushroomLayer`, whose trunk mushrooms stand in the model's frame.
                Fix::Back | Fix::Rump => {
                    let rest = def.rest();
                    let back = rest.q.conj();
                    crate::client::place(draw, mul(back.rotate(rest.p), -1.0 / 16.0), back);
                    draw.translate([0.2, -0.35, 0.5]);
                    if *fix == Fix::Rump {
                        turn(draw, Y, 42.0);
                        draw.translate([0.1, 0.0, -0.6]);
                    }
                    turn(draw, Y, -48.0);
                    draw.scale([-1.0, -1.0, 1.0]);
                    draw.translate([-0.5; 3]);
                }
                Fix::Crown => {
                    draw.translate([0.0, -0.7, -0.2]);
                    turn(draw, Y, -78.0);
                    draw.scale([-1.0, -1.0, 1.0]);
                    draw.translate([-0.5; 3]);
                }
                Fix::Skull => {
                    draw.scale([1.1875, -1.1875, -1.1875]);
                    draw.translate([-0.5, 0.0, -0.5]);
                }
            }
            draw.block(*block, &[]);
            draw.pop();
        }
    }
}

impl Wardrobe {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    fn baked(&mut self, host: &dyn ClientHost, species: usize, layer: &str, take: Take) -> Option<Arc<Baked>> {
        let key = (species, layer.to_owned(), take);
        // What can't be had now isn't given up: the next body asks again.
        if let Some(b) = self.baked.get(&key) {
            return Some(b.clone());
        }
        let b = Arc::new(take_apart(&SPECIES[species], &host.bake_layer(layer)?, take));
        self.baked.insert(key, b.clone());
        Some(b)
    }
    /// The horns, hats and outer clothes the creature's own model has over its body's boxes.
    pub fn extras(&mut self, host: &dyn ClientHost, species: usize, layer: &str, on: &Wearer, bare: bool) -> Option<ModelPart> {
        let baked = self.baked(host, species, layer, if bare { Take::Bare } else { Take::Extras })?;
        on.cloth(baked.parts.get(on.part)?, true)
    }
    /// An equipment asset's textures for one kind of wearer, and the colour each has undyed: none
    /// for one that no dye changes, 0 for one that shows only when dyed.
    fn textures(&mut self, host: &dyn ClientHost, asset: &str, kind: &str) -> &[Sheet] {
        let key = (asset.to_owned(), kind.to_owned());
        if !self.assets.contains_key(&key) {
            let (space, name) = asset.split_once(':').unwrap_or(("minecraft", asset));
            let file = Identifier::parse(&format!("{space}:equipment/{name}.json")).ok();
            let bytes = file.and_then(|id| host.resource(PackType::ClientResources, &id));
            let Some(bytes) = bytes else { return &[] };
            self.assets.insert(key.clone(), layers_in(&bytes, asset, kind));
        }
        &self.assets[&key]
    }

    /// Shares what was worn out among a body's pieces. `skin` gives the quads of a piece's own
    /// skin, for what is only painted over it. `own` is for the game's own model.
    #[allow(clippy::too_many_arguments)]
    pub fn dress(
        &mut self,
        host: &dyn ClientHost,
        species: usize,
        main: &str,
        texture: &str,
        worn: &[Worn],
        pieces: &[Wearer],
        skin: impl Fn(usize) -> Vec<Side>,
        own: bool,
        which: Which,
    ) -> Vec<Outfit> {
        let s = &SPECIES[species];
        let mut out: Vec<Outfit> = pieces.iter().map(|_| Outfit::default()).collect();
        let mut share = |baked: &Baked, texture: &str, tint: u32, foil: bool, soft: bool| {
            for (o, on) in out.iter_mut().zip(pieces) {
                if let Some(part) = on.cloth(&baked.parts[on.part], soft) {
                    o.cloths.push(Cloth { part, texture: texture.to_owned(), tint, foil });
                }
            }
        };
        // A resource pack's model has trimmings of its own.
        let take = match which {
            Which::All => Take::Extras,
            Which::Bare => Take::Bare,
            Which::Hat => Take::Hat,
        };
        let extras = if own { self.baked(host, species, main, take) } else { None };
        if let Some(b) = &extras {
            share(b, texture, 0xFF_FFFF, false, true);
        }
        let mut painted = Vec::new();
        for w in worn {
            match w {
                // Painted over the body itself, and what its own model has over it.
                Worn::Layer { layer, texture, tint } if layer == s.layer => {
                    if let Some(b) = &extras {
                        share(b, texture, *tint, false, true);
                    }
                    painted.push((texture, *tint));
                }
                Worn::Layer { layer, texture, tint } if which != Which::Hat => {
                    if let Some(b) = self.baked(host, species, layer, Take::All) {
                        share(&b, texture, *tint, false, true);
                    }
                }
                Worn::Gear { layer, kind, asset, dye, foil } if which.takes(layer.ends_with("#helmet")) => {
                    let Some(b) = self.baked(host, species, layer, Take::All) else {
                        continue;
                    };
                    for (texture, undyed) in self.textures(host, asset, kind) {
                        let tint = match undyed {
                            None => 0xFF_FFFF,
                            Some(0) if dye.is_none() => continue,
                            Some(c) => dye.unwrap_or(*c) & 0xFF_FFFF,
                        };
                        share(&b, texture, tint, *foil, soft(asset));
                    }
                }
                Worn::Chests if which != Which::Hat => {
                    if let Some(b) = self.baked(host, species, main, Take::Chests) {
                        share(&b, texture, 0xFF_FFFF, false, false);
                    }
                }
                _ => {}
            }
        }
        for (i, o) in out.iter_mut().enumerate().filter(|_| which != Which::Hat && !painted.is_empty()) {
            let faces: Vec<Face> = skin(i).into_iter().map(|(at, uv)| Face { at, uv }).collect();
            // Under everything else that is worn.
            for (texture, tint) in painted.iter().rev() {
                if let Some(part) = pieces[i].cloth(&faces, true) {
                    let cloth = Cloth { part, texture: (*texture).clone(), tint: *tint, foil: false };
                    o.cloths.insert(0, cloth);
                }
            }
        }
        for w in worn {
            let Worn::Item { place, stack } = w else { continue };
            if !which.takes(*place == Place::Head) {
                continue;
            }
            let Some((Tag::Compound(nbt), _)) = Tag::from_network_bytes(stack, None).ok() else {
                continue;
            };
            let holder = pieces.iter().position(|Wearer { part, ends, .. }| match (place, s.body.parts[*part].role) {
                // The end of the arm, where the hand is.
                (Place::Right, Role::Arm(true)) | (Place::Left, Role::Arm(false)) => ends.hi[1].is_infinite(),
                (Place::Head, Role::Head) => ends.lo[1].is_infinite(),
                _ => false,
            });
            let Some((i, stack)) = holder.zip(ItemStack::from_nbt(host, &nbt)) else {
                continue;
            };
            let id = stack.item().id(host);
            let skull = *place == Place::Head && (id.ends_with("_head") || id.ends_with("_skull"));
            match host.block_key(&id).filter(|_| skull) {
                Some(block) => out[i].blocks.push((Fix::Skull, block)),
                None => out[i].items.push((*place, stack)),
            }
        }
        if s.kind == "minecraft:mooshroom" && which != Which::Hat {
            let kind = if texture.contains("brown") { "brown" } else { "red" };
            let block = host.block_key(&format!("minecraft:{kind}_mushroom"));
            for (o, Wearer { part, ends, .. }) in out.iter_mut().zip(pieces) {
                let role = s.body.parts[*part].role;
                let fixes: &[Fix] = match role {
                    // The trunk lies: its front is up in its own frame.
                    Role::Torso if ends.hi[1].is_infinite() => &[Fix::Back, Fix::Rump],
                    Role::Head => &[Fix::Crown],
                    _ => &[],
                };
                o.blocks.extend(fixes.iter().zip(block.iter().cycle()).map(|(f, b)| (*f, *b)));
            }
        }
        out
    }
}

/// Reads an equipment asset's file: `{"layers": {"humanoid": [{"texture": .., "dyeable": ..}]}}`.
fn layers_in(bytes: &[u8], asset: &str, kind: &str) -> Vec<Sheet> {
    let Some(file) = std::str::from_utf8(bytes).ok().and_then(json::parse) else {
        return Vec::new();
    };
    let layers = file.get("layers").and_then(|l| l.get(kind));
    let Some(json::Value::List(layers)) = layers else {
        return Vec::new();
    };
    let dir = format!("entity/equipment/{kind}");
    layers
        .iter()
        .map(|l| {
            let texture = match l.get("texture") {
                Some(json::Value::Text(t)) => t,
                _ => asset,
            };
            let undyed = l.get("dyeable").map(|d| match d.get("color_when_undyed") {
                Some(json::Value::Number(n)) => *n as i64 as u32 | 0xFF00_0000,
                _ => 0,
            });
            (texture_in(&dir, texture), undyed)
        })
        .collect()
}
/// As much of JSON as an equipment file needs.
pub mod json {
    #[derive(Clone, Debug, PartialEq)]
    pub enum Value {
        Null,
        Bool(bool),
        Number(f64),
        Text(String),
        List(Vec<Value>),
        Map(Vec<(String, Value)>),
    }
    impl Value {
        pub fn get(&self, key: &str) -> Option<&Value> {
            match self {
                Self::Map(m) => m.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
                _ => None,
            }
        }
    }
    pub fn parse(text: &str) -> Option<Value> {
        let mut rest = text;
        value(&mut rest, 0)
    }
    /// Skips blanks and remarks, which packs leave in their files and the game doesn't mind.
    fn skip(s: &mut &str) {
        loop {
            *s = s.trim_start();
            if s.starts_with('#') || s.starts_with("//") {
                *s = s.find('\n').map_or("", |i| &s[i..]);
            } else if s.starts_with("/*") {
                *s = s.find("*/").map_or("", |i| &s[i + 2..]);
            } else {
                return;
            }
        }
    }
    fn eat(s: &mut &str, c: char) -> bool {
        skip(s);
        let rest = s.strip_prefix(c);
        *s = rest.unwrap_or(s);
        rest.is_some()
    }
    fn value(s: &mut &str, depth: u8) -> Option<Value> {
        if depth > 96 {
            return None;
        }
        if eat(s, '{') {
            let mut map = Vec::new();
            while !eat(s, '}') {
                let Value::Text(key) = value(s, depth + 1)? else {
                    return None;
                };
                (eat(s, ':') || eat(s, '=')).then_some(())?;
                map.push((key, value(s, depth + 1)?));
                let _ = eat(s, ',') || eat(s, ';');
            }
            return Some(Value::Map(map));
        }
        if eat(s, '[') {
            let mut list = Vec::new();
            while !eat(s, ']') {
                list.push(value(s, depth + 1)?);
                let _ = eat(s, ',') || eat(s, ';');
            }
            return Some(Value::List(list));
        }
        let quote = if eat(s, '"') { Some('"') } else { eat(s, '\'').then_some('\'') };
        if let Some(quote) = quote {
            let mut out = String::new();
            let mut chars = s.char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    c if c == quote => {
                        *s = &s[i + 1..];
                        return Some(Value::Text(out));
                    }
                    // Names of files have none that matter.
                    '\\' => out.extend(chars.next().map(|c| c.1)),
                    c => out.push(c),
                }
            }
            return None;
        }
        let ends = |c: char| c.is_whitespace() || ",:;={}[]\"'#/".contains(c);
        let (word, rest) = s.split_at(s.find(ends).unwrap_or(s.len()));
        *s = rest;
        match word {
            "" => None,
            "null" => Some(Value::Null),
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            n => Some(n.parse().map_or_else(|_| Value::Text(n.to_owned()), Value::Number)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::len;
    use crate::model::species_index;
    use mod_api::{CubeDeformation, CubeListBuilder, LayerDefinition, MeshDefinition};

    fn species(kind: &str) -> usize {
        species_index(kind).unwrap()
    }
    /// The species' own model with a hat on its head, or armour alone, by the API's mesh builder.
    fn baked(kind: usize, own: bool, over: f32) -> ModelPart {
        let mut mesh = MeshDefinition::new();
        let root = mesh.root();
        for def in SPECIES[kind].body.parts {
            let [x, y, z] = def.pivot;
            let pose = PartPose::offset_and_rotation(x, y, z, def.x_rot, def.yz_rot[0], def.yz_rot[1]);
            let cubes = || {
                let cubes = CubeListBuilder::create().tex_offs(0, 0);
                let size = |s: [u8; 3]| s.map(f32::from);
                def.boxes.iter().fold(cubes, |c, b| {
                    c.add_box_with(b.min, size(b.size), CubeDeformation::new(if own { 0.0 } else { over }))
                })
            };
            let part = mesh.add_or_replace_child(root, def.name, cubes(), pose);
            if own && def.role == Role::Head {
                let hat = CubeListBuilder::create().tex_offs(32, 0).add_box_with(
                    def.boxes[0].min,
                    def.boxes[0].size.map(f32::from),
                    CubeDeformation::new(over),
                );
                let brim = CubeListBuilder::create().tex_offs(0, 40).add_box([-8.0, -8.0, -6.0], [16.0, 16.0, 1.0]);
                let hat = mesh.add_or_replace_child(part, "hat", hat, PartPose::ZERO);
                let tilt = PartPose::rotation(-std::f32::consts::FRAC_PI_2, 0.0, 0.0);
                mesh.add_or_replace_child(hat, "hat_rim", brim, tilt);
            }
        }
        LayerDefinition::create(mesh, 64, 64).bake_root()
    }
    const WHOLE: Ends = Ends { lo: [f64::NEG_INFINITY; 3], hi: [f64::INFINITY; 3] };
    fn span(p: &ModelPart, a: usize) -> (f32, f32) {
        let on = || p.polygons.iter().flat_map(|q| q.vertices.iter().map(move |v| v.pos[a]));
        (on().fold(f32::MAX, f32::min), on().fold(f32::MIN, f32::max))
    }

    #[test]
    fn a_hat_is_kept_and_the_body_is_not_drawn_twice() {
        for kind in ["minecraft:villager", "minecraft:zombie", "minecraft:pillager"] {
            let s = species(kind);
            let parts = take_apart(&SPECIES[s], &baked(s, true, 0.5), Take::Extras).parts;
            let head = SPECIES[s].body.parts.iter().position(|p| p.role == Role::Head).unwrap();
            assert_eq!(parts[head].len(), 12, "{kind}: the hat and its brim");
            let others = parts.iter().enumerate().filter(|(i, _)| *i != head);
            assert!(others.clone().all(|(_, f)| f.is_empty()), "{kind}");
            // The brim lies flat about the head, eight texels out.
            let (lo, hi) = span(&model(&parts[head], &WHOLE).unwrap(), 2);
            assert_eq!((lo, hi), (-8.0, 8.0), "{kind}");
        }
    }
    #[test]
    fn cloth_rips_about_a_wound_and_metal_has_its_hole() {
        let s = species("minecraft:zombie");
        let all = take_apart(&SPECIES[s], &baked(s, false, 1.0), Take::All);
        let layout = Layout::of(s, 1);
        let trunk = SPECIES[s].body.parts.iter().position(|p| p.role == Role::Torso).unwrap();
        let p = &layout.parts[trunk];
        let area = |m: &ModelPart| -> f64 {
            let side = |q: &ModelPolygon, i: usize, k: usize| sub(q.vertices[i].pos.map(f64::from), q.vertices[k].pos.map(f64::from));
            m.polygons.iter().map(|q| len(crate::math::cross(side(q, 1, 0), side(q, 2, 1)))).sum()
        };
        let whole = Wearer::left(layout, trunk, &Bits::new(p.len()));
        assert_eq!(whole.missing(), 0.0);
        let uncut = whole.cloth(&all.parts[trunk], true).unwrap();
        assert_eq!(uncut.polygons.len(), 6, "nothing is ripped yet");
        // A hole of four by four texels in the chest.
        let mut gone = Bits::new(p.len());
        for i in 0..p.len() {
            let c = p.centre(i, 1);
            gone.set(i, c[0].abs() < 2.0 && (3.0..7.0).contains(&c[1]) && c[2] < 0.0);
        }
        let hurt = Wearer::left(layout, trunk, &gone);
        let metal = hurt.cloth(&all.parts[trunk], false).unwrap();
        let cloth = hurt.cloth(&all.parts[trunk], true).unwrap();
        let (holed, ripped) = (area(&uncut) - area(&metal), area(&uncut) - area(&cloth));
        assert!((14.0..26.0).contains(&holed), "{holed}");
        assert!(ripped > holed + 6.0 && ripped < holed * 4.0, "{ripped} of {holed}");
        assert!(metal.polygons.len() < 20 && cloth.polygons.len() < 60, "{} {}", metal.polygons.len(), cloth.polygons.len());
        // The back is whole, and every texel is where it was.
        let back = |m: &ModelPart| m.polygons.iter().filter(|q| q.normal[2] > 0.5).count();
        assert_eq!((back(&metal), back(&cloth)), (1, 1));
        assert!(soft("minecraft:leather") && !soft("minecraft:iron"));
    }
    #[test]
    fn a_hat_comes_off_whole_and_a_nose_stays() {
        let s = species("minecraft:villager");
        let head = SPECIES[s].body.parts.iter().position(|p| p.role == Role::Head).unwrap();
        let take = |t| take_apart(&SPECIES[s], &baked(s, true, 0.5), t).parts[head].len();
        assert_eq!((take(Take::Extras), take(Take::Hat), take(Take::Bare)), (12, 12, 0));
        // A zombie's outer head is no hat.
        let z = species("minecraft:zombie");
        let take = |t| take_apart(&SPECIES[z], &baked(z, true, 0.5), t).parts[head].len();
        assert_eq!((take(Take::Hat), take(Take::Bare)), (0, 12));
        let on = Wearer::left(Layout::of(s, 1), head, &Bits::new(Layout::of(s, 1).parts[head].len()));
        let hat = take_apart(&SPECIES[s], &baked(s, true, 0.5), Take::Hat);
        let mut o = Outfit::default();
        assert!(o.is_empty());
        o.cloths.push(Cloth { part: on.cloth(&hat.parts[head], true).unwrap(), texture: "x".into(), tint: 0, foil: false });
        let (lo, hi) = o.span(&SPECIES[s].body.parts[head]);
        assert_eq!((lo[2], hi[2]), (-8.0, 8.0));
    }
    #[test]
    fn armour_goes_with_its_limb_and_is_cut_where_that_is() {
        let s = species("minecraft:zombie");
        let all = take_apart(&SPECIES[s], &baked(s, false, 1.0), Take::All);
        assert!(all.parts.iter().all(|p| p.len() == 6));
        let layout = Layout::of(s, 1);
        let arm = SPECIES[s].body.parts.iter().position(|p| p.role == Role::Arm(true)).unwrap();
        let p = &layout.parts[arm];
        let whole = model(&all.parts[arm], &ends(layout, arm, 0..p.len())).unwrap();
        assert_eq!(span(&whole, 1), (-3.0, 11.0));
        // The lower half of the arm wears the lower half of the sleeve.
        let low = (0..p.len()).filter(|i| p.centre(*i, 1)[1] > 4.0);
        let half = model(&all.parts[arm], &ends(layout, arm, low)).unwrap();
        assert_eq!(span(&half, 1), (4.0, 11.0));
        // Each texel of it stays where it was: 7 of the 14 texels of the sleeve's length are left.
        let v = |m: &ModelPart| {
            let side = m.polygons.iter().find(|q| q.normal[0] > 0.5).unwrap();
            let vs = side.vertices.map(|v| v.v);
            vs.iter().fold(0.0, |m: f32, v| m.max(*v)) - vs.iter().fold(9.0, |m: f32, v| m.min(*v))
        };
        assert!((v(&half) / v(&whole) - 0.5).abs() < 1e-4);
    }
    #[test]
    fn a_cut_off_corner_leaves_five_sides_and_no_hole() {
        let at = [[0.0, 0.0, 0.0], [0.0, 4.0, 0.0], [4.0, 4.0, 2.0], [4.0, 0.0, 2.0]];
        let f = Face { at, uv: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]] };
        let mut out = Vec::new();
        cut(&f, &Ends { hi: [3.0, 3.0, f64::INFINITY], ..WHOLE }, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].vertices.iter().all(|v| v.pos[0] <= 3.0 && v.pos[1] <= 3.0));
        cut(&f, &Ends { lo: [5.0, 0.0, 0.0], ..WHOLE }, &mut out);
        assert_eq!(out.len(), 1, "nothing of it is left");
        let turned = Pose { p: [1.0, 2.0, 3.0], q: Quat::axis_angle([0.0, 1.0, 0.0], 0.7) };
        assert!(len(sub(turned.unapply(turned.apply(at[2])), at[2])) < 1e-9);
    }
    #[test]
    fn creatures_are_known_by_their_clothes() {
        let data = |all: Vec<(&str, Tag)>| -> Compound {
            let Tag::Compound(c) = Tag::compound(all) else { unreachable!() };
            c
        };
        let name = |s: &str| Tag::String(s.into());
        let job = Tag::compound(vec![
            ("type", name("minecraft:snow")),
            ("profession", name("mymod:baker")),
            ("level", Tag::Int(3)),
        ]);
        let all = own_layers("minecraft:villager", &data(vec![("VillagerData", job)]));
        let textures: Vec<&str> = all
            .iter()
            .filter_map(|w| match w {
                Worn::Layer { layer, texture, .. } if layer == "minecraft:villager#main" => Some(texture.as_str()),
                _ => None,
            })
            .collect();
        let want = [
            "entity/villager/type/snow",
            "mymod:entity/villager/profession/baker",
            "entity/villager/profession_level/gold",
        ];
        assert_eq!(textures, want);
        let red = data(vec![("Color", Tag::Byte(14))]);
        assert_eq!(own_layers("minecraft:sheep", &red).len(), 2);
        let shorn = data(vec![("Color", Tag::Byte(0)), ("Sheared", Tag::Byte(1))]);
        assert!(own_layers("minecraft:sheep", &shorn).is_empty());
        assert_eq!((wool(0), wool(14)), (0xE6_E6E6, 0x84_221C));
    }
    #[test]
    fn an_equipment_file_names_its_layers() {
        let file = br#"{ "layers": {
            "humanoid": [
                { "dyeable": { "color_when_undyed": -6265536 }, "texture": "minecraft:leather" },
                { "texture": "minecraft:leather_overlay" }
            ],
            "wolf_body": [{ "texture": "mymod:scute", "dyeable": {} }]
        } }"#;
        let got = layers_in(file, "minecraft:leather", "humanoid");
        let want = [
            ("entity/equipment/humanoid/leather".to_owned(), Some(0xFFA0_6540)),
            ("entity/equipment/humanoid/leather_overlay".to_owned(), None),
        ];
        assert_eq!(got, want);
        let got = layers_in(file, "x", "wolf_body");
        assert_eq!(got, [("mymod:entity/equipment/wolf_body/scute".to_owned(), Some(0))]);
        assert!(layers_in(b"{", "x", "humanoid").is_empty());
        assert!(layers_in(file, "x", "wings").is_empty());
    }
}
