//! What a creature is at this moment, in a word, for who looks at it.
//!
//! Most mobs have goals, whose names the game tells. Those that think with a brain instead (villagers,
//! piglins, goats) have none: theirs is told by what can be seen of them, the hour and their work.
use super::{V3, len, sub};
use crate::vitals::Act;
use mod_api::{EntityRef, ServerHost, Tag};

/// Words in the names of goals, and what they come down to. The first that fits counts, so what
/// matters more stands first. `_` and capitals are left out of the names.
const WORDS: [(&str, Act); 54] = [
    ("swell", Act::Exploding),
    ("fleesun", Act::Hiding),
    ("restrictsun", Act::Hiding),
    ("panic", Act::Fleeing),
    ("avoid", Act::Fleeing),
    ("flee", Act::Fleeing),
    ("bowattack", Act::Shooting),
    ("rangedattack", Act::Shooting),
    ("crossbow", Act::Shooting),
    ("tridentattack", Act::Shooting),
    ("shoot", Act::Shooting),
    ("fireball", Act::Shooting),
    ("spell", Act::Casting),
    ("attack", Act::Fighting),
    ("leap", Act::Fighting),
    ("strike", Act::Fighting),
    ("breed", Act::Breeding),
    ("layegg", Act::Laying),
    ("growcrop", Act::Farming),
    ("raidgarden", Act::Eating),
    ("eat", Act::Eating),
    ("pollinate", Act::Pollinating),
    ("knownflower", Act::Pollinating),
    ("hive", Act::GoingHome),
    ("gohome", Act::GoingHome),
    ("takeblock", Act::Carrying),
    ("leaveblock", Act::Carrying),
    ("mergewithstone", Act::Hiding),
    ("wakeupfriends", Act::Calling),
    ("offerflower", Act::Giving),
    ("beg", Act::Begging),
    ("tempt", Act::Following),
    ("caravan", Act::Following),
    ("sleep", Act::Sleeping),
    ("sit", Act::Sitting),
    ("follow", Act::Following),
    ("play", Act::Playing),
    ("defendvillage", Act::Guarding),
    ("tradewith", Act::Trading),
    ("interact", Act::Talking),
    ("useitem", Act::Drinking),
    ("breathair", Act::Swimming),
    ("swim", Act::Swimming),
    ("gotowater", Act::Swimming),
    ("float", Act::Swimming),
    ("findwater", Act::Wandering),
    ("stroll", Act::Wandering),
    ("wander", Act::Wandering),
    ("travel", Act::Wandering),
    ("goto", Act::Wandering),
    ("village", Act::Wandering),
    ("walk", Act::Wandering),
    ("look", Act::Looking),
    ("stand", Act::Looking),
];

/// What goals with these names come down to, or none when none of them says anything.
pub fn by_goals<'a>(names: impl Iterator<Item = &'a str>) -> Option<Act> {
    let best = names.filter_map(|name| {
        let plain: String = name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
        WORDS.iter().position(|(word, _)| plain.contains(word))
    });
    best.min().map(|i| WORDS[i].1)
}
/// What one does that uses this item.
fn by_item(id: &str, eaten: bool) -> Act {
    match id.trim_start_matches("minecraft:") {
        "bow" | "crossbow" | "trident" => Act::Shooting,
        "shield" => Act::Blocking,
        "potion" | "milk_bucket" | "honey_bottle" | "ominous_bottle" => Act::Drinking,
        _ if eaten => Act::Eating,
        _ => Act::Using,
    }
}
/// What a villager is at by the hour (`Schedule.VILLAGER_DEFAULT`), where it stands and whether it moves.
fn by_the_hour(time: i64, trade: &str, at_work: bool, on_field: bool, moves: bool) -> Act {
    let works = !matches!(trade.trim_start_matches("minecraft:"), "none" | "nitwit" | "");
    let farmer = trade.ends_with(":farmer");
    match time.rem_euclid(24_000) {
        12_000.. => if moves { Act::GoingHome } else { Act::Resting },
        2_000..9_000 if farmer && (on_field || at_work) => Act::Farming,
        2_000..9_000 if works && at_work => Act::Working,
        9_000..11_000 if !moves => Act::Talking,
        _ if moves => Act::Wandering,
        _ => Act::Idle,
    }
}
/// The block a villager works at, by its saved memories.
fn job_site(host: &mut dyn ServerHost, e: EntityRef) -> Option<V3> {
    let inner = |t: &Tag, key: &str| match t {
        Tag::Compound(c) => c.get(&key.into()).cloned(),
        _ => None,
    };
    let data = Tag::Compound(e.nbt(host)?);
    let mut at = data;
    for key in ["Brain", "memories", "minecraft:job_site", "value", "pos"] {
        at = inner(&at, key)?;
    }
    match at {
        Tag::IntArray(v) => Some([*v.first()?, *v.get(1)?, *v.get(2)?].map(|v| f64::from(v) + 0.5)),
        _ => None,
    }
}

/// What `e` is at, as long as it is on its feet.
pub fn act(host: &mut dyn ServerHost, e: EntityRef, kind: &str) -> Act {
    let Some(living) = host.living(e) else { return Act::Idle };
    if living.is_sleeping(host) == Some(true) {
        return Act::Sleeping;
    }
    let speed = e.velocity(host).map_or(0.0, |v| len([v[0], 0.0, v[2]]));
    let mob = host.mob(e);
    if let Some(hand) = living.used_item_hand(host)
        && let Some(stack) = living.hand_item(host, hand)
    {
        let eaten = stack.components().is_some_and(|c| c.as_nbt().contains_key(&"minecraft:consumable".into()))
            || host.item_default_component(stack.item(), "minecraft:consumable").is_some();
        return by_item(&stack.item().id(host), eaten);
    }
    if e.is_on_fire(host) == Some(true) {
        return Act::Burning;
    }
    if living.is_climbing(host) == Some(true) && e.on_ground(host) == Some(false) {
        return Act::Climbing;
    }
    let Some(mob) = mob else {
        // A player. Their own speed is theirs to know: only what shows is told.
        return match () {
            () if living.is_gliding(host) == Some(true) => Act::Flying,
            () if e.is_passenger(host) == Some(true) => Act::Riding,
            () if e.is_sprinting(host) == Some(true) => Act::Running,
            () if e.is_in_water(host) == Some(true) => Act::Swimming,
            () => Act::Idle,
        };
    };
    let target = mob.target(host).filter(|t| t.entity().is_alive(host) == Some(true));
    let far = target.and_then(|t| Some(len(sub(t.entity().position(host)?, e.position(host)?))));
    let goals = mob.goals(host).unwrap_or_default();
    match by_goals(goals.iter().filter(|g| g.running).map(|g| g.id)) {
        // Still on its way.
        Some(Act::Fighting) if far.is_some_and(|d| d > 3.5) => return Act::Hunting,
        Some(Act::Looking | Act::Swimming | Act::Wandering) if far.is_some() => return Act::Hunting,
        Some(Act::Swimming) if e.is_in_water(host) != Some(true) => {}
        Some(act) => return act,
        None => {}
    }
    if let Some(far) = far {
        return if far > 3.5 { Act::Hunting } else { Act::Fighting };
    }
    let moves = mob.is_done(host) == Some(false) || speed > 0.03;
    if let Some(trader) = host.merchant(e) {
        if trader.trading_player(host).is_some() {
            return Act::Trading;
        }
        if kind == "minecraft:villager" {
            if living.baby(host) == Some(true) && moves {
                return Act::Playing;
            }
            let trade = trader.profession(host).unwrap_or_default();
            let (Some(level), Some(at)) = (e.level(host), e.position(host)) else { return Act::Idle };
            let near = job_site(host, e).is_some_and(|j| len(sub(j, at)) < 3.2);
            let cell = at.map(|v| v.floor() as i32);
            let field = [[0, 0, 0], [0, -1, 0]].iter().any(|d| {
                let b = level.block(host, std::array::from_fn(|i| cell[i] + d[i]));
                b.is_some_and(|b| b.id(host) == "minecraft:farmland")
            });
            return by_the_hour(level.day_time(host).unwrap_or(0), &trade, near, field, moves);
        }
    }
    match () {
        () if living.is_in_sitting_pose(host) == Some(true) => Act::Sitting,
        () if e.is_passenger(host) == Some(true) => Act::Riding,
        () if e.is_in_water(host) == Some(true) => Act::Swimming,
        () if moves && e.on_ground(host) == Some(false) => Act::Flying,
        () if moves => Act::Wandering,
        () => Act::Idle,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goals_come_down_to_what_matters_most() {
        let of = |names: &[&str]| by_goals(names.iter().copied());
        assert_eq!(of(&["look_at_player", "BowAttack", "float"]), Some(Act::Shooting));
        assert_eq!(of(&["stroll", "random_look_around"]), Some(Act::Wandering));
        assert_eq!(of(&["eat_block"]), Some(Act::Eating));
        assert_eq!(of(&["melee_attack"]), Some(Act::Fighting));
        assert_eq!(of(&["DrownedTridentAttackGoal"]), Some(Act::Shooting));
        assert_eq!(of(&["BeeGrowCropGoal"]), Some(Act::Farming));
        assert_eq!(of(&["follow_parent"]), Some(Act::Following));
        assert_eq!(of(&["restrict_sun", "panic"]), Some(Act::Hiding));
        assert_eq!(of(&["ModGoal"]), None);
        assert_eq!(of(&[]), None);
    }
    #[test]
    fn a_villager_keeps_its_hours() {
        let farmer = "minecraft:farmer";
        assert_eq!(by_the_hour(3000, farmer, false, true, true), Act::Farming);
        assert_eq!(by_the_hour(3000, farmer, false, false, true), Act::Wandering);
        assert_eq!(by_the_hour(27_000, "minecraft:mason", true, false, false), Act::Working);
        assert_eq!(by_the_hour(3000, "minecraft:nitwit", true, false, false), Act::Idle);
        assert_eq!(by_the_hour(10_000, farmer, false, false, false), Act::Talking);
        assert_eq!(by_the_hour(13_000, farmer, true, true, true), Act::GoingHome);
    }
    #[test]
    fn what_is_used_tells_what_is_done() {
        assert_eq!(by_item("minecraft:bow", false), Act::Shooting);
        assert_eq!(by_item("minecraft:bread", true), Act::Eating);
        assert_eq!(by_item("minecraft:potion", true), Act::Drinking);
        assert_eq!(by_item("minecraft:spyglass", false), Act::Using);
    }
}
