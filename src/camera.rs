//! Pinhole-камера. Ничего не знает о сцене: только строит луч по (u, v) ∈ [0,1).

use crate::math::{Ray, V3};

#[derive(Clone)]
pub struct Camera {
    pub pos: V3,
    pub target: V3,
    /// Вертикальный угол обзора, градусы.
    pub fov_y_deg: f32,
    pub aspect: f32,
}

impl Camera {
    /// u — слева направо, v — сверху вниз.
    pub fn ray(&self, u: f32, v: f32) -> Ray {
        let fwd = (self.target - self.pos).norm();
        let right = fwd.cross(V3::new(0.0, 1.0, 0.0)).norm();
        let up = right.cross(fwd);
        let half_h = (self.fov_y_deg.to_radians() * 0.5).tan();
        let half_w = half_h * self.aspect;
        let sx = (2.0 * u - 1.0) * half_w;
        let sy = (1.0 - 2.0 * v) * half_h;
        Ray::new(self.pos, (fwd + right * sx + up * sy).norm())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_ray_points_at_target() {
        let cam = Camera {
            pos: V3::new(0.0, 10.0, 30.0),
            target: V3::new(0.0, 0.0, 0.0),
            fov_y_deg: 50.0,
            aspect: 16.0 / 9.0,
        };
        let r = cam.ray(0.5, 0.5);
        let to_target = (cam.target - cam.pos).norm();
        assert!(r.d.dot(to_target) > 0.9999);
        // верхний край смотрит выше, правый — правее
        assert!(cam.ray(0.5, 0.0).d.y > r.d.y);
        assert!(cam.ray(1.0, 0.5).d.x > r.d.x);
    }
}
