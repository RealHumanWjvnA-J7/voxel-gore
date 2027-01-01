# Voxel Gore

A native mod for [Horizon](https://github.com/horizon-rust/horizon) (Minecraft in Rust). Bodies are made of
voxels: hits carve them where they land, limbs hang by their flesh and come off, and the dead fall as ragdolls.

> **Early.** It is tested and builds against the real SDK, but it is written without a running game: what it looks and
> feels like is only known from players' reports. [The in-game checklist](docs/TESTING.md) says what to look for.

Pinned to Horizon `66610a2` (Minecraft 26.4.1, 2026-12-30). It uses the mod API, no other crates, and one mixin, which
draws blood into other cameras' pictures and ties each version to that build.
What the API gives and what it doesn't is in [docs/FINDINGS.md](docs/FINDINGS.md).

## What it does

- **Vitals decide who dies.** See [below](#vitals).
- **Wounds.** Skin, flesh, bone and organs, one voxel to a texel. Depth goes by the damage over the victim's full
  health. Blades cut, blunt blows bruise and break bones, arrows leave narrow holes, rounds go through and leave
  wider, blasts tear craters.
- **Dismemberment.** Cut a limb's bone and it hangs. Hit it again and it comes off as a thing of its own. A killing
  blow can cut the trunk or head apart.
- **Blood** is a fluid. Drops have a size, weight and air drag, splash when they land hard, and leave stains stretched
  along their way. What lands keeps its volume: it gathers in pools, spreads until it is thin, runs down walls, drips
  from edges and ceilings, and dries brown. Rain under open sky and water wash it away. Fists and falls draw none until
  the skin breaks.
- **Arteries.** The stump of a lost limb or head sprays in heartbeats, weaker and weaker, for about ten seconds.
- **What is inside.** A wound opens onto a rib cage with a heart between two lungs, a liver, guts below them, and a folded
  brain in the skull.
- **Footprints and drag marks.** Who walks through fresh blood carries it along and leaves prints that fade step by step. An
  open body that slides, is shoved or dragged leaves a trail. Both take their blood from where it was: none is made.
- **Blood sticks.** Splashes stay on skin, clothes and armour of whoever is near a wound, run down, and move with them. What
  walks through a pool gets bloody legs, and a blade that struck stays red. Rain and water wash it off; on the dead it stays.
- **In scopes too.** Blood, drops and bits show in the picture of any other camera a mod has: a gun's scope, a mirror, a monitor.
- **X-ray.** **B** makes the skin of creatures within 48 blocks nearly clear: ribs, skull, heart, lungs and guts show, less what
  was shot away. **K** goes through bones, organs and both. Bodies on the ground too. It doesn't see through walls. Both keys are
  under Options > Controls.
- **Fresh Animations and its like.** Wounds, lost limbs and blood follow a resource pack's own model and animation, and its eyes
  and ears stay until they are hit. See below.
- **Chunks, brains and guts.** What a hit takes out flies: bits of flesh, chips of bone, and brain that sticks to walls
  and slides down. An opened belly lets its guts hang out, and a body cut in two is held together by them until they tear.
- **Bodies can be moved.** Walk into a body or a chunk and it is shoved along. Look at one and press **N** to pick it up by
  the part you look at: the rest dangles. Press N again to put it down. The key is under Options > Controls.
- **Clothes rip.** Robes, wool and leather tear in rags about a wound, metal has the wound's own hole, and scraps flutter off.
  On the living too: armour is drawn by this mod on the parts that are wounded.
- **Hats come off.** A knock on the head throws a villager's or a witch's hat. Most hats, and some helmets, leave the dead as they
  fall. They tumble, come to rest, and roll when you walk into them.
- **Organs fall out.** A heart, a lung, the liver or the brain that has lost most of what held it drops out, slaps down, bleeds
  where it lies, and can be kicked about.
- **The dead keep their clothes.** Armour, wool, robes, hats, horns, saddles and held items stay on the body, move with
  the limb that wore them and are cut where it is cut.
- **The dead can be cut up.** Blades, arrows, bullets and blasts go on carving bodies on the ground, and take pieces off.
- **Blasts** tear craters and limbs off. A deadly one leaves a body in pieces.
- **Fire chars.** What burns to death comes out black and smoking, and a body that lies in fire chars until it no longer
  bleeds. Lava takes it in the end. A body that bleeds out turns pale.
- **Very long falls burst a body,** and an anvil, a mace or a golem's fist crushes what it kills. It takes a hit far harder
  than it had to be: one and a half times the full health for a fall, most of it for a blow.
- **Ragdolls.** Up to 24 rigid pieces on ball joints with limits, thrown by the killing blow. They fall, bounce,
  float, settle, bleed out, and sink away.
- **The dying struggle.** They stagger to stay on their feet, throw their arms out as they fall, hold their wound and
  writhe, weaker and weaker, by muscles that pull on the ragdoll and not by an animation. It takes most of a brain, joined
  to the body: shot through the head, headless or cut off from it, a body drops limp. Iron golems always do. A hard blow
  or a blast leaves no time to stand.
- **Knocked down, and up again.** A mob that can't stay up falls alive. It reels first, lies, pushes itself up on its arms and
  gets its feet under it. Sometimes its strength gives out half way and it tries again; sometimes it stands, sways, and is the mob
  it was. Some never try, and some give up after a try or two: the worse they are, the more. Hit it while it lies and it dies there. The dying try too, and now and then stand for a moment.
- **Slimes** are clear jelly around a core: hits tear holes in them, green goo runs out, and they fall into lumps. Magma cubes
  bleed fire and break into glowing rock once dead.
- **Consequences.** Lost legs slow you, and a player without legs crawls. Losing the main arm drops what it held and
  halves attack damage. Wounds close as health comes back.
- **Two sets of options.** The server decides what happens. Each player decides what they see.

| Full voxel bodies | |
|---|---|
| Players and like them | players (wide and slim), zombie, husk, drowned, zombified piglin, piglin, piglin brute, skeleton, stray, bogged, wither skeleton, enderman |
| Others | spider, cave spider, villager, wandering trader, witch, pig, cow, mooshroom, sheep, chicken, creeper, iron golem, slime |

| Bodies near the game's | |
|---|---|
| Animals | horse, donkey, mule, skeleton and zombie horse, llama, trader llama, camel, camel husk, goat, wolf, fox, cat, ocelot, rabbit, polar bear, panda, turtle, armadillo |
| Monsters | hoglin, zoglin, zombie villager, frostbite, parched, pillager, vindicator, evoker, illusioner, magma cube, ravager, vex, phantom, ghast, blaze, breeze, shulker, silverfish, endermite, guardian, elder guardian, warden, wither, giant |
| In the air and water | parrot, bee, bat, allay, happy ghast, squid, glow squid, cod, salmon, tropical fish, pufferfish, dolphin, axolotl, tadpole, frog, nautilus, zombie nautilus |
| More | sniffer, strider, snow golem, copper golem, sulfur cube, mannequin |
| Babies | of every creature in both tables, at half size |

While they live their wounds are painted on the game's own model, and no limb comes off; that shows when they die. Their
shapes are close to the game's, not exact. Blazes burn inside, snow golems crumble, wardens are of sculk, and allays, vexes and breezes of light.
The ender dragon and the creaking, and every mod's creatures, bleed when hit and otherwise die as usual. So does a
creature of the first table whose own model isn't the one this mod knows, and the console says so.

## Install

Both the server and the players need it. In the launcher's Mods page, paste this repository's link under **Add a
native mod from GitHub**, then build. The instance must be on the pinned Horizon build or one the mod still fits.
Or build it from a copy of this folder:

```sh
horizon-launcher native-build . --instance "My Instance" --trust-native-code
```

Joining without it was not tested: such a player would see vanilla deaths at best.

## The world's rules

`serverconfig/voxel_gore-server.toml` in the world's folder. Saving it applies it at once. A line that can't be read
keeps the preset's value and is named in the console.

| Option | Off | Low | **Medium** | High | Extreme | |
|---|---|---|---|---|---|---|
| `severity` | 0 | 0.6 | **1** | 1.25 | 1.75 | How deep hits go |
| `dismemberment` | no | no | **yes** | yes | yes | Limbs and trunks come apart |
| `tendon_chance` | 0 | 0 | **0.6** | 0.5 | 0.3 | A limb with its bone cut hangs instead of coming off |
| `ragdolls` | off | jointed | **jointed** | jointed | jointed | `jointed`, `simple` (loose pieces) or `off` |
| `impulse` | 0 | 0.8 | **1** | 1.2 | 1.7 | How hard blows throw bodies |
| `struggle_seconds` | 0 | 4 | **6** | 8 | 11 | About how long the dying go on moving; 0 is limp |
| `bursting` | no | no | **yes** | yes | yes | Very long falls burst, heavy blows crush |
| `chunk_seconds` | 0 | 120 | **300** | 600 | 1200 | Before bodies and chunks sink; `"forever"`: never |
| `max_bodies` | 0 | 16 | **48** | 96 | 160 | At once; a new one replaces the oldest bit, then the oldest body |
| `voxels_per_tick` | 0 | 1500 | **4000** | 8000 | 16000 | Hits past it wait a tick |

Not set by the preset: `double_detail` (`false`), `voxel_size` (1, or 2 for coarse), `wounds_heal`, `limbs_regrow`, `leg_loss_slows`,
`arm_loss_drops_item`, `mutilate_bodies`, `push_bodies`, `carry_bodies`, `burn_bodies`, `vitals`, `knockdowns`, `players`, `passive_mobs`, `hostile_mobs`, `bosses` (all `true`).

## Each player's looks

**Options > Mods > Voxel Gore.** Nothing here reaches the server.

**Double detail** makes blood, wounds, chunks and bodies of pieces half as big: 8 voxels for each one, and 4 cells of blood.
Wounds go as deep, bodies weigh as much and pools get as wide as before. It is off at first, as it is up to 8 times the
work. On this page it covers everything in a world you host. On someone else's server it covers your blood, and the
server's `double_detail` the rest. Wounds that are already there keep their size.

| Setting | Off | Low | **Medium** | High | Extreme |
|---|---|---|---|---|---|
| Blood drops for a hit worth full health | 0 | 25 | **70** | 130 | 260 |
| Most drops in the air | 0 | 400 | **1200** | 2500 | 5000 |
| Most block sides with blood on them | 0 | 300 | **1000** | 2000 | 3500 |
| Bits that fly out, times | 0 | 0.5 | **1** | 1.6 | 2.5 |
| Droplet size | 0 | 0.8 | **1** | 1.15 | 1.4 |
| Pools and stains | no | no | **yes** | yes | yes |
| Wounds, ragdolls | no | yes | **yes** | yes | yes |
| Dismemberment | no | no | **yes** | yes | yes |
| Most bodies drawn | 0 | 12 | **32** | 64 | 128 |
| Draw distance, blocks | 0 | 32 | **48** | 64 | 96 |

Over the preset: blood colour (natural, red, green, blue, black, white, or your own), multipliers for amount and
size, on or off for stains and pools, for rain and water washing them away, for wounds, dismemberment and ragdolls, who shows gore (players, passive, hostile, bosses),
and the limits. With ragdolls off you see the usual death.

Blood has more of its own: its **resolution** (8, 16, 32 or 64 cells along a block; 64 needs a fast computer and holds at
most 1024 block sides), switches for **spurting arteries** and for **footprints and drag marks**, how many times a second it **flows**, the **minutes** it stays (10 at first, 0 for good, until the
most block sides is reached), and the two most-numbers above. **Chunks, brains and guts** have an amount, a switch for guts
and the seconds they stay. **Dying bodies struggle** switches that off in worlds you host. **Blood on skin and weapons** is a switch. **Sounds of wounds** sets how loud flesh and bone are. Blood is seen twice as far as
bodies are drawn.

## Vitals

Every mob has them. Look at one within 20 blocks and the panel shows them; **U** switches it off and on.

| | |
|---|---|
| Blood, Blood Loss | By the creature's size: five litres in a villager. It loses more the more is torn open, most from lost limbs and organs, and small wounds clot. The loss is for each second |
| Heart Rate | Fast in small creatures. It races with fear, pain and lost blood, and fails when too little is left |
| Brain, Spine, Heart, Organ Condition | Read off the voxels that are left. Bruised ones count half |
| Pain, Panic | Rise with hits and ebb. Seeing others hurt frightens |
| Action | What it is at: eating, farming, working, wandering, hunting, shooting, fleeing, bleeding out and 34 more. Most mobs' own goals tell; for those with a brain instead (villagers, piglins) it goes by the hour, their work and how they move |
| Mood | Calm, happy (tame or young), worried, scared, panicked, angry (it hunts), hurting, sad or PTSD (it saw others die), unconscious. The undead are hungry, skeletons and golems mindless |

For mobs of the two tables below, except slimes, golems and bosses, **weapons no longer kill by health**:

- A destroyed brain or heart, or too little blood, kills, however much health there was. So does bleeding, later.
- A weapon that takes the last of their health knocks them down; what is lower than half a block just dies. What their wounds are decides whether they get up.
- Limbs cost less health than the trunk. On zombies only brain, spine and being cut to pieces count: they need no blood.
- One that lies dies after half as much harm again, or by itself after half a minute.
- Pain and lost blood slow them.
- Falls, fire, water, magic, cramming and the like kill as the game has it, so farms built on them work. Players keep their health.

In tests that play such fights, a pistol needs about 3 rounds to a zombie's head and 7 to its chest, an iron sword 3 and 6.

Mobs without a body of voxels have vitals by where they were hit, which change nothing yet.

`vitals = false` in the world's rules is the game's own way, and `knockdowns = false` kills at once whom a weapon left no health.

## Resource packs with their own mob models

Packs such as Fresh Animations replace a mob's model by a file (`.jem`, in `optifine/cem` or `emf/cem`) and move its bones by
formulas. Horizon draws them itself. This mod reads the same file, checks that the bones it found are the ones the game draws,
and matches each part of a body to the bone with a box of its shape. Then it asks the game where that bone is, every frame.

- The console names each such creature once, and how many of its parts were found.
- A model it can't read stays as the game draws it: it bleeds, but its wounds don't show.
- What covers a limb, such as vines on a golem, goes with that limb, whichever bone the pack hung it on.
- A part that isn't found has its wounds painted over the pack's model instead of cut into it.
- A file that can't be read, or isn't the model the game draws, changes nothing: wounds are then drawn on the game's own shape.
- Bodies on the ground wear the pack's texture, eyes, ears and hair, as they were when it died.

**Made from the format's rules and tried with models written for the tests, not with Fresh Animations itself.** Please report a mob
that looks wrong, with the pack's version and the console's line.

## Guns

Any gun mod works to some degree, in this order:

1. The server's own lines in `[damage_types]` and `[weapons]`:
   `"mygun:bullet" = "gun 1.5 1 2.5 8"` is class, depth, width, how much wider it leaves, and push in blocks a second.
2. The TaCZ adapter.
3. A guess: a damage type or projectile named like a bullet, or an "arrow" that no arrow dealt.

| TaCZ port | Its hits are known by | Checked |
|---|---|---|
| [sivorytks/tacz-horizon](https://github.com/sivorytks/tacz-horizon) | `tacz:bullet*`, or `minecraft:arrow` / `minecraft:indirect_magic` with no direct entity and a `tacz:` gun in hand | Read in its source. 0.1.1 is pinned to Horizon `c666da0`; the copy named below runs beside this mod |
| [Mathieumk2/tacz-horizon](https://github.com/Mathieumk2/tacz-horizon) | `armes:balle`, `armes:explosion` | Read in its source |
| [dorfandiysoftware-glitch/TACZ-for-Horizon](https://github.com/dorfandiysoftware-glitch/TACZ-for-Horizon) | `minecraft:arrow` with no direct entity | Read in its source |

[RealHumanWjvnA-J7/tacz-horizon](https://github.com/RealHumanWjvnA-J7/tacz-horizon) 0.2.0 and later tells this mod
where each round goes, so its hits are exact, and its rounds and rockets cut up bodies on the ground. Any mod can do the
same: declare the trait `Rounds` as in `src/server.rs` and ask for the service `voxel_gore:rounds`.

For the others: **inferred, not read from the gun:** calibre comes from the damage dealt (5 is
about a pistol, 9 a rifle, over 20 a heavy rifle), and the place from where the shooter looks as the hit lands, so
a slow bullet at a moving shooter can mark the wrong spot.

To add an adapter, implement `GunAdapter` in `src/damage.rs` and list it in `Rules::default`.

## Known limits

- **Hit places.** The API gives none for damage. Vanilla projectiles are exact, players' blows follow their view, and
  mobs' blows, falls and blasts are aimed at a likely part. All are traced against the body standing at rest, so a hit
  on a swinging arm may land on the trunk.
- **On their feet, living creatures don't ragdoll.** They do once they are down. A player who doesn't draw a body that lies (too
  many, too far, or ragdolls off) sees the mob stand still there. Who stands up again snaps into the game's own pose.
- **What has no legs** (bats, fish, ghasts) can't get up: if it has it in it, it comes round after five to eighteen seconds, and
  takes off or swims on. Who rides one that falls is thrown off.
- **Loose bodies** (horses and the others of the second table) that lost a limb don't get up: the game can't draw them without it.
- **A lost arm** drops its item once. The API can't stop a player from selecting another.
- **Pieces** don't collide with each other or with entities. `simple` has no joints, and doesn't pretend to.
- **Torn armour** on the living shows no trims, and leaves out a limb that hangs. What sheep, drowned, strays and bogged wear over
  their skin isn't torn while they live: the game gives no way to hide it.
- **A hat that fell** is drawn along with whoever lost it, so it isn't seen while they are out of sight. It is only for the eye:
  a helmet's item drops, or doesn't, as the game has it.
- **Looks.** Armour trims, players' capes, the clothes of babies and guns in hand are not drawn on bodies. What a creature
  drops as it dies is seen on its body too. Wounded living sheep and the undead lose overlays such as wool on that part.
- **X-ray.** Villagers, sheep, drowned, strays, bogged, zombie villagers and wolves wear a layer that mods can't make clear, so only
  their insides are drawn, moved by this mod's own walk. Babies are left as they are.
- **Blood on a held thing** tints all of it, and only swords, axes, other tools and maces. Creatures of the second table get none
  on their skin while they live.
- **Voxel size 2** has no visible bone in limbs, and so no hanging limbs.
- **Ragdolls** start from the standing pose, not the one the creature died or fell in.
- **A wounded slime** is drawn by this mod, without the game's wobble.
- **Bits and guts** are each player's own, like blood: two players don't see the same ones.
- **Fire** on the living leaves no mark until they die, and a body chars evenly, not from where the fire is.
- **Organs** have no joints inside the body: they move with it until they fall out.

## What is kept

| | Across save and load |
|---|---|
| Wounds of the living | Kept with the creature or player |
| Bodies, chunks, blood, vitals | Not kept. Who lay as the world was saved stands when it is loaded |

A respawned player is whole.

## Cost

- A wound is sent once a hit, as one or two bits a voxel: under 500 bytes for a human body.
- A body is sent once (about 1 KB for a human), then a key frame (about 600 bytes) twice a second while it moves, four times while it struggles, and
  one as it settles. A client that comes later is sent the same by the game.
- Measured outside the game on a cloud machine, optimised: about 60 microseconds a tick for one moving ragdoll, limp or
  struggling, and about 130 for one large blast. So 32 bodies moving at once is about 2 ms of a 50 ms tick. Settled
  bodies cost next to nothing.
- Blood, measured the same way with 1000 block sides covered and six bodies bleeding: 0.45 ms a tick at 16 cells a block
  (at most 1.0), 1.8 at 32 and 7.7 at 64, without what the game takes to answer where blocks are. A block side is one
  rectangle to draw.
- Nothing is carved or simulated with no player within 96 blocks.
- The caps are `max_bodies`, `voxels_per_tick`, 24 pieces a body, 600 drops a hit and 6 bodies meshed a tick.
  Reading blocks allocates once a tick for each moving body, because the API returns a list.

## Work on it

```sh
cargo install --locked --git https://github.com/horizon-rust/horizon --rev 66610a21ef0f07dd79a9c333f58d96a10c3b4186 cargo-horizon-mod
```

```sh
cargo horizon-mod check
```

```sh
cargo test
```

```sh
cargo clippy --all-targets -- -D warnings
```

```sh
cargo horizon-mod build
```

| File | |
|---|---|
| `model.rs`, `voxel.rs` | The bodies, their layers, what holds together, healing |
| `damage.rs`, `carve.rs` | What a hit is, and what it does |
| `ragdoll.rs` | The solver |
| `state.rs` | What is sent and saved |
| `server.rs`, `client.rs`, `mesh.rs` | The two halves, and turning voxels into quads |
| `blood.rs`, `stain.rs` | Drops and stains |
| `artery.rs`, `tread.rs` | Stumps that spray, and feet that carry blood |
| `soil.rs`, `client/soiling.rs` | Blood on bodies and in hands, and who gets it |
| `rig.rs`, `client/rigs.rs` | Resource packs' models, and where a body's parts are in them |
| `client/xray.rs` | The X-ray |
| `vitals.rs`, `server/life.rs`, `client/panel.rs` | Vitals, who falls, rises and dies by them, and the panel |
| `nerve.rs` | What muscles do: stagger, writhe, get up |
| `client/jelly.rs` | Slimes |
| `client/hats.rs`, `client/organs.rs`, `dress.rs` | Hats that come off, organs that fall out, clothes and how they tear |
| `server/doing.rs` | What a mob is at |
| `views.rs`, `client/pictures.rs`, `mixins/view_drawn.rs` | Blood in the pictures of other cameras |
| `config.rs` | Both sets of options |

MIT. Written from scratch: no code, asset or texture of another mod is in it.
