use super::{
    material::Material,
    mesh::{Index, Primitive, Vertex},
};
use crate::asset_manager::texture::{AddressMode, FilterMode, Sampler, Texture};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytemuck::Pod;
use gltf::Semantic;
use gltf::{self, Gltf, import};

//use std::fs::File;
//use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub struct GltfImporter;

impl GltfImporter {
    pub fn new() -> Self {
        Self
    }

    //fn split_key<'a>(key: &'a str) -> (&'a str, Option<&'a str>) {
    //    let mut it = key.splitn(2, '#');
    //    let path = it.next().unwrap_or(key);
    //    let selector = it.next();
    //    (path, selector)
    //}

    fn read_data<T: Pod>(buffers: &[gltf::buffer::Data], accessor: &gltf::Accessor) -> Vec<T> {
        let view = accessor.view().expect("Sparse accessors are not supported");
        let buf = &buffers[view.buffer().index()];

        let stride = view.stride().unwrap_or(std::mem::size_of::<T>());
        let elem_size = std::mem::size_of::<T>();
        let count = accessor.count();

        let base_offset = view.offset() + accessor.offset();
        let bytes = &buf.0;

        if stride == elem_size {
            let start = base_offset;
            let end = start + count * elem_size;
            let chunk = bytes.get(start..end).expect("Accessor slice OOB");
            bytemuck::cast_slice(chunk).to_vec()
        } else {
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let offset = base_offset + i * stride;
                let slice = bytes
                    .get(offset..offset + elem_size)
                    .expect("Accessor stride OOB");
                out.push(*bytemuck::from_bytes::<T>(slice));
            }
            out
        }
    }

    fn select_mesh<'a>(doc: &'a gltf::Document, selector: usize) -> gltf::Mesh<'a> {
        let mut meshes = doc.meshes();
        meshes
            .nth(selector)
            .unwrap_or_else(|| panic!("Mesh index {selector} not found"))
    }

    pub fn load_mesh(&mut self, path_str: &str, selector: usize) -> Vec<Primitive> {
        let path = Path::new(path_str);
        let base_path = path.parent().unwrap_or_else(|| Path::new("."));

        let gltf = gltf::Gltf::open(path).expect("Failed to open glTF file");
        let doc = gltf.document;

        let mut buffers = Vec::new();
        for buffer in doc.buffers() {
            match buffer.source() {
                gltf::buffer::Source::Uri(uri) => {
                    if let Some(rest) = uri.strip_prefix("data:") {
                        let b64 = rest
                            .split(',')
                            .nth(1)
                            .expect("Invalid data URI format for buffer");
                        let data = STANDARD
                            .decode(b64)
                            .expect("Failed to decode base64 buffer");

                        buffers.push(gltf::buffer::Data(data));
                    } else {
                        let buffer_path = base_path.join(uri);
                        let data = std::fs::read(&buffer_path)
                            .unwrap_or_else(|_| panic!("Failed to load buffer file {uri}"));
                        buffers.push(gltf::buffer::Data(data));
                    }
                }
                gltf::buffer::Source::Bin => {
                    panic!("Binary .glb not supported in this loader");
                }
            }
        }

        let mesh = Self::select_mesh(&doc, selector);
        let mut out: Vec<Primitive> = Vec::new();

        for prim in mesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                panic!("Unsupported primitive mode: {:?}", prim.mode());
            }

            let pos_accessor = prim
                .get(&Semantic::Positions)
                .expect("Primitive missing POSITION attribute");

            let positions: Vec<[f32; 3]> = Self::read_data(&buffers, &pos_accessor);
            let num_verts = positions.len();

            let normals: Vec<[f32; 3]> = prim
                .get(&Semantic::Normals)
                .map(|a| Self::read_data(&buffers, &a))
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; num_verts]);

            let uvs: Vec<[f32; 2]> = prim
                .get(&Semantic::TexCoords(0))
                .map(|a| Self::read_data(&buffers, &a))
                .unwrap_or_else(|| vec![[0.0, 0.0]; num_verts]);

            let tangents: Vec<[f32; 4]> = prim
                .get(&Semantic::Tangents)
                .map(|a| Self::read_data(&buffers, &a))
                .unwrap_or_else(|| vec![[1.0, 0.0, 0.0, 1.0]; num_verts]);

            let indices: Vec<u32> = if let Some(accessor) = prim.indices() {
                match accessor.data_type() {
                    gltf::accessor::DataType::U8 => Self::read_data::<u8>(&buffers, &accessor)
                        .into_iter()
                        .map(|i| i as u32)
                        .collect(),
                    gltf::accessor::DataType::U16 => Self::read_data::<u16>(&buffers, &accessor)
                        .into_iter()
                        .map(|i| i as u32)
                        .collect(),
                    gltf::accessor::DataType::U32 => Self::read_data::<u32>(&buffers, &accessor),
                    _ => panic!("Invalid index type"),
                }
            } else {
                (0..num_verts as u32).collect()
            };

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

    pub fn load_material(&self, path: &str, selector: usize) -> Material {
        let gltf = Gltf::open(path).expect("Failed to open glTF file");
        let doc = gltf.document;

        let material = doc
            .materials()
            .nth(selector)
            .unwrap_or_else(|| panic!("Material index {selector} not found in '{path}'"));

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

    pub fn load_texture(&mut self, path: &str, selector: usize) -> Texture {
        let (doc, buffers, _images) = import(path).expect("Failed to import glTF");
        let tex = doc.textures().nth(selector).expect("Invalid texture index");
        let img = tex.source().source();
        let sampler_index = tex.sampler().index();

        let (pixels, width, height) = match img {
            gltf::image::Source::View { view, mime_type: _ } => {
                let buffer = &buffers[view.buffer().index()];
                let start = view.offset();
                let end = start + view.length();
                let data = &buffer[start..end];
                let dyn_img =
                    image::load_from_memory(data).expect("Failed to decode embedded image");
                let rgba = dyn_img.to_rgba8();
                let (w, h) = rgba.dimensions();
                // Get the raw Vec<u8> directly
                let pixels = rgba.into_raw();
                (pixels, w, h)
            }
            gltf::image::Source::Uri { uri, mime_type: _ } => {
                let parent = std::path::Path::new(path)
                    .parent()
                    .unwrap_or(std::path::Path::new("."));
                let img_path = parent.join(uri);
                let dyn_img = image::open(img_path).expect("Failed to open external image");
                let rgba = dyn_img.to_rgba8();
                let (w, h) = rgba.dimensions();
                // Get the raw Vec<u8> directly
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
    pub fn load_sampler(&mut self, path: &str, selector: usize) -> Sampler {
        let gltf = Gltf::open(path).expect("Failed to open glTF file");
        let s = gltf
            .samplers()
            .nth(selector)
            .expect("Sampler index out of range");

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

        let sampler = Sampler {
            address_mode_u: wrap(s.wrap_s()),
            address_mode_v: wrap(s.wrap_t()),
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: mag,
            min_filter: min,
            mipmap_filter: mipmap,
        };

        sampler
    }
}
