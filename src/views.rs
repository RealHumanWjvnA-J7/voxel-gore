//! The picture of another camera: a gun's scope, a mirror, a monitor.
//!
//! The game draws the world again for such a camera, but without anything mods add to it freely, so
//! lying blood, drops and bits would be missing there. `src/mixins/view_drawn.rs` runs in the
//! game's renderer once such a picture is drawn, and adds them by what is made ready here. Creatures
//! and bodies are the game's own to draw and need nothing.
use crate::client::Client;
use std::any::Any;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// What the renderer keeps between frames. Only it knows the type.
pub type Kept = Option<Box<dyn Any + Send>>;

/// The side of the texture that holds the colours of lying blood, a texel for each cell.
pub const SHEET: u32 = 2048;
/// The bytes of a corner: its place from the camera, where it is on that texture or -1, its colour.
pub const STRIDE: u64 = 24;

/// A face's cells, red, green, blue and alpha, and where they go on the texture.
pub struct Tile {
    pub at: [u32; 2],
    pub side: u32,
    pub cells: Vec<u8>,
}
/// What to draw, as triangles. First what lies flat on blocks, then what is solid, then what is clear.
#[derive(Default)]
pub struct Picture {
    pub tiles: Vec<Tile>,
    pub corners: Vec<u8>,
    pub flat: u32,
    pub solid: u32,
    pub clear: u32,
}
impl Picture {
    pub(crate) fn put(&mut self, at: [[f32; 3]; 4], uv: [[f32; 2]; 4], argb: u32) -> u32 {
        for i in [0, 1, 2, 0, 2, 3] {
            at[i].iter().chain(&uv[i]).for_each(|v| self.corners.extend(v.to_le_bytes()));
            let [a, r, g, b] = argb.to_be_bytes();
            self.corners.extend([r, g, b, a]);
        }
        6
    }
    pub fn is_empty(&self) -> bool {
        self.flat + self.solid + self.clear == 0
    }
}

static CLIENT: Mutex<Weak<Client>> = Mutex::new(Weak::new());
static KEPT: Mutex<Kept> = Mutex::new(None);

pub(crate) fn watch(client: &Arc<Client>) {
    *CLIENT.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(client);
}

/// Adds this mod's share to a picture from `eye`, seen by the matrix `view`, by columns. `ready` sets
/// up what is kept and tells whether it had to; then `show` draws.
pub fn draw(eye: [f64; 3], view: [f32; 16], ready: impl FnOnce(&mut Kept) -> bool, show: impl FnOnce(&Picture, &mut Kept)) {
    let client = CLIENT.lock().unwrap_or_else(PoisonError::into_inner).upgrade();
    let Some(client) = client.filter(|c| c.has_blood()) else { return };
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let anew = ready(&mut kept);
    let picture = client.picture(eye, view, anew);
    if !picture.is_empty() {
        show(&picture, &mut kept);
    }
}

pub const SHADER: &str = r#"
struct View {
    matrix: mat4x4<f32>,
    // x: the picture is kept as linear light.
    light: vec4<f32>,
}
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var sheet: texture_2d<f32>;

struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}
@vertex
fn corner(@location(0) at: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>) -> Corner {
    return Corner(view.matrix * vec4<f32>(at, 1.0), uv, color);
}
fn kept(c: vec4<f32>) -> vec4<f32> {
    if (view.light.x < 0.5) {
        return c;
    }
    let low = c.rgb / 12.92;
    let high = pow((c.rgb + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(high, low, c.rgb <= vec3<f32>(0.04045)), c.a);
}
@fragment
fn lying(in: Corner) -> @location(0) vec4<f32> {
    let c = textureLoad(sheet, vec2<i32>(floor(in.uv)), 0);
    if (c.a < 0.01) {
        discard;
    }
    return kept(c * in.color);
}
@fragment
fn plain(in: Corner) -> @location(0) vec4<f32> {
    return kept(in.color);
}
"#;
