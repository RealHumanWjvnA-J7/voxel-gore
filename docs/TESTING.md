# In-game checklist

Mostly not done yet. Use a creative world on the pinned build, mobs in the open on flat ground, and keep
the console in view: the mod's lines start with `[voxel_gore]`.

## 1. First look

- [ ] The game starts, and the Mods page shows no warning for Voxel Gore.
- [ ] Options > Mods > Voxel Gore shows every setting with readable names.
- [ ] The world has `serverconfig/voxel_gore-server.toml`.
- [ ] No `[voxel_gore] ... is not the model expected` line. If there is one, that creature's model differs from the
      table in `src/model.rs`; note which.
- [ ] Hit a zombie once with a sword. The cut is where you aimed, the rest of its texture is unchanged, and the part
      doesn't jump, flicker or turn inside out as it walks.

## 2. Weapons by preset

Set the same preset in the rules file and the settings page. In each cell, check the wound, the blood and the death.

| | Off | Low | Medium | High | Extreme |
|---|---|---|---|---|---|
| Sword: clean cut | [ ] | [ ] | [ ] | [ ] | [ ] |
| Axe: wider, deeper | [ ] | [ ] | [ ] | [ ] | [ ] |
| Trident, in hand and thrown | [ ] | [ ] | [ ] | [ ] | [ ] |
| Mace: bruise, broken limb | [ ] | [ ] | [ ] | [ ] | [ ] |
| Fist | [ ] | [ ] | [ ] | [ ] | [ ] |
| Fall: legs | [ ] | [ ] | [ ] | [ ] | [ ] |
| Anvil: head | [ ] | [ ] | [ ] | [ ] | [ ] |
| Bow, crossbow: hole where it struck | [ ] | [ ] | [ ] | [ ] | [ ] |
| Gun: hole in, wider out | [ ] | [ ] | [ ] | [ ] | [ ] |
| TNT, creeper, firework | [ ] | [ ] | [ ] | [ ] | [ ] |

- [ ] Off is vanilla: no wound, no blood, no body.
- [ ] Fire, drowning, hunger and poison leave no wound.

## 3. Limbs

- [ ] A limb with its bone cut hangs, points at the ground and sways. The next hit takes it off.
- [ ] What came off lies as its own piece and bleeds.
- [ ] Legs: a player is slowed, then crawls with both gone. A mob is slowed.
- [ ] Main arm: the item drops, and can be picked up.
- [ ] Healing closes wounds. At full health limbs are back, and speed, pose and attack damage are normal.

## 4. Bodies

- [ ] The body appears where the creature stood, facing the same way, with no second body beside it.
- [ ] On medium a body lies for five minutes before it sinks, and with `chunk_seconds = "forever"` until 48 newer ones lie about.
- [ ] With Fresh Animations: shoot an arm off an iron golem. Its vines go with it, and the rest stands as before.
- [ ] It falls the way it was struck, settles in about 3 seconds, and doesn't shake or sink into the ground.
- [ ] Killed with an arrow to the chest, a zombie, a player, a cow and a chicken stagger, fall and writhe, then lie still.
      None flies off, spins or shakes. Shot in the head, each drops at once. An iron golem always does.
- [ ] A struggling body moves smoothly, with no jumps four times a second.
- [ ] On stairs, on a cliff's edge, against a wall, in water, and in a one block gap.
- [ ] `ragdolls = "simple"` gives loose pieces, and `"off"` vanilla's death.
- [ ] A strong killing cut through the middle leaves two halves.
- [ ] The pool grows, stays on its block, and goes with the body.
- [ ] Each creature in the README's table, once. A spider bleeds and dies as usual; a baby zombie falls as a small body.
- [ ] A slim skin and a downloaded skin look right on a wounded player and on their body.

- [ ] Strike a body with a sword: it is cut where you look, the arm swings, and the block behind isn't dug.
- [ ] Shoot a body with a bow and with a gun, and blow it up. Pieces come off and move.
- [ ] A cold cow, a black horse and a tame wolf keep their colours as bodies.

- [ ] Walk and sprint into a body, along flat ground and against a wall: it slides ahead or aside, and lies still again
      once you stop. Standing on it doesn't wake it, and none is flung away or shakes.
- [ ] N picks up what you look at by that part, N again drops it. Holding the key down does it once. It follows smoothly
      as you walk, turn and jump, and slips from your hand when it is caught behind a wall.
- [ ] A second player sees both, and can't take a body out of your hands.

- [ ] Bodies keep what they wore: a zombie in iron and one in dyed leather armour, a player with a hat layer, a villager
      with a job, a red and a shorn sheep, a stray, a drowned, a saddled and armoured horse, a donkey with chests, a
      mooshroom, a pillager with its crossbow. It moves with the limbs, and a cut off arm keeps its sleeve and item.
- [ ] A wounded living villager keeps its hat, a wounded player their hat layer and sleeves.

- [ ] Take an arm off a living zombie, and the head off another with a killing blow: blood sprays from the stump in beats,
      away from the body, and is down to drips after ten seconds.
- [ ] Open a cow's chest and belly: ribs, pink lungs, a red heart, pale guts. Open a skull: a pinkish brain with folds.
- [ ] Walk through a fresh pool: prints left and right, in your direction, fading within about ten steps. None from a dry
      pool, in the air or while you stand. Sheep and zombies leave them too. Carry or shove a bleeding body: it leaves a trail.
- [ ] Burn a pig to death, and throw a body on a fire and into lava: it turns black, smokes, and lava takes it.
- [ ] A cow that lies still turns paler as its pool grows.
- [ ] Fall from 25 blocks (an ordinary body) and from 60 (it bursts). Drop an anvil on a villager: its head is crushed.
- [ ] Hits into flesh and bone are heard, punches are not. Nothing ticks or repeats. At 0 all is silent.

- [ ] Cut a zombie with a sword from close by: it, you (F5) and anyone beside it get spots, more on the side of the wound. The
      sword turns red, before the eye and in F5, held and swung as before. Step into water: it goes in seconds.
- [ ] A bloody zombie that dies stays bloody on the ground. One in armour has the spots on the armour.
- [ ] B: skins go clear and insides show on a zombie, a cow, a player and a body, and not through a wall. K goes through bones,
      organs and both. B again: all is as before. Villagers and sheep show their insides alone.
- [ ] With Fresh Animations on: the console has a line for each wounded kind with the parts found. Hit a zombie, a cow, a pig, a
      creeper, a villager and a spider in the head and in a limb, standing and walking. The hole is where you hit and moves
      with the animation, eyes stay unless they are hit, no part is there twice or missing, and nothing flickers. Cut an arm
      off. Kill each: the body looks like the living one. Switch the pack off and on in mid-game.

- [ ] Look at a cow, a zombie, a skeleton, a slime, a bat and a player: the panel names each, with numbers that make sense. Hit the
      cow: loss, pulse, pain and panic rise, then ebb. Kill one cow beside others: they are scared, then sad. U hides the panel.
- [ ] Shoot zombies in the head, the chest and the legs: few, more, and most rounds. Cut a villager's arm off and leave it: it bleeds,
      weakens, falls and dies. Loot and experience drop, and the killer is the player.
- [ ] Take a zombie's, a pig's and a creeper's health with a sword: it falls, lies where its body is, and tries to get up. Some stand,
      turn on you and can be fought again; note how many, and whether one is ever left standing still, or two of it are seen.
- [ ] Hit one that lies, with a sword, a bow and a gun: it is cut where you aim and dies after a few. Save and load while one lies:
      it stands and moves.
- [ ] Falls, fire, drowning, a mob grinder and `/kill` kill at once, as ever. With `vitals = false` everything does.
- [ ] Slimes of all three sizes: holes where they are hit, clear jelly with the core and eyes in it, lumps when dead, and the small
      ones still come out. A magma cube when dead.

- [ ] On mobs nobody has touched: the panel comes up, and B shows their insides.
- [ ] The Action line: a skeleton that shoots, a sheep that grazes, a farmer in his field by day and in bed by night, a wolf that
      follows, a creeper about to go off, a player who eats.
- [ ] Of ten zombies knocked down, some never try to get up.
- [ ] Shoot a villager in the robe, and a zombie in leather and one in iron: rags, and holes. Take an arm off one in iron: the rest of
      the chestplate stays. Nothing it wears is gone for good, and nothing is drawn twice.
- [ ] Kill villagers, witches and zombies with helmets and pumpkins: hats fly, land, lie, and roll when walked into.
- [ ] Open a chest with an axe or a shotgun: heart, lungs and liver fall out, bleed, and can be kicked.
- [ ] A body with open wounds bleeds on for a minute or so. One beaten to death with fists doesn't.

- [ ] With a gun mod whose scope shows a picture (TaCZ 0.10 or later): blood on the ground and walls, drops in the air and bits
      show in it, in place, and not through walls. By day, at night and under a shader pack.
- [ ] One of each that is new in 0.11: ghast, blaze, bee, squid, cod, phantom, warden, ravager, snow golem, shulker. It is hit where
      you aim, its body looks like it, and comes to rest. A happy ghast with riders. A bat that comes round and flies off.
- [ ] Shoot a horse, a wolf, a pillager and a ghast, and don't kill them: holes show where they were hit, on the skin, go with it as
      it walks, and none float beside it.
- [ ] One hit that takes all its health kills a silverfish and a cod at once.
- [ ] The wither and the warden fight on until their health is gone.

- [ ] Double detail on, in a world of your own: new wounds, chunks, bodies and blood are twice as fine, and as deep and
      wide as before. Turn it on and off in mid-game. Note the frame rate with ten bodies about.

## 4b. Blood

- [ ] A hit bursts where it lands, visibly outside the body.
- [ ] A deep wound goes on spraying in beats, then drips. The spray leaves the wound as the creature walks and turns.
- [ ] Drops stain floors and walls, and run down walls. They dry brown and stay for 10 minutes, or as long as is set.
- [ ] Blood shows every time something is hit, also against a wall, on the ground, and 80 blocks away.
- [ ] After a big fight the first stains are still there, and none flicker or vanish as you turn.
- [ ] No line `blood is drawn the slow way` in the console. If there is one, the game refused the shader or the models.
- [ ] Each resolution, 8 to 64, looks right and lines up with the blocks' own texels. Note the frame rate.
- [ ] Punch a cow to death: no spray. A sword still draws blood.
- [ ] A rifle to the head throws bone and brain, which sticks to a wall behind and slides down.
- [ ] A sword or rifle to the belly of something that lives on: guts hang out and swing as it walks. They stay with the body.
- [ ] A body cut through the middle is joined by guts, which tear when a blast parts the halves.
- [ ] A shader pack on: blood, bits and drops still show.
- [ ] A pool spreads and comes to rest, and spills over the edge of a block onto what is below.
- [ ] Rain takes stains under open sky away in about 10 seconds, and leaves those under a roof. Water takes 3.
- [ ] Blood at night and in a cave is dark, not glowing.
- [ ] Skeletons and golems give chips, and leave no stain.
- [ ] A creature killed by TNT or a creeper is missing chunks, and usually limbs.
- [ ] With a pack such as Fresh Animations, a zombie hit in the head keeps its eyes.

## 5. Guns

- [ ] A TaCZ port that runs on this build: which one, a pistol, a rifle, a sniper rifle, a rocket.
- [ ] A bow with a gun in the other hand is still an arrow's wound.
- [ ] A `[damage_types]` line changes another mod's damage as soon as the file is saved.

## 6. Several players

- [ ] Two clients, one on Extreme and one on Off, in the same fight: each sees their own setting, and neither errs.
- [ ] One with ragdolls off sees vanilla's death while the other sees the body.
- [ ] Both see the body come to rest in the same place.
- [ ] A client that joins or walks up later sees wounds and bodies already there.
- [ ] A client without the mod: note whether it can join, and what it sees.
- [ ] Dedicated server: start, fight, stop, with no error in its log.

## 7. Save and load

- [ ] A wounded mob and a wounded player keep their wounds over a restart, and their slowness.
- [ ] Bodies and chunks are gone after it.
- [ ] A respawned player is whole.

## 8. Load

- [ ] Kill 50 mobs at once with TNT on Medium, then on Extreme. Note the tick time and frame rate.
- [ ] Bodies never go past `max_bodies`, and none stay behind after `chunk_seconds`.
