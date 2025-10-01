// WGSL Shadow Map Shader

struct ShadowMatrix {
    view_proj: mat4x4<f32>,
};

struct ShadowMatrices {
    matrices: array<ShadowMatrix>,
};
@group(0) @binding(0)
var<storage, read> shadow_matrices: ShadowMatrices;


struct ModelInput {
    @location(0) position: vec3<f32>,
};

struct InstanceInput {
    @location(4) mat_id: u32,
}


@vertex
fn vs_main(
    model: ModelInput,
    instance: InstanceInput,
) -> @builtin(position) vec4<f32> {
    let light_view_proj = shadow_matrices.matrices[instance.mat_id].view_proj;

    return light_view_proj * vec4<f32>(model.position, 1.0);
}
