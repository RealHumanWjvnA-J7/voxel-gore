use super::*;
use crate::mesh::{skin_of, tests::tree};
use crate::model::{SPECIES, Species, species_index};

fn species(kind: &str) -> &'static Species {
    &SPECIES[species_index(kind).unwrap()]
}
/// What the game would tell of a model as `now` has it.
fn told<'a>(m: &'a Model, now: &'a [Placed]) -> impl Iterator<Item = (&'a str, PartPose)> {
    m.bones.iter().zip(now).map(|(b, p)| {
        let turn = p.pose.q.to_vec();
        let only = turn.iter().filter(|t| t.abs() > 1e-9).count() <= 1;
        assert!(only, "a test turns about one axis");
        let [x, y, z] = p.pose.p.map(|v| v as f32);
        let [rx, ry, rz] = turn.map(|v| v as f32);
        let [sx, sy, sz] = p.scale.map(|v| v as f32);
        let mut out = PartPose::offset_and_rotation(x, y, z, rx, ry, rz);
        (out.x_scale, out.y_scale, out.z_scale) = (sx, sy, sz);
        (b.name.as_str(), out)
    })
}
/// Each bone's name, what the pack calls it, and how it rests.
pub fn rests(m: &Model) -> Vec<(String, String, PartPose)> {
    let now = m.resting();
    let all: Vec<PartPose> = told(m, &now).map(|t| t.1).collect();
    m.bones.iter().zip(all).map(|(b, p)| (b.name.clone(), b.id.clone(), p)).collect()
}
/// A zombie as an export of the vanilla model writes it.
const PLAIN: &str = r#"{ "textureSize": [64, 64], "models": [
  {"part": "head", "id": "head", "invertAxis": "xy", "translate": [0, -24, 0],
   "boxes": [{"coordinates": [-4, 24, -4, 8, 8, 8], "textureOffset": [0, 0]}]},
  {"part": "body", "id": "body", "invertAxis": "xy", "translate": [0, -24, 0],
   "boxes": [{"coordinates": [-4, 12, -2, 8, 12, 4], "textureOffset": [16, 16]}]},
  {"part": "right_arm", "id": "right_arm", "invertAxis": "xy", "translate": [-5, -22, 0],
   "boxes": [{"coordinates": [4, 12, -2, 4, 12, 4], "textureOffset": [40, 16]}]},
  {"part": "left_arm", "id": "left_arm", "invertAxis": "xy", "translate": [5, -22, 0], "mirrorTexture": "u",
   "boxes": [{"coordinates": [-8, 12, -2, 4, 12, 4], "textureOffset": [40, 16]}]},
  {"part": "right_leg", "id": "right_leg", "invertAxis": "xy", "translate": [-1.9, -12, 0],
   "boxes": [{"coordinates": [-0.1, 0, -2, 4, 12, 4], "textureOffset": [0, 16]}]},
  {"part": "left_leg", "id": "left_leg", "invertAxis": "xy", "translate": [1.9, -12, 0], "mirrorTexture": "u",
   "boxes": [{"coordinates": [-3.9, 0, -2, 4, 12, 4], "textureOffset": [0, 16]}]}
]}"#;
/// One made for movement: all hangs on the body, the eyes are boxes of their own, a lid is shrunk
/// away, the parts of the game stay empty.
pub const LIVELY: &str = r#"{ "texture": "textures/entity/zombie/zombie.png", "textureSize": [64, 64], "models": [
  {"part": "head", "id": "head", "submodels": []},
  {"part": "right_arm", "id": "right_arm"}, {"part": "left_arm", "id": "left_arm"},
  {"part": "right_leg", "id": "right_leg"}, {"part": "left_leg", "id": "left_leg"},
  {"part": "nothing_like_it", "id": "x", "submodels": [{"id": "y"}]},
  {"part": "body", "id": "body", "invertAxis": "xy", "translate": [0, -24, 0], "submodels": [
    {"id": "body2", "invertAxis": "xy", "translate": [0, 12, 0],
     "boxes": [{"coordinates": [-4, 0, -2, 8, 12, 4], "textureOffset": [16, 16]}],
     "submodels": [
      {"id": "head2", "invertAxis": "xy", "translate": [0, 12, 0],
       "boxes": [{"coordinates": [-4, 0, -4, 8, 8, 8], "textureOffset": [0, 0]},
                 {"coordinates": [-4, 0, -4, 8, 8, 8], "textureOffset": [32, 0], "sizeAdd": 0.5}],
       "submodels": [
        {"id": "left_eye", "invertAxis": "xy", "translate": [0, 4, -4],
         "boxes": [{"coordinates": [-3, -1, -0.1, 2, 1, 0], "uvNorth": [8, 12, 10, 13]}]},
        {"id": "lid", "invertAxis": "xy", "translate": [0, 4, -4], "scale": 0,
         "boxes": [{"coordinates": [-3, -1, -0.2, 2, 1, 0], "uvNorth": [8, 10, 10, 11]}]}]},
      {"id": "right_arm2", "invertAxis": "xy", "translate": [5, 10, 0],
       "boxes": [{"coordinates": [-1, -10, -2, 4, 12, 4], "textureOffset": [40, 16]}]},
      {"id": "left_arm2", "invertAxis": "xy", "translate": [-5, 10, 0],
       "boxes": [{"coordinates": [-3, -10, -2, 4, 12, 4], "textureOffset": [40, 16]}]}]},
    {"id": "right_leg2", "invertAxis": "xy", "translate": [1.9, 12, 0],
     "boxes": [{"coordinates": [-2, -12, -2, 4, 12, 4], "textureOffset": [0, 16]}]},
    {"id": "left_leg2", "invertAxis": "xy", "translate": [-1.9, 12, 0],
     "boxes": [{"coordinates": [-2, -12, -2, 4, 12, 4], "textureOffset": [0, 16]}]}]}
]}"#;
fn model(text: &str) -> (Model, Model) {
    let plain = Model::vanilla(&tree(species("minecraft:zombie").body, false));
    let packed = plain.packed("minecraft:zombie", "optifine/cem", text, &mut |_| None).unwrap();
    (plain, packed)
}
fn fitted(m: &Model) -> Fit {
    let body = species("minecraft:zombie").body;
    m.fit(body.parts, skin_of(&tree(body, false), body).as_ref())
}

#[test]
fn a_box_is_unfolded_as_the_game_unfolds_its_own() {
    // The same box twice: by the game, and as an export would write it.
    let (plain, packed) = model(PLAIN);
    for s in packed.bones.iter().flat_map(|b| &b.boxes).flat_map(|c| &c.sides) {
        // Faces look out.
        let n = crate::math::cross(sub(s.at[1], s.at[0]), sub(s.at[2], s.at[1]));
        assert!(len(n) > 1.0, "{s:?}");
    }
    let by_name = |m: &Model, name: &str| {
        let i = m.find(name).unwrap();
        let here = m.place(i, &m.resting());
        let mut sides: Vec<Side> = m.bones[i].boxes[0].sides.clone();
        sides.iter_mut().for_each(|s| s.at = s.at.map(|v| here.apply(v)));
        sides
    };
    // The test's own tree takes its textures from (0, 16), as the right leg does.
    let (ours, theirs) = (by_name(&packed, "cem#4"), by_name(&plain, "right_leg"));
    for a in &ours {
        let b = theirs.iter().find(|b| a.at.iter().all(|v| b.at.iter().any(|w| len(sub(*v, *w)) < 1e-4)));
        let b = b.unwrap_or_else(|| panic!("no such side: {a:?}"));
        for (v, uv) in a.at.iter().zip(a.uv) {
            let k = b.at.iter().position(|w| len(sub(*v, *w)) < 1e-4).unwrap();
            assert!((0..2).all(|i| (uv[i] - b.uv[k][i]).abs() < 1e-5), "{a:?} {b:?}");
        }
        let normal = |s: &Side| crate::math::cross(sub(s.at[1], s.at[0]), sub(s.at[2], s.at[1]));
        assert!(crate::math::dot(normal(a), normal(b)) > 0.0, "{a:?} {b:?}");
    }
}
#[test]
fn every_part_finds_its_bone_and_rests_where_the_body_does() {
    for text in [PLAIN, LIVELY] {
        let (_, m) = model(text);
        let fit = fitted(&m);
        let now = m.resting();
        for (def, slot) in species("minecraft:zombie").body.parts.iter().zip(&fit.slots) {
            let slot = slot.as_ref().unwrap_or_else(|| panic!("{}", def.name));
            let id = &m.bones[slot.bone].id;
            assert_eq!(plain_name(id), def.name);
            let here = m.place(slot.bone, &now).then(&Placed::rigid(slot.to));
            let rest = def.rest();
            assert!(len(sub(here.pose.p, rest.p)) < 0.01, "{id}: {:?} {:?}", here.pose.p, rest.p);
            assert!(slot.missing.is_empty());
        }
    }
}
#[test]
fn a_model_is_used_only_when_the_game_has_the_same_bones() {
    let (plain, a) = model(PLAIN);
    let (_, b) = model(LIVELY);
    let rest = |m: &Model| m.resting();
    assert!(a.is(&mut told(&a, &rest(&a))));
    assert!(b.is(&mut told(&b, &rest(&b))));
    assert!(!a.is(&mut told(&b, &rest(&b))) && !b.is(&mut told(&a, &rest(&a))));
    assert!(plain.is(&mut told(&plain, &rest(&plain))) && !plain.is(&mut told(&a, &rest(&a))));
    // A bone whose part the game doesn't know is counted, but isn't there.
    assert!(b.find("cem#5").is_none() && b.find("cem#6").is_none() && b.find("cem#7").is_some());
    // And read a little wrongly it is another model.
    let mut off = rest(&a);
    off[1].pose.p[1] += 1.0;
    let moved: Vec<(String, PartPose)> = told(&a, &off).map(|(n, p)| (n.to_owned(), p)).collect();
    let cem = a.bones.iter().position(|b| b.name.starts_with("cem#")).unwrap();
    off = rest(&a);
    off[cem].pose.p[1] += 1.0;
    let bent: Vec<(String, PartPose)> = told(&a, &off).map(|(n, p)| (n.to_owned(), p)).collect();
    assert!(a.is(&mut moved.iter().map(|(n, p)| (n.as_str(), *p))), "only the pack's own are looked at");
    assert!(!a.is(&mut bent.iter().map(|(n, p)| (n.as_str(), *p))));
}
#[test]
fn a_part_goes_where_its_bone_does() {
    let (_, m) = model(LIVELY);
    let fit = fitted(&m);
    let id = |id: &str| m.bones.iter().position(|b| b.id == id).unwrap();
    let mut now = m.resting();
    // The body bows a quarter turn about the waist: the head goes ahead and down with it.
    now[id("body2")].pose.q = Quat::euler_zyx(std::f64::consts::FRAC_PI_2, 0.0, 0.0);
    let mut heard = Vec::new();
    m.take(&mut told(&m, &now), &mut heard);
    let slot = fit.slots[1].as_ref().unwrap();
    let head = m.place(slot.bone, &heard).then(&Placed::rigid(slot.to));
    // The waist is at y 12 of the model, the neck 12 texels from it.
    assert!(len(sub(head.pose.p, [0.0, 12.0, -12.0])) < 0.01, "{:?}", head.pose.p);
    let leg = fit.slots[4].as_ref().unwrap();
    let leg = m.place(leg.bone, &heard).then(&Placed::rigid(leg.to));
    assert!(len(sub(leg.pose.p, [-1.9, 12.0, 0.0])) < 0.01, "{:?}", leg.pose.p);
}
#[test]
fn what_hangs_on_a_part_is_known_to() {
    let (_, m) = model(LIVELY);
    let fit = fitted(&m);
    let of = |id: &str| fit.extras.iter().filter(|e| m.bones[e.bone].id == id).collect::<Vec<_>>();
    let eye = of("left_eye")[0];
    let (part, mid) = eye.on.unwrap();
    assert_eq!((part, eye.is, eye.coat, eye.sides.len()), (1, None, false, 1));
    // On the face, which is ahead: low z; above the middle of it is a lower y.
    assert!(mid[2] < -3.9 && (-5.0..-2.0).contains(&mid[1]), "{mid:?}");
    let hat = of("head2");
    assert_eq!(hat.len(), 2);
    assert!(hat.iter().any(|h| h.is == Some(1)) && hat.iter().any(|h| h.is.is_none() && h.coat));
    assert!(m.place(of("lid")[0].bone, &m.resting()).gone());
    assert_eq!(m.texture_of(eye.bone), Some("entity/zombie/zombie"));
    // The head is under the body's bone: hidden with it, it has to be drawn.
    let body = fit.slots[0].as_ref().unwrap().bone;
    assert!(m.under(fit.slots[1].as_ref().unwrap().bone, &[body]));
    assert!(!m.under(fit.slots[4].as_ref().unwrap().bone, &[body]));
}
#[test]
fn a_lying_trunk_is_found_whichever_way_the_pack_made_it() {
    // A cow's: the game turns an upright box down, this pack makes a lying one.
    let body = species("minecraft:cow").body;
    let plain = Model::vanilla(&tree(body, false));
    let text = r#"{"textureSize": [64, 64], "models": [{"part": "body", "id": "body", "submodels": [
        {"id": "trunk", "translate": [0, 0, 0],
         "boxes": [{"coordinates": [-6, -3, -10, 12, 10, 18], "uvNorth": [0, 0, 12, 10]}]}]}]}"#;
    let m = plain.packed("minecraft:cow", "emf/cem", text, &mut |_| None).unwrap();
    let fit = m.fit(body.parts, None);
    let slot = fit.slots[0].as_ref().expect("the trunk");
    assert_eq!(m.bones[slot.bone].id, "trunk");
    // The box it found is its own, in its own frame.
    let (min, max) = m.bones[slot.bone].boxes[0].span(|v| slot.to.unapply(v));
    let b = body.parts[0].boxes[0];
    assert!(min.iter().zip(b.min).all(|(a, b)| (a - f64::from(b)).abs() < 1e-6), "{min:?}");
    assert!((max[1] - min[1] - 18.0).abs() < 1e-6, "{min:?} {max:?}");
}
#[test]
fn files_name_other_files_and_textures() {
    let plain = Model::vanilla(&tree(species("minecraft:pig").body, false));
    let text = r#"{"models": [{"model": "pig_head.jpm", "part": "head", "texture": "skin.png"}]}"#;
    let mut asked = Vec::new();
    let m = plain.packed("minecraft:pig", "emf/cem/pig", text, &mut |p| {
        asked.push(p.to_owned());
        Some(r#"{"id": "noddle", "boxes": [{"coordinates": [0, 0, 0, 1, 1, 1], "textureOffset": [0, 0]}]}"#.into())
    });
    let m = m.unwrap();
    assert_eq!(asked, ["emf/cem/pig/pig_head.jpm"]);
    let bone = m.find("cem#0").unwrap();
    assert_eq!(m.bones[bone].id, "noddle");
    assert_eq!(m.texture_of(bone), Some("minecraft:emf/cem/pig/skin"));
    assert_eq!(sprite("optifine/cem", "textures/entity/pig/pig.png").unwrap(), "entity/pig/pig");
    assert_eq!(path("optifine/cem", "~/cem/a.jpm"), "optifine/cem/a.jpm");
    assert!(sprite("optifine/cem", "../../x").is_none());
    // Nonsense is no model, and no panic.
    for bad in ["", "{", "[1]", "{\"models\": 3}", "{\"models\": [{\"part\": 1}]}"] {
        let _ = plain.packed("minecraft:pig", "emf/cem", bad, &mut |_| None);
    }
}
/// A golem whose vines all hang on its trunk, with a texture of their own, and one on no part at all.
pub const OVERGROWN: &str = r#"{ "textureSize": [128, 128], "models": [
  # Packs leave remarks in their files,
  {"part": "head", "id": "head", "translate": [0, 0, 0],
   "boxes": [{"coordinates": [-4, -12, -5.5, 8, 10, 8], "textureOffset": [0, 0]}]},
  {"part": "right_arm", "id": "right_arm", "translate": [0, 0, 0],
   "boxes": [{"coordinates": [-13, -2.5, -3, 4, 30, 6], "textureOffset": [60, 21]}]},
  {"part": "left_arm", "id": "left_arm", "translate": [0, 0, 0],
   "boxes": [{"coordinates": [9, -2.5, -3, 4, 30, 6], "textureOffset": [60, 58]}],
   /* and write numbers as words; */ "scale": '1'},
  {"part": "right_leg", "id": "right_leg", "translate": [0, 0, 0],
   "boxes": [{"coordinates": [-3.5, -3, -3, 6, 16, 5], "textureOffset": [37, 0]}]},
  {"part": "left_leg", "id": "left_leg", "translate": [0, 0, 0], "submodels": [
    {"id": "far_vine", "translate": [-16, -12, 0], "texture": "vines.png",
     "boxes": [{"coordinates": [-2.2, -2, -2, 0, 8, 4], "uvWest": [0, 0, 4, 8]}]}],
   "boxes": [{"coordinates": [-3.5, -3, -3, 6, 16, 5], "textureOffset": [60, 0]}]},
  {"part": "body", "id": "body", "translate": [0, 0, 0],
   "boxes": [{"coordinates": [-9, -2, -6, 18, 12, 11], "textureOffset": [0, 40]}], "submodels": [
    {"id": "head_vine", "translate": [0, -8, -2], "texture": "vines.png",
     "boxes": [{"coordinates": [-3, -3, -6, 6, 6, 0], "uvNorth": [0, 0, 6, 6]}]},
    {"id": "arm_vine", "translate": [11, 20, 0], "texture": "vines.png",
     "boxes": [{"coordinates": [-2, -3, -3.2, 4, 6, 0], "uvNorth": [0, 0, 4, 6]}]},
    {"id": "trunk_vine", "translate": [0, 4, 0], "texture": "vines.png",
     "boxes": [{"coordinates": [-2, -3, -6.2, 4, 6, 0], "uvNorth": [0, 0, 4, 6]}]}]}
]}"#;
#[test]
fn vines_belong_to_what_they_grow_on() {
    let body = species("minecraft:iron_golem").body;
    let tree = tree(body, false);
    let m = Model::vanilla(&tree).packed("minecraft:iron_golem", "optifine/cem", OVERGROWN, &mut |_| None).unwrap();
    let fit = m.fit(body.parts, skin_of(&tree, body).as_ref());
    assert!(fit.slots.iter().all(Option::is_some));
    let on = |id: &str| {
        let e = fit.extras.iter().find(|e| m.bones[e.bone].id == id).unwrap();
        body.parts[e.on.unwrap().0].name
    };
    assert_eq!([on("head_vine"), on("arm_vine"), on("trunk_vine"), on("far_vine")], ["head", "left_arm", "body", "right_arm"]);
}
#[test]
fn what_a_pack_leaves_out_looks_as_the_game_has_it() {
    let body = species("minecraft:zombie").body;
    let tree = tree(body, false);
    let plain = skin_of(&tree, body).unwrap();
    // A head of which the pack paints the face alone.
    let text = r#"{"textureSize": [64, 64], "models": [{"part": "head", "id": "head",
        "boxes": [{"coordinates": [-4, -8, -4, 8, 8, 8], "uvNorth": [8, 8, 16, 16]}]}]}"#;
    let m = Model::vanilla(&tree).packed("minecraft:zombie", "emf/cem", text, &mut |_| None).unwrap();
    let head = body.parts.iter().position(|p| p.name == "head").unwrap();
    let faces = |skin: Option<&Skin>| {
        let l = crate::voxel::Layout::of(species_index("minecraft:zombie").unwrap(), 1);
        let n = l.parts[head].len();
        let mut out = Vec::new();
        crate::mesh::build(l, head, &crate::voxel::Bits::full(n), &crate::voxel::Bits::new(n), skin, &mut out);
        out.iter().filter(|q| q.paint == crate::mesh::Paint::Skin).count()
    };
    let whole = faces(Some(&plain));
    assert!(whole >= 6);
    assert_eq!(faces(Some(&m.fit(body.parts, Some(&plain)).skin)), whole);
    // With nothing to take its place a side is flesh, and never the whole sheet at once.
    assert!(faces(Some(&m.fit(body.parts, None).skin)) < whole);
}
