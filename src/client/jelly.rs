//! Slimes: clear jelly around a darker core, with holes in it where it was hit.
//!
//! The game draws a slime's jelly as a layer of its own that no mod can cut into or hide. So a
//! wounded slime is drawn here whole, before the game would, and the game is told not to.
use super::{Batch, Look, Scene, batches, ready, rigs::there, times};
use crate::math::{V3, mul};
use crate::mesh::{Paint, Quad};
use crate::model::{JELLY_WIDE, SPECIES, Tissue};
use crate::ragdoll::Stand;
use crate::rig::{Model, Side, drawn};
use crate::voxel::Layout;
use mod_api::{BlockEntityDrawContext, ClientHost, DynamicTextureError, Identifier, MobRender, ModelPart, RenderTypeRef};
use std::sync::Arc;

/// Where each of them is, and it.
pub type Eyes = Vec<(V3, ModelPart)>;
const TEXTURE: &str = "voxel_gore:jelly";
const SKIN: &str = "entity/slime/slime";

/// A clear green with a little more in it here and there.
fn pixels() -> Vec<u8> {
    let mut rng = crate::math::Rng(11);
    (0..256)
        .flat_map(|i| {
            let edge = i % 16 == 0 || i % 16 == 15 || !(16..240).contains(&i);
            let l = 0.9 + 0.1 * rng.unit() + if edge { 0.06 } else { 0.0 };
            let c = |v: f64| (v * l).min(255.0) as u8;
            [c(126.0), c(206.0), c(104.0), if edge { 176 } else { 146 }]
        })
        .collect()
}

impl Scene {
    /// Makes what jelly is drawn with, once there is any.
    pub fn jelly_ready(&mut self, host: &mut dyn ClientHost) {
        let slimy = |i: usize| SPECIES[i].tissue == Tissue::Slime;
        let any = self.wounds.values().any(|w| slimy(w.species)) || self.lying.values().any(|l| slimy(l.remains.layout.species));
        if !any {
            return;
        }
        if self.tools.jelly.is_none()
            && let Ok(id) = Identifier::parse(TEXTURE)
            && matches!(host.create_dynamic_texture(&id, 16, 16, &pixels()), Ok(()) | Err(DynamicTextureError::NameTaken))
        {
            self.tools.jelly = Some(host.render_assets().entity_translucent(&id));
        }
        if self.eyes.is_none() {
            let tree = host.bake_layer("minecraft:slime#main");
            self.eyes = Some(Arc::new(tree.map_or(Vec::new(), |t| eyes(&t))));
        }
    }
    /// Draws a living slime that has wounds. False when there is none to draw.
    pub fn jelly_lives(&mut self, host: &dyn ClientHost, e: &MobRender<'_>, draw: &mut dyn BlockEntityDrawContext) -> bool {
        let Some(w) = self.wounds.get(&e.id).filter(|w| w.shown && SPECIES[w.species].tissue == Tissue::Slime) else {
            return false;
        };
        let size = host.entity(e.id).and_then(|e| e.dimensions(host)).map_or(1.0, |d| d[0] / JELLY_WIDE);
        draw.push();
        draw.translate([0.0, (1.501 * size) as f32, 0.0]);
        draw.scale([size as f32; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], 180.0, [0.0; 3]);
        let look = Look { texture: SKIN, plain: SKIN, tissue: Tissue::Slime, red: e.hurt_time > 0, aged: Default::default() };
        for m in &w.parts {
            let gone = &w.state.parts[m.part].gone;
            self.jelly(draw, &m.quads, &m.ready[0], w.layout, |v| !gone.get(v), &look);
        }
        draw.pop();
        // Where its wounds are, for what runs out of them.
        let body = SPECIES[w.species].body;
        let rest = body.parts.iter().map(|p| p.rest()).collect();
        let stand = Stand { yaw: e.body_yaw.into(), scale: size, vel: [0.0; 3] };
        if let Some(w) = self.wounds.get_mut(&e.id) {
            w.seen = Some((stand, rest));
        }
        true
    }
    /// Draws a piece of jelly in its part's frame: the core first, then what it shows through.
    pub fn jelly(
        &self,
        draw: &mut dyn BlockEntityDrawContext,
        quads: &[Quad],
        solid: &[Batch],
        layout: &Layout,
        has: impl Fn(usize) -> bool,
        look: &Look<'_>,
    ) {
        let Some(clear) = self.tools.jelly else {
            batches(draw, solid, look);
            return;
        };
        let core: Vec<Quad> = quads.iter().filter(|q| q.paint == Paint::Organ).copied().collect();
        // The core is whole inside the jelly, where no wall of it shows by itself.
        batches(draw, &ready(&core), look);
        let inner = core_of(layout, &has);
        if !inner.is_empty() {
            batches(draw, &inner, look);
        }
        let red = if look.red { 0xFF_8080 } else { 0xFF_FFFF };
        for (at, part) in self.eyes.iter().flat_map(|e| e.iter()) {
            if there(layout, 0, *at, &has) {
                draw.model_part(part, SKIN, red);
            }
        }
        shell(draw, quads, clear, times(red, look.aged.cloth()));
    }
}
/// The jelly's own faces, clear.
fn shell(draw: &mut dyn BlockEntityDrawContext, quads: &[Quad], clear: RenderTypeRef, tint: u32) {
    for q in quads.iter().filter(|q| q.paint != Paint::Organ) {
        let corners = q.corners.map(|c| mul(c, 1.0 / 16.0).map(|v| v as f32));
        let [u0, v0, u1, v1] = q.uv.map(|t| t / 16.0);
        // A wall inside a wound is a little darker than the skin.
        let tint = if q.paint == Paint::Skin { tint } else { times(tint, 0xC8_D8C0) };
        draw.textured_quad(clear, corners, [[u0, v0], [u0, v1], [u1, v1], [u1, v0]], tint);
    }
}
/// The core's own walls, which the jelly around them leaves out of the mesh.
fn core_of(layout: &Layout, has: &impl Fn(usize) -> bool) -> Vec<Batch> {
    let p = &layout.parts[0];
    let none = crate::voxel::Bits::new(p.len());
    let mut keep = crate::voxel::Bits::new(p.len());
    let core = |i: &usize| p.mats[*i] == crate::voxel::Mat::Organ && has(*i);
    (0..p.len()).filter(core).for_each(|i| keep.set(i, true));
    let mut out = Vec::new();
    crate::mesh::build(layout, 0, &keep, &none, None, &mut out);
    ready(&out)
}
/// A slime's eyes and mouth, in its model's frame.
fn eyes(tree: &ModelPart) -> Eyes {
    let m = Model::vanilla(tree);
    let now = m.resting();
    let mut out = Vec::new();
    for (i, b) in m.bones.iter().enumerate() {
        if !(b.name.contains("eye") || b.name.contains("mouth")) {
            continue;
        }
        let here = m.place(i, &now);
        for cube in b.cubes() {
            let sides: Vec<Side> = cube.sides.iter().map(|s| Side { at: s.at.map(|v| here.apply(v)), uv: s.uv }).collect();
            out.push((super::middle(&sides), drawn(&sides)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::{Bits, BodyState, Mat};

    fn slime() -> &'static Layout {
        Layout::of(crate::model::species_index("minecraft:slime").unwrap(), 1)
    }
    #[test]
    fn a_slime_is_jelly_around_a_core_and_has_no_bones() {
        let l = slime();
        let p = &l.parts[0];
        let count = |m: Mat| p.mats.iter().filter(|x| **x == m).count();
        assert_eq!((p.len(), count(Mat::Bone), count(Mat::Organ)), (512, 0, 64));
        // The core shows all its sides, though jelly is around it.
        let all = core_of(l, &|_| true);
        let area: usize = all.iter().map(|b| b.part.polygons.len()).sum();
        assert!(all.iter().all(|b| b.paint == Paint::Organ) && area == 6, "{area}");
        let half = core_of(l, &|i| p.slice(i) < 3);
        assert!(half.iter().map(|b| b.part.polygons.len()).sum::<usize>() == 6);
        assert_eq!(pixels().len(), 1024);
    }
    #[test]
    fn a_slime_is_cut_apart_like_anything_else() {
        let l = slime();
        let mut state = BodyState::whole(l);
        let hit = crate::carve::Hit {
            wound: crate::damage::Wound::new(crate::damage::Class::Blade),
            from: [0.0, 20.0, -50.0],
            dir: [0.0, 0.0, 1.0],
            ratio: 1.2,
            seed: 3,
            lethal: true,
        };
        let limits = crate::carve::Limits { dismember: true, hang_chance: 0.0, max_voxels: 9999 };
        let out = crate::carve::carve(l, &mut state, &hit, &limits).unwrap();
        assert!(out.removed > 20 && state.gone() > 20);
        let parts = crate::ragdoll::assemble(l, &state, true);
        assert!(parts.pieces.len() >= 2, "{}", parts.pieces.len());
        let mut quads = Vec::new();
        crate::mesh::build(l, 0, &parts.pieces[0].keep, &Bits::new(512), None, &mut quads);
        assert!(quads.iter().any(|q| q.paint == Paint::Flesh));
    }
}
