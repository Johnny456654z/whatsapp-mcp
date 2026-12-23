//! Spring motion: values that glide to a target, overshoot a little and
//! settle, and can be redirected at any moment without a jump.

#[derive(Clone, Copy, Debug, Default)]
pub struct Spring {
    pub v: f32,
    pub vel: f32,
}

/// (stiffness, damping). Higher stiffness is faster; less damping bounces.
pub type Feel = (f32, f32);
pub const SMOOTH: Feel = (260.0, 30.0);
pub const BOUNCY: Feel = (380.0, 20.0);
pub const SHAKE: Feel = (900.0, 14.0);

impl Spring {
    pub const fn at(v: f32) -> Self {
        Self { v, vel: 0.0 }
    }

    /// Moves toward `target`. Returns true while still moving.
    pub fn step(&mut self, target: f32, dt: f32, (stiffness, damping): Feel) -> bool {
        // Small fixed steps keep it stable whatever the frame rate.
        let n = (dt / 0.004).ceil().max(1.0);
        let h = dt / n;
        for _ in 0..n as u32 {
            self.vel += (stiffness * (target - self.v) - damping * self.vel) * h;
            self.v += self.vel * h;
        }
        if (self.v - target).abs() < 0.001 && self.vel.abs() < 0.01 {
            *self = Self::at(target);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_settle_at_any_frame_rate() {
        for feel in [SMOOTH, BOUNCY, SHAKE] {
            for dt in [0.004, 0.016, 0.033] {
                let mut s = Spring::at(0.0);
                let steps = (0..(3.0 / dt) as u32).take_while(|_| s.step(1.0, dt, feel)).count();
                assert_eq!(s.v, 1.0, "{feel:?} at {dt} after {steps} steps");
            }
        }
    }
}
