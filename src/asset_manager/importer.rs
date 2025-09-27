use super::{
    material::Material,
    mesh::{Index, Primitive, Vertex},
};
use crate::asset_manager::texture::{AddressMode, FilterMode, Sampler, Texture};
use gltf::Document;
use gltf::buffer::Data as BufferData;
use gltf::image::Data as ImageData;
use gltf::{self, import};
use std::path::PathBuf;

use std::path::Path;

pub struct GltfData {
    pub doc: Document,
    pub buffers: Vec<BufferData>,
    pub images: Vec<ImageData>,
}

#[derive(Default)]
pub struct GltfImporter {
    pub data: Option<GltfData>,
    pub path: PathBuf,
}
impl GltfImporter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_mesh(&mut self, path_str: &str, selector: usize) -> Vec<Primitive> {
        self.ensure_file_loaded(path_str);

        let data = self
            .data
            .as_ref()
            .expect("Data should be loaded by this point");

        let mesh = data
            .doc
            .meshes()
            .nth(selector)
            .unwrap_or_else(|| panic!("Mesh index {} not found", selector));

        let mut out: Vec<Primitive> = Vec::new();

        for prim in mesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                panic!("Unsupported primitive mode: {:?}", prim.mode());
            }

            let reader = prim.reader(|buffer| Some(&data.buffers[buffer.index()].0));

            let positions: Vec<[f32; 3]> = reader
                .read_positions()
                .expect("Primitive missing POSITION attribute")
                .collect();
            let num_verts = positions.len();

            let normals: Vec<[f32; 3]> = reader
                .read_normals()
                .map(|it| it.collect())
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; num_verts]);

            let uvs: Vec<[f32; 2]> = reader
                .read_tex_coords(0)
                .map(|tc| tc.into_f32().collect())
                .unwrap_or_else(|| vec![[0.0, 0.0]; num_verts]);

            let tangents: Vec<[f32; 4]> = reader
                .read_tangents()
                .map(|it| it.collect())
                .unwrap_or_else(|| vec![[1.0, 0.0, 0.0, 1.0]; num_verts]);

            let indices: Vec<u32> = reader.read_indices().map_or_else(
                || (0..num_verts as u32).collect(),
                |indices| indices.into_u32().collect(),
            );

            let vertices = (0..num_verts)
                .map(|i| Vertex {
                    position: positions[i],
                    uv: uvs[i],
                    normal: normals[i],
                    tangent: tangents[i],
                })
                .collect();

            let tri_indices = indices
                .chunks_exact(3)
                .map(|tri| Index {
                    idx: [tri[0], tri[1], tri[2]],
                })
                .collect();

            out.push(Primitive {
                vertex: vertices,
                index: tri_indices,
                material: prim.material().index(),
            });
        }

        out
    }

    pub fn load_material(&mut self, path_str: &str, selector: usize) -> Material {
        self.ensure_file_loaded(path_str);

        let data = self
            .data
            .as_ref()
            .expect("Data should be loaded by this point");
        let material = data
            .doc
            .materials()
            .nth(selector)
            .unwrap_or_else(|| panic!("Material index {selector} not found in '{path_str}'"));

        let pbr = material.pbr_metallic_roughness();

        Material {
            base_color_factor: pbr.base_color_factor(),
            metallic_factor: pbr.metallic_factor(),
            roughness_factor: pbr.roughness_factor(),
            emissive_factor: material.emissive_factor(),
            alpha_cutoff: material.alpha_cutoff().unwrap_or(0.5),
            double_sided: material.double_sided(),
            base_color_texture: pbr.base_color_texture().map(|info| info.texture().index()),
            metallic_roughness_texture: pbr
                .metallic_roughness_texture()
                .map(|info| info.texture().index()),
            normal_texture: material.normal_texture().map(|info| info.texture().index()),
            emissive_texture: material
                .emissive_texture()
                .map(|info| info.texture().index()),
        }
    }

    pub fn load_texture(&mut self, path_str: &str, selector: usize) -> Texture {
        self.ensure_file_loaded(path_str);

        let data = self
            .data
            .as_ref()
            .expect("Data should be loaded by this point");

        let tex = data
            .doc
            .textures()
            .nth(selector)
            .unwrap_or_else(|| panic!("Texture index {selector} not found in '{path_str}'"));

        let img = tex.source().source();
        let sampler_index = tex.sampler().index();

        let (pixels, width, height) = match img {
            gltf::image::Source::View { view, mime_type: _ } => {
                let buffer = &data.buffers[view.buffer().index()];
                let start = view.offset();
                let end = start + view.length();
                let image_bytes = &buffer.0[start..end];

                let dyn_img =
                    image::load_from_memory(image_bytes).expect("Failed to decode embedded image");
                let rgba = dyn_img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let pixels = rgba.into_raw();
                (pixels, w, h)
            }
            gltf::image::Source::Uri { uri, mime_type: _ } => {
                let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
                let img_path = parent.join(uri);

                let dyn_img = image::open(&img_path)
                    .unwrap_or_else(|_| panic!("Failed to open external image at {:?}", img_path));
                let rgba = dyn_img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let pixels = rgba.into_raw();
                (pixels, w, h)
            }
        };

        Texture {
            pixels,
            width,
            height,
            sampler: sampler_index,
        }
    }

    pub fn load_sampler(&mut self, path_str: &str, selector: usize) -> Sampler {
        self.ensure_file_loaded(path_str);

        let data = self
            .data
            .as_ref()
            .expect("Data should be loaded by this point");

        let s = data
            .doc
            .samplers()
            .nth(selector)
            .unwrap_or_else(|| panic!("Sampler index {selector} not found in '{path_str}'"));

        let wrap = |mode: gltf::texture::WrappingMode| match mode {
            gltf::texture::WrappingMode::ClampToEdge => AddressMode::ClampToEdge,
            gltf::texture::WrappingMode::MirroredRepeat => AddressMode::MirrorRepeat,
            gltf::texture::WrappingMode::Repeat => AddressMode::Repeat,
        };

        let mag = match s.mag_filter() {
            Some(gltf::texture::MagFilter::Nearest) => FilterMode::Nearest,
            Some(gltf::texture::MagFilter::Linear) | None => FilterMode::Linear,
        };

        let (min, mipmap) = match s.min_filter() {
            Some(gltf::texture::MinFilter::Nearest) => (FilterMode::Nearest, FilterMode::Nearest),
            Some(gltf::texture::MinFilter::Linear) => (FilterMode::Linear, FilterMode::Nearest),
            Some(gltf::texture::MinFilter::NearestMipmapNearest) => {
                (FilterMode::Nearest, FilterMode::Nearest)
            }
            Some(gltf::texture::MinFilter::LinearMipmapNearest) => {
                (FilterMode::Linear, FilterMode::Nearest)
            }
            Some(gltf::texture::MinFilter::NearestMipmapLinear) => {
                (FilterMode::Nearest, FilterMode::Linear)
            }
            Some(gltf::texture::MinFilter::LinearMipmapLinear) => {
                (FilterMode::Linear, FilterMode::Linear)
            }
            None => (FilterMode::Linear, FilterMode::Nearest),
        };

        Sampler {
            address_mode_u: wrap(s.wrap_s()),
            address_mode_v: wrap(s.wrap_t()),
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: mag,
            min_filter: min,
            mipmap_filter: mipmap,
        }
    }

    fn ensure_file_loaded(&mut self, path_str: &str) {
        if self.path.as_path() != Path::new(path_str) || self.data.is_none() {
            let path = Path::new(path_str);
            let (doc, buffers, images) = import(path)
                .unwrap_or_else(|e| panic!("Failed to import glTF from '{}': {}", path_str, e));

            let static_doc = unsafe { std::mem::transmute(doc) };

            self.data = Some(GltfData {
                doc: static_doc,
                buffers,
                images,
            });
            self.path = path.to_path_buf();
        }
    }
}
