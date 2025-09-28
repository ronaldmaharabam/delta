// WGSL Shadow Map Shader

struct ModelInput {
    @location(0) position: vec3<f32>,
};

//struct InstanceInput {
//    @location(5) model_mat_0: vec4<f32>,
//    @location(6) model_mat_1: vec4<f32>,
//    @location(7) model_mat_2: vec4<f32>,
//    @location(8) model_mat_3: vec4<f32>,
//}

struct ShadowInput {
    @location(4) mat_id   : u32,
}


@vertex
fn vs_main(
    model: ModelInput,
    shadow: ShadowInput
) -> @builtin(position) vec4<f32> {
//    let model_matrix = mat4x4<f32>(
//        instance.model_mat_0,
//        instance.model_mat_1,
//        instance.model_mat_2,
//        instance.model_mat_3,
//    );


    return  vec4<f32>(model.position, 1.0);
}
