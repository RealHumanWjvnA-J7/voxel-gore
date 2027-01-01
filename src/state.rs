//! What crosses from the server to clients, and what a world keeps.
//!
//! | what | how | when | saved |
//! |---|---|---|---|
//! | a living body's wounds ([`WOUNDS`]) | attachment on the entity or player | once a hit, once a healing step | yes |
//! | what a wounded one wears ([`WORN`]) | attachment on the entity or player | when it is wounded, and when it changes | yes |
//! | a ragdoll's or chunk's make-up ([`REMAINS`]) | attachment on its own entity | once, as it appears | no |
//! | where its pieces are ([`MOTION`]) | attachment on its own entity | twice a second while it moves, once as it settles | no |
//! | blood and its direction ([`Splash`]) | payload to players near | once a hit | no |
//!
//! Attachments also reach a client that comes into view later, so nothing is sent again by hand.
use crate::carve::Fragment;
use crate::dress::{Place, Worn};
use crate::math::{Pose, Quat, V3};
use crate::model::species_index;
use crate::nerve::{Life, Nerves};
use crate::ragdoll::{Assembly, Body, Joint, MAX_PIECES, Ragdoll, Stand};
use crate::voxel::{Bits, Layout, SIZES, take};
use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, PayloadCodec, Tag};

pub const REMAINS_KIND: &str = "voxel_gore:remains";

const fn bytes(name: &'static str) -> AttachmentType<Vec<u8>> {
    AttachmentType {
        namespace: "voxel_gore",
        name,
        default: Vec::new,
        codec: Some(AttachmentCodec {
            encode: |v| Ok([("v".into(), Tag::ByteArray(v.clone()))].into()),
            decode: |c: &Compound| match c.get(&"v".into()) {
                Some(Tag::ByteArray(v)) => Ok(v.clone()),
                _ => Err(AttachmentError::Decode),
            },
        }),
        copy_on_death: false,
        sync: true,
    }
}
pub static WOUNDS: AttachmentType<Vec<u8>> = bytes("wounds");
pub static REMAINS: AttachmentType<Vec<u8>> = bytes("remains");
pub static MOTION: AttachmentType<Vec<u8>> = bytes("motion");

/// What a wounded one wears that its wounds tear: its clothes and armour.
pub static WORN: AttachmentType<Vec<u8>> = bytes("worn");
pub fn encode_worn(all: &[Worn]) -> Vec<u8> {
    let mut o = Out::default();
    o.worn(all);
    o.0
}
pub fn decode_worn(bytes: &[u8]) -> Option<Vec<Worn>> {
    let mut i = In(bytes);
    let worn = i.worn()?;
    i.0.is_empty().then_some(worn)
}

/// Blood at a hit.
#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct Splash {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub dx: f32,
    pub dy: f32,
    pub dz: f32,
    /// The damage over the victim's full health.
    pub ratio: f32,
    /// `Class` as a number.
    pub class: u8,
    /// The victim's type, and the entity it is or its remains are.
    pub kind: String,
    pub hostile: bool,
    pub victim: i32,
    /// What it turned to bits, in voxels of a texel.
    pub flesh: i32,
    pub bone: i32,
    pub brain: i32,
    pub guts: i32,
}
impl Splash {
    /// Whether the blow broke the skin.
    pub fn broke(&self) -> bool {
        self.flesh + self.bone + self.brain + self.guts > 0
    }
    pub fn spill(&mut self, s: &crate::carve::Spill, fineness: f64) {
        let texels = |n: u32| (f64::from(n) / fineness).ceil() as i32;
        (self.flesh, self.bone) = (texels(s.flesh), texels(s.bone));
        (self.brain, self.guts) = (texels(s.brain), texels(s.guts));
    }
}

/// A player struck at a body on the ground. The server looks for itself what they hit.
#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct Strike {
    pub body: i32,
}

/// A player pressed the key to pick up `body`, or to put down what they carry.
#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct Carry {
    pub body: i32,
}

/// What a ragdoll or chunk entity is made of, and how it started.
#[derive(Clone, Debug)]
pub struct Remains {
    pub layout: &'static Layout,
    /// The dead entity these are of, whose own body a client then hides. 0 for a chunk.
    pub victim: u32,
    /// The player whose skin it wears.
    pub skin: Option<u128>,
    /// Its own texture where its species has several, such as a cold cow's or a black horse's.
    pub coat: Option<String>,
    pub baby: bool,
    pub hostile: bool,
    /// The dead entity's feet: pieces' places are from here.
    pub origin: V3,
    pub stand: Stand,
    pub parts: Assembly,
    pub life: Life,
    /// What it wore as it died.
    pub worn: Vec<Worn>,
}

#[derive(Default)]
struct Out(Vec<u8>);
impl Out {
    fn text(&mut self, v: &str) {
        self.u8(v.len().min(255) as u8);
        self.0.extend(v.bytes().take(255));
    }
    fn worn(&mut self, all: &[Worn]) {
        self.u8(all.len().min(255) as u8);
        for w in all.iter().take(255) {
            match w {
                Worn::Layer { layer, texture, tint } => {
                    self.u8(0);
                    self.text(layer);
                    self.text(texture);
                    self.u32(*tint);
                }
                Worn::Gear { layer, kind, asset, dye, foil } => {
                    self.u8(1);
                    [layer, kind, asset].iter().for_each(|t| self.text(t));
                    self.u32(dye.map_or(u32::MAX, |d| d & 0xFF_FFFF));
                    self.u8((*foil).into());
                }
                Worn::Item { place, stack } => {
                    self.u8(2);
                    self.u8(*place as u8);
                    self.u32(stack.len() as u32);
                    self.0.extend(stack);
                }
                Worn::Chests => self.u8(3),
            }
        }
    }
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }
    fn f32(&mut self, v: f64) {
        self.0.extend((v as f32).to_le_bytes());
    }
    fn f64(&mut self, v: f64) {
        self.0.extend(v.to_le_bytes());
    }
}
struct In<'a>(&'a [u8]);
impl In<'_> {
    fn worn(&mut self) -> Option<Vec<Worn>> {
        let mut worn = Vec::new();
        for _ in 0..self.u8()? {
            worn.push(match self.u8()? {
                0 => Worn::Layer { layer: self.text()?, texture: self.text()?, tint: self.u32()? },
                1 => Worn::Gear {
                    layer: self.text()?,
                    kind: self.text()?,
                    asset: self.text()?,
                    dye: Some(self.u32()?).filter(|d| *d != u32::MAX),
                    foil: self.u8()? != 0,
                },
                2 => {
                    let place = match self.u8()? {
                        0 => Place::Right,
                        1 => Place::Left,
                        2 => Place::Head,
                        _ => return None,
                    };
                    let n = self.u32()? as usize;
                    Worn::Item { place, stack: take(&mut self.0, n)?.to_vec() }
                }
                3 => Worn::Chests,
                _ => return None,
            });
        }
        Some(worn)
    }
    fn text(&mut self) -> Option<String> {
        let n = usize::from(self.u8()?);
        Some(std::str::from_utf8(take(&mut self.0, n)?).ok()?.to_owned())
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        take(&mut self.0, N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }
    /// A finite number.
    fn f32(&mut self) -> Option<f64> {
        let v = f32::from_le_bytes(self.array()?);
        v.is_finite().then_some(f64::from(v))
    }
    fn f64(&mut self) -> Option<f64> {
        let v = f64::from_le_bytes(self.array()?);
        v.is_finite().then_some(v)
    }
    fn v3(&mut self) -> Option<V3> {
        Some([self.f32()?, self.f32()?, self.f32()?])
    }
}

impl Remains {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Out::default();
        let species = &crate::model::SPECIES[self.layout.species];
        o.u8(5);
        o.u8(species.kind.len() as u8);
        o.0.extend(species.kind.bytes());
        o.u8(self.layout.vs);
        o.u32(self.victim);
        let flags = [
            self.skin.is_some(),
            self.hostile,
            self.baby,
            self.coat.is_some(),
        ];
        o.u8((0..4).map(|n| u8::from(flags[n]) << n).sum());
        if let Some(uuid) = self.skin {
            o.0.extend(uuid.to_le_bytes());
        }
        if let Some(coat) = &self.coat {
            o.u8(coat.len().min(255) as u8);
            o.0.extend(coat.bytes().take(255));
        }
        self.origin.iter().for_each(|v| o.f64(*v));
        o.f32(self.stand.yaw);
        o.f32(self.stand.scale);
        o.f32(self.life.seconds);
        o.u32(self.life.seed);
        o.f32(self.life.hard);
        o.f32(self.life.rises);
        o.u8(self.life.living.into());
        o.u8(self.life.wound.is_some().into());
        self.life.wound.iter().flatten().for_each(|v| o.f32(*v));
        o.u8(self.parts.pieces.len() as u8);
        for f in &self.parts.pieces {
            let n = self.layout.parts[usize::from(f.part)].len();
            o.u8(f.part);
            f.keep.put(n, self.layout.vs, &mut o.0);
            f.hurt.put(n, self.layout.vs, &mut o.0);
        }
        o.u8(self.parts.joints.len() as u8);
        for j in &self.parts.joints {
            o.u8(j.a);
            o.u8(j.b);
            j.at.iter().for_each(|v| o.f32(f64::from(*v)));
            o.f32(f64::from(j.limit));
        }
        o.worn(&self.worn);
        o.0
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut i = In(bytes);
        if i.u8()? != 5 {
            return None;
        }
        let n = usize::from(i.u8()?);
        let kind = std::str::from_utf8(take(&mut i.0, n)?).ok()?;
        let species = species_index(kind)?;
        let vs = i.u8()?;
        if !SIZES.contains(&vs) {
            return None;
        }
        let layout = Layout::of(species, vs);
        let victim = i.u32()?;
        let flags = i.u8()?;
        let skin = if flags & 1 != 0 {
            Some(u128::from_le_bytes(i.array()?))
        } else {
            None
        };
        let coat = if flags & 8 != 0 {
            let n = usize::from(i.u8()?);
            Some(std::str::from_utf8(take(&mut i.0, n)?).ok()?.to_owned())
        } else {
            None
        };
        let origin = [i.f64()?, i.f64()?, i.f64()?];
        let stand = Stand {
            yaw: i.f32()?,
            scale: i.f32()?.clamp(0.01, 64.0),
            vel: [0.0; 3],
        };
        let mut life = Life {
            seconds: i.f32()?.clamp(0.0, 60.0),
            seed: i.u32()?,
            hard: i.f32()?,
            rises: i.f32()?.clamp(0.0, 1.0),
            living: i.u8()? != 0,
            wound: None,
        };
        if i.u8()? != 0 {
            life.wound = Some(i.v3()?);
        }
        let mut parts = Assembly::default();
        let pieces = usize::from(i.u8()?);
        if pieces > MAX_PIECES {
            return None;
        }
        for _ in 0..pieces {
            let part = i.u8()?;
            let n = layout.parts.get(usize::from(part))?.len();
            parts.pieces.push(Fragment {
                part,
                keep: Bits::get_from(n, vs, &mut i.0)?,
                hurt: Bits::get_from(n, vs, &mut i.0)?,
            });
        }
        for _ in 0..i.u8()? {
            let (a, b) = (i.u8()?, i.u8()?);
            let at = i.v3()?.map(|v| v as f32);
            let limit = i.f32()? as f32;
            if usize::from(a.max(b)) >= pieces {
                return None;
            }
            parts.joints.push(Joint { a, b, at, limit });
        }
        let worn = i.worn()?;
        i.0.is_empty().then_some(Self {
            layout,
            victim,
            skin,
            coat,
            baby: flags & 4 != 0,
            hostile: flags & 2 != 0,
            origin,
            stand,
            parts,
            life,
            worn,
        })
    }
    /// The nerves of the ragdoll `doll` of these remains.
    pub fn nerves(&self, doll: &Ragdoll) -> Option<Nerves> {
        doll.nerves_of(self.layout, &self.parts, self.stand.scale, &self.life)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Moving,
    Settled,
    /// Its time is up: it sinks for [`SINK_TICKS`], then its entity goes.
    Sinking,
}
pub const SINK_TICKS: u32 = 30;

/// A key frame: where every piece is.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    pub phase: Phase,
    /// Ticks the body has moved of itself.
    pub lived: u32,
    /// How charred it is: 255 is black all over.
    pub burnt: u8,
    /// Its owner isn't dead.
    pub living: bool,
    /// The entity that carries it, the piece it holds and where on that.
    pub held: Option<(u32, u8, V3)>,
    /// Each piece's pose, speed and spin.
    pub pieces: Vec<(Pose, V3, V3)>,
}
impl Motion {
    pub fn of(phase: Phase, r: &Ragdoll) -> Self {
        let piece = |b: &Body| (b.pose, b.vel, b.spin);
        Self {
            phase,
            lived: r.lived,
            burnt: 0,
            living: false,
            held: None,
            pieces: r.bodies.iter().map(piece).collect(),
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Out::default();
        o.u8(match self.phase {
            Phase::Moving if self.held.is_some() => 3,
            Phase::Moving => 0,
            Phase::Settled => 1,
            Phase::Sinking => 2,
        });
        o.u8(self.burnt);
        o.u8(self.living.into());
        if self.phase == Phase::Moving {
            o.u32(self.lived);
            if let Some((by, piece, at)) = &self.held {
                o.u32(*by);
                o.u8(*piece);
                at.iter().for_each(|v| o.f32(*v));
            }
        }
        for (pose, vel, spin) in &self.pieces {
            pose.p.iter().chain(&pose.q.0).for_each(|v| o.f32(*v));
            if self.phase == Phase::Moving {
                vel.iter().chain(spin).for_each(|v| o.f32(*v));
            }
        }
        o.0
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut i = In(bytes);
        let kind = i.u8()?;
        let phase = match kind {
            0 | 3 => Phase::Moving,
            1 => Phase::Settled,
            2 => Phase::Sinking,
            _ => return None,
        };
        let burnt = i.u8()?;
        let living = i.u8()? != 0;
        let lived = if phase == Phase::Moving { i.u32()? } else { 0 };
        let held = if kind == 3 { Some((i.u32()?, i.u8()?, i.v3()?)) } else { None };
        let mut pieces = Vec::new();
        while !i.0.is_empty() {
            if pieces.len() >= MAX_PIECES {
                return None;
            }
            let p = i.v3()?;
            let q = Quat([i.f32()?, i.f32()?, i.f32()?, i.f32()?]).normalized();
            let (vel, spin) = if phase == Phase::Moving {
                (i.v3()?, i.v3()?)
            } else {
                ([0.0; 3], [0.0; 3])
            };
            pieces.push((Pose { p, q }, vel, spin));
        }
        let there = |h: &(u32, u8, V3)| usize::from(h.1) < pieces.len();
        let held = held.filter(there);
        Some(Self { phase, lived, burnt, living, held, pieces })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ragdoll::assemble;
    use crate::voxel::BodyState;

    fn remains(kind: &str) -> Remains {
        let i = species_index(kind).unwrap();
        let layout = Layout::of(i, crate::model::SPECIES[i].fineness(1));
        let mut body = BodyState::whole(layout);
        body.parts[0].gone.set(30, true);
        body.parts.last_mut().unwrap().hurt.set(9, true);
        Remains {
            layout,
            victim: 77,
            coat: Some("entity/cow/cow_cold".into()),
            baby: true,
            skin: Some(u128::MAX - 5),
            hostile: true,
            origin: [1.5, 64.0, -30_000_000.25],
            stand: Stand {
                yaw: 45.0,
                scale: 0.9375,
                vel: [0.0; 3],
            },
            parts: assemble(layout, &body, true),
            life: Life { seconds: 6.5, seed: 77, wound: Some([1.0, 2.5, -3.0]), hard: 4.0, living: true, rises: 0.25 },
            worn: vec![
                Worn::Layer { layer: "minecraft:sheep#wool".into(), texture: "a/b".into(), tint: 0xFF_8800 },
                Worn::Gear {
                    layer: "minecraft:player#helmet".into(),
                    kind: "humanoid".into(),
                    asset: "minecraft:iron".into(),
                    dye: None,
                    foil: true,
                },
                Worn::Item { place: Place::Left, stack: vec![10, 0, 3] },
                Worn::Chests,
            ],
        }
    }
    #[test]
    fn remains_cross_whole() {
        let r = remains("minecraft:player");
        let bytes = r.encode();
        let got = Remains::decode(&bytes).unwrap();
        assert_eq!(got.parts, r.parts);
        assert_eq!((got.victim, got.skin, got.hostile), (77, r.skin, true));
        assert_eq!((got.coat, got.baby), (r.coat, true));
        assert_eq!(got.origin, r.origin);
        assert_eq!((got.stand.scale, got.life), (0.9375, r.life));
        for cut in 0..bytes.len() {
            assert!(Remains::decode(&bytes[..cut]).is_none(), "cut at {cut}");
        }
    }
    #[test]
    fn a_detailed_body_costs_not_much_more() {
        for s in crate::model::SPECIES {
            let layout = Layout::of(species_index(s.kind).unwrap(), s.fineness(0));
            let mut r = remains(s.kind);
            r.layout = layout;
            let mut body = BodyState::whole(layout);
            // Holes all over it.
            for (n, p) in body.parts.iter_mut().enumerate() {
                let all = layout.parts[n].len();
                (0..all).filter(|i| i / 9 % 5 == 1).for_each(|i| p.gone.set(i, true));
                (0..all).filter(|i| i / 31 % 7 == 1).for_each(|i| p.hurt.set(i, true));
            }
            r.parts = assemble(layout, &body, true);
            let bytes = r.encode();
            assert!(bytes.len() < 60_000, "{}: {}", s.kind, bytes.len());
            assert_eq!(Remains::decode(&bytes).unwrap().parts, r.parts);
        }
        let whole = remains("minecraft:zombie");
        let layout = Layout::of(whole.layout.species, 0);
        let parts = assemble(layout, &BodyState::whole(layout), true);
        let bytes = Remains { layout, parts, ..whole }.encode();
        assert!(bytes.len() < 2500, "{}", bytes.len());
    }
    #[test]
    fn a_death_costs_little_on_the_wire() {
        let (mut most, mut whose) = (0, "");
        for s in crate::model::SPECIES {
            let r = remains(s.kind);
            let doll = Ragdoll::new(r.layout, &r.parts, &r.stand);
            let frame = Motion::of(Phase::Moving, &doll).encode().len();
            let size = r.encode().len();
            if size > most {
                (most, whose) = (size, s.kind);
            }
            // A spider is twenty pieces, most others eleven.
            assert!(frame < 55 * r.parts.pieces.len() + 100, "{}: {frame}", s.kind);
        }
        // A ravager is ten cows; that much is sent once.
        assert!(most < 11_000, "{whose}: {most}");
    }
    #[test]
    fn key_frames_cross_and_refuse_nonsense() {
        let r = remains("minecraft:pig");
        let doll = Ragdoll::new(r.layout, &r.parts, &r.stand);
        for phase in [Phase::Moving, Phase::Settled, Phase::Sinking] {
            let bytes = Motion::of(phase, &doll).encode();
            let got = Motion::decode(&bytes).unwrap();
            assert_eq!((got.phase, got.pieces.len()), (phase, doll.bodies.len()));
            assert!(Motion::decode(&bytes[..bytes.len() - 1]).is_none());
        }
        let mut carried = Motion::of(Phase::Moving, &doll);
        carried.held = Some((8, 2, [0.25, -0.5, 0.0]));
        carried.burnt = 200;
        assert_eq!(Motion::decode(&carried.encode()).unwrap().burnt, 200);
        assert_eq!(Motion::decode(&carried.encode()).unwrap().held, carried.held);
        carried.held = Some((8, 200, [0.0; 3]));
        assert_eq!(Motion::decode(&carried.encode()).unwrap().held, None);
        assert!(Motion::decode(&[]).is_none());
        assert!(Motion::decode(&[9]).is_none());
        let mut bad = Motion::of(Phase::Settled, &doll).encode();
        bad[3..7].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Motion::decode(&bad).is_none());
    }
    #[test]
    fn clothes_reach_the_client_as_they_are() {
        let all = vec![
            Worn::Layer { layer: "minecraft:villager#main".into(), texture: "entity/villager/type/snow".into(), tint: 0xFF_FFFF },
            Worn::Gear { layer: "minecraft:player#boots".into(), kind: "humanoid".into(), asset: "minecraft:iron".into(), dye: None, foil: true },
        ];
        let bytes = encode_worn(&all);
        assert_eq!(decode_worn(&bytes), Some(all));
        assert_eq!(decode_worn(&bytes[..bytes.len() - 1]), None);
        assert_eq!(decode_worn(&[]), None);
    }
}
