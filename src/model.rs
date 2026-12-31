//! Which entities have a voxel body, and what it is made of.
//!
//! The boxes are the sizes and places of vanilla's model parts, in texels, in vanilla's model
//! frame (+y down, the front towards -z, the feet at y 24). The server carves these boxes, so it
//! needs them without a model file; the client matches each one to the model it really baked
//! (`crate::mesh::skin_of`) and leaves an entity alone when they differ.
use crate::math::{Pose, Quat, V3};

/// What a part is to the body, which decides what is inside it and what losing it means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Head,
    Torso,
    /// Right first: `Arm(true)` is the right one.
    Arm(bool),
    Leg(bool),
    /// Wings and the like: they come off, and nothing else follows.
    Extra,
}
impl Role {
    /// Head and torso only come apart when the entity dies.
    pub fn vital(self) -> bool {
        matches!(self, Self::Head | Self::Torso)
    }
}

/// What a body is made of: its colours, whether it bleeds, how its inside is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tissue {
    Flesh,
    /// Walking dead: darker, dried out.
    Rotten,
    /// Skeletons: bone all through, chips instead of blood.
    Bone,
    /// Creepers.
    Plant,
    /// Endermen.
    Ender,
    /// Golems: no soft layers, sparks of metal instead of blood.
    Metal,
}
impl Tissue {
    /// The blood's own colour, or none to use the client's `blood_color`.
    pub fn fluid(self) -> Option<u32> {
        match self {
            Self::Flesh => None,
            Self::Rotten => Some(0x4A_0F0C),
            Self::Bone => Some(0xD8_D2BE),
            Self::Plant => Some(0x3E_7A2B),
            Self::Ender => Some(0x7A_1FA8),
            Self::Metal => Some(0xB8_B4AC),
        }
    }
    pub fn bleeds(self) -> bool {
        !matches!(self, Self::Bone | Self::Metal)
    }
    pub fn solid(self) -> bool {
        matches!(self, Self::Bone | Self::Metal)
    }
}

/// One box of a part, in the part's own frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxDef {
    pub min: [f32; 3],
    pub size: [u8; 3],
}
/// One model part: a rigid piece that hangs from `parent` at `pivot`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartDef {
    /// The part's name in vanilla's model, by which the client hides it.
    pub name: &'static str,
    pub role: Role,
    pub pivot: [f32; 3],
    /// Its turn about x in the rest pose: a quadruped's body lies down.
    pub x_rot: f32,
    /// The first box is the one that is cut through; the others (a snout, a nose) go with it.
    pub boxes: &'static [BoxDef],
}
/// How the client poses the legs when the game has no posed parts to give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gait {
    /// Posed parts come from the game (`PosedParts`).
    Humanoid,
    Quadruped,
    /// Two legs, swinging half as far.
    Villager,
    Chicken,
    Golem,
}
#[derive(Debug, PartialEq)]
pub struct BodyDef {
    pub parts: &'static [PartDef],
    pub gait: Gait,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Player,
    Passive,
    Hostile,
    Boss,
}
#[derive(Debug)]
pub struct Species {
    pub kind: &'static str,
    /// Vanilla's model layer, as `bake_layer` names it.
    pub layer: &'static str,
    pub texture: &'static str,
    pub body: &'static BodyDef,
    pub tissue: Tissue,
    pub scale: f64,
}

const fn b(x: f32, y: f32, z: f32, w: u8, h: u8, d: u8) -> BoxDef {
    BoxDef {
        min: [x, y, z],
        size: [w, h, d],
    }
}
const fn p(
    name: &'static str,
    role: Role,
    pivot: [f32; 3],
    x_rot: f32,
    boxes: &'static [BoxDef],
) -> PartDef {
    PartDef {
        name,
        role,
        pivot,
        x_rot,
        boxes,
    }
}
const DOWN: f32 = std::f32::consts::FRAC_PI_2;
const R: bool = true;
const L: bool = false;

macro_rules! body {
    ($name:ident, $gait:ident, $($part:expr),+ $(,)?) => {
        static $name: BodyDef = BodyDef { parts: &[$($part),+], gait: Gait::$gait };
    };
}

const HEAD: PartDef = p(
    "head",
    Role::Head,
    [0.0; 3],
    0.0,
    &[b(-4.0, -8.0, -4.0, 8, 8, 8)],
);
const TORSO: PartDef = p(
    "body",
    Role::Torso,
    [0.0; 3],
    0.0,
    &[b(-4.0, 0.0, -2.0, 8, 12, 4)],
);
const R_LEG: PartDef = p(
    "right_leg",
    Role::Leg(R),
    [-1.9, 12.0, 0.0],
    0.0,
    &[b(-2.0, 0.0, -2.0, 4, 12, 4)],
);
const L_LEG: PartDef = p(
    "left_leg",
    Role::Leg(L),
    [1.9, 12.0, 0.0],
    0.0,
    &[b(-2.0, 0.0, -2.0, 4, 12, 4)],
);
const R_ARM: PartDef = p(
    "right_arm",
    Role::Arm(R),
    [-5.0, 2.0, 0.0],
    0.0,
    &[b(-3.0, -2.0, -2.0, 4, 12, 4)],
);
const L_ARM: PartDef = p(
    "left_arm",
    Role::Arm(L),
    [5.0, 2.0, 0.0],
    0.0,
    &[b(-1.0, -2.0, -2.0, 4, 12, 4)],
);
// Order matters nowhere but in saved wounds, which name parts by index: only append.
body!(HUMANOID, Humanoid, TORSO, HEAD, R_ARM, L_ARM, R_LEG, L_LEG);
body!(
    SKELETON,
    Humanoid,
    TORSO,
    HEAD,
    p(
        "right_arm",
        Role::Arm(R),
        [-5.0, 2.0, 0.0],
        0.0,
        &[b(-1.0, -2.0, -1.0, 2, 12, 2)]
    ),
    p(
        "left_arm",
        Role::Arm(L),
        [5.0, 2.0, 0.0],
        0.0,
        &[b(-1.0, -2.0, -1.0, 2, 12, 2)]
    ),
    p(
        "right_leg",
        Role::Leg(R),
        [-2.0, 12.0, 0.0],
        0.0,
        &[b(-1.0, 0.0, -1.0, 2, 12, 2)]
    ),
    p(
        "left_leg",
        Role::Leg(L),
        [2.0, 12.0, 0.0],
        0.0,
        &[b(-1.0, 0.0, -1.0, 2, 12, 2)]
    ),
);
body!(
    ENDERMAN,
    Humanoid,
    p(
        "body",
        Role::Torso,
        [0.0, -14.0, 0.0],
        0.0,
        &[b(-4.0, 0.0, -2.0, 8, 12, 4)]
    ),
    p(
        "head",
        Role::Head,
        [0.0, -13.0, 0.0],
        0.0,
        &[b(-4.0, -8.0, -4.0, 8, 8, 8)]
    ),
    p(
        "right_arm",
        Role::Arm(R),
        [-5.0, -12.0, 0.0],
        0.0,
        &[b(-1.0, -2.0, -1.0, 2, 30, 2)]
    ),
    p(
        "left_arm",
        Role::Arm(L),
        [5.0, -12.0, 0.0],
        0.0,
        &[b(-1.0, -2.0, -1.0, 2, 30, 2)]
    ),
    p(
        "right_leg",
        Role::Leg(R),
        [-2.0, -5.0, 0.0],
        0.0,
        &[b(-1.0, 0.0, -1.0, 2, 30, 2)]
    ),
    p(
        "left_leg",
        Role::Leg(L),
        [2.0, -5.0, 0.0],
        0.0,
        &[b(-1.0, 0.0, -1.0, 2, 30, 2)]
    ),
);
body!(
    PIGLIN,
    Humanoid,
    TORSO,
    p(
        "head",
        Role::Head,
        [0.0; 3],
        0.0,
        &[b(-5.0, -8.0, -4.0, 10, 8, 8), b(-2.0, -4.0, -5.0, 4, 4, 1)]
    ),
    R_ARM,
    L_ARM,
    R_LEG,
    L_LEG,
);
const V_HEAD: PartDef = p(
    "head",
    Role::Head,
    [0.0; 3],
    0.0,
    &[
        b(-4.0, -10.0, -4.0, 8, 10, 8),
        // The nose, its own part in vanilla's model, given in the head's frame.
        b(-1.0, -3.0, -6.0, 2, 4, 2),
    ],
);
const V_TORSO: PartDef = p(
    "body",
    Role::Torso,
    [0.0; 3],
    0.0,
    &[b(-4.0, 0.0, -3.0, 8, 12, 6)],
);
const V_R_LEG: PartDef = p(
    "right_leg",
    Role::Leg(R),
    [-2.0, 12.0, 0.0],
    0.0,
    &[b(-2.0, 0.0, -2.0, 4, 12, 4)],
);
const V_L_LEG: PartDef = p(
    "left_leg",
    Role::Leg(L),
    [2.0, 12.0, 0.0],
    0.0,
    &[b(-2.0, 0.0, -2.0, 4, 12, 4)],
);
body!(
    VILLAGER,
    Villager,
    V_TORSO,
    V_HEAD,
    p(
        "arms",
        Role::Extra,
        [0.0, 3.0, -1.0],
        -0.75,
        &[
            b(-4.0, 2.0, -2.0, 8, 4, 4),
            b(-8.0, -2.0, -2.0, 4, 8, 4),
            b(4.0, -2.0, -2.0, 4, 8, 4),
        ]
    ),
    V_R_LEG,
    V_L_LEG,
);
macro_rules! quadruped {
    ($name:ident, $body:expr, $head:expr, x $x:literal, y $y:literal, back $zb:literal, front $zf:literal, leg $h:literal) => {
        body!(
            $name,
            Quadruped,
            $body,
            $head,
            p(
                "right_hind_leg",
                Role::Leg(R),
                [-$x, $y, $zb],
                0.0,
                &[b(-2.0, 0.0, -2.0, 4, $h, 4)]
            ),
            p(
                "left_hind_leg",
                Role::Leg(L),
                [$x, $y, $zb],
                0.0,
                &[b(-2.0, 0.0, -2.0, 4, $h, 4)]
            ),
            p(
                "right_front_leg",
                Role::Leg(R),
                [-$x, $y, $zf],
                0.0,
                &[b(-2.0, 0.0, -2.0, 4, $h, 4)]
            ),
            p(
                "left_front_leg",
                Role::Leg(L),
                [$x, $y, $zf],
                0.0,
                &[b(-2.0, 0.0, -2.0, 4, $h, 4)]
            ),
        );
    };
}
quadruped!(
    PIG,
    p("body", Role::Torso, [0.0, 11.0, 2.0], DOWN, &[b(-5.0, -10.0, -7.0, 10, 16, 8)]),
    p(
        "head",
        Role::Head,
        [0.0, 12.0, -6.0],
        0.0,
        &[b(-4.0, -4.0, -8.0, 8, 8, 8), b(-2.0, 0.0, -9.0, 4, 3, 1)]
    ),
    x 3.0, y 18.0, back 7.0, front -5.0, leg 6
);
quadruped!(
    COW,
    p("body", Role::Torso, [0.0, 5.0, 2.0], DOWN, &[b(-6.0, -10.0, -7.0, 12, 18, 10)]),
    p("head", Role::Head, [0.0, 4.0, -8.0], 0.0, &[b(-4.0, -4.0, -6.0, 8, 8, 6)]),
    x 4.0, y 12.0, back 7.0, front -6.0, leg 12
);
quadruped!(
    SHEEP,
    p("body", Role::Torso, [0.0, 5.0, 2.0], DOWN, &[b(-4.0, -10.0, -7.0, 8, 16, 6)]),
    p("head", Role::Head, [0.0, 6.0, -8.0], 0.0, &[b(-3.0, -4.0, -6.0, 6, 6, 8)]),
    x 3.0, y 12.0, back 7.0, front -5.0, leg 12
);
quadruped!(
    CREEPER,
    p("body", Role::Torso, [0.0, 6.0, 0.0], 0.0, &[b(-4.0, 0.0, -2.0, 8, 12, 4)]),
    p("head", Role::Head, [0.0, 6.0, 0.0], 0.0, &[b(-4.0, -8.0, -4.0, 8, 8, 8)]),
    x 2.0, y 18.0, back 4.0, front -4.0, leg 6
);
body!(
    CHICKEN,
    Chicken,
    p(
        "body",
        Role::Torso,
        [0.0, 16.0, 0.0],
        DOWN,
        &[b(-3.0, -4.0, -3.0, 6, 8, 6)]
    ),
    p(
        "head",
        Role::Head,
        [0.0, 15.0, -4.0],
        0.0,
        &[b(-2.0, -6.0, -2.0, 4, 6, 3)]
    ),
    p(
        "right_leg",
        Role::Leg(R),
        [-2.0, 19.0, 1.0],
        0.0,
        &[b(-1.0, 0.0, -3.0, 3, 5, 3)]
    ),
    p(
        "left_leg",
        Role::Leg(L),
        [1.0, 19.0, 1.0],
        0.0,
        &[b(-1.0, 0.0, -3.0, 3, 5, 3)]
    ),
    p(
        "right_wing",
        Role::Extra,
        [-4.0, 13.0, 0.0],
        0.0,
        &[b(0.0, 0.0, -3.0, 1, 4, 6)]
    ),
    p(
        "left_wing",
        Role::Extra,
        [4.0, 13.0, 0.0],
        0.0,
        &[b(-1.0, 0.0, -3.0, 1, 4, 6)]
    ),
);
body!(
    IRON_GOLEM,
    Golem,
    p(
        "body",
        Role::Torso,
        [0.0, -7.0, 0.0],
        0.0,
        &[b(-9.0, -2.0, -6.0, 18, 12, 11)]
    ),
    p(
        "head",
        Role::Head,
        [0.0, -7.0, -2.0],
        0.0,
        &[b(-4.0, -12.0, -5.5, 8, 10, 8)]
    ),
    p(
        "right_arm",
        Role::Arm(R),
        [0.0, -7.0, 0.0],
        0.0,
        &[b(-13.0, -2.5, -3.0, 4, 30, 6)]
    ),
    p(
        "left_arm",
        Role::Arm(L),
        [0.0, -7.0, 0.0],
        0.0,
        &[b(9.0, -2.5, -3.0, 4, 30, 6)]
    ),
    p(
        "right_leg",
        Role::Leg(R),
        [-4.0, 11.0, 0.0],
        0.0,
        &[b(-3.5, -3.0, -3.0, 6, 16, 5)]
    ),
    p(
        "left_leg",
        Role::Leg(L),
        [5.0, 11.0, 0.0],
        0.0,
        &[b(-3.5, -3.0, -3.0, 6, 16, 5)]
    ),
);

macro_rules! species {
    ($($name:literal $layer:literal $texture:literal $body:ident $tissue:ident $scale:literal;)+) => {
        pub static SPECIES: &[Species] = &[$(Species {
            kind: concat!("minecraft:", $name),
            layer: concat!("minecraft:", $layer, "#main"),
            texture: $texture,
            body: &$body,
            tissue: Tissue::$tissue,
            scale: $scale,
        }),+];
    };
}
species! {
    "player" "player" "entity/player/wide/steve" HUMANOID Flesh 0.9375;
    "zombie" "zombie" "entity/zombie/zombie" HUMANOID Rotten 1.0;
    "husk" "husk" "entity/zombie/husk" HUMANOID Rotten 1.0625;
    "drowned" "drowned" "entity/zombie/drowned" HUMANOID Rotten 1.0;
    "zombified_piglin" "zombified_piglin" "entity/piglin/zombified_piglin" PIGLIN Rotten 1.0;
    "piglin" "piglin" "entity/piglin/piglin" PIGLIN Flesh 1.0;
    "piglin_brute" "piglin_brute" "entity/piglin/piglin_brute" PIGLIN Flesh 1.0;
    "skeleton" "skeleton" "entity/skeleton/skeleton" SKELETON Bone 1.0;
    "stray" "stray" "entity/skeleton/stray" SKELETON Bone 1.0;
    "bogged" "bogged" "entity/skeleton/bogged" SKELETON Bone 1.0;
    "wither_skeleton" "wither_skeleton" "entity/skeleton/wither_skeleton" SKELETON Bone 1.2;
    "enderman" "enderman" "entity/enderman/enderman" ENDERMAN Ender 1.0;
    "villager" "villager" "entity/villager/villager" VILLAGER Flesh 0.9375;
    "wandering_trader" "wandering_trader" "entity/wandering_trader/wandering_trader" VILLAGER Flesh 0.9375;
    "witch" "witch" "entity/witch/witch" VILLAGER Flesh 0.9375;
    "pig" "pig" "entity/pig/pig_temperate" PIG Flesh 1.0;
    "cow" "cow" "entity/cow/cow_temperate" COW Flesh 1.0;
    "mooshroom" "mooshroom" "entity/cow/mooshroom_red" COW Flesh 1.0;
    "sheep" "sheep" "entity/sheep/sheep" SHEEP Flesh 1.0;
    "chicken" "chicken" "entity/chicken/chicken_temperate" CHICKEN Flesh 1.0;
    "creeper" "creeper" "entity/creeper/creeper" CREEPER Plant 1.0;
    "iron_golem" "iron_golem" "entity/iron_golem/iron_golem" IRON_GOLEM Metal 1.0;
}

/// `kind`'s index in [`SPECIES`]. A player's arms are the wide model's on the server, which isn't
/// told which model a skin uses; the client fits them to the one it draws.
pub fn species_index(kind: &str) -> Option<usize> {
    SPECIES.iter().position(|s| s.kind == kind)
}

/// The player-facing category, by which both sides switch gore off.
pub fn category(kind: &str, hostile: bool) -> Category {
    match kind {
        "minecraft:player" => Category::Player,
        "minecraft:ender_dragon"
        | "minecraft:wither"
        | "minecraft:warden"
        | "minecraft:elder_guardian" => Category::Boss,
        _ if hostile => Category::Hostile,
        _ => Category::Passive,
    }
}

impl PartDef {
    /// Where the part stands in the rest pose, in texels in the model frame.
    pub fn rest(&self) -> Pose {
        Pose {
            p: self.pivot.map(f64::from),
            q: Quat::axis_angle([1.0, 0.0, 0.0], f64::from(self.x_rot)),
        }
    }
    /// The axis a limb is cut across: the longest of its first box.
    pub fn long_axis(&self) -> usize {
        let s = self.boxes[0].size;
        (0..3).max_by_key(|&i| (s[i], i == 1)).unwrap_or(1)
    }
}

/// Between a body's model frame (texels, +y down) and its entity frame (blocks, feet at the
/// origin, +z ahead, +x its left, +y up).
pub fn model_to_entity(v: V3, scale: f64) -> V3 {
    [
        v[0] / 16.0 * scale,
        (1.501 - v[1] / 16.0) * scale,
        -v[2] / 16.0 * scale,
    ]
}
/// A direction or offset from the entity frame into the model frame, lengths in texels.
pub fn entity_to_model(v: V3, scale: f64) -> V3 {
    let s = scale.max(1e-6);
    [v[0] * 16.0 / s, (1.501 - v[1] / s) * 16.0, -v[2] * 16.0 / s]
}
/// The turn that takes the entity frame into the world for a body facing `yaw` degrees.
pub fn yaw_turn(yaw: f64) -> Quat {
    Quat::axis_angle([0.0, 1.0, 0.0], -yaw.to_radians())
}
/// The turn that takes the model frame into the entity frame.
pub fn model_turn() -> Quat {
    Quat([1.0, 0.0, 0.0, 0.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{len, sub};

    #[test]
    fn species_are_found_by_kind() {
        assert_eq!(species_index("minecraft:player"), Some(0));
        let pig = species_index("minecraft:pig").unwrap();
        assert_eq!(SPECIES[pig].kind, "minecraft:pig");
        assert_eq!(species_index("minecraft:spider"), None);
        assert_eq!(species_index("somemod:beast"), None);
    }
    #[test]
    fn frames_agree() {
        // Facing south (yaw 0) the front is +z, and the body's left is east, +x.
        let front = yaw_turn(0.0).rotate([0.0, 0.0, 1.0]);
        assert!(len(sub(front, [0.0, 0.0, 1.0])) < 1e-9);
        // Yaw 90 faces west.
        let front = yaw_turn(90.0).rotate([0.0, 0.0, 1.0]);
        assert!(len(sub(front, [-1.0, 0.0, 0.0])) < 1e-9);
        let v = [3.0, -7.0, 2.5];
        let there = model_to_entity(v, 1.2);
        assert!(len(sub(entity_to_model(there, 1.2), v)) < 1e-9);
        // The model's feet are at the entity's.
        assert!(model_to_entity([0.0, 24.0, 0.0], 1.0)[1].abs() < 0.01);
        // The turn alone and the full map agree on directions.
        let d = sub(
            model_to_entity([1.0, 2.0, 3.0], 16.0),
            model_to_entity([0.0; 3], 16.0),
        );
        assert!(len(sub(model_turn().rotate([1.0, 2.0, 3.0]), d)) < 1e-9);
    }
    #[test]
    fn every_body_stands_on_the_ground() {
        for s in SPECIES {
            let mut lowest = f64::NEG_INFINITY;
            for part in s.body.parts {
                let rest = part.rest();
                for b in part.boxes {
                    for i in 0..8 {
                        let c: V3 = std::array::from_fn(|a| {
                            f64::from(b.min[a])
                                + if i >> a & 1 == 1 {
                                    f64::from(b.size[a])
                                } else {
                                    0.0
                                }
                        });
                        lowest = lowest.max(rest.apply(c)[1]);
                    }
                }
            }
            assert!((lowest - 24.0).abs() < 1.1, "{} ends at {lowest}", s.kind);
        }
    }
    #[test]
    fn categories() {
        assert_eq!(category("minecraft:player", false), Category::Player);
        assert_eq!(category("minecraft:zombie", true), Category::Hostile);
        assert_eq!(category("minecraft:pig", false), Category::Passive);
        assert_eq!(category("minecraft:warden", true), Category::Boss);
    }
}
