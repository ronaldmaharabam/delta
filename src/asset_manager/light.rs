use glam::{Mat4, Vec3};
//use std::f32::consts::FRAC_PI_2;
use std::mem;

pub const MAX_LIGHTS: usize = 16;

#[derive(Clone, Copy, Debug)]
pub enum LightKind {
    Point,
    Directional,
    Spot,
}

#[derive(Clone, Copy, Debug)]
pub struct Light {
    pub kind: LightKind,

    pub position: [f32; 3],

    pub direction: [f32; 3],

    pub color: [f32; 3],

    pub range: f32,

    pub inner_angle: f32,

    pub outer_angle: f32,

    pub shadow_indices: [u32; 2],
}

impl Light {
    pub fn calc_view_proj(&self) -> [[f32; 4]; 4] {
        let projection_matrix = match self.kind {
            LightKind::Directional => {
                let size = 500.0;
                let near = 0.1;
                let far = self.range;
                Mat4::orthographic_rh(-size, size, -size, size, near, far)
            }
            LightKind::Spot => {
                let aspect_ratio = 1.0;
                let fov_y = self.outer_angle;
                let near = 0.1;
                let far = self.range;
                Mat4::perspective_rh(fov_y, aspect_ratio, near, far)
            }
            LightKind::Point => {
                unimplemented!("Point light shadows require a cubemap and 6 matrices.");
            }
        };

        let view_matrix = {
            let direction = Vec3::from_slice(&self.direction).normalize();
            let up = if direction.dot(Vec3::Y).abs() > 0.99 {
                Vec3::Z
            } else {
                Vec3::Y
            };

            match self.kind {
                LightKind::Directional => {
                    let eye = Vec3::from_slice(&self.position);
                    let target = eye + direction;
                    Mat4::look_at_rh(eye, target, up)
                }
                LightKind::Spot => {
                    let eye = Vec3::from_slice(&self.position);
                    let target = eye + direction;
                    Mat4::look_at_rh(eye, target, up)
                }
                LightKind::Point => {
                    unimplemented!();
                }
            }
        };

        (projection_matrix * view_matrix).to_cols_array_2d()
    }
}

impl Default for Light {
    fn default() -> Self {
        Self {
            kind: LightKind::Point,
            position: [0.0, 0.0, 0.0],
            direction: [0.0, -1.0, 0.0],
            color: [1.0, 1.0, 1.0],
            range: 10.0,
            inner_angle: 0.5, // ~30 deg
            outer_angle: 0.7, // ~40 deg
            shadow_indices: [0; 2],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LightUniform {
    pub position: [f32; 4],

    pub color: [f32; 4],

    pub direction: [f32; 4],

    pub light_type: u32,
    pub range: f32,
    pub inner_cos: f32,
    pub outer_cos: f32,

    pub shadow_indices: [u32; 2],
    pub _pad: [f32; 2],
}

impl From<&Light> for LightUniform {
    fn from(l: &Light) -> Self {
        let kind = match l.kind {
            LightKind::Point => 0,
            LightKind::Directional => 1,
            LightKind::Spot => 2,
        };

        Self {
            position: [l.position[0], l.position[1], l.position[2], 1.0],

            color: [l.color[0], l.color[1], l.color[2], 1.0],

            direction: [l.direction[0], l.direction[1], l.direction[2], 0.0],

            light_type: kind,
            range: l.range,
            inner_cos: l.inner_angle.cos(),
            outer_cos: l.outer_angle.cos(),

            shadow_indices: l.shadow_indices,
            _pad: [0.0; 2],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LightParams {
    pub count: u32,
    pub _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShadowMatrix {
    pub view_proj: [[f32; 4]; 4],
}
