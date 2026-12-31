//! Small vector and quaternion maths, and the mod's own deterministic random stream.
//!
//! The mod uses no registry crates, so nothing has to be pinned with `native-lock` and players
//! compile nothing beyond this crate.

pub type V3 = [f64; 3];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
/// `a` at length 1, or `fallback` when it has no usable direction.
pub fn norm_or(a: V3, fallback: V3) -> V3 {
    let l = len(a);
    if l.is_finite() && l > 1e-9 {
        mul(a, 1.0 / l)
    } else {
        fallback
    }
}
pub fn finite(a: V3) -> bool {
    a.iter().all(|x| x.is_finite())
}
/// Some direction at right angles to the unit vector `a`.
pub fn any_perp(a: V3) -> V3 {
    let other = if a[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    norm_or(cross(a, other), [1.0, 0.0, 0.0])
}

/// A unit quaternion, `[x, y, z, w]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat(pub [f64; 4]);

impl Quat {
    pub const IDENTITY: Self = Self([0.0, 0.0, 0.0, 1.0]);

    pub fn axis_angle(axis: V3, radians: f64) -> Self {
        let (s, c) = (radians * 0.5).sin_cos();
        Self([axis[0] * s, axis[1] * s, axis[2] * s, c])
    }
    /// Vanilla's `ModelPart` order: turned about z, then y, then x.
    pub fn euler_zyx(x: f64, y: f64, z: f64) -> Self {
        Self::axis_angle([0.0, 0.0, 1.0], z)
            .then_local(Self::axis_angle([0.0, 1.0, 0.0], y))
            .then_local(Self::axis_angle([1.0, 0.0, 0.0], x))
    }
    /// `self * o`: `o` applied first, in `self`'s frame.
    pub fn then_local(self, o: Self) -> Self {
        let ([ax, ay, az, aw], [bx, by, bz, bw]) = (self.0, o.0);
        Self([
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz,
        ])
    }
    pub fn conj(self) -> Self {
        let [x, y, z, w] = self.0;
        Self([-x, -y, -z, w])
    }
    pub fn rotate(self, v: V3) -> V3 {
        let u = [self.0[0], self.0[1], self.0[2]];
        let t = mul(cross(u, v), 2.0);
        add(add(v, mul(t, self.0[3])), cross(u, t))
    }
    pub fn unrotate(self, v: V3) -> V3 {
        self.conj().rotate(v)
    }
    pub fn normalized(self) -> Self {
        let l = self.0.iter().map(|x| x * x).sum::<f64>().sqrt();
        if l.is_finite() && l > 1e-12 {
            Self(self.0.map(|x| x / l))
        } else {
            Self::IDENTITY
        }
    }
    /// Turned by the small world rotation vector `r` (axis times radians).
    pub fn nudged(self, r: V3) -> Self {
        let [x, y, z, w] = self.0;
        let d = Self([r[0], r[1], r[2], 0.0]).then_local(self).0;
        Self([
            x + 0.5 * d[0],
            y + 0.5 * d[1],
            z + 0.5 * d[2],
            w + 0.5 * d[3],
        ])
        .normalized()
    }
    /// The rotation as axis times radians, the short way round.
    pub fn to_vec(self) -> V3 {
        let [x, y, z, w] = if self.0[3] < 0.0 {
            self.0.map(|v| -v)
        } else {
            self.0
        };
        let s = len([x, y, z]);
        if s < 1e-9 {
            return [2.0 * x, 2.0 * y, 2.0 * z];
        }
        mul([x, y, z], 2.0 * s.atan2(w) / s)
    }
    /// The shortest turn that takes unit vector `a` to unit vector `b`.
    pub fn between(a: V3, b: V3) -> Self {
        let d = dot(a, b);
        if d < -0.999_999 {
            return Self::axis_angle(any_perp(a), std::f64::consts::PI);
        }
        let c = cross(a, b);
        Self([c[0], c[1], c[2], 1.0 + d]).normalized()
    }
    pub fn lerp(self, o: Self, t: f64) -> Self {
        let sign = if self.0.iter().zip(o.0).map(|(a, b)| a * b).sum::<f64>() < 0.0 {
            -1.0
        } else {
            1.0
        };
        Self(std::array::from_fn(|i| {
            self.0[i] + (o.0[i] * sign - self.0[i]) * t
        }))
        .normalized()
    }
}

/// A rigid placement: turn, then move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub p: V3,
    pub q: Quat,
}
impl Pose {
    pub fn apply(&self, v: V3) -> V3 {
        add(self.p, self.q.rotate(v))
    }
    pub fn unapply(&self, v: V3) -> V3 {
        self.q.unrotate(sub(v, self.p))
    }
    pub fn lerp(&self, o: &Self, t: f64) -> Self {
        Self {
            p: add(self.p, mul(sub(o.p, self.p), t)),
            q: self.q.lerp(o.q, t),
        }
    }
}

/// SplitMix64. The mod never draws from the level's own stream, so vanilla's random order stays
/// as it was.
#[derive(Clone, Copy, Debug)]
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0 to 1, 1 left out.
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// -1 to 1.
    pub fn signed(&mut self) -> f64 {
        self.unit() * 2.0 - 1.0
    }
    pub fn dir(&mut self) -> V3 {
        norm_or(
            [self.signed(), self.signed(), self.signed()],
            [0.0, 1.0, 0.0],
        )
    }
}

/// Where the ray from `o` along `d` enters and leaves the box, if it does.
/// The way someone looks, from their yaw and pitch in degrees.
pub fn looking([yaw, pitch]: [f32; 2]) -> V3 {
    let (yaw, pitch) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
    [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()]
}
pub fn ray_box(o: V3, d: V3, min: V3, max: V3) -> Option<(f64, f64)> {
    let (mut near, mut far) = (f64::NEG_INFINITY, f64::INFINITY);
    for i in 0..3 {
        if d[i].abs() < 1e-12 {
            if o[i] < min[i] || o[i] > max[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((min[i] - o[i]) / d[i], (max[i] - o[i]) / d[i]);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far && far >= 0.0).then_some((near.max(0.0), far))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: V3, b: V3) {
        assert!(len(sub(a, b)) < 1e-9, "{a:?} != {b:?}");
    }
    #[test]
    fn quaternions_turn_as_right_handed_axes_do() {
        let q = Quat::axis_angle([0.0, 0.0, 1.0], std::f64::consts::FRAC_PI_2);
        close(q.rotate([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        close(q.unrotate(q.rotate([0.3, -2.0, 5.0])), [0.3, -2.0, 5.0]);
        close(q.to_vec(), [0.0, 0.0, std::f64::consts::FRAC_PI_2]);
        let b = Quat::between([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        close(b.rotate([1.0, 0.0, 0.0]), [0.0, 0.0, -1.0]);
        let flip = Quat::between([0.0, 1.0, 0.0], [0.0, -1.0, 0.0]);
        close(flip.rotate([0.0, 1.0, 0.0]), [0.0, -1.0, 0.0]);
    }
    #[test]
    fn rays_meet_boxes_only_in_front() {
        let b = ([-1.0; 3], [1.0; 3]);
        assert_eq!(
            ray_box([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], b.0, b.1),
            Some((4.0, 6.0))
        );
        assert_eq!(ray_box([5.0, 0.0, 0.0], [1.0, 0.0, 0.0], b.0, b.1), None);
        assert_eq!(ray_box([0.0, 3.0, 0.0], [1.0, 0.0, 0.0], b.0, b.1), None);
    }
    #[test]
    fn the_random_stream_repeats_for_a_seed() {
        let (mut a, mut b) = (Rng(7), Rng(7));
        for _ in 0..50 {
            let x = a.unit();
            assert_eq!(x, b.unit());
            assert!((0.0..1.0).contains(&x));
        }
    }
}
