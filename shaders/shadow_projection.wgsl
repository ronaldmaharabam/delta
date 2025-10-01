// WGSL Shadow Map Shader (Modified for Debugging)

// (Your existing structs are fine)
struct ShadowMatrix {
    view_proj: mat4x4<f32>,
}
struct ShadowMatrices {
    matrices: array<ShadowMatrix>,
}
@group(0) @binding(0)
var<storage, read> shadow_matrices: ShadowMatrices;

struct ModelInput {
    @location(0) position: vec3<f32>,
}
struct InstanceInput {
    @location(4) mat_id: u32,
}

// NEW: Create an output struct for the vertex shader
struct VSOutput {
    @builtin(position) pos_clip: vec4<f32>,
};

// UPDATED: The vertex shader now returns the new struct
@vertex
fn vs_main(model: ModelInput, instance: InstanceInput) -> VSOutput {
    var out: VSOutput;
    let light_view_proj = shadow_matrices.matrices[instance.mat_id].view_proj;
    out.pos_clip = light_view_proj * vec4<f32>(model.position, 1.0);
    return out;
}

// NEW: Add a fragment shader
@fragment
fn fs_main(in: VSOutput) -> @location(0) vec4<f32> {
    // The depth value is the Z component after perspective division.
    // This value is naturally in the [0, 1] range.
    let depth_value = in.pos_clip.z / in.pos_clip.w;

    // Output the depth as a grayscale color.
    return vec4<f32>(depth_value, depth_value, depth_value, 1.0);
}
