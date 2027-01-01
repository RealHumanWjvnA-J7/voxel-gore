//! The two sets of options: the server's rules (a file per world) and each client's looks (the
//! mod's page in Options > Mods). Each has presets, and every option can be set over them.
use std::sync::atomic::{AtomicBool, Ordering};
use crate::damage::{Mapping, Rules};
use crate::model::{Category, Tissue};
use mod_api::SettingSpecBuilder;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Preset {
    Off,
    Low,
    Medium,
    High,
    Extreme,
}
impl Preset {
    pub const NAMES: [&str; 5] = ["off", "low", "medium", "high", "extreme"];
    const ALL: [Self; 5] = [
        Self::Off,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Extreme,
    ];
    fn parse(s: &str) -> Option<Self> {
        let at = Self::NAMES.iter().position(|n| *n == s)?;
        Some(Self::ALL[at])
    }
    fn pick<T: Copy>(self, by: [T; 5]) -> T {
        by[self as usize]
    }
}

/// Seconds that never pass: a body lies until it has to make room for a new one.
pub const FOREVER: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ragdolls {
    Off,
    /// Loose pieces, no joints.
    Simple,
    Jointed,
}

/// The server's rules.
#[derive(Clone, Debug)]
pub struct Server {
    pub preset: Preset,
    /// Multiplies every hit's share of the victim's health before it is carved.
    pub severity: f64,
    pub dismember: bool,
    /// Hits carve bodies that already lie.
    pub cut_bodies: bool,
    /// Players shove bodies as they walk into them.
    pub push_bodies: bool,
    /// Players can pick bodies up.
    pub carry_bodies: bool,
    /// Fire and lava char them.
    pub burn_bodies: bool,
    /// Mobs with a body live and die by their vitals: weapons alone don't kill by health.
    pub vitals: bool,
    /// Those that can't stay up fall alive, and may get up again.
    pub knockdowns: bool,
    /// The dead burst on a very long fall, and a heavy blow crushes what it kills.
    pub burst: bool,
    pub hang_chance: f64,
    pub ragdolls: Ragdolls,
    pub impulse: f64,
    /// How long a body whose brain is whole goes on moving of itself, in seconds. 0 is limp.
    pub struggle: f64,
    /// [`FOREVER`] for bodies that only make room for new ones.
    pub chunk_seconds: u32,
    pub max_bodies: usize,
    pub voxel_size: u8,
    /// Voxels half as big as `voxel_size` says.
    pub double_detail: bool,
    pub voxels_per_tick: usize,
    pub heal: bool,
    pub regrow_limbs: bool,
    pub leg_loss: bool,
    pub arm_loss: bool,
    pub players: bool,
    pub passive: bool,
    pub hostile: bool,
    pub bosses: bool,
    pub hits: Rules,
}
impl Server {
    pub fn preset(preset: Preset) -> Self {
        Self {
            preset,
            severity: preset.pick([0.0, 0.6, 1.0, 1.25, 1.75]),
            dismember: preset >= Preset::Medium,
            cut_bodies: true,
            push_bodies: true,
            carry_bodies: true,
            burn_bodies: true,
            vitals: preset != Preset::Off,
            knockdowns: preset != Preset::Off,
            burst: preset >= Preset::Medium,
            hang_chance: preset.pick([0.0, 0.0, 0.6, 0.5, 0.3]),
            ragdolls: if preset == Preset::Off {
                Ragdolls::Off
            } else {
                Ragdolls::Jointed
            },
            impulse: preset.pick([0.0, 0.8, 1.0, 1.2, 1.7]),
            struggle: preset.pick([0.0, 4.0, 6.0, 8.0, 11.0]),
            chunk_seconds: preset.pick([0, 120, 300, 600, 1200]),
            max_bodies: preset.pick([0, 16, 48, 96, 160]),
            voxel_size: 1,
            double_detail: false,
            voxels_per_tick: preset.pick([0, 1500, 4000, 8000, 16_000]),
            heal: true,
            regrow_limbs: true,
            leg_loss: true,
            arm_loss: true,
            players: true,
            passive: true,
            hostile: true,
            bosses: true,
            hits: Rules::default(),
        }
    }
    pub fn on(&self, c: Category) -> bool {
        self.preset != Preset::Off
            && match c {
                Category::Player => self.players,
                Category::Passive => self.passive,
                Category::Hostile => self.hostile,
                Category::Boss => self.bosses,
            }
    }
    /// The voxel size new wounds and bodies get, as `voxel::SIZES` numbers it: half as big when
    /// the world's rules or the settings page of the player who hosts it ask for double detail.
    pub fn voxels(&self) -> u8 {
        let double = self.double_detail || HOST_DOUBLE.load(Ordering::Relaxed);
        self.voxel_size - u8::from(double)
    }
    /// How long bodies struggle, unless the player who hosts the world wants them limp.
    pub fn struggles(&self) -> f64 {
        if HOST_LIMP.load(Ordering::Relaxed) { 0.0 } else { self.struggle }
    }

    /// Reads the config file's text. What can't be read keeps the preset's value and is named in
    /// the second answer.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let mut lines = Vec::new();
        let mut section = String::new();
        for (n, line) in text.lines().enumerate() {
            let line = without_comment(line).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_owned();
            } else if let Some((key, value)) = split_pair(line) {
                lines.push((n + 1, section.clone(), key, value));
            } else {
                problems.push(format!("line {}: expected key = value", n + 1));
            }
        }
        let preset = lines
            .iter()
            .find(|(_, s, k, _)| s.is_empty() && k == "preset");
        let mut out = Self::preset(match preset {
            Some((n, _, _, v)) => Preset::parse(v).unwrap_or_else(|| {
                problems.push(format!("line {n}: no preset {v:?}"));
                Preset::Medium
            }),
            None => Preset::Medium,
        });
        for (n, section, key, value) in &lines {
            let set = match section.as_str() {
                "" if key == "preset" => Ok(()),
                "" => out.set(key, value),
                "damage_types" => Mapping::parse(key, value).map(|m| out.hits.damage_types.push(m)),
                "weapons" => Mapping::parse(key, value).map(|m| out.hits.weapons.push(m)),
                _ => Err(format!("no section [{section}]")),
            };
            if let Err(why) = set {
                problems.push(format!("line {n}: {why}"));
            }
        }
        (out, problems)
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        // `preset` anywhere keeps the preset's value.
        if value == "preset" {
            return Ok(());
        }
        fn number(value: &str, min: f64, max: f64) -> Result<f64, String> {
            let n: f64 = value
                .parse()
                .map_err(|_| format!("{value:?} is no number"))?;
            if (min..=max).contains(&n) {
                Ok(n)
            } else {
                Err(format!("{n} is outside {min} to {max}"))
            }
        }
        fn yes(value: &str) -> Result<bool, String> {
            value
                .parse()
                .map_err(|_| format!("{value:?} is not true or false"))
        }
        match key {
            "severity" => self.severity = number(value, 0.0, 10.0)?,
            "dismemberment" => self.dismember = yes(value)?,
            "mutilate_bodies" => self.cut_bodies = yes(value)?,
            "push_bodies" => self.push_bodies = yes(value)?,
            "carry_bodies" => self.carry_bodies = yes(value)?,
            "burn_bodies" => self.burn_bodies = yes(value)?,
            "vitals" => self.vitals = yes(value)?,
            "knockdowns" => self.knockdowns = yes(value)?,
            "bursting" => self.burst = yes(value)?,
            "tendon_chance" => self.hang_chance = number(value, 0.0, 1.0)?,
            "ragdolls" => {
                self.ragdolls = match value {
                    "off" => Ragdolls::Off,
                    "simple" => Ragdolls::Simple,
                    "jointed" => Ragdolls::Jointed,
                    _ => return Err(format!("ragdolls is off, simple or jointed, not {value:?}")),
                }
            }
            "impulse" => self.impulse = number(value, 0.0, 10.0)?,
            "struggle_seconds" => self.struggle = number(value, 0.0, 60.0)?,
            "chunk_seconds" if value == "forever" => self.chunk_seconds = FOREVER,
            "chunk_seconds" => self.chunk_seconds = number(value, 0.0, 86_400.0)? as u32,
            "max_bodies" => self.max_bodies = number(value, 0.0, 512.0)? as usize,
            "voxel_size" => {
                self.voxel_size = match value {
                    "1" => 1,
                    "2" => 2,
                    _ => return Err("voxel_size is 1 or 2".into()),
                }
            }
            "double_detail" => self.double_detail = yes(value)?,
            "voxels_per_tick" => {
                self.voxels_per_tick = number(value, 0.0, 1_000_000.0)? as usize;
            }
            "wounds_heal" => self.heal = yes(value)?,
            "limbs_regrow" => self.regrow_limbs = yes(value)?,
            "leg_loss_slows" => self.leg_loss = yes(value)?,
            "arm_loss_drops_item" => self.arm_loss = yes(value)?,
            "players" => self.players = yes(value)?,
            "passive_mobs" => self.passive = yes(value)?,
            "hostile_mobs" => self.hostile = yes(value)?,
            "bosses" => self.bosses = yes(value)?,
            _ => return Err(format!("no option {key:?}")),
        }
        Ok(())
    }
}

/// `line` up to a `#` outside quotes.
fn without_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}
fn split_pair(line: &str) -> Option<(String, String)> {
    let (key, rest) = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => line.split_once('=').map(|(k, _)| (k, &line[k.len()..]))?,
    };
    let value = rest.trim_start().strip_prefix('=')?.trim();
    let value = match value.strip_prefix('"') {
        Some(v) => v.strip_suffix('"')?,
        None => value,
    };
    (!key.trim().is_empty() && !value.is_empty() && !value.contains('"'))
        .then(|| (key.trim().to_owned(), value.to_owned()))
}

/// Double detail on this process's own settings page. A world played alone or opened to friends is
/// run by the same process, so there it counts as a rule; a dedicated server has no such page.
pub static HOST_DOUBLE: AtomicBool = AtomicBool::new(false);
/// The same for bodies that don't struggle.
pub static HOST_LIMP: AtomicBool = AtomicBool::new(false);

/// The file each world starts with.
pub const DEFAULT_TEXT: &str = include_str!("default_rules.toml");

/// One client's looks. Nothing here reaches the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Client {
    pub preset: Preset,
    /// None lets each creature bleed its own colour.
    pub blood: Option<u32>,
    /// Blood particles for a hit worth all of the victim's health.
    pub particles: f64,
    pub particle_size: f32,
    /// The most drops in the air, and the most block faces with blood on them.
    pub drops: usize,
    pub faces: usize,
    /// Cells of blood along a block's side.
    pub cells: i32,
    /// Ticks between two steps of its flow.
    pub every: u32,
    /// Ticks it stays, or 0 for good.
    pub stays: u32,
    /// Multiplies the bits a wound throws out; 0 is none.
    pub gibs: f64,
    pub most_gibs: usize,
    pub gibs_stay: u32,
    pub guts: bool,
    /// Bodies in worlds this player hosts struggle as they die.
    pub struggle: bool,
    /// Blood stays where it lands.
    pub pools: bool,
    /// Blood in cells half as big, and bodies too in worlds this player hosts.
    pub double: bool,
    /// Rain and water carry it off.
    pub wash: bool,
    /// Stumps spray in the beat of the heart.
    pub arteries: bool,
    /// Feet and dragged bodies carry it along.
    pub prints: bool,
    /// Blood sticks to bodies, clothes and blades.
    pub soiled: bool,
    /// How loud wounds are, 0 to 2.
    pub sounds: f32,
    pub wounds: bool,
    pub dismember: bool,
    pub ragdolls: bool,
    pub max_bodies: usize,
    pub distance: f64,
    pub players: bool,
    pub passive: bool,
    pub hostile: bool,
    pub bosses: bool,
}
/// The settings page's own colours, in the order of its choices after "natural".
const COLORS: [u32; 5] = [0x8A_0303, 0x2F_8F2A, 0x1E_4FC8, 0x10_1010, 0xF2_F2F2];
/// The blood of flesh when nothing else is chosen.
pub const NATURAL: u32 = 0x8A_0303;

impl Client {
    pub fn on(&self, c: Category) -> bool {
        self.preset != Preset::Off
            && match c {
                Category::Player => self.players,
                Category::Passive => self.passive,
                Category::Hostile => self.hostile,
                Category::Boss => self.bosses,
            }
    }
    /// How far off blood is seen. A shot's victim is often further than bodies are drawn.
    pub fn blood_distance(&self) -> f64 {
        (self.distance * 2.0).min(160.0)
    }
    /// The colour of what comes out of `tissue`. The player's own choice covers all that bleeds;
    /// bone chips and metal keep theirs.
    pub fn color(&self, tissue: Tissue) -> u32 {
        match self.blood {
            Some(c) if tissue.bleeds() => c,
            _ => tissue.fluid().unwrap_or(NATURAL),
        }
    }

    /// Reads the page through `read`, which answers a setting's kept text, or none.
    pub fn read(read: impl Fn(&str) -> Option<String>) -> Self {
        let specs = settings();
        let value = |key: &str| {
            let spec = specs.iter().map(|b| &b.spec).find(|s| s.key == key);
            spec.map(|s| s.read(read(key).as_deref()))
        };
        use mod_api::SettingValue as V;
        let choice = |key: &str| match value(key) {
            Some(V::Choice(n)) => n,
            _ => 0,
        };
        let number = |key: &str| match value(key) {
            Some(V::Range(n)) => n,
            _ => 0.0,
        };
        let on = |key: &str| matches!(value(key), Some(V::Toggle(true)));
        let preset = Preset::ALL[choice("preset").min(4)];
        // "As the preset", on, off.
        let over = |key: &str, preset: bool| match choice(key) {
            1 => true,
            2 => false,
            _ => preset,
        };
        // 0 is "as the preset".
        let count = |key: &str, preset: f64| match number(key) {
            n if n > 0.0 => n,
            _ => preset,
        };
        let blood = match choice("blood.color") {
            0 => None,
            n if n <= COLORS.len() => Some(COLORS[n - 1]),
            _ => match value("blood.custom") {
                Some(V::Color(c)) => Some(c),
                _ => None,
            },
        };
        let double = on("double_detail");
        // Double detail halves them, down to the finest.
        let cells = match choice("blood.resolution") {
            0 => 16,
            n => 4 << n.min(4),
        };
        let cells = if double { (cells * 2).min(64) } else { cells };
        Self {
            preset,
            blood,
            particles: preset.pick([0.0, 25.0, 70.0, 130.0, 260.0]) * number("blood.amount"),
            particle_size: (preset.pick([0.0, 0.8, 1.0, 1.15, 1.4]) * number("blood.size")) as f32,
            drops: count("blood.max_drops", preset.pick([0.0, 400.0, 1200.0, 2500.0, 5000.0])) as usize,
            faces: count("blood.max_stains", preset.pick([0.0, 300.0, 1000.0, 2000.0, 3500.0])) as usize,
            cells,
            every: 1 << choice("blood.rate").min(3),
            stays: (number("blood.minutes") * 1200.0) as u32,
            gibs: preset.pick([0.0, 0.5, 1.0, 1.6, 2.5]) * number("bits.amount"),
            most_gibs: preset.pick([0, 80, 250, 500, 1200]),
            gibs_stay: (number("bits.seconds") * 20.0) as u32,
            guts: on("bits.guts"),
            struggle: on("body.struggle"),
            pools: over("blood.pools", preset >= Preset::Medium),
            wash: on("blood.wash"),
            arteries: on("blood.arteries"),
            prints: on("blood.prints"),
            soiled: on("body.soiled"),
            sounds: number("body.sounds") as f32,
            double,
            wounds: over("body.wounds", preset != Preset::Off),
            dismember: over("body.dismemberment", preset >= Preset::Medium),
            ragdolls: over("body.ragdolls", preset != Preset::Off),
            max_bodies: count(
                "performance.max_bodies",
                preset.pick([0.0, 12.0, 32.0, 64.0, 128.0]),
            ) as usize,
            distance: count(
                "performance.distance",
                preset.pick([0.0, 32.0, 48.0, 64.0, 96.0]),
            ),
            players: on("who.players"),
            passive: on("who.passive"),
            hostile: on("who.hostile"),
            bosses: on("who.bosses"),
        }
    }
}

/// The settings page.
pub fn settings() -> Vec<mod_api::BuiltSettingSpec> {
    let mut b = SettingSpecBuilder::new("voxel_gore");
    let names = |group: &'static str, all: &'static [&'static str]| {
        all.iter()
            .map(move |n| format!("voxel_gore.choice.{group}.{n}"))
    };
    let over = || names("override", &["preset", "on", "off"]);
    b.choice("preset", names("preset", &Preset::NAMES), 2);
    b.toggle("double_detail", false);
    b.group("blood", |b| {
        b.choice(
            "color",
            names(
                "color",
                &[
                    "natural", "red", "green", "blue", "black", "white", "custom",
                ],
            ),
            0,
        );
        b.color("custom", NATURAL);
        b.range("amount", 0.0, 4.0, 0.1, 1.0);
        b.range("size", 0.2, 3.0, 0.1, 1.0);
        b.choice("pools", over(), 0);
        b.toggle("wash", true);
        b.toggle("arteries", true);
        b.toggle("prints", true);
        b.range("minutes", 0.0, 60.0, 1.0, 10.0);
        b.choice("resolution", names("resolution", &["auto", "8", "16", "32", "64"]), 0);
        b.choice("rate", names("rate", &["20", "10", "5", "2"]), 0);
        b.range("max_drops", 0.0, 8000.0, 100.0, 0.0);
        b.range("max_stains", 0.0, 4000.0, 100.0, 0.0);
    });
    b.group("bits", |b| {
        b.range("amount", 0.0, 4.0, 0.1, 1.0);
        b.toggle("guts", true);
        b.range("seconds", 5.0, 600.0, 5.0, 60.0);
    });
    b.group("body", |b| {
        b.choice("wounds", over(), 0);
        b.choice("dismemberment", over(), 0);
        b.choice("ragdolls", over(), 0);
        b.toggle("struggle", true);
        b.toggle("soiled", true);
        b.range("sounds", 0.0, 2.0, 0.1, 1.0);
    });
    b.group("who", |b| {
        b.toggle("players", true);
        b.toggle("passive", true);
        b.toggle("hostile", true);
        b.toggle("bosses", true);
    });
    b.group("performance", |b| {
        b.range("max_bodies", 0.0, 128.0, 4.0, 0.0);
        b.range("distance", 0.0, 128.0, 8.0, 0.0);
    });
    b.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::Class;
    use mod_api::SettingSpec;

    fn specs() -> impl Iterator<Item = SettingSpec> {
        settings().into_iter().map(|b| b.spec)
    }

    #[test]
    fn the_shipped_file_is_the_medium_preset() {
        let (rules, problems) = Server::parse(DEFAULT_TEXT);
        assert_eq!(problems, Vec::<String>::new());
        let medium = Server::preset(Preset::Medium);
        assert_eq!(format!("{rules:?}"), format!("{medium:?}"));
    }
    #[test]
    fn options_go_over_the_preset_wherever_it_stands() {
        let text = "dismemberment = false\n# a note\npreset = \"extreme\" # loud\nmax_bodies = 7\n\
                    [damage_types]\n\"mygun:*\" = \"gun 2 1.5\"\n[weapons]\n\"a:saw\" = \"blade\"";
        let (rules, problems) = Server::parse(text);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(rules.preset, Preset::Extreme);
        assert!(!rules.dismember);
        assert_eq!((rules.max_bodies, rules.chunk_seconds), (7, 1200));
        assert_eq!(Server::parse("chunk_seconds = \"forever\"").0.chunk_seconds, FOREVER);
        assert!(Server::preset(Preset::Medium).chunk_seconds >= 300);
        assert_eq!(rules.hits.damage_types[0].wound.class, Class::Ballistic);
        assert_eq!(rules.hits.weapons[0].id, "a:saw");
    }
    #[test]
    fn double_detail_halves_either_size() {
        for (text, size) in [
            ("", 1),
            ("double_detail = true", 0),
            ("voxel_size = 2", 2),
            ("voxel_size = 2\ndouble_detail = true", 1),
        ] {
            let (rules, problems) = Server::parse(text);
            assert_eq!((rules.voxels(), problems.len()), (size, 0), "{text}");
        }
        assert!(!Client::read(|_| None).double);
    }
    #[test]
    fn mistakes_are_named_and_change_nothing() {
        let text = "preset = \"loud\"\nmax_bodies = many\ntendon_chance = 3\nwhat = 1\nnonsense\n\
                    voxel_size = 3\n[guns]\na = 1\n[damage_types]\n\"x\" = \"sharp\"";
        let (rules, problems) = Server::parse(text);
        assert_eq!(problems.len(), 8, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("line 5:")));
        let medium = Server::preset(Preset::Medium);
        assert_eq!(format!("{rules:?}"), format!("{medium:?}"));
    }
    #[test]
    fn off_is_off() {
        let rules = Server::preset(Preset::Off);
        assert!(!rules.on(Category::Player) && !rules.on(Category::Hostile));
        let looks = Client::read(|k| (k == "preset").then(|| choice_text("preset", 0)));
        assert_eq!(looks.preset, Preset::Off);
        assert!(!looks.on(Category::Passive));
    }
    fn choice_text(key: &str, n: usize) -> String {
        let spec = specs().find(|s| s.key == key).unwrap();
        spec.store(mod_api::SettingValue::Choice(n)).unwrap()
    }
    #[test]
    fn the_page_is_one_the_registrar_takes() {
        for spec in specs() {
            assert_eq!(spec.check(), Ok(()), "{}", spec.key);
        }
    }
    #[test]
    fn every_label_and_choice_has_its_english_text() {
        let lang = include_str!("../assets/voxel_gore/lang/en_us.json");
        for b in settings() {
            let mut keys = vec![b.spec.label.clone()];
            keys.extend(b.spec.tooltip.clone());
            keys.extend(b.category.clone());
            if let mod_api::SettingKind::Choice { options, .. } = &b.spec.kind {
                keys.extend(options.iter().cloned());
            }
            for key in keys {
                assert!(lang.contains(&format!("\"{key}\"")), "{key}");
            }
        }
    }
    #[test]
    fn a_client_reads_its_page() {
        let looks = Client::read(|_| None);
        assert_eq!(looks.preset, Preset::Medium);
        assert_eq!(
            (looks.max_bodies, looks.pools, looks.blood),
            (32, true, None)
        );
        assert_eq!(looks.color(Tissue::Flesh), NATURAL);
        assert_ne!(looks.color(Tissue::Plant), NATURAL);
        let looks = Client::read(|k| match k {
            "blood.color" => Some(choice_text(k, 5)),
            "blood.pools" => Some(choice_text(k, 2)),
            _ => None,
        });
        assert!(!looks.pools);
        assert_eq!(looks.color(Tissue::Plant), 0xF2_F2F2);
        assert_ne!(looks.color(Tissue::Bone), 0xF2_F2F2);
    }
}
