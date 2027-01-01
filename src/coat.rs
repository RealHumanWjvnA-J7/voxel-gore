//! Which texture an animal wears, from its own saved data: species come in climates, colours and
//! breeds, and a body on the ground should be the animal that died.
use mod_api::{Compound, Tag};

/// `kind`'s own texture, or none for the species' usual one. A baby's is this with `_baby` after.
pub fn coat(kind: &str, data: &Compound) -> Option<String> {
    let text = |key: &str| match data.get(&key.into()) {
        Some(Tag::String(s)) => s.to_string().ok(),
        _ => None,
    };
    let number = |key: &str| match data.get(&key.into()) {
        Some(Tag::Int(n)) => usize::try_from(*n).ok(),
        Some(Tag::Byte(n)) => usize::try_from(*n).ok(),
        _ => None,
    };
    // A data pack's own variant has a texture this can't know.
    let variant = || {
        let v = text("variant")?;
        let name = v.strip_prefix("minecraft:").unwrap_or(&v);
        (!name.contains(':')).then(|| name.to_owned())
    };
    let name = kind.strip_prefix("minecraft:")?;
    Some(match name {
        "cow" | "pig" | "chicken" => match variant()?.as_str() {
            v @ ("cold" | "warm") => format!("entity/{name}/{name}_{v}"),
            _ => return None,
        },
        "mooshroom" if text("Type")? == "brown" => "entity/cow/mooshroom_brown".into(),
        "wolf" => {
            let breed = match variant().as_deref() {
                None | Some("pale") => String::new(),
                Some(v) => format!("_{v}"),
            };
            let tame = if data.contains_key(&"Owner".into()) {
                "_tame"
            } else {
                ""
            };
            format!("entity/wolf/wolf{breed}{tame}")
        }
        "cat" => format!("entity/cat/cat_{}", variant()?),
        "fox" if text("Type")? == "snow" => "entity/fox/fox_snow".into(),
        "horse" => {
            const COLORS: [&str; 7] = [
                "white",
                "creamy",
                "chestnut",
                "brown",
                "black",
                "gray",
                "darkbrown",
            ];
            // The markings are in the higher bits.
            let color = COLORS.get(number("Variant")? & 255)?;
            format!("entity/horse/horse_{color}")
        }
        "llama" | "trader_llama" => {
            let color = ["creamy", "white", "brown", "gray"].get(number("Variant")?)?;
            format!("entity/llama/llama_{color}")
        }
        "rabbit" => {
            let coat = match number("RabbitType")? {
                1 => "white",
                2 => "black",
                3 => "white_splotched",
                4 => "gold",
                5 => "salt",
                99 => "caerbannog",
                _ => return None,
            };
            format!("entity/rabbit/rabbit_{coat}")
        }
        "frog" => match variant()?.as_str() {
            v @ ("cold" | "warm") => format!("entity/frog/frog_{v}"),
            _ => return None,
        },
        "zombie_nautilus" if variant()? == "warm" => "entity/nautilus/zombie_nautilus_coral".into(),
        "axolotl" => {
            let color = ["lucy", "wild", "gold", "cyan", "blue"].get(number("Variant")?)?;
            format!("entity/axolotl/axolotl_{color}")
        }
        "parrot" => {
            let color = ["red_blue", "blue", "green", "yellow_blue", "grey"].get(number("Variant")?)?;
            format!("entity/parrot/parrot_{color}")
        }
        "shulker" => {
            const DYES: [&str; 16] = [
                "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple",
                "blue", "brown", "green", "red", "black",
            ];
            // One that was never dyed has a number past them.
            format!("entity/shulker/shulker_{}", DYES.get(number("Color")?)?)
        }
        "copper_golem" => match text("weather_state")?.as_str() {
            w @ ("exposed" | "weathered" | "oxidized") => format!("entity/copper_golem/copper_golem_{w}"),
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animals_keep_their_coats() {
        let one = |kind: &str, key: &str, tag: Tag| coat(kind, &[(key.into(), tag)].into());
        let text = |s: &str| Tag::String(s.into());
        let cow = one("minecraft:cow", "variant", text("minecraft:cold"));
        assert_eq!(cow.as_deref(), Some("entity/cow/cow_cold"));
        assert_eq!(
            one("minecraft:cow", "variant", text("minecraft:temperate")),
            None
        );
        assert_eq!(one("minecraft:cow", "variant", text("mymod:blue")), None);
        let horse = one("minecraft:horse", "Variant", Tag::Int(4 | 2 << 8));
        assert_eq!(horse.as_deref(), Some("entity/horse/horse_black"));
        assert_eq!(one("minecraft:horse", "Variant", Tag::Int(-1)), None);
        let wolf = one("minecraft:wolf", "variant", text("minecraft:ashen"));
        assert_eq!(wolf.as_deref(), Some("entity/wolf/wolf_ashen"));
        let parrot = one("minecraft:parrot", "Variant", Tag::Int(2));
        assert_eq!(parrot.as_deref(), Some("entity/parrot/parrot_green"));
        let shulker = |n| one("minecraft:shulker", "Color", Tag::Byte(n));
        assert_eq!((shulker(14).as_deref(), shulker(16)), (Some("entity/shulker/shulker_red"), None));
        let golem = one("minecraft:copper_golem", "weather_state", text("oxidized"));
        assert_eq!(golem.as_deref(), Some("entity/copper_golem/copper_golem_oxidized"));
        assert_eq!(coat("minecraft:zombie", &Compound::new()), None);
    }
}
