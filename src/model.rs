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
    /// Spiders: what runs in them isn't red.
    Insect,
    /// Golems: no soft layers, sparks of metal instead of blood.
    Metal,
    /// Slimes: jelly around a core.
    Slime,
    /// The same of glowing rock.
    Magma,
    /// And of brimstone.
    Sulfur,
    /// Blazes: something burns in them.
    Fire,
    /// Snow golems: packed snow, which crumbles.
    Snow,
    /// Allays, vexes and breezes: as much light as body.
    Spirit,
    /// Wardens.
    Sculk,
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
            Self::Insect => Some(0x7C_8A1E),
            Self::Metal => Some(0xB8_B4AC),
            Self::Slime => Some(0x62_B848),
            Self::Magma => Some(0xF0_7A1C),
            Self::Sulfur => Some(0xE2_D23A),
            Self::Fire => Some(0xF6_A01E),
            Self::Snow => Some(0xEE_F6FA),
            Self::Spirit => Some(0x8E_D4EE),
            Self::Sculk => Some(0x12_6A72),
        }
    }
    pub fn bleeds(self) -> bool {
        !self.solid()
    }
    pub fn solid(self) -> bool {
        matches!(self, Self::Bone | Self::Metal | Self::Snow)
    }
    /// One soft mass around a core.
    pub fn jelly(self) -> bool {
        matches!(self, Self::Slime | Self::Magma | Self::Sulfur)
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
    /// Its turns about y and z: a spider's legs are spread.
    pub yz_rot: [f32; 2],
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
    Spider,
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
    /// The boxes are only near the model's: it lives as the game draws it, and its wounds and
    /// lost limbs show once it is dead.
    pub loose: bool,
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
        yz_rot: [0.0; 2],
        boxes,
    }
}
/// A spider's leg, spread by `y` and `z`.
const fn spread(
    name: &'static str,
    right: bool,
    along: f32,
    y: f32,
    z: f32,
    boxes: &'static [BoxDef],
) -> PartDef {
    let side = if right { -1.0 } else { 1.0 };
    PartDef {
        yz_rot: [-side * y, side * z],
        ..p(name, Role::Leg(right), [side * 4.0, 15.0, along], 0.0, boxes)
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

// The bodies below stand for models with more or oddly turned boxes. Each is the main shapes only,
// one trunk for what the model makes of several, and takes its texture from the nearest box.
macro_rules! four_legs {
    ($name:ident, $body:expr, $head:expr,
     hind [$hx:literal, $hy:literal, $hz:literal] $hb:expr,
     front [$fx:literal, $fy:literal, $fz:literal] $fb:expr $(, $more:expr)*) => {
        body!(
            $name,
            Quadruped,
            $body,
            $head,
            p("right_hind_leg", Role::Leg(R), [-$hx, $hy, $hz], 0.0, &[$hb]),
            p("left_hind_leg", Role::Leg(L), [$hx, $hy, $hz], 0.0, &[$hb]),
            p("right_front_leg", Role::Leg(R), [-$fx, $fy, $fz], 0.0, &[$fb]),
            p("left_front_leg", Role::Leg(L), [$fx, $fy, $fz], 0.0, &[$fb]),
            $($more,)*
        );
    };
}
four_legs!(
    HORSE,
    p("body", Role::Torso, [0.0, 11.0, 5.0], 0.0, &[b(-5.0, -8.0, -17.0, 10, 10, 22)]),
    p(
        "head_parts",
        Role::Head,
        [0.0, 4.0, -12.0],
        std::f32::consts::FRAC_PI_6,
        &[
            b(-2.0, -6.0, -2.0, 4, 12, 7),
            b(-3.0, -11.0, -2.0, 6, 5, 7),
            b(-2.0, -11.0, -7.0, 4, 5, 5),
        ]
    ),
    hind [3.0, 13.0, 8.0] b(-2.0, 0.0, -2.0, 4, 11, 4),
    front [3.0, 13.0, -9.0] b(-2.0, 0.0, -2.0, 4, 11, 4),
    p("tail", Role::Extra, [0.0, 6.0, 10.0], std::f32::consts::FRAC_PI_6, &[b(-1.5, 0.0, 0.0, 3, 14, 4)])
);
four_legs!(
    LLAMA,
    p("body", Role::Torso, [0.0, 5.0, 2.0], DOWN, &[b(-6.0, -10.0, -7.0, 12, 18, 10)]),
    p(
        "head",
        Role::Head,
        [0.0, 7.0, -6.0],
        0.0,
        &[b(-4.0, -12.0, -6.0, 8, 18, 6), b(-2.0, -14.0, -10.0, 4, 4, 9)]
    ),
    hind [3.5, 10.0, 6.0] b(-2.0, 0.0, -2.0, 4, 14, 4),
    front [3.5, 10.0, -5.0] b(-2.0, 0.0, -2.0, 4, 14, 4)
);
four_legs!(
    CAMEL,
    p("body", Role::Torso, [0.0, 4.0, 9.5], 0.0, &[b(-7.5, -12.0, -23.5, 15, 12, 27)]),
    p(
        "head",
        Role::Head,
        [0.0, 1.0, -10.0],
        0.0,
        &[
            b(-3.5, -7.0, -15.0, 7, 8, 19),
            b(-3.5, -21.0, -15.0, 7, 14, 7),
            b(-2.5, -21.0, -21.0, 5, 5, 6),
        ]
    ),
    hind [4.9, 1.0, 9.5] b(-2.5, 2.0, -2.5, 5, 21, 5),
    front [4.9, 1.0, -10.5] b(-2.5, 2.0, -2.5, 5, 21, 5)
);
four_legs!(
    GOAT,
    p("body", Role::Torso, [0.0, 24.0, 0.0], 0.0, &[b(-5.0, -18.0, -8.0, 10, 12, 17)]),
    p("head", Role::Head, [0.0, 9.0, -7.0], 0.0, &[b(-2.5, -7.0, -7.0, 5, 8, 8)]),
    hind [2.5, 18.0, 6.0] b(-1.5, 0.0, -1.5, 3, 6, 3),
    front [2.5, 14.0, -4.5] b(-1.5, 0.0, -1.5, 3, 10, 3)
);
four_legs!(
    WOLF,
    p("body", Role::Torso, [0.0, 14.0, 2.0], DOWN, &[b(-3.0, -8.0, -3.0, 6, 15, 6)]),
    p(
        "head",
        Role::Head,
        [0.0, 13.5, -7.0],
        0.0,
        &[b(-3.0, -3.0, -2.0, 6, 6, 4), b(-1.5, 0.0, -5.0, 3, 3, 4)]
    ),
    hind [1.5, 16.0, 7.0] b(-1.0, 0.0, -1.0, 2, 8, 2),
    front [1.5, 16.0, -4.0] b(-1.0, 0.0, -1.0, 2, 8, 2),
    p("tail", Role::Extra, [0.0, 12.0, 8.0], 0.6283, &[b(-1.0, 0.0, -1.0, 2, 8, 2)])
);
four_legs!(
    FOX,
    p("body", Role::Torso, [0.0, 16.0, -6.0], DOWN, &[b(-3.0, 4.0, -3.5, 6, 11, 6)]),
    p(
        "head",
        Role::Head,
        [0.0, 16.5, -3.0],
        0.0,
        &[b(-4.0, -2.0, -5.0, 8, 6, 6), b(-2.0, 2.0, -8.0, 4, 2, 3)]
    ),
    hind [2.0, 17.5, 7.0] b(-1.0, 0.5, -1.0, 2, 6, 2),
    front [2.0, 17.5, 0.0] b(-1.0, 0.5, -1.0, 2, 6, 2),
    p("tail", Role::Extra, [0.0, 15.0, 8.0], 1.4, &[b(-2.0, 0.0, -2.5, 4, 9, 5)])
);
four_legs!(
    CAT,
    p("body", Role::Torso, [0.0, 12.0, -10.0], DOWN, &[b(-2.0, 3.0, -8.0, 4, 16, 6)]),
    p(
        "head",
        Role::Head,
        [0.0, 15.0, -9.0],
        0.0,
        &[b(-2.5, -2.0, -3.0, 5, 4, 5), b(-1.5, 0.0, -4.0, 3, 2, 2)]
    ),
    hind [1.0, 18.0, 6.0] b(-1.0, 0.0, -1.0, 2, 6, 2),
    front [1.0, 18.0, -4.0] b(-1.0, 0.0, -1.0, 2, 6, 2),
    p("tail1", Role::Extra, [0.0, 15.0, 8.0], 0.9, &[b(-0.5, 0.0, 0.0, 1, 8, 1)])
);
four_legs!(
    RABBIT,
    p("body", Role::Torso, [0.0, 18.0, 6.0], 0.0, &[b(-3.0, -2.0, -8.0, 6, 5, 10)]),
    p(
        "head",
        Role::Head,
        [0.0, 16.0, -1.0],
        0.0,
        &[
            b(-2.5, -4.0, -5.0, 5, 4, 5),
            b(0.5, -9.0, -1.0, 2, 5, 1),
            b(-2.5, -9.0, -1.0, 2, 5, 1),
        ]
    ),
    hind [2.0, 20.0, 6.0] b(-1.0, 0.0, -3.0, 2, 4, 5),
    front [2.0, 20.0, -1.0] b(-1.0, 0.0, -1.0, 2, 4, 2)
);
four_legs!(
    BEAR,
    p("body", Role::Torso, [0.0, 9.0, 12.0], DOWN, &[b(-6.0, -25.0, -7.0, 12, 26, 11)]),
    p(
        "head",
        Role::Head,
        [0.0, 10.0, -14.0],
        0.0,
        &[b(-3.5, -3.0, -5.0, 7, 7, 7), b(-2.5, 1.0, -8.0, 5, 3, 3)]
    ),
    hind [4.0, 14.0, 6.0] b(-2.0, 0.0, -2.0, 4, 10, 8),
    front [4.0, 14.0, -8.0] b(-2.0, 0.0, -2.0, 4, 10, 6)
);
four_legs!(
    PANDA,
    p("body", Role::Torso, [0.0, 10.0, 0.0], DOWN, &[b(-9.5, -13.0, -6.5, 19, 26, 13)]),
    p(
        "head",
        Role::Head,
        [0.0, 11.5, -14.0],
        0.0,
        &[b(-6.5, -5.0, -7.0, 13, 10, 9), b(-3.5, 0.0, -9.0, 7, 5, 2)]
    ),
    hind [5.5, 15.0, 9.0] b(-3.0, 0.0, -3.0, 6, 9, 6),
    front [5.5, 15.0, -9.0] b(-3.0, 0.0, -3.0, 6, 9, 6)
);
four_legs!(
    TURTLE,
    p("body", Role::Torso, [0.0, 11.0, -10.0], DOWN, &[b(-9.5, 3.0, -11.0, 19, 20, 7)]),
    p("head", Role::Head, [0.0, 19.0, -8.0], 0.0, &[b(-3.0, -1.0, -5.0, 6, 5, 6)]),
    hind [6.0, 22.0, 11.0] b(-2.0, 0.0, 0.0, 4, 1, 9),
    front [9.0, 21.0, -4.0] b(-3.0, 0.0, -5.0, 6, 1, 9)
);
four_legs!(
    HOGLIN,
    p("body", Role::Torso, [0.0, 7.0, 0.0], 0.0, &[b(-8.0, -7.0, -13.0, 16, 14, 26)]),
    p("head", Role::Head, [0.0, 2.0, -12.0], 0.8727, &[b(-7.0, -3.0, -19.0, 14, 6, 19)]),
    hind [5.0, 13.0, 10.0] b(-2.5, 0.0, -2.5, 5, 11, 5),
    front [4.0, 10.0, -8.5] b(-3.0, 0.0, -3.0, 6, 14, 6)
);
four_legs!(
    ARMADILLO,
    p("body", Role::Torso, [0.0, 21.0, 4.0], 0.0, &[b(-4.0, -7.0, -10.0, 8, 8, 12)]),
    p("head", Role::Head, [0.0, 19.0, -6.0], 0.0, &[b(-1.5, -2.0, -5.0, 3, 4, 5)]),
    hind [2.0, 21.0, 4.0] b(-1.0, 0.0, -1.0, 2, 3, 2),
    front [2.0, 21.0, -4.0] b(-1.0, 0.0, -1.0, 2, 3, 2)
);
body!(
    ILLAGER,
    Humanoid,
    V_TORSO,
    V_HEAD,
    p(
        "right_arm",
        Role::Arm(R),
        [-5.0, 2.0, 0.0],
        0.0,
        &[b(-3.0, -2.0, -2.0, 4, 12, 4)]
    ),
    p(
        "left_arm",
        Role::Arm(L),
        [5.0, 2.0, 0.0],
        0.0,
        &[b(-1.0, -2.0, -2.0, 4, 12, 4)]
    ),
    V_R_LEG,
    V_L_LEG,
);

const R_SPAN: &[BoxDef] = &[b(-15.0, -1.0, -1.0, 16, 2, 2)];
const L_SPAN: &[BoxDef] = &[b(-1.0, -1.0, -1.0, 16, 2, 2)];
const OUTER: f32 = std::f32::consts::FRAC_PI_4;
const INNER: f32 = std::f32::consts::FRAC_PI_8;
const FLAT: f32 = 0.581_194_64;
body!(
    SPIDER,
    Spider,
    p("body0", Role::Torso, [0.0, 15.0, 0.0], 0.0, &[b(-3.0, -3.0, -3.0, 6, 6, 6)]),
    p("body1", Role::Torso, [0.0, 15.0, 9.0], 0.0, &[b(-5.0, -4.0, -6.0, 10, 8, 12)]),
    p("head", Role::Head, [0.0, 15.0, -3.0], 0.0, &[b(-4.0, -4.0, -8.0, 8, 8, 8)]),
    spread("right_hind_leg", R, 2.0, OUTER, OUTER, R_SPAN),
    spread("left_hind_leg", L, 2.0, OUTER, OUTER, L_SPAN),
    spread("right_middle_hind_leg", R, 1.0, INNER, FLAT, R_SPAN),
    spread("left_middle_hind_leg", L, 1.0, INNER, FLAT, L_SPAN),
    spread("right_middle_front_leg", R, 0.0, -INNER, FLAT, R_SPAN),
    spread("left_middle_front_leg", L, 0.0, -INNER, FLAT, L_SPAN),
    spread("right_front_leg", R, -1.0, -OUTER, OUTER, R_SPAN),
    spread("left_front_leg", L, -1.0, -OUTER, OUTER, L_SPAN),
);

// What flies, swims and hovers. None of these models is made of one head, a trunk and limbs: what bears
// the face is the head here, and what is behind it the trunk. Those that don't stand are where the game
// has them over their feet.
body!(
    PARROT,
    Chicken,
    p("body", Role::Torso, [0.0, 16.5, -3.0], 0.4937, &[b(-1.5, 0.0, -1.5, 3, 6, 3)]),
    p("head", Role::Head, [0.0, 16.2, -2.8], 0.0, &[b(-1.0, -3.0, -2.0, 2, 4, 3)]),
    p("right_leg", Role::Leg(R), [-1.0, 22.0, -1.0], 0.0, &[b(-0.5, 0.0, -0.5, 1, 2, 1)]),
    p("left_leg", Role::Leg(L), [1.0, 22.0, -1.0], 0.0, &[b(-0.5, 0.0, -0.5, 1, 2, 1)]),
    p("right_wing", Role::Extra, [-1.5, 16.9, -2.8], 0.7, &[b(-0.5, 0.0, -1.5, 1, 5, 3)]),
    p("left_wing", Role::Extra, [1.5, 16.9, -2.8], 0.7, &[b(-0.5, 0.0, -1.5, 1, 5, 3)]),
    p("tail", Role::Extra, [0.0, 21.1, 1.2], 1.015, &[b(-1.5, -1.0, -1.0, 3, 4, 1)]),
);
body!(
    BEE,
    Golem,
    p("body", Role::Torso, [0.0, 19.0, -2.0], 0.0, &[b(-3.5, -4.0, 0.0, 7, 7, 7)]),
    p("head", Role::Head, [0.0, 19.0, -2.0], 0.0, &[b(-3.5, -4.0, -3.0, 7, 7, 3)]),
    p("right_wing", Role::Extra, [-1.5, 15.0, -3.0], 0.0, &[b(-8.0, -1.0, 0.0, 9, 1, 6)]),
    p("left_wing", Role::Extra, [1.5, 15.0, -3.0], 0.0, &[b(-1.0, -1.0, 0.0, 9, 1, 6)]),
);
four_legs!(
    FROG,
    p("body", Role::Torso, [0.0, 20.0, -1.0], 0.0, &[b(-3.5, 0.0, 0.0, 7, 3, 6)]),
    p("head", Role::Head, [0.0, 21.0, 0.0], 0.0, &[b(-3.5, -3.0, -5.0, 7, 4, 5)]),
    hind [3.5, 21.0, 4.0] b(-1.0, 0.0, -2.0, 2, 3, 4),
    front [3.5, 21.0, -2.5] b(-1.0, 0.0, -1.0, 2, 3, 3)
);
body!(
    TADPOLE,
    Golem,
    p("body", Role::Torso, [0.0, 22.0, -3.0], 0.0, &[b(-1.5, 0.0, 0.0, 3, 2, 3)]),
    p("tail", Role::Extra, [0.0, 23.0, 0.0], 0.0, &[b(-0.5, -1.0, -1.0, 1, 2, 8)]),
);
four_legs!(
    AXOLOTL,
    p("body", Role::Torso, [0.0, 20.0, 5.0], 0.0, &[b(-4.0, -2.0, -9.0, 8, 4, 10)]),
    p("head", Role::Head, [0.0, 20.0, -4.0], 0.0, &[b(-4.0, -3.0, -5.0, 8, 5, 5)]),
    hind [4.0, 21.0, 4.0] b(-1.0, 0.0, -1.0, 2, 3, 2),
    front [4.0, 21.0, -3.0] b(-1.0, 0.0, -1.0, 2, 3, 2),
    p("tail", Role::Extra, [0.0, 20.0, 6.0], 0.0, &[b(-0.5, -3.0, -1.0, 1, 5, 12)])
);
const ARM: &[BoxDef] = &[b(-1.0, -1.0, -1.0, 2, 14, 2)];
body!(
    SQUID,
    Golem,
    p("body", Role::Torso, [0.0, 14.0, 0.0], 0.0, &[b(-6.0, -6.0, -6.0, 12, 9, 12)]),
    p("head", Role::Head, [0.0, 17.0, 0.0], 0.0, &[b(-6.0, 0.0, -6.0, 12, 7, 12)]),
    p("tentacle0", Role::Extra, [5.0, 24.0, 0.0], 0.0, ARM),
    p("tentacle1", Role::Extra, [3.5, 24.0, 3.5], 0.0, ARM),
    p("tentacle2", Role::Extra, [0.0, 24.0, 5.0], 0.0, ARM),
    p("tentacle3", Role::Extra, [-3.5, 24.0, 3.5], 0.0, ARM),
    p("tentacle4", Role::Extra, [-5.0, 24.0, 0.0], 0.0, ARM),
    p("tentacle5", Role::Extra, [-3.5, 24.0, -3.5], 0.0, ARM),
    p("tentacle6", Role::Extra, [0.0, 24.0, -5.0], 0.0, ARM),
    p("tentacle7", Role::Extra, [3.5, 24.0, -3.5], 0.0, ARM),
);
body!(
    COD,
    Golem,
    p("body", Role::Torso, [0.0, 22.0, 0.0], 0.0, &[b(-1.0, -2.0, 0.0, 2, 4, 7)]),
    p("head", Role::Head, [0.0, 22.0, 0.0], 0.0, &[b(-1.0, -2.0, -4.0, 2, 4, 4)]),
    p("tail_fin", Role::Extra, [0.0, 22.0, 7.0], 0.0, &[b(-0.5, -2.0, -1.0, 1, 4, 5)]),
);
body!(
    SALMON,
    Golem,
    p("body_front", Role::Torso, [0.0, 20.0, 0.0], 0.0, &[b(-1.5, -2.5, 0.0, 3, 5, 8)]),
    p("body_back", Role::Torso, [0.0, 20.0, 8.0], 0.0, &[b(-1.5, -2.5, 0.0, 3, 5, 8)]),
    p("head", Role::Head, [0.0, 20.0, 0.0], 0.0, &[b(-1.0, -2.0, -3.0, 2, 4, 3)]),
    p("back_fin", Role::Extra, [0.0, 20.0, 16.0], 0.0, &[b(-0.5, -2.5, -1.0, 1, 5, 7)]),
);
body!(
    TROPICAL,
    Golem,
    p("body", Role::Torso, [0.0, 22.0, -1.0], 0.0, &[b(-1.0, -1.5, 0.0, 2, 3, 4)]),
    p("head", Role::Head, [0.0, 22.0, -1.0], 0.0, &[b(-1.0, -1.5, -2.0, 2, 3, 2)]),
    p("tail", Role::Extra, [0.0, 22.0, 3.0], 0.0, &[b(-0.5, -1.5, -1.0, 1, 3, 5)]),
);
body!(
    PUFFERFISH,
    Golem,
    p("body", Role::Torso, [0.0, 18.0, -1.0], 0.0, &[b(-4.0, -4.0, 0.0, 8, 8, 5)]),
    p("head", Role::Head, [0.0, 18.0, -1.0], 0.0, &[b(-4.0, -4.0, -3.0, 8, 8, 3)]),
    p("right_blue_fin", Role::Extra, [-4.0, 15.0, -2.0], 0.0, &[b(-2.0, 0.0, 0.0, 3, 1, 2)]),
    p("left_blue_fin", Role::Extra, [4.0, 15.0, -2.0], 0.0, &[b(-1.0, 0.0, 0.0, 3, 1, 2)]),
);
body!(
    DOLPHIN,
    Golem,
    p("body", Role::Torso, [0.0, 22.0, -5.0], 0.0, &[b(-4.0, -7.0, 0.0, 8, 7, 13)]),
    p("head", Role::Head, [0.0, 18.0, -5.0], 0.0, &[b(-4.0, -3.0, -6.0, 8, 7, 6), b(-1.0, 2.0, -10.0, 2, 2, 4)]),
    p("tail", Role::Torso, [0.0, 19.5, 8.0], 0.0, &[b(-2.0, -2.5, 0.0, 4, 5, 11)]),
    p("tail_fin", Role::Extra, [0.0, 20.0, 18.0], 0.0, &[b(-5.0, -0.5, -1.0, 10, 1, 7)]),
    p("right_fin", Role::Extra, [-4.0, 20.0, -1.0], 0.0, &[b(-4.0, -0.5, -1.0, 5, 1, 4)]),
    p("left_fin", Role::Extra, [4.0, 20.0, -1.0], 0.0, &[b(-1.0, -0.5, -1.0, 5, 1, 4)]),
);
body!(
    BAT,
    Golem,
    p("body", Role::Torso, [0.0, 17.0, 0.0], 0.0, &[b(-1.5, 0.0, -1.0, 3, 5, 2)]),
    p("head", Role::Head, [0.0, 17.0, 0.0], 0.0, &[b(-2.0, -3.0, -1.0, 4, 3, 2)]),
    p("right_wing", Role::Extra, [-1.5, 17.0, 0.0], 0.0, &[b(-8.0, -2.0, -0.5, 9, 8, 1)]),
    p("left_wing", Role::Extra, [1.5, 17.0, 0.0], 0.0, &[b(-1.0, -2.0, -0.5, 9, 8, 1)]),
);
body!(
    SNOW_GOLEM,
    Golem,
    p("lower_body", Role::Torso, [0.0, 24.0, 0.0], 0.0, &[b(-6.0, -12.0, -6.0, 12, 12, 12)]),
    p("upper_body", Role::Torso, [0.0, 13.0, 0.0], 0.0, &[b(-5.0, -10.0, -5.0, 10, 10, 10)]),
    p("head", Role::Head, [0.0, 4.0, 0.0], 0.0, &[b(-4.0, -8.0, -4.0, 8, 8, 8)]),
    p("right_arm", Role::Arm(R), [-5.0, 6.0, -1.0], 0.0, &[b(-11.0, 0.0, -1.0, 12, 2, 2)]),
    p("left_arm", Role::Arm(L), [5.0, 6.0, 1.0], 0.0, &[b(-1.0, 0.0, -1.0, 12, 2, 2)]),
);
body!(
    COPPER_GOLEM,
    Golem,
    p("body", Role::Torso, [0.0, 19.0, 0.0], 0.0, &[b(-4.0, -6.0, -3.0, 8, 6, 6)]),
    p("head", Role::Head, [0.0, 13.0, 0.0], 0.0, &[b(-4.0, -5.0, -5.0, 8, 5, 10)]),
    p("right_arm", Role::Arm(R), [-4.0, 13.0, 0.0], 0.0, &[b(-3.0, -1.0, -2.0, 3, 10, 4)]),
    p("left_arm", Role::Arm(L), [4.0, 13.0, 0.0], 0.0, &[b(0.0, -1.0, -2.0, 3, 10, 4)]),
    p("right_leg", Role::Leg(R), [-2.0, 19.0, 0.0], 0.0, &[b(-2.0, 0.0, -2.0, 4, 5, 4)]),
    p("left_leg", Role::Leg(L), [2.0, 19.0, 0.0], 0.0, &[b(-2.0, 0.0, -2.0, 4, 5, 4)]),
);
body!(
    ENDERMITE,
    Golem,
    p("segment1", Role::Torso, [0.0, 20.0, -1.5], 0.0, &[b(-3.0, 0.0, 0.0, 6, 4, 5)]),
    p("segment0", Role::Head, [0.0, 21.5, -1.5], 0.0, &[b(-2.0, -0.5, -2.0, 4, 3, 2)]),
    p("segment2", Role::Extra, [0.0, 21.0, 3.5], 0.0, &[b(-1.5, 0.0, -0.5, 3, 3, 2)]),
);
body!(
    SILVERFISH,
    Golem,
    p("segment2", Role::Torso, [0.0, 20.0, -2.5], 0.0, &[b(-3.0, 0.0, 0.0, 6, 4, 4)]),
    p("segment1", Role::Head, [0.0, 21.0, -2.5], 0.0, &[b(-2.0, 0.0, -3.0, 4, 3, 3)]),
    p("segment4", Role::Extra, [0.0, 21.0, 1.5], 0.0, &[b(-1.0, 0.0, -0.5, 2, 2, 8)]),
);
body!(
    PHANTOM,
    Golem,
    p("body", Role::Torso, [0.0, 21.0, 3.0], 0.0, &[b(-3.0, -2.0, -8.0, 5, 3, 9)]),
    p("head", Role::Head, [0.0, 22.0, -5.0], 0.0, &[b(-4.0, -2.0, -5.0, 7, 3, 5)]),
    p("right_wing_base", Role::Extra, [-3.0, 19.0, -5.0], 0.0, &[b(-18.0, 0.0, 0.0, 19, 2, 9)]),
    p("left_wing_base", Role::Extra, [2.0, 19.0, -5.0], 0.0, &[b(-1.0, 0.0, 0.0, 19, 2, 9)]),
    p("tail_base", Role::Extra, [0.0, 19.0, 4.0], 0.0, &[b(-2.0, 0.0, -1.0, 3, 2, 12)]),
);
macro_rules! sprite {
    ($name:ident, $arm:literal) => {
        body!(
            $name,
            Golem,
            p("body", Role::Torso, [0.0, 18.5, 0.0], 0.0, &[b(-1.5, 0.0, -1.0, 3, 5, 2)]),
            p("head", Role::Head, [0.0, 18.5, 0.0], 0.0, &[b(-2.5, -5.0, -2.5, 5, 5, 5)]),
            p("right_arm", Role::Arm(R), [-1.75, 19.0, 0.0], 0.0, &[b(-1.25, -0.5, -1.0, $arm, 4, 2)]),
            p("left_arm", Role::Arm(L), [1.75, 19.0, 0.0], 0.0, &[b(-0.75, -0.5, -1.0, $arm, 4, 2)]),
            p("right_wing", Role::Extra, [-0.5, 19.0, 1.0], 0.0, &[b(-0.5, 0.0, 0.0, 1, 5, 8)]),
            p("left_wing", Role::Extra, [0.5, 19.0, 1.0], 0.0, &[b(-0.5, 0.0, 0.0, 1, 5, 8)]),
        );
    };
}
sprite!(ALLAY, 1);
sprite!(VEX, 2);
const LONG: &[BoxDef] = &[b(-1.0, -1.0, -1.0, 2, 8, 2)];
macro_rules! ghast {
    ($name:ident, $low:literal) => {
        body!(
            $name,
            Golem,
            p("body", Role::Torso, [0.0, $low, -2.0], 0.0, &[b(-8.0, -8.0, 0.0, 16, 16, 10)]),
            p("head", Role::Head, [0.0, $low, -2.0], 0.0, &[b(-8.0, -8.0, -6.0, 16, 16, 6)]),
            p("tentacle0", Role::Extra, [-3.75, $low + 7.5, -5.0], 0.0, LONG),
            p("tentacle1", Role::Extra, [1.25, $low + 7.5, -5.0], 0.0, LONG),
            p("tentacle2", Role::Extra, [6.25, $low + 7.5, -5.0], 0.0, LONG),
            p("tentacle3", Role::Extra, [-6.25, $low + 7.5, 0.0], 0.0, LONG),
            p("tentacle4", Role::Extra, [-1.25, $low + 7.5, 0.0], 0.0, LONG),
            p("tentacle5", Role::Extra, [3.75, $low + 7.5, 0.0], 0.0, LONG),
            p("tentacle6", Role::Extra, [-3.75, $low + 7.5, 5.0], 0.0, LONG),
            p("tentacle8", Role::Extra, [6.25, $low + 7.5, 5.0], 0.0, LONG),
        );
    };
}
ghast!(GHAST, 17.6);
ghast!(HAPPY_GHAST, 16.0);
four_legs!(
    SNIFFER,
    p("body", Role::Torso, [0.0, 5.0, 0.0], 0.0, &[b(-12.0, -14.0, -20.0, 24, 29, 40)]),
    p("head", Role::Head, [0.0, 11.5, -19.5], 0.0, &[b(-6.5, -7.5, -11.5, 13, 18, 11)]),
    hind [7.5, 15.0, 15.0] b(-3.5, -1.0, -4.0, 7, 10, 8),
    front [7.5, 15.0, -15.0] b(-3.5, -1.0, -4.0, 7, 10, 8),
    p("right_mid_leg", Role::Leg(R), [-7.5, 15.0, 0.0], 0.0, &[b(-3.5, -1.0, -4.0, 7, 10, 8)]),
    p("left_mid_leg", Role::Leg(L), [7.5, 15.0, 0.0], 0.0, &[b(-3.5, -1.0, -4.0, 7, 10, 8)])
);
body!(
    BREEZE,
    Golem,
    p("body", Role::Torso, [0.0, 4.0, 0.0], 0.0, &[b(-3.0, 0.0, -3.0, 6, 14, 6)]),
    p("head", Role::Head, [0.0, 4.0, 0.0], 0.0, &[b(-4.0, -8.0, -4.0, 8, 8, 8)]),
    p("rod_1", Role::Extra, [3.5, 8.0, 2.5], 0.0, LONG),
    p("rod_2", Role::Extra, [-3.5, 8.0, 2.5], 0.0, LONG),
    p("rod_3", Role::Extra, [0.0, 8.0, -4.0], 0.0, LONG),
);
body!(
    BLAZE,
    Golem,
    p("body", Role::Torso, [0.0, 4.0, 0.0], 0.0, &[b(-3.0, 0.0, -3.0, 6, 16, 6)]),
    p("head", Role::Head, [0.0, 4.0, 0.0], 0.0, &[b(-4.0, -8.0, -4.0, 8, 8, 8)]),
    p("part0", Role::Extra, [6.0, 1.0, 0.0], 0.0, LONG),
    p("part1", Role::Extra, [0.0, 1.0, 6.0], 0.0, LONG),
    p("part2", Role::Extra, [-6.0, 1.0, 0.0], 0.0, LONG),
    p("part3", Role::Extra, [0.0, 1.0, -6.0], 0.0, LONG),
    p("part4", Role::Extra, [4.0, 8.0, 4.0], 0.0, LONG),
    p("part5", Role::Extra, [-4.0, 8.0, 4.0], 0.0, LONG),
    p("part6", Role::Extra, [-4.0, 8.0, -4.0], 0.0, LONG),
    p("part7", Role::Extra, [4.0, 8.0, -4.0], 0.0, LONG),
);
body!(
    WITHER,
    Golem,
    p("ribcage", Role::Torso, [0.0, 7.0, 0.5], 0.0, &[b(-5.5, 0.0, -1.5, 11, 10, 3)]),
    p("shoulders", Role::Torso, [0.0, 4.0, 1.0], 0.0, &[b(-10.0, 0.0, -1.5, 20, 3, 3)]),
    p("center_head", Role::Head, [0.0, 4.0, 0.0], 0.0, &[b(-4.0, -8.0, -4.0, 8, 8, 8)]),
    p("right_head", Role::Extra, [-9.0, 5.0, 0.0], 0.0, &[b(-3.0, -5.0, -4.0, 6, 6, 6)]),
    p("left_head", Role::Extra, [9.0, 5.0, 0.0], 0.0, &[b(-3.0, -5.0, -4.0, 6, 6, 6)]),
    p("tail", Role::Extra, [0.0, 17.0, 0.5], 0.0, &[b(-1.5, -1.0, -1.5, 3, 7, 3)]),
);
four_legs!(
    RAVAGER,
    p("body", Role::Torso, [0.0, 1.0, 2.0], DOWN, &[b(-7.0, -10.0, -7.0, 14, 16, 20), b(-6.0, 6.0, -7.0, 12, 13, 18)]),
    p("head", Role::Head, [0.0, 2.0, -8.0], 0.0, &[b(-8.0, -12.0, -16.0, 16, 20, 16), b(-2.0, 2.0, -20.0, 4, 8, 4)]),
    hind [8.0, -13.0, 18.0] b(-4.0, 0.0, -4.0, 8, 37, 8),
    front [8.0, -13.0, -5.0] b(-4.0, 0.0, -4.0, 8, 37, 8)
);
body!(
    SHULKER,
    Golem,
    p("base", Role::Torso, [0.0, 24.0, 0.0], 0.0, &[b(-8.0, -8.0, -8.0, 16, 8, 16)]),
    p("lid", Role::Torso, [0.0, 16.0, 0.0], 0.0, &[b(-8.0, -8.0, -8.0, 16, 8, 16)]),
    p("head", Role::Head, [0.0, 18.0, 0.0], 0.0, &[b(-3.0, -6.0, -3.0, 6, 6, 6)]),
);
body!(
    GUARDIAN,
    Golem,
    p("body", Role::Torso, [0.0, 16.0, -2.0], 0.0, &[b(-7.0, -7.0, 0.0, 14, 14, 10)]),
    p("head", Role::Head, [0.0, 16.0, -2.0], 0.0, &[b(-7.0, -7.0, -6.0, 14, 14, 6)]),
    p("tail0", Role::Extra, [0.0, 16.0, 8.0], 0.0, &[b(-2.0, -2.0, -1.0, 4, 4, 8)]),
    p("spike0", Role::Extra, [0.0, 10.0, 0.0], 0.0, &[b(-1.0, -7.0, -1.0, 2, 8, 2)]),
    p("spike1", Role::Extra, [0.0, 22.0, 0.0], 0.0, &[b(-1.0, -1.0, -1.0, 2, 8, 2)]),
    p("spike2", Role::Extra, [-6.0, 16.0, 0.0], 0.0, &[b(-7.0, -1.0, -1.0, 8, 2, 2)]),
    p("spike3", Role::Extra, [6.0, 16.0, 0.0], 0.0, &[b(-1.0, -1.0, -1.0, 8, 2, 2)]),
);
body!(
    STRIDER,
    Villager,
    p("body", Role::Torso, [0.0, 1.0, -3.0], 0.0, &[b(-8.0, -6.0, 0.0, 16, 14, 11)]),
    p("head", Role::Head, [0.0, 1.0, -3.0], 0.0, &[b(-8.0, -6.0, -5.0, 16, 14, 5)]),
    p("right_leg", Role::Leg(R), [-4.0, 8.0, 0.0], 0.0, &[b(-2.0, 0.0, -2.0, 4, 16, 4)]),
    p("left_leg", Role::Leg(L), [4.0, 8.0, 0.0], 0.0, &[b(-2.0, 0.0, -2.0, 4, 16, 4)]),
);
body!(
    WARDEN,
    Golem,
    p("body", Role::Torso, [0.0, 3.0, 0.0], 0.0, &[b(-9.0, -13.0, -4.0, 18, 21, 11)]),
    p("head", Role::Head, [0.0, -10.0, 0.0], 0.0, &[b(-8.0, -16.0, -5.0, 16, 16, 10)]),
    p("right_arm", Role::Arm(R), [-13.0, -10.0, 1.0], 0.0, &[b(-4.0, 0.0, -4.0, 8, 28, 8)]),
    p("left_arm", Role::Arm(L), [13.0, -10.0, 1.0], 0.0, &[b(-4.0, 0.0, -4.0, 8, 28, 8)]),
    p("right_leg", Role::Leg(R), [-5.9, 11.0, 0.0], 0.0, &[b(-3.0, 0.0, -3.0, 6, 13, 6)]),
    p("left_leg", Role::Leg(L), [5.9, 11.0, 0.0], 0.0, &[b(-3.0, 0.0, -3.0, 6, 13, 6)]),
);
body!(
    NAUTILUS,
    Golem,
    p("shell", Role::Torso, [0.0, 17.0, -2.0], 0.0, &[b(-6.0, -7.0, 0.0, 12, 14, 12)]),
    p("body", Role::Head, [0.0, 19.0, -2.0], 0.0, &[b(-5.0, -5.0, -8.0, 10, 9, 8)]),
);

macro_rules! species {
    ($($name:literal $layer:literal $texture:literal $body:ident $tissue:ident $scale:literal $loose:literal;)+) => {
        pub static SPECIES: &[Species] = &[$(Species {
            kind: concat!("minecraft:", $name),
            layer: concat!("minecraft:", $layer, "#main"),
            texture: $texture,
            body: &$body,
            tissue: Tissue::$tissue,
            scale: $scale,
            loose: $loose,
        }),+];
    };
}
body!(
    JELLY,
    Golem,
    p("cube", Role::Torso, [0.0; 3], 0.0, &[b(-4.0, 16.0, -4.0, 8, 8, 8)]),
);
impl Species {
    /// How wide one is, in blocks, that is as large as its boxes say. None for a kind all of one size.
    pub fn wide(&self) -> Option<f64> {
        match self.kind.trim_start_matches("minecraft:") {
            _ if self.tissue.jelly() => Some(JELLY_WIDE),
            "pufferfish" => Some(0.7),
            "phantom" => Some(0.9),
            _ => None,
        }
    }
    /// Nothing it could get up on: it swims, flies or floats.
    pub fn legless(&self) -> bool {
        !self.body.parts.iter().any(|p| matches!(p.role, Role::Leg(_)))
    }
    /// It lives and dies by its organs, and not by the game's health alone. Bosses fight to the end.
    pub fn vital(&self) -> bool {
        category(self.kind, true) != Category::Boss && !matches!(self.tissue, Tissue::Metal | Tissue::Snow) && !self.tissue.jelly() && self.body.parts.iter().any(|p| p.role == Role::Head)
    }
    /// The voxel size it is carved at when the world asks for `vs`: the largest are kept coarser, so that a
    /// hit on them costs no more than one on a horse.
    pub fn fineness(&self, vs: u8) -> u8 {
        let texels: usize = self.body.parts.iter().flat_map(|p| p.boxes).map(|b| b.size.iter().map(|s| usize::from(*s)).product::<usize>()).sum();
        match texels {
            24_000.. => 2,
            9_000.. => vs.max(1),
            _ => vs,
        }
    }
}
/// How wide a jelly of size 1 is, in blocks.
pub const JELLY_WIDE: f64 = 0.52;
species! {
    "player" "player" "entity/player/wide/steve" HUMANOID Flesh 0.9375 false;
    "zombie" "zombie" "entity/zombie/zombie" HUMANOID Rotten 1.0 false;
    "husk" "husk" "entity/zombie/husk" HUMANOID Rotten 1.0625 false;
    "drowned" "drowned" "entity/zombie/drowned" HUMANOID Rotten 1.0 false;
    "zombified_piglin" "zombified_piglin" "entity/piglin/zombified_piglin" PIGLIN Rotten 1.0 false;
    "piglin" "piglin" "entity/piglin/piglin" PIGLIN Flesh 1.0 false;
    "piglin_brute" "piglin_brute" "entity/piglin/piglin_brute" PIGLIN Flesh 1.0 false;
    "skeleton" "skeleton" "entity/skeleton/skeleton" SKELETON Bone 1.0 false;
    "stray" "stray" "entity/skeleton/stray" SKELETON Bone 1.0 false;
    "bogged" "bogged" "entity/skeleton/bogged" SKELETON Bone 1.0 false;
    "wither_skeleton" "wither_skeleton" "entity/skeleton/wither_skeleton" SKELETON Bone 1.2 false;
    "enderman" "enderman" "entity/enderman/enderman" ENDERMAN Ender 1.0 false;
    "villager" "villager" "entity/villager/villager" VILLAGER Flesh 0.9375 false;
    "wandering_trader" "wandering_trader" "entity/wandering_trader/wandering_trader" VILLAGER Flesh 0.9375 false;
    "witch" "witch" "entity/witch/witch" VILLAGER Flesh 0.9375 false;
    "pig" "pig" "entity/pig/pig_temperate" PIG Flesh 1.0 false;
    "cow" "cow" "entity/cow/cow_temperate" COW Flesh 1.0 false;
    "mooshroom" "mooshroom" "entity/cow/mooshroom_red" COW Flesh 1.0 false;
    "sheep" "sheep" "entity/sheep/sheep" SHEEP Flesh 1.0 false;
    "chicken" "chicken" "entity/chicken/chicken_temperate" CHICKEN Flesh 1.0 false;
    "creeper" "creeper" "entity/creeper/creeper" CREEPER Plant 1.0 false;
    "spider" "spider" "entity/spider/spider" SPIDER Insect 1.0 false;
    "cave_spider" "cave_spider" "entity/spider/cave_spider" SPIDER Insect 0.7 false;
    "iron_golem" "iron_golem" "entity/iron_golem/iron_golem" IRON_GOLEM Metal 1.0 false;
    "slime" "slime" "entity/slime/slime" JELLY Slime 1.0 false;
    "magma_cube" "magma_cube" "entity/slime/magmacube" JELLY Magma 1.0 true;
    "horse" "horse" "entity/horse/horse_brown" HORSE Flesh 1.1 true;
    "donkey" "donkey" "entity/horse/donkey" HORSE Flesh 0.87 true;
    "mule" "mule" "entity/horse/mule" HORSE Flesh 0.92 true;
    "skeleton_horse" "skeleton_horse" "entity/horse/horse_skeleton" HORSE Bone 1.0 true;
    "zombie_horse" "zombie_horse" "entity/horse/horse_zombie" HORSE Rotten 1.0 true;
    "llama" "llama" "entity/llama/llama_creamy" LLAMA Flesh 1.0 true;
    "trader_llama" "trader_llama" "entity/llama/llama_creamy" LLAMA Flesh 1.0 true;
    "camel" "camel" "entity/camel/camel" CAMEL Flesh 1.0 true;
    "camel_husk" "camel" "entity/camel/camel_husk" CAMEL Rotten 1.0 true;
    "goat" "goat" "entity/goat/goat" GOAT Flesh 1.0 true;
    "wolf" "wolf" "entity/wolf/wolf" WOLF Flesh 1.0 true;
    "fox" "fox" "entity/fox/fox" FOX Flesh 1.0 true;
    "cat" "cat" "entity/cat/cat_tabby" CAT Flesh 0.8 true;
    "ocelot" "ocelot" "entity/cat/ocelot" CAT Flesh 1.0 true;
    "rabbit" "rabbit" "entity/rabbit/rabbit_brown" RABBIT Flesh 0.6 true;
    "polar_bear" "polar_bear" "entity/bear/polarbear" BEAR Flesh 1.2 true;
    "panda" "panda" "entity/panda/panda" PANDA Flesh 1.0 true;
    "turtle" "turtle" "entity/turtle/turtle" TURTLE Flesh 1.0 true;
    "armadillo" "armadillo" "entity/armadillo/armadillo" ARMADILLO Flesh 1.0 true;
    "hoglin" "hoglin" "entity/hoglin/hoglin" HOGLIN Flesh 1.0 true;
    "zoglin" "zoglin" "entity/hoglin/zoglin" HOGLIN Rotten 1.0 true;
    "zombie_villager" "zombie_villager" "entity/zombie_villager/zombie_villager" ILLAGER Rotten 1.0 true;
    "frostbite" "frostbite" "entity/zombie/frostbite" HUMANOID Rotten 1.0 true;
    "parched" "parched" "entity/skeleton/parched" SKELETON Bone 1.0 true;
    "pillager" "pillager" "entity/illager/pillager" ILLAGER Flesh 0.9375 true;
    "vindicator" "vindicator" "entity/illager/vindicator" ILLAGER Flesh 0.9375 true;
    "evoker" "evoker" "entity/illager/evoker" ILLAGER Flesh 0.9375 true;
    "illusioner" "illusioner" "entity/illager/illusioner" ILLAGER Flesh 0.9375 true;
    "giant" "giant" "entity/zombie/zombie" HUMANOID Rotten 6.0 true;
    "mannequin" "player" "entity/player/wide/steve" HUMANOID Flesh 0.9375 true;
    "parrot" "parrot" "entity/parrot/parrot_red_blue" PARROT Flesh 1.0 true;
    "bee" "bee" "entity/bee/bee" BEE Insect 1.0 true;
    "frog" "frog" "entity/frog/frog_temperate" FROG Flesh 1.0 true;
    "tadpole" "tadpole" "entity/tadpole/tadpole" TADPOLE Flesh 1.0 true;
    "axolotl" "axolotl" "entity/axolotl/axolotl_lucy" AXOLOTL Flesh 1.0 true;
    "squid" "squid" "entity/squid/squid" SQUID Flesh 1.0 true;
    "glow_squid" "glow_squid" "entity/squid/glow_squid" SQUID Spirit 1.0 true;
    "cod" "cod" "entity/fish/cod" COD Flesh 1.0 true;
    "salmon" "salmon" "entity/fish/salmon" SALMON Flesh 1.0 true;
    "tropical_fish" "tropical_fish_small" "entity/fish/tropical_a" TROPICAL Flesh 1.0 true;
    "pufferfish" "pufferfish_big" "entity/fish/pufferfish" PUFFERFISH Flesh 1.0 true;
    "dolphin" "dolphin" "entity/dolphin/dolphin" DOLPHIN Flesh 1.0 true;
    "bat" "bat" "entity/bat/bat" BAT Flesh 1.0 true;
    "snow_golem" "snow_golem" "entity/snow_golem/snow_golem" SNOW_GOLEM Snow 1.0 true;
    "copper_golem" "copper_golem" "entity/copper_golem/copper_golem" COPPER_GOLEM Metal 1.0 true;
    "endermite" "endermite" "entity/endermite/endermite" ENDERMITE Ender 1.0 true;
    "silverfish" "silverfish" "entity/silverfish/silverfish" SILVERFISH Insect 1.0 true;
    "phantom" "phantom" "entity/phantom/phantom" PHANTOM Rotten 1.0 true;
    "allay" "allay" "entity/allay/allay" ALLAY Spirit 1.0 true;
    "vex" "vex" "entity/illager/vex" VEX Spirit 1.0 true;
    "ghast" "ghast" "entity/ghast/ghast" GHAST Flesh 4.5 true;
    "happy_ghast" "happy_ghast" "entity/ghast/happy_ghast" HAPPY_GHAST Flesh 4.0 true;
    "sniffer" "sniffer" "entity/sniffer/sniffer" SNIFFER Flesh 1.0 true;
    "breeze" "breeze" "entity/breeze/breeze" BREEZE Spirit 1.0 true;
    "blaze" "blaze" "entity/blaze/blaze" BLAZE Fire 1.0 true;
    "wither" "wither" "entity/wither/wither" WITHER Bone 2.0 true;
    "ravager" "ravager" "entity/illager/ravager" RAVAGER Flesh 1.0 true;
    "shulker" "shulker" "entity/shulker/shulker" SHULKER Ender 1.0 true;
    "guardian" "guardian" "entity/guardian/guardian" GUARDIAN Flesh 1.0 true;
    "elder_guardian" "elder_guardian" "entity/guardian/guardian_elder" GUARDIAN Flesh 2.35 true;
    "strider" "strider" "entity/strider/strider" STRIDER Flesh 1.0 true;
    "warden" "warden" "entity/warden/warden" WARDEN Sculk 1.0 true;
    "nautilus" "nautilus" "entity/nautilus/nautilus" NAUTILUS Flesh 1.0 true;
    "zombie_nautilus" "zombie_nautilus" "entity/nautilus/zombie_nautilus" NAUTILUS Rotten 1.0 true;
    "sulfur_cube" "sulfur_cube" "entity/sulfur_cube/sulfur_cube_outer" JELLY Sulfur 1.0 true;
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
            q: Quat::euler_zyx(
                self.x_rot.into(),
                self.yz_rot[0].into(),
                self.yz_rot[1].into(),
            ),
        }
    }
    /// Where the part hangs on the trunk. A spider's abdomen does so by its near end, and not by
    /// its middle, which it turns about.
    pub fn joint(&self) -> [f32; 3] {
        if self.role != Role::Torso {
            return self.pivot;
        }
        let b = &self.boxes[0];
        let mut at: [f32; 3] = std::array::from_fn(|a| b.min[a] + f32::from(b.size[a]) * 0.5);
        at[self.long_axis()] = b.min[self.long_axis()];
        self.rest().apply(at.map(f64::from)).map(|v| v as f32)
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
        assert!(species_index("minecraft:spider").is_some());
        assert_eq!(species_index("somemod:beast"), None);
    }
    /// A spider's feet are out to its sides, each on its own.
    #[test]
    fn a_spider_stands_on_eight_feet() {
        let s = &SPECIES[species_index("minecraft:cave_spider").unwrap()];
        let feet: Vec<V3> = (s.body.parts.iter())
            .filter(|p| matches!(p.role, Role::Leg(_)))
            .map(|p| {
                let out = if p.pivot[0] < 0.0 { -15.0 } else { 15.0 };
                p.rest().apply([out, 0.0, 0.0])
            })
            .collect();
        assert_eq!(feet.len(), 8);
        for (i, f) in feet.iter().enumerate() {
            assert!(f[0].abs() > 10.0 && f[1] > 22.0 && f[1] < 26.5, "{f:?}");
            assert!(feet[..i].iter().all(|g| len(sub(*f, *g)) > 3.0));
        }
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
    /// What hovers, hangs or swims is where the game has it over its feet: how far its middle is up, in
    /// blocks, by the height of its box.
    const AIRY: [(&str, f64); 16] = [
        ("dolphin", 0.6),
        ("bee", 0.6), ("squid", 0.8), ("glow_squid", 0.8), ("bat", 0.9), ("phantom", 0.5), ("allay", 0.6), ("vex", 0.8),
        ("ghast", 4.0), ("happy_ghast", 4.0), ("breeze", 1.77), ("blaze", 1.8), ("wither", 3.5), ("pufferfish", 0.7), ("salmon", 0.4), ("guardian", 0.85),
    ];
    #[test]
    fn every_body_stands_on_the_ground() {
        for s in SPECIES {
            let (mut lowest, mut highest) = (f64::NEG_INFINITY, f64::INFINITY);
            for part in s.body.parts {
                let rest = part.rest();
                for b in part.boxes {
                    for i in 0..8 {
                        let c: V3 = std::array::from_fn(|a| f64::from(b.min[a]) + if i >> a & 1 == 1 { f64::from(b.size[a]) } else { 0.0 });
                        let y = rest.apply(c)[1];
                        (lowest, highest) = (lowest.max(y), highest.min(y));
                    }
                }
            }
            let name = s.kind.trim_start_matches("minecraft:").trim_start_matches("elder_");
            if let Some((_, tall)) = AIRY.iter().find(|a| a.0 == name) {
                let scale = if s.kind.contains("elder") { 1.0 } else { s.scale };
                let up = |y: f64| model_to_entity([0.0, y, 0.0], scale)[1];
                let middle = (up(lowest) + up(highest)) * 0.5;
                assert!((middle / tall - 0.5).abs() < 0.42, "{}: its middle is {middle} up of {tall}", s.kind);
                continue;
            }
            assert!((lowest - 24.0).abs() < 1.1, "{} ends at {lowest}", s.kind);
        }
    }
    #[test]
    fn the_largest_are_carved_coarser() {
        let of = |k: &str| &SPECIES[species_index(k).unwrap()];
        assert_eq!((of("minecraft:cow").fineness(0), of("minecraft:cow").fineness(1)), (0, 1));
        assert_eq!((of("minecraft:sniffer").fineness(0), of("minecraft:ravager").fineness(0)), (2, 1));
        assert!(!of("minecraft:snow_golem").vital() && of("minecraft:blaze").vital() && !of("minecraft:sulfur_cube").vital());
        assert!(!of("minecraft:warden").vital() && !of("minecraft:elder_guardian").vital() && of("minecraft:guardian").vital());
        assert!(of("minecraft:bat").legless() && !of("minecraft:parrot").legless());
    }
    #[test]
    fn categories() {
        assert_eq!(category("minecraft:player", false), Category::Player);
        assert_eq!(category("minecraft:zombie", true), Category::Hostile);
        assert_eq!(category("minecraft:pig", false), Category::Passive);
        assert_eq!(category("minecraft:warden", true), Category::Boss);
    }
}
