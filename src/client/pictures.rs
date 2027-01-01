//! Blood and bits as plain triangles, for the pictures of other cameras (`crate::views`).
use super::{BLOOD_QUADS, Client, shade};
use crate::blood::bright;
use crate::math::{V3, sub};
use crate::views::{Picture, SHEET, Tile};

/// Faces whose colours are sent in one picture.
const TILES: usize = 400;
/// A scope looks further than the eye.
const FURTHER: f64 = 2.0;

/// Which faces' colours the renderer has: for each slot the state of it that was sent.
#[derive(Default)]
pub struct Sent {
    side: usize,
    states: Vec<u32>,
}

/// Whether any of `corners`, from the eye, may be in the picture `view` draws.
fn in_sight(view: &[f32; 16], corners: &[[f32; 3]; 4]) -> bool {
    let at = corners.map(|c| -> [f32; 4] {
        std::array::from_fn(|r| view[r] * c[0] + view[4 + r] * c[1] + view[8 + r] * c[2] + view[12 + r])
    });
    // Out of it only when all are past the same side.
    let past = |side: &dyn Fn(&[f32; 4]) -> bool| at.iter().all(side);
    !(past(&|p| p[0] > p[3]) || past(&|p| p[0] < -p[3]) || past(&|p| p[1] > p[3]) || past(&|p| p[1] < -p[3]) || past(&|p| p[3] <= 0.0))
}

impl Client {
    /// Whether there is anything to add to a picture.
    pub fn has_blood(&self) -> bool {
        let s = self.scene();
        s.looks.is_some() && !(s.blood.films.is_empty() && s.blood.dry() && s.gibs.is_empty())
    }
    /// What this mod draws freely in the world, from `eye`. `anew` when the renderer has no colours yet.
    pub fn picture(&self, eye: V3, view: [f32; 16], anew: bool) -> Picture {
        const PLAIN: [[f32; 2]; 4] = [[-1.0; 2]; 4];
        let mut out = Picture::default();
        let mut s = self.scene();
        let s = &mut *s;
        let Some(looks) = s.looks else { return out };
        let (far, partial, dark) = (looks.blood_distance() * FURTHER, s.partial, s.dark);
        let from = |q: &[V3; 4]| q.map(|c| sub(c, eye).map(|v| v as f32));

        let films = &s.blood.films;
        let side = films.side();
        if anew || s.sent.side != side {
            s.sent = Sent { side, states: Vec::new() };
        }
        let across = SHEET as usize / side;
        let (mut tiles, mut quads) = (0, 0);
        for slot in films.seen(eye, far, usize::MAX) {
            if slot >= across * across || quads >= BLOOD_QUADS {
                continue;
            }
            let Some((corners, uv)) = films.sheet(slot) else { continue };
            let corners = from(&corners);
            if !in_sight(&view, &corners) {
                continue;
            }
            let at = [slot % across * side, slot / across * side];
            let (state, cells) = films.state(slot);
            if s.sent.states.len() <= slot {
                s.sent.states.resize(slot + 1, 0);
            }
            if s.sent.states[slot] != state {
                if tiles >= TILES {
                    // Its turn comes in the next picture.
                    continue;
                }
                tiles += 1;
                s.sent.states[slot] = state;
                let cells = cells.iter().flat_map(|c| [c >> 16, c >> 8, *c, c >> 24].map(|v| v as u8)).collect();
                out.tiles.push(Tile { at: at.map(|v| v as u32), side: side as u32, cells });
            }
            // A hair within the face's own cells, so that none of its neighbour's shows.
            let on = |v: f32, at: usize| at as f32 + (v * side as f32).clamp(0.01, side as f32 - 0.01);
            let uv = uv.map(|[u, v]| [on(u, at[0]), on(v, at[1])]);
            out.flat += out.put(corners, uv, 0xFFFF_FFFF);
            quads += 1;
        }
        let light = |lamps: [u8; 2]| bright(i32::from(lamps[0]).max(i32::from(lamps[1]) - dark));
        let mut clear = Vec::new();
        s.blood.streaks(eye, partial, far, |d| {
            let (q, argb) = (from(&d.quad(eye)), d.alpha << 24 | shade(d.color, d.light));
            if !in_sight(&view, &q) {
                return;
            }
            if d.alpha < 0xFF {
                clear.push((q, argb));
            } else {
                out.solid += out.put(q, PLAIN, argb);
            }
        });
        s.gibs.blocks(eye, partial, far, |b| {
            let light = light(b.lamps);
            b.faces(eye, |q, side| {
                let q = from(&q);
                if in_sight(&view, &q) {
                    out.solid += out.put(q, PLAIN, 0xFF00_0000 | shade(b.color, side * light));
                }
            });
        });
        for (q, argb) in clear {
            out.clear += out.put(q, PLAIN, argb);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gibs::Kind;
    use crate::math::Rng;
    use crate::stain::{Ground, Spot, Wet};

    struct Sky;
    impl Ground for Sky {
        fn meets(&self, _: V3, _: V3) -> Option<(V3, V3)> {
            None
        }
        fn buried(&self, _: V3) -> bool {
            false
        }
        fn lamps(&self, _: V3) -> [u8; 2] {
            [0, 15]
        }
        fn spot(&self, _: V3, _: V3) -> Spot {
            Spot::Edge
        }
        fn light(&self, _: V3) -> f32 {
            1.0
        }
        fn wet(&self, _: V3) -> Wet {
            Wet::Dry
        }
    }
    #[test]
    fn a_bit_ahead_is_in_the_picture_and_darker_by_night() {
        let client = Client::default();
        assert!(!client.has_blood());
        {
            let mut s = client.scene();
            s.looks = Some(crate::client::Looks::read(|_| None));
            s.gibs.most = 9;
            for z in [-5.0, 5.0] {
                s.gibs.drop(Kind::Heart, [0.0, 0.0, z], [0.2; 3], [0.0; 3], 0xFF_FFFF, None, &Sky, &mut Rng(1));
            }
        }
        assert!(client.has_blood());
        let day = client.picture([0.0; 3], AHEAD, true);
        // Three sides of the one ahead, and none of the one behind.
        assert_eq!((day.flat, day.solid, day.clear), (0, 18, 0));
        assert_eq!(day.corners.len() as u64, 18 * crate::views::STRIDE);
        client.scene().dark = 11;
        let night = client.picture([0.0; 3], AHEAD, false);
        assert!(night.corners[20] < day.corners[20], "{} {}", night.corners[20], day.corners[20]);
    }

    /// Looks along -z, 90 degrees wide and high, with the far end at depth 0.
    const AHEAD: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., -1., 0., 0., 0.05, 0.];

    #[test]
    fn what_is_beside_or_behind_is_left_out() {
        let quad = |at: V3| [[-0.1, 0.1], [-0.1, -0.1], [0.1, -0.1], [0.1, 0.1]].map(|[x, y]| [x + at[0] as f32, y + at[1] as f32, at[2] as f32]);
        assert!(in_sight(&AHEAD, &quad([0.0, 0.0, -5.0])) && in_sight(&AHEAD, &quad([5.05, 0.0, -5.0])));
        assert!(!in_sight(&AHEAD, &quad([6.0, 0.0, -5.0])) && !in_sight(&AHEAD, &quad([0.0, 0.0, 5.0])));
        // One that reaches past both sides is in it.
        assert!(in_sight(&AHEAD, &[[-9.0, 1.0, -2.0], [-9.0, -1.0, -2.0], [9.0, -1.0, -2.0], [9.0, 1.0, -2.0]]));
    }
}
