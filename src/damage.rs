//! What kind of hit it was, and how hard: from the damage type, the weapon and the source.
//!
//! Guns come through adapters ([`GunAdapter`]): each says whether a hit is its mod's, by the ids
//! that mod really uses, and how the round behaves. [`Rules::classify`] asks them first, then the
//! server's own mapping lines, then falls back to the damage type's name.
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Class {
    Blade = 0,
    Blunt = 1,
    Pierce = 2,
    Ballistic = 3,
    Blast = 4,
    /// Drowning, hunger, poison, fire: nothing is carved.
    None = 5,
}
impl Class {
    pub fn from_u8(n: u8) -> Self {
        match n {
            0 => Self::Blade,
            1 => Self::Blunt,
            2 => Self::Pierce,
            3 => Self::Ballistic,
            4 => Self::Blast,
            _ => Self::None,
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "blade" => Self::Blade,
            "blunt" => Self::Blunt,
            "pierce" | "projectile" => Self::Pierce,
            "ballistic" | "gun" => Self::Ballistic,
            "blast" | "explosion" => Self::Blast,
            "none" => Self::None,
            _ => return None,
        })
    }
}

/// What the server knows of one hit, before it is placed on a body.
#[derive(Clone, Copy, Debug, Default)]
pub struct HitInfo<'a> {
    pub damage_type: &'a str,
    /// The item in the attacker's main hand, or empty.
    pub weapon: &'a str,
    /// The type of the entity that struck (`minecraft:arrow`), or empty.
    pub direct_kind: &'a str,
    /// The source names an attacker.
    pub has_attacker: bool,
    /// The source names the entity that struck. Every real projectile's does.
    pub has_direct: bool,
    pub damage: f32,
}

/// How a hit behaves inside a body. Lengths are in texels, 16 to a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wound {
    pub class: Class,
    /// Multiplies how far it goes in.
    pub depth: f64,
    /// Multiplies how wide it is.
    pub width: f64,
    /// For a round: how much wider it leaves than it came in.
    pub exit: f64,
    /// Blocks a second given to what it hits, at a hit worth all of its health.
    pub impulse: f64,
}
impl Wound {
    pub const fn new(class: Class) -> Self {
        let (exit, impulse) = match class {
            Class::Ballistic => (2.2, 7.0),
            Class::Blast => (1.0, 13.0),
            Class::Blade => (1.0, 4.0),
            Class::Blunt => (1.0, 6.0),
            Class::Pierce => (1.0, 3.5),
            Class::None => (1.0, 0.0),
        };
        Self {
            class,
            depth: 1.0,
            width: 1.0,
            exit,
            impulse,
        }
    }
}

/// Knows one gun mod.
pub trait GunAdapter: Send + Sync {
    fn name(&self) -> &str;
    /// The round's behaviour if this hit came from this mod, else none.
    fn wound(&self, hit: &HitInfo<'_>) -> Option<Wound>;
}

/// A round's behaviour from the damage it did, when nothing says its calibre: 5 is a pistol's,
/// 9 a rifle's, 20 and more a heavy rifle's.
pub fn round(damage: f32) -> Wound {
    let d = f64::from(damage.clamp(0.0, 60.0));
    Wound {
        class: Class::Ballistic,
        depth: 0.8 + d / 10.0,
        width: (0.8 + d / 25.0).min(2.0),
        exit: (1.6 + d / 15.0).min(3.2),
        impulse: 5.0 + (d / 4.0).min(8.0),
    }
}

fn namespace(id: &str) -> &str {
    id.split_once(':').map_or("minecraft", |(ns, _)| ns)
}
fn path(id: &str) -> &str {
    id.split_once(':').map_or(id, |(_, p)| p)
}

/// The TaCZ ports for Horizon (`tacz`, `armes`, `tacz_horizon`).
///
/// They hurt through `EntityRef::hurt` with no direct entity. `tacz` asks for `tacz:bullet`,
/// which it doesn't register, so the game refuses it and the port hurts again as
/// `minecraft:arrow` or `minecraft:indirect_magic`; the gun in the shooter's hand is what tells
/// these hits apart. `armes` has its own damage types.
pub struct Tacz;
impl GunAdapter for Tacz {
    fn name(&self) -> &str {
        "tacz"
    }
    fn wound(&self, hit: &HitInfo<'_>) -> Option<Wound> {
        match hit.damage_type {
            "armes:balle" => return Some(round(hit.damage)),
            "armes:explosion" => return Some(Wound::new(Class::Blast)),
            _ => {}
        }
        if namespace(hit.damage_type) == "tacz" {
            return Some(if hit.damage_type.contains("explo") {
                Wound::new(Class::Blast)
            } else if hit.damage_type.contains("bullet") {
                let mut w = round(hit.damage);
                if hit.damage_type.contains("ignore_armor") {
                    w.depth *= 1.4;
                }
                w
            } else {
                return None;
            });
        }
        let gun = matches!(namespace(hit.weapon), "tacz" | "tacz_horizon" | "armes");
        if !gun || hit.has_direct || !hit.has_attacker {
            return None;
        }
        match hit.damage_type {
            "minecraft:arrow" => Some(round(hit.damage)),
            // The port's armour piercing share.
            "minecraft:indirect_magic" => {
                let mut w = round(hit.damage);
                w.depth *= 1.4;
                Some(w)
            }
            "minecraft:explosion" | "minecraft:player_explosion" => Some(Wound::new(Class::Blast)),
            // `tacz` deals a bayonet's blow as an ordinary attack: a stab.
            _ => None,
        }
    }
}

/// Any other gun mod: by the words in its damage type, or an "arrow" that no arrow dealt.
pub struct AnyGun;
const GUN_WORDS: [&str; 9] = [
    "bullet",
    "gunshot",
    "gun_shot",
    "firearm",
    "ballistic",
    "shotgun",
    "sniper",
    "pellet",
    "hitscan",
];
impl GunAdapter for AnyGun {
    fn name(&self) -> &str {
        "generic"
    }
    fn wound(&self, hit: &HitInfo<'_>) -> Option<Wound> {
        // `shulker_bullet` is an entity, and vanilla's damage type for it is `mob_projectile`.
        if namespace(hit.damage_type) != "minecraft"
            && GUN_WORDS.iter().any(|w| path(hit.damage_type).contains(w))
        {
            return Some(round(hit.damage));
        }
        // Or by the projectile it fires. Vanilla's shulker bullet is none.
        if namespace(hit.direct_kind) != "minecraft"
            && GUN_WORDS.iter().any(|w| path(hit.direct_kind).contains(w))
        {
            return Some(round(hit.damage));
        }
        let hitscan = hit.damage_type == "minecraft:arrow" && !hit.has_direct && hit.has_attacker;
        hitscan.then(|| round(hit.damage))
    }
}

/// One mapping line of the server's config: `"id" = "class depth width exit impulse"`.
#[derive(Clone, Debug, PartialEq)]
pub struct Mapping {
    /// A damage type or weapon id. A trailing `*` matches any ending.
    pub id: String,
    pub wound: Wound,
}
impl Mapping {
    pub fn parse(id: &str, value: &str) -> Result<Self, String> {
        let mut words = value.split_whitespace();
        let class = words.next().unwrap_or_default();
        let mut wound =
            Wound::new(Class::parse(class).ok_or_else(|| format!("unknown class {class:?}"))?);
        for (slot, name) in [
            (&mut wound.depth, "depth"),
            (&mut wound.width, "width"),
            (&mut wound.exit, "exit"),
            (&mut wound.impulse, "impulse"),
        ] {
            let Some(word) = words.next() else { break };
            let n: f64 = word
                .parse()
                .map_err(|_| format!("{name} {word:?} is no number"))?;
            if !(0.0..=50.0).contains(&n) {
                return Err(format!("{name} {n} is outside 0 to 50"));
            }
            *slot = n;
        }
        if id.is_empty() || words.next().is_some() {
            return Err("expected \"id\" = \"class [depth [width [exit [impulse]]]]\"".into());
        }
        Ok(Self {
            id: id.to_owned(),
            wound,
        })
    }
    fn matches(&self, id: &str) -> bool {
        match self.id.strip_suffix('*') {
            Some(start) => id.starts_with(start),
            None => self.id == id,
        }
    }
}

/// How this server reads hits.
#[derive(Clone)]
pub struct Rules {
    pub damage_types: Vec<Mapping>,
    pub weapons: Vec<Mapping>,
    adapters: Arc<[Arc<dyn GunAdapter>]>,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            damage_types: Vec::new(),
            weapons: Vec::new(),
            adapters: Arc::new([Arc::new(Tacz), Arc::new(AnyGun)]),
        }
    }
}
impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = self.adapters.iter().map(|a| a.name()).collect();
        f.debug_struct("Rules")
            .field("damage_types", &self.damage_types)
            .field("weapons", &self.weapons)
            .field("adapters", &names)
            .finish()
    }
}

impl Rules {
    pub fn classify(&self, hit: &HitInfo<'_>) -> Wound {
        let mapped = self
            .damage_types
            .iter()
            .find(|m| m.matches(hit.damage_type))
            .or_else(|| {
                // A gun's id says nothing of the blast its owner is standing in.
                let held = hit.has_attacker && !hit.has_direct || melee(hit.damage_type);
                (held && !hit.weapon.is_empty())
                    .then(|| self.weapons.iter().find(|m| m.matches(hit.weapon)))?
            });
        if let Some(m) = mapped {
            return m.wound;
        }
        if let Some(w) = self.adapters.iter().find_map(|a| a.wound(hit)) {
            return w;
        }
        vanilla(hit)
    }
}

fn melee(damage_type: &str) -> bool {
    matches!(
        damage_type,
        "minecraft:player_attack"
            | "minecraft:mob_attack"
            | "minecraft:mob_attack_no_aggro"
            | "minecraft:mace_smash"
            | "minecraft:spear"
            | "minecraft:sting"
    )
}

fn vanilla(hit: &HitInfo<'_>) -> Wound {
    let kind = path(hit.damage_type);
    let class = match kind {
        "player_attack" | "mob_attack" | "mob_attack_no_aggro" => return held(hit.weapon),
        "mace_smash" => {
            return Wound {
                depth: 1.4,
                width: 1.5,
                impulse: 9.0,
                ..Wound::new(Class::Blunt)
            };
        }
        "spear" | "arrow" | "trident" | "thrown" | "mob_projectile" | "sting" | "stalagmite"
        | "falling_stalactite" | "thorns" | "cactus" | "sweet_berry_bush" => Class::Pierce,
        "fall" | "fly_into_wall" | "falling_anvil" | "falling_block" | "cramming"
        | "ender_pearl" | "wind_charge" => Class::Blunt,
        "explosion"
        | "player_explosion"
        | "fireworks"
        | "fireball"
        | "unattributed_fireball"
        | "wither_skull"
        | "bad_respawn_point"
        | "sonic_boom" => Class::Blast,
        _ if kind.contains("explo") || kind.contains("blast") => Class::Blast,
        _ if namespace(hit.damage_type) != "minecraft" && hit.has_direct && hit.has_attacker => {
            Class::Pierce
        }
        _ => Class::None,
    };
    let mut w = Wound::new(class);
    match kind {
        "trident" | "spear" => (w.depth, w.width) = (1.5, 1.4),
        // A prick, not a wound.
        "thorns" | "cactus" | "sweet_berry_bush" | "sting" => w.depth = 0.3,
        _ => {}
    }
    w
}

/// A blow with `weapon` in hand.
fn held(weapon: &str) -> Wound {
    let name = path(weapon);
    if name.ends_with("pickaxe") {
        return Wound {
            depth: 1.2,
            width: 1.3,
            ..Wound::new(Class::Pierce)
        };
    }
    let mut w = Wound::new(Class::Blade);
    if name.ends_with("_axe") || name == "axe" || name.contains("battleaxe") {
        // Heavier than a sword: deeper, and it opens wider.
        (w.depth, w.width) = (1.15, 1.6);
    } else if [
        "sword", "hoe", "shears", "knife", "dagger", "katana", "scythe", "sickle",
    ]
    .iter()
    .any(|k| name.contains(k))
    {
    } else if name == "trident" || name.contains("spear") || name.contains("bayonet") {
        w = Wound {
            depth: 1.4,
            width: 1.3,
            ..Wound::new(Class::Pierce)
        };
    } else {
        // A fist, a mace, a shovel, a block, or a mob with nothing in hand.
        w = Wound::new(Class::Blunt);
        if name == "mace" {
            (w.depth, w.width) = (1.3, 1.3);
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hit<'a>(damage_type: &'a str, weapon: &'a str) -> HitInfo<'a> {
        HitInfo {
            damage_type,
            weapon,
            has_attacker: true,
            has_direct: true,
            damage: 6.0,
            ..HitInfo::default()
        }
    }
    fn class(damage_type: &str, weapon: &str) -> Class {
        Rules::default().classify(&hit(damage_type, weapon)).class
    }
    #[test]
    fn melee_goes_by_the_weapon() {
        let attack = "minecraft:player_attack";
        assert_eq!(class(attack, "minecraft:iron_sword"), Class::Blade);
        assert_eq!(class(attack, "minecraft:iron_axe"), Class::Blade);
        assert_eq!(class(attack, "minecraft:iron_pickaxe"), Class::Pierce);
        assert_eq!(class(attack, "minecraft:trident"), Class::Pierce);
        assert_eq!(class(attack, "minecraft:mace"), Class::Blunt);
        assert_eq!(class(attack, ""), Class::Blunt);
        assert_eq!(class("minecraft:mob_attack", ""), Class::Blunt);
        assert_eq!(
            class("minecraft:mace_smash", "minecraft:mace"),
            Class::Blunt
        );
    }
    #[test]
    fn the_rest_goes_by_the_damage_type() {
        for (kind, want) in [
            ("minecraft:arrow", Class::Pierce),
            ("minecraft:trident", Class::Pierce),
            ("minecraft:thrown", Class::Pierce),
            ("minecraft:fall", Class::Blunt),
            ("minecraft:falling_anvil", Class::Blunt),
            ("minecraft:explosion", Class::Blast),
            ("minecraft:player_explosion", Class::Blast),
            ("minecraft:fireworks", Class::Blast),
            ("minecraft:drown", Class::None),
            ("minecraft:starve", Class::None),
            ("minecraft:on_fire", Class::None),
            ("minecraft:magic", Class::None),
        ] {
            assert_eq!(class(kind, ""), want, "{kind}");
        }
    }
    #[test]
    fn a_bow_shot_stays_an_arrow_with_a_gun_in_hand() {
        // A real arrow names itself as the direct entity.
        assert_eq!(
            class("minecraft:arrow", "tacz:modern_kinetic_gun"),
            Class::Pierce
        );
    }
    #[test]
    fn tacz_rounds_are_found_behind_their_fallback_types() {
        let shot = |damage_type, weapon| {
            let h = HitInfo {
                has_direct: false,
                ..hit(damage_type, weapon)
            };
            Rules::default().classify(&h)
        };
        let gun = "tacz:modern_kinetic_gun";
        assert_eq!(shot("minecraft:arrow", gun).class, Class::Ballistic);
        assert_eq!(
            shot("minecraft:indirect_magic", gun).class,
            Class::Ballistic
        );
        assert_eq!(shot("armes:balle", "").class, Class::Ballistic);
        assert_eq!(shot("armes:explosion", "").class, Class::Blast);
        assert_eq!(shot("tacz:bullet", "").class, Class::Ballistic);
        assert!(shot("tacz:bullet_ignore_armor", "").depth > shot("tacz:bullet", "").depth);
        // A witch's potion is no bullet.
        assert_eq!(
            shot("minecraft:indirect_magic", "minecraft:stick").class,
            Class::None
        );
    }
    #[test]
    fn other_guns_are_guessed() {
        let mut h = hit("someguns:shotgun_pellet", "");
        assert_eq!(Rules::default().classify(&h).class, Class::Ballistic);
        h.damage_type = "minecraft:arrow";
        h.has_direct = false;
        assert_eq!(Rules::default().classify(&h).class, Class::Ballistic);
        let shot = HitInfo {
            direct_kind: "someguns:bullet",
            ..hit("minecraft:mob_projectile", "")
        };
        assert_eq!(Rules::default().classify(&shot).class, Class::Ballistic);
        let shulker = HitInfo {
            direct_kind: "minecraft:shulker_bullet",
            ..shot
        };
        assert_eq!(Rules::default().classify(&shulker).class, Class::Pierce);
        // A dispenser's or ownerless "arrow" with no arrow is left alone.
        h.has_attacker = false;
        assert_eq!(Rules::default().classify(&h).class, Class::Pierce);
    }
    #[test]
    fn heavier_rounds_do_more() {
        let (pistol, rifle, heavy) = (round(5.0), round(9.0), round(30.0));
        assert!(pistol.depth < rifle.depth && rifle.depth < heavy.depth);
        assert!(pistol.exit < heavy.exit && pistol.impulse < heavy.impulse);
    }
    #[test]
    fn the_servers_mapping_comes_first() {
        let rules = Rules {
            damage_types: vec![Mapping::parse("mygun:*", "gun 2 1.5").unwrap()],
            weapons: vec![Mapping::parse("mymod:chainsaw", "blade 3").unwrap()],
            ..Rules::default()
        };
        let w = rules.classify(&hit("mygun:rail", ""));
        assert_eq!((w.class, w.depth, w.width), (Class::Ballistic, 2.0, 1.5));
        let w = rules.classify(&hit("minecraft:player_attack", "mymod:chainsaw"));
        assert_eq!((w.class, w.depth), (Class::Blade, 3.0));
        // The chainsaw in hand doesn't turn the arrow its owner shot into a blade.
        let w = rules.classify(&hit("minecraft:arrow", "mymod:chainsaw"));
        assert_eq!(w.class, Class::Pierce);
        assert!(Mapping::parse("a", "sharp").is_err());
        assert!(Mapping::parse("a", "gun x").is_err());
        assert!(Mapping::parse("a", "gun 99").is_err());
        assert!(Mapping::parse("a", "gun 1 1 1 1 1").is_err());
    }
}
