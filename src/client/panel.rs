//! The panel of vitals of whoever this player looks at.
//!
//! The server is asked for them four times a second and only while somebody is looked at; the
//! numbers it sends back are all there is to it.
use super::Scene;
use crate::math::{V3, len, looking, mul, ray_box, sub};
use crate::vitals::{Act, Chart, Mood};
use mod_api::{ClientHost, ClipBlock, ClipFluid, DrawContext, Text};

/// How far off somebody can be looked at, in blocks.
const REACH: f64 = 20.0;
/// Ticks between two questions, and how long an answer is shown after the last look.
const ASKS: u32 = 5;
const KEEPS: u32 = 24;
/// The labels, in order.
const LABELS: [&str; 11] =
    ["blood", "loss", "rate", "brain", "spine", "heart", "organs", "pain", "panic", "mood", "act"];

#[derive(Default)]
pub struct Panel {
    pub off: bool,
    chart: Option<Chart>,
    /// Who is looked at, its name, and the tick it last was.
    of: Option<(u32, String)>,
    seen: u32,
    /// The words of the labels and moods in the player's language.
    labels: Vec<String>,
    moods: Vec<String>,
    acts: Vec<String>,
}
impl Panel {
    pub fn told(&mut self, chart: Chart) {
        if self.of.as_ref().is_some_and(|o| o.0 as i32 == chart.id) {
            self.chart = Some(chart);
        }
    }
    pub fn forget_words(&mut self) {
        self.labels.clear();
    }
    fn words(&mut self, host: &dyn ClientHost) {
        let word = |key: String| host.text_string(&Text::translate(&key, Vec::new())).unwrap_or(key);
        self.labels = LABELS.iter().map(|l| word(format!("voxel_gore.vitals.{l}"))).collect();
        self.moods = Mood::ALL.iter().map(|m| word(format!("voxel_gore.mood.{}", m.1))).collect();
        self.acts = Act::ALL.iter().map(|a| word(format!("voxel_gore.act.{a}"))).collect();
    }
    /// The lines to show: a label, a value and its colour.
    fn lines(&self) -> Vec<(&str, String, u32)> {
        let Some(c) = &self.chart else { return Vec::new() };
        let share = |v: f32| (format!("{:.0}%", v * 100.0), health_color(v));
        let feel = |v: f32| (format!("{:.2}%", v * 100.0), health_color(1.0 - v));
        let left = if c.full > 0.0 { c.blood / c.full } else { 1.0 };
        let heavy = if c.full > 0.0 { c.loss / c.full * 60.0 } else { 0.0 };
        let mood = usize::from(c.mood).min(Mood::ALL.len() - 1);
        let values = [
            (format!("{:.0}/{:.0} ml", c.blood, c.full), health_color(((left - 0.4) / 0.6).clamp(0.0, 1.0))),
            (format!("{:.3} ml/s", c.loss), health_color(1.0 - heavy.clamp(0.0, 1.0))),
            (format!("{:.0}", c.rate), 0xFF_FFFF_u32 | 0xFF00_0000),
            share(c.brain),
            share(c.spine),
            share(c.heart),
            share(c.organs),
            feel(c.pain),
            feel(c.panic),
            (self.moods.get(mood).cloned().unwrap_or_default(), Mood::ALL[mood].2 | 0xFF00_0000),
            (self.acts.get(usize::from(c.act)).cloned().unwrap_or_default(), 0xFFE8_E2C8),
        ];
        self.labels.iter().zip(values).map(|(l, (v, color))| (l.as_str(), v, color)).collect()
    }
    pub fn draw(&self, draw: &mut dyn DrawContext) {
        let (Some((_, name)), false) = (&self.of, self.off) else { return };
        let lines = self.lines();
        if lines.is_empty() {
            return;
        }
        let wide = lines.iter().map(|(l, v, _)| draw.text_width(l) + draw.text_width(v) + 10.0).fold(draw.text_width(name), f32::max);
        let [_, high] = draw.size();
        let tall = 13.0 + lines.len() as f32 * 10.0;
        let (x, mut y) = (6.0, ((high - tall) * 0.5).max(2.0));
        draw.fill([x - 3.0, y - 3.0, wide + 6.0, tall + 4.0], 0x90_101014);
        draw.text(name, [x, y], 0xFFFF_FFFF, true);
        y += 13.0;
        for (label, value, color) in lines {
            draw.text(label, [x, y], 0xFFB0_B4BC, true);
            let at = x + wide - draw.text_width(&value);
            draw.text(&value, [at, y], color, true);
            y += 10.0;
        }
    }
}
/// Green when whole, through yellow to red.
fn health_color(v: f32) -> u32 {
    let v = v.clamp(0.0, 1.0);
    let (r, g) = if v > 0.5 { (255.0 * (1.0 - v) * 2.0, 215.0) } else { (255.0, 215.0 * v * 2.0) };
    0xFF00_0000 | ((70.0 + r * 185.0 / 255.0) as u32) << 16 | ((60.0 + g * 0.8) as u32) << 8 | 70
}

impl Scene {
    /// Who this player looks at. A body that lies and lives counts as who it is.
    fn looked_at(&self, host: &dyn ClientHost) -> Option<u32> {
        let me = host.local_player()?;
        let (eye, level) = (me.entity().eye_position(host)?, me.level(host)?);
        let dir = looking(me.entity().rotation(host)?);
        let to = crate::math::add(eye, mul(dir, REACH));
        let wall = level
            .clip(host, eye, to, ClipBlock::Collider, ClipFluid::None)
            .filter(|h| !h.miss)
            .map_or(REACH, |h| len(sub(h.location, eye)) + 0.2);
        let (low, high): (V3, V3) = (std::array::from_fn(|a| eye[a].min(to[a]) - 1.0), std::array::from_fn(|a| eye[a].max(to[a]) + 1.0));
        let mut best: Option<(f64, u32)> = None;
        let mut take = |far: f64, id: u32| {
            if (0.0..wall).contains(&far) && best.is_none_or(|b| far < b.0) {
                best = Some((far, id));
            }
        };
        for l in self.lying.values().filter(|l| l.shown && l.living) {
            let body = crate::cut::Body { layout: l.remains.layout, stand: &l.remains.stand, parts: &l.remains.parts, doll: &l.doll };
            if let Some((far, _)) = body.meet(sub(eye, l.remains.origin), dir, wall) {
                take(far, l.remains.victim);
            }
        }
        for e in level.entities_in(host, low, high).unwrap_or_default() {
            if e != me.entity()
                && super::lives(host, e)
                && let Some([lo, hi]) = e.bounding_box(host)
                && let Some((near, _)) = ray_box(eye, dir, lo.map(|v| v - 0.1), hi.map(|v| v + 0.1))
            {
                take(near.max(0.0), e.id());
            }
        }
        best.map(|b| b.1)
    }
    /// Once a tick. Gives whom to ask the server about.
    pub fn look(&mut self, host: &dyn ClientHost) -> Option<u32> {
        if self.panel.off || !self.now.is_multiple_of(ASKS) {
            return None;
        }
        if self.panel.labels.is_empty() {
            self.panel.words(host);
        }
        let Some(id) = self.looked_at(host) else {
            if self.now.wrapping_sub(self.panel.seen) > KEEPS {
                (self.panel.of, self.panel.chart) = (None, None);
            }
            return None;
        };
        self.panel.seen = self.now;
        if self.panel.of.as_ref().is_none_or(|o| o.0 != id) {
            let e = host.entity(id)?;
            let own = e.custom_name(host).ok().flatten().and_then(|n| host.text_string(&n).ok());
            let kind = e.kind(host).map(|k| k.id(host)).unwrap_or_default();
            let named = || {
                let key = format!("entity.{}", kind.replace(':', "."));
                host.text_string(&Text::translate(&key, Vec::new())).unwrap_or(key)
            };
            (self.panel.of, self.panel.chart) = (Some((id, own.unwrap_or_else(named))), None);
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vitals::{Doing, Sort, Vitals};

    #[test]
    fn it_shows_what_it_was_told_of_whom_it_asked() {
        let mut p = Panel { labels: LABELS.iter().map(|l| (*l).to_owned()).collect(), ..Panel::default() };
        p.moods = Mood::ALL.iter().map(|m| m.1.to_owned()).collect();
        p.acts = Act::ALL.iter().map(|a| (*a).to_owned()).collect();
        let v = Vitals::new(Sort::Alive, 0.6, 1.95);
        p.told(v.chart(7, Doing::default()));
        assert!(p.lines().is_empty(), "nobody asked");
        p.of = Some((7, "Cow".into()));
        p.told(v.chart(7, Doing::default()));
        let lines = p.lines();
        assert_eq!(lines.len(), 11);
        assert!(lines[0].1.ends_with("/4984 ml") && lines[0].1.starts_with("4984"), "{}", lines[0].1);
        assert_eq!((lines[1].1.as_str(), lines[2].1.as_str()), ("0.000 ml/s", "72"));
        assert_eq!((lines[3].1.as_str(), lines[7].1.as_str(), lines[9].1.as_str()), ("100%", "0.00%", "calm"));
        assert_eq!(lines[10].1, "idle");
        p.told(v.chart(7, Doing { act: Act::GettingUp, ..Doing::default() }));
        assert_eq!(p.lines()[10].1, "getting_up");
    }
    #[test]
    fn green_is_well_and_red_is_not() {
        let [r, g] = [16, 8].map(|s| health_color(1.0) >> s & 255);
        let [r0, g0] = [16, 8].map(|s| health_color(0.0) >> s & 255);
        assert!(g > r && r0 > g0);
    }
}
