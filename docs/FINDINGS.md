# Findings: what Horizon gives this mod

Pinned build: `66610a21ef0f07dd79a9c333f58d96a10c3b4186` (Minecraft 26.4.1, 2026-12-30), Rust 1.99.1.
Read from that build's signed SDK (`surface.json`, the API source), its docs and its engine source.
Nothing here was seen in a running game: Minecraft's assets could not be downloaded where this was written.

## Pipeline

`cargo horizon-mod new`, then `build`, on the untouched template: packs the `.hmod` and compiles a Linux
library against the SDK. Since 0.11.0 there is one mixin, so the tool packs the mod and leaves the library to the
launcher, and a version fits only the build it is pinned to.

## Damage events

| Need | Where it is | Limits |
|---|---|---|
| Final damage | `living_damage_post`, `container.health_damage()` | Runs inside the hit: the entity can't be written, so work waits for the end of the tick |
| Attacker, striking entity | `HurtSource.causing`, `.direct` | Ids. `direct` is 0 when the source names none |
| Weapon | `level.hit().causing()`, the main hand | Native only. `living_incoming_damage` and `living_death` also carry `weapon` |
| Hit position | **Not in any damage event.** `HurtSource.position` is where the damage came from | See below |
| Projectile hit position | `projectile_impact`, `at` | Only for the vanilla projectile families, and only with `hears_projectile_impacts` |
| Direction | **Not given** | Projectile velocity, the attacker's eyes and view, or the source position |
| Death | `living_death` | A player's death can come after the tick of the hit |

So a projectile's place is exact, a player's melee hit is traced from their eyes, and a mob's blow, a fall or a
blast is aimed at a likely part. The server doesn't know the animation, so it traces against the body at rest.

## Physics

There are no rigid bodies, joints or impulses. No physics crate (Rapier or other) is in the engine or its lock
file. What exists: `LevelRef::collision_boxes`, `clip`, `fluid_height`, and entity velocity.

Decision: jointed ragdolls with the mod's own solver (position based dynamics: real point joints with angle
limits, friction, bounce, sleep) on `collision_boxes`. `ragdolls = "simple"` drops the joints for loose pieces.
Pieces don't collide with each other. Players on foot shove them, by the player's box and `EntityRef::velocity`, and a
player who carries one draws a point of it to their hand. The server decides both, and each client works them out ahead.

## Entities and drawing

- `declare_general_entity` gives bodies and chunks real tracked entities. **A registered renderer is required**: the docs
  say `render_non_living_pre` hears of a mod's own general entities, but the engine skips every one without a renderer
  (`general_entity_geometry` returns early), so the hook alone draws nothing. 0.1.0 had invisible ragdolls for it.
- Clients cull a general entity by its declared size. `set_render_bounding_box` doesn't reach them.
- Attachments with `sync` reach clients that start tracking later, and save with the entity.
- `HiddenParts` hides one model part; an entity layer draws in its place, in the model's own frame.
- Posed parts are given for humanoid models only. Other bodies' legs are posed by this mod.
- `bake_layer` gives the baked model, so textures come from the model the client really uses.
- The server isn't told whether a skin uses slim arms.

- `living_model_posed` tells every part's name, pose and rest pose after the game's and a resource pack's animation. It tells no
  shapes, and `bake_layer` gives the game's own model even when a pack replaces it, so a pack's `.jem` has to be read here.
  Its bones are named `cem#0`, `cem#1`... in the file's order, each before those on it. `hide_named` takes those names too, and
  refuses the whole creature's drawing for a name its model lacks.
- `render_living_tint` below full alpha draws a clear body that still writes depth, so what is to be seen inside it has to be
  drawn before it, in `render_living_pre`, which comes before the posing.
- No layer of the game's own that a villager or a sheep wears can be hidden or tinted.
- The thing in the first-person hand can't be tinted. `render_hand` can leave it out, and `item_tinted` draws it again.

## What a client knows

- `ClientHost::living` answers for the local player alone: for every other creature it is none. Anything that asks it to tell
  creatures from things finds nobody. `EntityRef::kind`, `bounding_box`, `position` and `LevelRef::entities_in` do work for all.
- So what others wear isn't known either. The server sends it for the wounded (`voxel_gore:worn`).
- `MobRef::goals` names a mob's goals and which of them run. Mobs with a brain have none, and their activity isn't told.
- A model with a texture can only be drawn along with an entity, not freely in the world.

## Who dies

- `living_damage_pre` comes after armour and lets a hit's damage be lowered, so that a weapon leaves a sliver of health.
  The mob can't be written inside its hit: the body is carved at the tick's end, and `hurt` with a great amount from the
  same attacker kills then, with loot and credit.
- `MobRef::set_ai_paused` rests a mob's mind while it can still be hit and pushed. It is saved with the mob, so it is taken off as
  a mob joins the level.
- A slime's jelly is a layer of the game's own that can't be hidden: a wounded one is drawn whole in `render_living_pre`, and
  that is cancelled. `textured_quad` with `entity_translucent` draws clear faces, sorted, from a texture made at run time.
- The SDK's test host has no mobs, health or AI, so the way from a hit to a body that stands up again is tested in parts only.

## Other cameras

- `world_views` draws the level again for a mod's camera, with entities and without anything drawn in
  `submit_custom_geometry`, by any mod. So lying blood, drops and bits were missing in gun mods' scopes.
- `horizon_mod_render::render::world_view_drawn` runs once for each such picture, with its depth, matrix and encoder. It is a
  place for mixins alone. Several mods' rows there all run, and the order doesn't matter: the picture is used later.
- That code can't be built by `cargo test`. It was compiled against the engine's own crate, and run on a software graphics
  card with a stand-in world: blood lies where it is, and what is behind a wall is hidden.

## Blood and bits

- A view takes 4096 world quads from all mods together. 0.4.0 drew each patch of one colour as a quad of its own, so a big
  fight ran out of them and far stains vanished. Now a block's side is one quad of a pipeline of this mod's, and its cells'
  colours lie in a buffer the shader reads (`RenderPipeline::reads_buffer`, `write_pipeline_buffer`). Only sides that
  changed are sent. Colours cross as whole numbers in float words, packed so that none is a NaN or a denormal.
- Drops and bits are copies of small models (`draw_model_instances`, 16,384 a view). A tint keeps them on the graphics
  card's path; `color` would not.
- The pipeline is optional and both ways fall back to plain quads.
- `clip` from inside a block says `inside` and nothing else, so a drop that starts in a wall or the ground falls through
  the world. Drops start from where the way out of the body first meets a block.

## TaCZ on Horizon

There is no single port. Three public ones were read for ids and behaviour only; no code or asset is copied.

| Port | How its hits arrive |
|---|---|
| `sivorytks/tacz-horizon` (id `tacz`) | Calls `hurt` with `tacz:bullet` or `tacz:bullet_ignore_armor`, but the repository has no data file for either type. The API answers false for an unregistered type, and the port then hurts again as `minecraft:arrow` or `minecraft:indirect_magic`. No direct entity, the shooter as attacker |
| `Mathieumk2/tacz-horizon` (id `armes`) | Its own registered types, `armes:balle` and `armes:explosion` |
| `dorfandiysoftware-glitch/TACZ-for-Horizon` (id `tacz_horizon`) | `minecraft:arrow` with no direct entity |

A real arrow always names itself as the direct entity, so an "arrow" with an attacker and no direct entity is a
gun's. No port passes calibre or hit position with the damage: calibre is inferred from the damage done, and the
place from the shooter's view when the hit lands.

`sivorytks/tacz-horizon` uses mixins, which ties it to its own pinned build (`c666da0`, Minecraft 26.3). It can't
share an instance with this mod's pinned build until one of them moves.
