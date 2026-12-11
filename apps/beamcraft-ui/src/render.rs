// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
//! Offscreen native wgpu renderer: one draw call per distinct mesh with one instance per element.
//! CPU serialization is explicit little endian, no unsafe casts. Derived from the V01 spike.
use crate::{
    Error,
    camera::View,
    scene::{DrawMesh, INSTANCE_BYTES, Scene, VERTEX_BYTES},
    stats::Stats,
};
use beamcraft_engine::RenderMode;
use beamcraft_model::digest::ContentDigest;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
fn error_scopes(device: &wgpu::Device) -> [wgpu::ErrorScopeGuard; 3] {
    [
        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
        device.push_error_scope(wgpu::ErrorFilter::Internal),
        device.push_error_scope(wgpu::ErrorFilter::Validation),
    ]
}
fn finish_scopes(scopes: [wgpu::ErrorScopeGuard; 3]) -> Result<(), Error> {
    let mut error = None;
    for scope in scopes.into_iter().rev() {
        if let Some(e) = pollster::block_on(scope.pop()) {
            error = Some(Error::Graphics(e.to_string()));
        }
    }
    match error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Graphics context and the actual adapter; selection prefers discrete, integrated, then CPU.
pub struct Gpu {
    /// Adapter used, never inferred from the operating system.
    pub adapter: wgpu::Adapter,
    /// Native graphics device.
    pub device: wgpu::Device,
    /// Its command queue.
    pub queue: wgpu::Queue,
}
impl Gpu {
    /// Enumerate native adapters; try device creation in ranked order, including software fallback.
    pub async fn headless() -> Result<Self, Error> {
        let backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::METAL;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends;
        let instance = wgpu::Instance::new(desc);
        let mut adapters = instance.enumerate_adapters(backends).await;
        adapters.sort_by_key(|a| match a.get_info().device_type {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Other => 3,
            wgpu::DeviceType::Cpu => 4,
        });
        if adapters.is_empty() {
            return Err(Error::NoAdapter);
        }
        let mut errors = Vec::new();
        for adapter in adapters {
            match adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("BeamCraft viewport"),
                    ..Default::default()
                })
                .await
            {
                Ok((device, queue)) => {
                    return Ok(Self {
                        adapter,
                        device,
                        queue,
                    });
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
        Err(Error::Graphics(errors.join("; ")))
    }
}
/// Wait for a specific submission, with a finite device timeout.
pub fn wait(device: &wgpu::Device, index: Option<wgpu::SubmissionIndex>) -> Result<(), Error> {
    let index = index
        .ok_or_else(|| Error::Graphics("GPU submission did not return a waitable index".into()))?;
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: Some(Duration::from_secs(60)),
        })
        .map_err(|e| Error::Graphics(e.to_string()))?;
    Ok(())
}
/// One distinct mesh on the device.
struct GpuMesh {
    digest: ContentDigest,
    vertices: wgpu::Buffer,
    instances: wgpu::Buffer,
    vertex_count: u32,
    instance_count: u32,
    /// The feature edges the wireframe draws, as a line list; `None` for a mesh with none.
    edges: Option<wgpu::Buffer>,
    edge_count: u32,
}

/// A facet angle above this draws as an edge: a box's corners, a hole's rim and a plate's
/// outline do, while the facets of a tessellated cylinder (a bolt, a round hole's wall) and
/// the diagonals that split a flat face do not, as a wireframe in Tekla shows a part.
const FEATURE_ANGLE_COS: f32 = 0.906; // cos 25 degrees
const FEATURE_VERTEX_BYTES: usize = 52;

/// The feature edges of a non-indexed triangle list (`VERTEX_BYTES` per vertex: position, then
/// normal, as `f32`s), as line-list vertices with the wireframe normal, two incident face
/// normals and a concavity flag. An edge is drawn when one
/// triangle owns it (an open border), more than two share it, or its two triangles meet at
/// more than the feature angle. Coincident corners are welded to a micrometre first, since the
/// tessellation repeats a corner per triangle. Malformed input yields no edges.
pub(crate) fn feature_edges(vertices: &[u8]) -> Vec<u8> {
    type Key = [i64; 3];
    /// An edge's ends and each incident triangle's normal and opposite vertex.
    type Sides = ([f32; 3], [f32; 3], Vec<([f32; 3], [f32; 3])>);
    let float = |bytes: &[u8]| {
        <[u8; 4]>::try_from(bytes)
            .ok()
            .map(f32::from_le_bytes)
            .filter(|x| x.is_finite())
    };
    let positions: Vec<[f32; 3]> = vertices
        .as_chunks::<VERTEX_BYTES>()
        .0
        .iter()
        .filter_map(|v| {
            let mut position = v.as_chunks::<4>().0.iter().take(3).map(|b| float(b));
            Some([position.next()??, position.next()??, position.next()??])
        })
        .collect();
    if positions.len() * VERTEX_BYTES != vertices.len() {
        return Vec::new();
    }
    let key = |p: [f32; 3]| p.map(|c| (f64::from(c) * 1000.0).round() as i64);
    let mut edges: BTreeMap<(Key, Key), Sides> = BTreeMap::new();
    for &[a, b, c] in positions.as_chunks::<3>().0 {
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if !(length.is_finite() && length > 0.0) {
            continue;
        }
        let n = n.map(|x| x / length);
        for (p, q, opposite) in [(a, b, c), (b, c, a), (c, a, b)] {
            let (kp, kq) = (key(p), key(q));
            if kp == kq {
                continue;
            }
            let (lo, hi, from, to) = if kp < kq {
                (kp, kq, p, q)
            } else {
                (kq, kp, q, p)
            };
            edges
                .entry((lo, hi))
                .or_insert_with(|| (from, to, Vec::new()))
                .2
                .push((n, opposite));
        }
    }
    let mut out = Vec::new();
    for (from, to, faces) in edges.into_values() {
        let feature = match faces.as_slice() {
            [(n, _), (m, _)] => n[0] * m[0] + n[1] * m[1] + n[2] * m[2] < FEATURE_ANGLE_COS,
            _ => true,
        };
        if !feature {
            continue;
        }
        // The lines are lit like the faces they bound: the mean of their normals.
        let sum = faces.iter().fold([0.0f32; 3], |s, (n, _)| {
            [s[0] + n[0], s[1] + n[1], s[2] + n[2]]
        });
        let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        let normal = if length > 1e-6 {
            sum.map(|x| x / length)
        } else {
            faces.first().map_or([0.0, 0.0, 1.0], |(n, _)| *n)
        };
        let (a, b, concave) = match faces.as_slice() {
            [(a, _), (b, opposite)] => {
                let side = a
                    .iter()
                    .zip(opposite.iter().zip(from))
                    .map(|(n, (to, from))| n * (to - from))
                    .sum::<f32>();
                (*a, *b, f32::from(u8::from(side > 0.0)))
            }
            [(a, _)] => (*a, *a, 0.0),
            _ => ([0.0; 3], [0.0; 3], 0.0),
        };
        for p in [from, to] {
            for x in p
                .into_iter()
                .chain(normal)
                .chain(a)
                .chain(b)
                .chain([concave])
            {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
    }
    out
}

/// The scene on the device: per distinct mesh one vertex buffer and one instance buffer.
pub struct Uploaded {
    meshes: Vec<GpuMesh>,
    intersections: Option<(wgpu::Buffer, u32)>,
    pub(crate) joint_segments: Vec<beamcraft_engine::query::intersection::DisplaySegment>,
    /// Exact vertex and instance bytes this upload sent (excludes the fixed 112-byte camera
    /// uniform); vertex buffers reused from the previous scene are not sent again.
    pub bytes: u64,
    /// Buffer allocation and writes, and for [`Uploaded::new`] the flush to completion.
    pub upload_ms: f64,
}
fn buffer(device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) -> wgpu::Buffer {
    let b = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("BeamCraft vertices/instances"),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&b, 0, bytes);
    b
}
/// Checks one mesh's buffer sizes; `vertices` is false for a mesh whose vertex buffer is reused.
fn check(mesh: &DrawMesh, vertices: bool, limit: u64) -> Result<(), Error> {
    let instances_ok = mesh.instances.len() == mesh.instance_count as usize * INSTANCE_BYTES
        && !mesh.instances.is_empty();
    let vertices_ok = !vertices
        || (mesh.vertices.len() == mesh.vertex_count as usize * VERTEX_BYTES
            && !mesh.vertices.is_empty());
    if !instances_ok || !vertices_ok {
        return Err(Error::Input("scene buffer sizes"));
    }
    if [mesh.vertices.len(), mesh.instances.len()]
        .iter()
        .any(|s| *s as u64 > limit)
    {
        return Err(Error::Input("adapter buffer limit"));
    }
    Ok(())
}

impl Uploaded {
    /// Uploads every mesh of the scene and its instances, then waits for completion: the
    /// measured upload of `--metrics` and the render tests. The window uses [`Uploaded::upload`].
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        stats: &Stats,
    ) -> Result<Self, Error> {
        let start = Instant::now();
        let scopes = error_scopes(device);
        let uploaded = Self::write(device, queue, scene, None);
        stats.submits.add(1);
        let completion = wait(device, queue.submit([]));
        finish_scopes(scopes)?;
        completion?;
        let mut uploaded = uploaded?;
        uploaded.upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(uploaded)
    }

    /// The window's upload: writes the scene's buffers without waiting for the device (the queue
    /// orders them before the next draw). A vertex buffer of `previous` with the same mesh digest
    /// is reused instead of being sent again (equal digests are equal blobs, so equal display
    /// vertices); instance buffers are always new, because they depend on the scene origin.
    /// Buffers of `previous` that the new scene does not use are released with it.
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        previous: Option<&Self>,
    ) -> Result<Self, Error> {
        let start = Instant::now();
        let scopes = error_scopes(device);
        let uploaded = Self::write(device, queue, scene, previous);
        finish_scopes(scopes)?;
        let mut uploaded = uploaded?;
        uploaded.upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(uploaded)
    }

    fn write(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        previous: Option<&Self>,
    ) -> Result<Self, Error> {
        let limit = device.limits().max_buffer_size;
        let on_device: BTreeMap<ContentDigest, &GpuMesh> = previous
            .map(|p| p.meshes.iter().map(|g| (g.digest, g)).collect())
            .unwrap_or_default();
        let mut meshes = Vec::with_capacity(scene.meshes.len());
        let mut bytes = 0u64;
        for mesh in &scene.meshes {
            let reused = on_device
                .get(&mesh.digest)
                .filter(|g| g.vertex_count == mesh.vertex_count);
            if mesh.resident && reused.is_none() {
                return Err(Error::Input("a resident mesh is not on the device"));
            }
            check(mesh, reused.is_none(), limit)?;
            let (vertices, edges, edge_count) = match reused {
                Some(gpu) => (gpu.vertices.clone(), gpu.edges.clone(), gpu.edge_count),
                None => {
                    bytes = bytes.saturating_add(mesh.vertices.len() as u64);
                    let lines = feature_edges(&mesh.vertices);
                    if lines.len() as u64 > limit {
                        return Err(Error::Input("feature edge buffer size"));
                    }
                    let count = u32::try_from(lines.len() / FEATURE_VERTEX_BYTES)
                        .map_err(|_| Error::Input("adapter buffer limit"))?;
                    let edges = (!lines.is_empty()).then(|| buffer(device, queue, &lines));
                    (buffer(device, queue, &mesh.vertices), edges, count)
                }
            };
            bytes = bytes.saturating_add(mesh.instances.len() as u64);
            meshes.push(GpuMesh {
                digest: mesh.digest,
                vertices,
                instances: buffer(device, queue, &mesh.instances),
                vertex_count: mesh.vertex_count,
                instance_count: mesh.instance_count,
                edges,
                edge_count,
            });
        }
        let lines: Vec<_> = scene
            .intersections
            .iter()
            .flatten()
            .flatten()
            .flat_map(|coordinate| coordinate.to_le_bytes())
            .collect();
        let count = u32::try_from(scene.intersections.len())
            .map_err(|_| Error::Input("adapter buffer limit"))?;
        if lines.len() as u64 > limit {
            return Err(Error::Input("intersection line buffer size"));
        }
        bytes = bytes.saturating_add(lines.len() as u64);
        let intersections = (count > 0).then(|| (buffer(device, queue, &lines), count));
        Ok(Self {
            meshes,
            intersections,
            joint_segments: scene.joint_segments.clone(),
            bytes,
            upload_ms: 0.0,
        })
    }

    /// The digests of the meshes on the device, for [`Scene::from_snapshot_reusing`].
    pub fn resident(&self) -> BTreeSet<ContentDigest> {
        self.meshes.iter().map(|m| m.digest).collect()
    }

    /// The device vertex buffer and vertex count of the mesh with `digest`, for
    /// [`Renderer::draw_one`].
    pub fn mesh_vertices(&self, digest: &ContentDigest) -> Option<(&wgpu::Buffer, u32)> {
        self.meshes
            .iter()
            .find(|m| &m.digest == digest)
            .map(|g| (&g.vertices, g.vertex_count))
    }

    /// Vertex buffers this scene shares with `other` (the same buffer, not a copy).
    pub fn shared_vertex_buffers(&self, other: &Self) -> usize {
        self.meshes
            .iter()
            .filter(|m| other.meshes.iter().any(|o| o.vertices == m.vertices))
            .count()
    }
}
/// The sample count a viewport uses by default: 4x MSAA on a hardware adapter that supports it,
/// 1x on a software (CPU) adapter, where every sample is rasterized by the processor: four times
/// the colour and depth work and a target of 36 instead of 8 bytes per pixel.
pub fn samples_for(device_type: wgpu::DeviceType, supports_4x: bool) -> u32 {
    if supports_4x && device_type != wgpu::DeviceType::Cpu {
        4
    } else {
        1
    }
}

/// The size-dependent half of the renderer: the resolved texture, the depth target and the
/// multisampled colour target.
struct Targets {
    view: wgpu::TextureView,
    texture: wgpu::Texture,
    depth: wgpu::TextureView,
    msaa: Option<wgpu::TextureView>,
}

fn targets(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    samples: u32,
    stats: &Stats,
) -> Result<Targets, Error> {
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || width > device.limits().max_texture_dimension_2d
        || height > device.limits().max_texture_dimension_2d
    {
        return Err(Error::Input("target size 1..=4096"));
    }
    let scopes = error_scopes(device);
    let texture_fn = |format, sample_count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("BeamCraft target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let texture = texture_fn(
        FORMAT,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let view = texture.create_view(&Default::default());
    let depth = texture_fn(DEPTH, samples, wgpu::TextureUsages::RENDER_ATTACHMENT)
        .create_view(&Default::default());
    let msaa = (samples > 1).then(|| {
        texture_fn(FORMAT, samples, wgpu::TextureUsages::RENDER_ATTACHMENT)
            .create_view(&Default::default())
    });
    finish_scopes(scopes)?;
    stats.target_builds.add(1);
    Ok(Targets {
        view,
        texture,
        depth,
        msaa,
    })
}

/// The device-, format- and sample-dependent half: the shader, the pipelines and the camera
/// uniform with its bind group. A resize keeps them.
struct Pipelines {
    /// Filled, lit faces in the part colours.
    shaded: wgpu::RenderPipeline,
    /// Triangle edges only.
    wireframe: wgpu::RenderPipeline,
    /// Filled faces at partial opacity, depth-tested without depth writes.
    transparent: wgpu::RenderPipeline,
    /// Filled, lit faces in one neutral grey.
    grey: wgpu::RenderPipeline,
    /// The ghost preview: the same vertices, a distinct fragment colour.
    ghost: wgpu::RenderPipeline,
    /// The faint pass beyond a view's depth slab: blended, depth-tested, no depth writes.
    beyond: wgpu::RenderPipeline,
    /// Actual seams of intersecting model bodies, depth-tested against their faces.
    intersections: wgpu::RenderPipeline,
    body_edges: wgpu::RenderPipeline,
    guides: wgpu::RenderPipeline,
}

fn depth_overlay_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    samples: u32,
    (vertex, fragment, topology): (&str, &str, wgpu::PrimitiveTopology),
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vertex),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn pipeline(
    device: &wgpu::Device,
    samples: u32,
    stats: &Stats,
) -> Result<(Pipelines, wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup), Error> {
    let scopes = error_scopes(device);
    let camera = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("BeamCraft camera"),
        size: 112,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let clip = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("BeamCraft cut planes"),
        size: crate::cut_plane::ClipGpu::BYTES as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("BeamCraft camera layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                // The face-on cap of a cut (issue 584 item 4) clamps vertices onto a plane in
                // the vertex stage, so the clip planes must be readable there too.
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("BeamCraft camera bind"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: clip.as_entire_binding(),
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("BeamCraft pipeline layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("BeamCraft viewport shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("viewport.wgsl").into()),
    });
    let attributes = wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x3];
    // The instance stride carries the pad word after the tint, so the bounds box the face-on
    // cut reads (issue 584 item 4) starts after it, at 48: the auto-accumulating macro would
    // pack the attributes tight and read the pad as part of the box.
    let instance_attributes = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 2,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 12,
            shader_location: 3,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 28,
            shader_location: 4,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 48,
            shader_location: 5,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 60,
            shader_location: 6,
        },
    ];
    let vertex_layout = |stride| {
        Some(wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })
    };
    let instance_layout = Some(wgpu::VertexBufferLayout {
        array_stride: INSTANCE_BYTES as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &instance_attributes,
    });
    let pipeline = |label, fragment, topology, blend, depth_write, cull| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("instanced"),
                compilation_options: Default::default(),
                buffers: &[
                    vertex_layout(if topology == wgpu::PrimitiveTopology::LineList {
                        FEATURE_VERTEX_BYTES as u64
                    } else {
                        VERTEX_BYTES as u64
                    }),
                    instance_layout.clone(),
                ],
            },
            primitive: wgpu::PrimitiveState {
                // The fill pipelines cull in the shader instead: with a cut applied the back
                // faces draw as the opened body's inside, and without one the fragment's
                // `front_facing` test culls exactly what the hardware would (issue 569 item 1).
                // The wireframe keeps the hardware cull: its line fragments carry no reliable
                // facing.
                cull_mode: cull,
                topology,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let alpha = wgpu::BlendState::ALPHA_BLENDING;
    let no_cull: Option<wgpu::Face> = None;
    let pipelines = Pipelines {
        intersections: depth_overlay_pipeline(
            device,
            &pipeline_layout,
            &shader,
            samples,
            (
                "intersection_vertex",
                "intersection_colour",
                wgpu::PrimitiveTopology::TriangleStrip,
            ),
            &[Some(wgpu::VertexBufferLayout {
                array_stride: 48,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x3],
            })],
            None,
        ),
        body_edges: depth_overlay_pipeline(
            device,
            &pipeline_layout,
            &shader,
            samples,
            (
                "body_edge",
                "body_edge_colour",
                wgpu::PrimitiveTopology::LineList,
            ),
            &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: FEATURE_VERTEX_BYTES as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 7 => Float32x3, 8 => Float32x3, 9 => Float32],
                }),
                instance_layout.clone(),
            ],
            None,
        ),
        guides: depth_overlay_pipeline(
            device,
            &pipeline_layout,
            &shader,
            samples,
            (
                "guide_vertex",
                "guide_colour",
                wgpu::PrimitiveTopology::LineList,
            ),
            &[Some(wgpu::VertexBufferLayout {
                array_stride: 28,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
            })],
            Some(alpha),
        ),
        shaded: pipeline(
            "BeamCraft shaded",
            "shade",
            wgpu::PrimitiveTopology::TriangleList,
            None,
            true,
            no_cull,
        ),
        // The meshes' feature edges as a line list (see `feature_edges`), hidden ones too, so
        // a wireframe shows what lies under a plate.
        wireframe: pipeline(
            "BeamCraft wireframe",
            "shade",
            wgpu::PrimitiveTopology::LineList,
            None,
            true,
            no_cull,
        ),
        transparent: pipeline(
            "BeamCraft transparent",
            "shade_transparent",
            wgpu::PrimitiveTopology::TriangleList,
            Some(alpha),
            false,
            no_cull,
        ),
        grey: pipeline(
            "BeamCraft grey",
            "shade_grey",
            wgpu::PrimitiveTopology::TriangleList,
            None,
            true,
            no_cull,
        ),
        ghost: pipeline(
            "BeamCraft ghost",
            "shade_ghost",
            wgpu::PrimitiveTopology::TriangleList,
            None,
            true,
            no_cull,
        ),
        beyond: pipeline(
            "BeamCraft beyond the depth",
            "shade_beyond",
            wgpu::PrimitiveTopology::TriangleList,
            Some(alpha),
            false,
            no_cull,
        ),
    };
    finish_scopes(scopes)?;
    stats.pipeline_builds.add(6);
    Ok((pipelines, camera, clip, bind))
}

/// The ghost preview's device buffers: one mesh, one instance.
struct GhostDraw {
    vertices: wgpu::Buffer,
    instances: wgpu::Buffer,
    vertex_count: u32,
}

/// Offscreen target with depth and, by default, 4x MSAA on a hardware adapter that supports it
/// ([`samples_for`]).
pub struct Renderer {
    /// Resolved texture view, suitable for registering with egui.
    pub view: wgpu::TextureView,
    texture: wgpu::Texture,
    depth: wgpu::TextureView,
    msaa: Option<wgpu::TextureView>,
    /// The pipelines of the five render modes and the ghost preview.
    pipeline: Pipelines,
    camera: wgpu::Buffer,
    /// The V15 cut-plane uniform, rewritten per draw.
    clip: wgpu::Buffer,
    bind: wgpu::BindGroup,
    /// The ghost preview's device buffers, when a placement is armed.
    ghost_buffers: Option<GhostDraw>,
    /// Unselected grid guides in scene coordinates, reused while the view's guides are unchanged.
    guides: Option<GuideDraw>,
    /// Actual sample count used.
    pub samples: u32,
    /// Offscreen width in pixels.
    pub width: u32,
    /// Offscreen height in pixels.
    pub height: u32,
    /// The colour behind the model; the window sets it from the theme.
    pub background: wgpu::Color,
}

struct GuideDraw {
    bytes: Vec<u8>,
    buffer: wgpu::Buffer,
    count: u32,
}

/// The dark clear colour of the model viewport, in sRGB bytes `(23, 33, 43)`: one colour for
/// the window's panes and for `screenshot-view --background dark`, so both surfaces name the
/// same value (issue 562 item 36).
pub const DARK_BACKGROUND: wgpu::Color = wgpu::Color {
    r: 23.0 / 255.0,
    g: 33.0 / 255.0,
    b: 43.0 / 255.0,
    a: 1.0,
};
/// The light clear colour of the model viewport, the drawing paper tone `rgb(245, 246, 248)`
/// (`srgb(0.961, 0.965, 0.973)` quantized): one colour for `screenshot-view --background
/// light` and the window's light theme (issue 562 item 36).
pub const LIGHT_BACKGROUND: wgpu::Color = wgpu::Color {
    r: 0.961,
    g: 0.965,
    b: 0.973,
    a: 1.0,
};
impl Renderer {
    /// Create bounded targets and pipelines with the adapter's default sample count
    /// ([`samples_for`]). Setup is excluded from upload and frame measurements.
    pub fn new(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        stats: &Stats,
    ) -> Result<Self, Error> {
        Self::with_samples(adapter, device, width, height, None, stats)
    }

    /// [`Renderer::new`] with an explicit sample count, 1 or 4; `None` is the adapter's default.
    /// 4 on an adapter whose formats do not support it is refused.
    pub fn with_samples(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        samples: Option<u32>,
        stats: &Stats,
    ) -> Result<Self, Error> {
        let supports_4x = [FORMAT, DEPTH].into_iter().all(|f| {
            adapter
                .get_texture_format_features(f)
                .flags
                .sample_count_supported(4)
        });
        let samples = match samples {
            None => samples_for(adapter.get_info().device_type, supports_4x),
            Some(1) => 1,
            Some(4) if supports_4x => 4,
            Some(4) => return Err(Error::Input("this adapter does not support 4x MSAA")),
            Some(_) => return Err(Error::Input("samples are 1 or 4")),
        };
        let Targets {
            view,
            texture,
            depth,
            msaa,
        } = targets(device, width, height, samples, stats)?;
        let (pipeline, camera, clip, bind) = pipeline(device, samples, stats)?;
        Ok(Self {
            view,
            texture,
            depth,
            msaa,
            pipeline,
            camera,
            clip,
            bind,
            ghost_buffers: None,
            guides: None,
            samples,
            width,
            height,
            background: DARK_BACKGROUND,
        })
    }

    /// Gives the targets a new size, keeping the shader, the pipeline and the camera uniform
    /// (they depend on the device, the formats and the sample count only). Returns whether
    /// anything changed; on an error the renderer keeps its previous targets.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        stats: &Stats,
    ) -> Result<bool, Error> {
        if width == self.width && height == self.height {
            return Ok(false);
        }
        let Targets {
            view,
            texture,
            depth,
            msaa,
        } = targets(device, width, height, self.samples, stats)?;
        self.view = view;
        self.texture = texture;
        self.depth = depth;
        self.msaa = msaa;
        self.width = width;
        self.height = height;
        Ok(true)
    }

    /// Replaces the ghost preview's buffers; `None` drops them.
    pub fn set_ghost(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ghost: Option<&crate::scene::GhostMesh>,
    ) {
        self.ghost_buffers = ghost.map(|g| GhostDraw {
            vertices: buffer(device, queue, &g.vertices),
            instances: buffer(device, queue, &g.instance),
            vertex_count: g.vertex_count,
        });
    }

    /// Uploads grid guides for the opaque model pass, keeping their world depth and display colour.
    pub fn set_guides(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        segments: impl IntoIterator<Item = [[f32; 3]; 2]>,
        colour: [u8; 4],
    ) {
        // The grid model already bounds its guides. Defend the render API independently.
        const MAX_GUIDE_VERTICES: usize = 262_144;
        let colour = colour.map(|channel| f32::from(channel) / 255.0);
        let bytes: Vec<_> = segments
            .into_iter()
            .take(MAX_GUIDE_VERTICES / 2)
            .flatten()
            .flat_map(|p| p.into_iter().chain(colour).flat_map(f32::to_le_bytes))
            .collect();
        if bytes.is_empty() || bytes.len() as u64 > device.limits().max_buffer_size {
            self.guides = None;
        } else if self
            .guides
            .as_ref()
            .is_none_or(|guides| guides.bytes != bytes)
        {
            self.guides = Some(GuideDraw {
                buffer: buffer(device, queue, &bytes),
                count: (bytes.len() / 28) as u32,
                bytes,
            });
        }
    }

    /// Drops the guides for a view that hides grids or draws them as an editing overlay.
    pub fn clear_guides(&mut self) {
        self.guides = None;
    }

    /// The pipeline a whole-scene mode draws with; `None` for [`RenderMode::SelectedOnly`],
    /// which draws no whole scene (see [`Renderer::draw_one`]).
    fn pipeline_of(&self, mode: RenderMode) -> Option<&wgpu::RenderPipeline> {
        match mode {
            RenderMode::Shaded => Some(&self.pipeline.shaded),
            RenderMode::Wireframe => Some(&self.pipeline.wireframe),
            RenderMode::Transparent => Some(&self.pipeline.transparent),
            RenderMode::Grey => Some(&self.pipeline.grey),
            _ => None,
        }
    }

    /// Paints the ghost placement preview, when one is armed, into an open pass.
    fn paint_ghost(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(g) = &self.ghost_buffers {
            pass.set_pipeline(&self.pipeline.ghost);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, g.vertices.slice(..));
            pass.set_vertex_buffer(1, g.instances.slice(..));
            pass.draw(0..g.vertex_count, 0..1);
        }
    }

    fn paint_body_edges(
        pass: &mut wgpu::RenderPass<'_>,
        mesh: &GpuMesh,
        instances: &wgpu::Buffer,
        instance_count: u32,
    ) {
        if let Some(edges) = &mesh.edges {
            pass.set_vertex_buffer(0, edges.slice(..));
            pass.set_vertex_buffer(1, instances.slice(..));
            pass.draw(0..mesh.edge_count, 0..instance_count);
        }
    }

    /// Encodes one lit, depth-tested frame in `mode` and submits it; completion is a separate
    /// measurement. [`RenderMode::SelectedOnly`] draws only the background and the ghost here;
    /// the selected element goes through [`Renderer::draw_one`]. The `clip` uniform cuts the
    /// image, never the data: a zero count draws everything.
    #[allow(clippy::too_many_arguments)] // one frame needs its scene, camera, mode and cut
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uploaded: &Uploaded,
        mut camera: View,
        stats: &Stats,
        mode: RenderMode,
        clip: &crate::cut_plane::ClipGpu,
    ) -> Option<wgpu::SubmissionIndex> {
        stats.viewport_draws.add(1);
        stats.submits.add(1);
        camera.mode[1] = 1.0 / self.height as f32;
        camera.mode[3] = 1.0 / self.width as f32;
        camera.mode[2] = f32::from(u8::from(mode == RenderMode::Transparent));
        queue.write_buffer(&self.camera, 0, &camera.bytes());
        queue.write_buffer(&self.clip, 0, &clip.bytes());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("BeamCraft frame"),
        });
        {
            let color = wgpu::RenderPassColorAttachment {
                view: self.msaa.as_ref().unwrap_or(&self.view),
                depth_slice: None,
                resolve_target: self.msaa.as_ref().map(|_| &self.view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.background),
                    // A multisampled target is resolved into `view` at the end of the pass;
                    // its own samples are never read again.
                    store: if self.msaa.is_some() {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                },
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("BeamCraft model"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if let Some(pipeline) = self.pipeline_of(mode) {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.bind, &[]);
                for mesh in &uploaded.meshes {
                    let (vertices, count) = if mode == RenderMode::Wireframe {
                        match &mesh.edges {
                            Some(edges) => (edges, mesh.edge_count),
                            None => continue,
                        }
                    } else {
                        (&mesh.vertices, mesh.vertex_count)
                    };
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.set_vertex_buffer(1, mesh.instances.slice(..));
                    pass.draw(0..count, 0..mesh.instance_count);
                }
                // A view that shows the parts beyond its depth draws them faintly over the
                // opaque pass; the wireframe has no faces to draw them with.
                if clip.soft > 0 && mode != RenderMode::Wireframe {
                    pass.set_pipeline(&self.pipeline.beyond);
                    for mesh in &uploaded.meshes {
                        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                        pass.set_vertex_buffer(1, mesh.instances.slice(..));
                        pass.draw(0..mesh.vertex_count, 0..mesh.instance_count);
                    }
                }
                if matches!(mode, RenderMode::Shaded | RenderMode::Grey) {
                    if let Some(guides) = &self.guides {
                        pass.set_pipeline(&self.pipeline.guides);
                        pass.set_vertex_buffer(0, guides.buffer.slice(..));
                        pass.draw(0..guides.count, 0..1);
                    }
                    pass.set_pipeline(&self.pipeline.body_edges);
                    for mesh in &uploaded.meshes {
                        Self::paint_body_edges(
                            &mut pass,
                            mesh,
                            &mesh.instances,
                            mesh.instance_count,
                        );
                    }
                }
                if mode != RenderMode::Wireframe
                    && let Some((vertices, count)) = &uploaded.intersections
                {
                    pass.set_pipeline(&self.pipeline.intersections);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.draw(0..4, 0..*count);
                }
            }
            self.paint_ghost(&mut pass);
        }
        queue.submit([encoder.finish()])
    }

    /// Encodes one frame in the selected-only mode: the one mesh `digest` with the single
    /// `instance` ([`INSTANCE_BYTES`] bytes, the element's placement), plus the ghost preview.
    /// The scene's instance buffers hold every element, so the selected element is drawn from
    /// its mesh buffer alone. Returns a submission index if the mesh was present and the queue
    /// accepted the frame.
    #[allow(clippy::too_many_arguments)] // one draw of one element needs its scene, camera and instance
    pub fn draw_one(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uploaded: &Uploaded,
        mut camera: View,
        stats: &Stats,
        digest: &ContentDigest,
        instance: &[u8; INSTANCE_BYTES],
        clip: &crate::cut_plane::ClipGpu,
    ) -> Option<wgpu::SubmissionIndex> {
        let mesh = uploaded.meshes.iter().find(|mesh| &mesh.digest == digest)?;
        stats.viewport_draws.add(1);
        stats.submits.add(1);
        camera.mode[1] = 1.0 / self.height as f32;
        camera.mode[3] = 1.0 / self.width as f32;
        queue.write_buffer(&self.camera, 0, &camera.bytes());
        queue.write_buffer(&self.clip, 0, &clip.bytes());
        let one = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("BeamCraft selected instance"),
            size: INSTANCE_BYTES as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&one, 0, instance);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("BeamCraft frame"),
        });
        {
            let color = wgpu::RenderPassColorAttachment {
                view: self.msaa.as_ref().unwrap_or(&self.view),
                depth_slice: None,
                resolve_target: self.msaa.as_ref().map(|_| &self.view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.background),
                    store: if self.msaa.is_some() {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                },
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("BeamCraft selected"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline.shaded);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_vertex_buffer(1, one.slice(..));
            pass.draw(0..mesh.vertex_count, 0..1);
            pass.set_pipeline(&self.pipeline.body_edges);
            Self::paint_body_edges(&mut pass, mesh, &one, 1);
            self.paint_ghost(&mut pass);
        }
        queue.submit([encoder.finish()])
    }
    /// Reads RGBA pixels (row padding retained) for headless validation; never used per frame.
    pub fn readback(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(Vec<u8>, u32), Error> {
        let row = (self.width * 4).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("BeamCraft readback"),
            size: u64::from(row) * u64::from(self.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        let index = queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        wait(device, index)?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|e| Error::Graphics(e.to_string()))?
            .map_err(|e| Error::Graphics(e.to_string()))?;
        let mapped = buffer
            .get_mapped_range(..)
            .map_err(|e| Error::Graphics(e.to_string()))?;
        let data = mapped.to_vec();
        drop(mapped);
        buffer.unmap();
        Ok((data, row))
    }
}

#[cfg(test)]
mod tests {
    /// The bytes of a non-indexed triangle list, every normal zero (the edges do not read it).
    fn triangles(points: &[[f32; 3]]) -> Vec<u8> {
        points
            .iter()
            .flat_map(|p| p.iter().chain(&[0.0f32; 3]).flat_map(|x| x.to_le_bytes()))
            .collect()
    }

    fn edge_count(points: &[[f32; 3]]) -> usize {
        super::feature_edges(&triangles(points)).len() / super::FEATURE_VERTEX_BYTES / 2
    }

    #[test]
    fn the_wireframe_draws_a_box_s_twelve_edges_and_no_face_diagonals() {
        // Eight corners, each face two outward triangles.
        let c = |i: usize| -> [f32; 3] {
            [
                if i & 1 == 0 { 0.0 } else { 100.0 },
                if i & 2 == 0 { 0.0 } else { 50.0 },
                if i & 4 == 0 { 0.0 } else { 20.0 },
            ]
        };
        let quads = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let points: Vec<[f32; 3]> = quads
            .iter()
            .flat_map(|[a, b, d, e]| [c(*a), c(*b), c(*d), c(*a), c(*d), c(*e)])
            .collect();
        assert_eq!(edge_count(&points), 12);
    }

    #[test]
    fn a_tessellated_cylinder_shows_its_rims_but_not_its_facets() {
        // An open 32-sided tube: the facets meet at 11.25 degrees, the rims are borders.
        let n = 32;
        let at = |i: usize, z: f32| {
            let a = std::f32::consts::TAU * (i % n) as f32 / n as f32;
            [10.0 * a.cos(), 10.0 * a.sin(), z]
        };
        let points: Vec<[f32; 3]> = (0..n)
            .flat_map(|i| {
                [
                    at(i, 0.0),
                    at(i + 1, 0.0),
                    at(i + 1, 30.0),
                    at(i, 0.0),
                    at(i + 1, 30.0),
                    at(i, 30.0),
                ]
            })
            .collect();
        assert_eq!(edge_count(&points), 2 * n, "only the two rims");
        assert!(
            super::feature_edges(&[1, 2, 3]).is_empty(),
            "malformed bytes"
        );
    }

    use super::*;

    fn required_adapter(result: Result<Gpu, Error>) -> Gpu {
        match result {
            Ok(gpu) => gpu,
            Err(error) => panic!("required native/software GPU adapter failed: {error}"),
        }
    }

    #[test]
    #[should_panic(expected = "required native/software GPU adapter failed")]
    fn a_missing_adapter_is_a_failed_check_not_a_successful_skip() {
        let _ = required_adapter(Err(Error::NoAdapter));
    }

    #[test]
    fn hardware_adapters_default_to_4x_and_software_ones_to_1x() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other, VirtualGpu};
        for gpu in [DiscreteGpu, IntegratedGpu, VirtualGpu, Other] {
            assert_eq!(samples_for(gpu, true), 4);
            assert_eq!(samples_for(gpu, false), 1);
        }
        assert_eq!(samples_for(Cpu, true), 1);
        assert_eq!(samples_for(Cpu, false), 1);
    }

    #[test]
    fn the_clear_colours_quantize_to_the_measured_viewport_values() {
        // The window's dark pane and `screenshot-view --background dark` share one colour, and
        // so do the light ones (issue 562 item 36): the bytes a viewer measures on both.
        let bytes = |c: wgpu::Color| [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
        assert_eq!(bytes(DARK_BACKGROUND), [23, 33, 43]);
        assert_eq!(bytes(LIGHT_BACKGROUND), [245, 246, 248]);
    }

    #[test]
    fn an_opaque_plate_masks_the_grid_and_keeps_its_visible_edges() {
        use beamcraft_engine::{Representation, ViewPin, ViewSnapshot};

        let gpu = required_adapter(pollster::block_on(Gpu::headless()));
        let stats = Stats::default();
        let mut renderer =
            Renderer::with_samples(&gpu.adapter, &gpu.device, 128, 128, Some(1), &stats).unwrap();
        let pin = ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"visible model lines").unwrap(),
            1,
        );
        let snapshot = ViewSnapshot::build(
            pin,
            beamcraft_engine::synthetic::plate_scene(1, false).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        let scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        let gpu_scene = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
        let plane = beamcraft_engine::work_plane::WorkPlane::new(
            scene.origin_mm,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )
        .unwrap();
        let view = crate::camera::Camera::aligned_to(plane, scene.origin_mm, 180.0, 180.0)
            .unwrap()
            .view(1.0)
            .unwrap();
        let render = |renderer: &Renderer| {
            let submission = renderer.draw(
                &gpu.device,
                &gpu.queue,
                &gpu_scene,
                view,
                &stats,
                RenderMode::Shaded,
                &crate::cut_plane::ClipGpu::none(),
            );
            wait(&gpu.device, submission).unwrap();
            let (pixels, _) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
            pixels
        };
        let guide = |z| [[[-100.0, 0.0, z], [100.0, 0.0, z]]];
        let red_x = |pixels: &[u8]| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter_map(|(i, &pixel)| (pixel == [255, 0, 0, 255]).then_some(i % 128))
                .collect::<Vec<_>>()
        };
        renderer.set_guides(&gpu.device, &gpu.queue, guide(-50.0), [255, 0, 0, 255]);
        let behind = render(&renderer);
        let behind_x = red_x(&behind);
        assert!(behind_x.iter().any(|&x| x < 25) && behind_x.iter().any(|&x| x > 103));
        assert!(!behind_x.iter().any(|x| (45..84).contains(x)));
        assert!(
            behind
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|&&pixel| pixel == [34, 43, 50, 255])
                .count()
                > 50
        );

        renderer.set_guides(&gpu.device, &gpu.queue, guide(50.0), [255, 0, 0, 255]);
        assert!(
            red_x(&render(&renderer))
                .iter()
                .any(|x| (45..84).contains(x))
        );
    }

    #[test]
    fn an_opaque_plate_hides_a_seam_even_when_it_is_close_behind_the_surface() {
        use beamcraft_engine::{Representation, ViewPin, ViewSnapshot};

        let gpu = required_adapter(pollster::block_on(Gpu::headless()));
        let stats = Stats::default();
        let renderer =
            Renderer::with_samples(&gpu.adapter, &gpu.device, 128, 128, Some(1), &stats).unwrap();
        let pin = ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"seam occlusion").unwrap(),
            1,
        );
        let snapshot = ViewSnapshot::build(
            pin,
            beamcraft_engine::synthetic::plate_scene(1, false).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        let mut scene = Scene::from_snapshot(&snapshot, Representation::Full).unwrap();
        // Reuse the synthetic plate as a smaller body just under the large plate's surface.
        // Its upper rim faces the eye, but lies 1 mm behind the large plate. A fixed one-pixel
        // pull toward the eye would expose it at this zoom (one pixel is about 1.4 mm).
        let mut buried = scene.meshes.first().unwrap().clone();
        buried.digest = beamcraft_model::digest::Sha256::digest(b"buried rim").unwrap();
        for vertex in buried.vertices.as_chunks_mut::<VERTEX_BYTES>().0 {
            for (coordinate, (scale, offset)) in
                vertex
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip([(0.5, 0.0), (0.5, 0.0), (1.0, -1.0)])
            {
                *coordinate = (f32::from_le_bytes(*coordinate) * scale + offset).to_le_bytes();
            }
        }
        scene.meshes.push(buried);
        let plane = beamcraft_engine::work_plane::WorkPlane::new(
            scene.origin_mm,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )
        .unwrap();
        let camera = crate::camera::Camera::aligned_to(plane, scene.origin_mm, 180.0, 180.0)
            .unwrap()
            .view(1.0)
            .unwrap();
        // The 6 mm plate masks the lower seam. Its face must still show a seam at the top.
        // The two normals face the eye, so only the depth test can hide the lower seam.
        for (z, visible) in [(-3.0, false), (3.0, true)] {
            scene.intersections = vec![[
                [-20.0, 0.0, z],
                [20.0, 0.0, z],
                [0.0, 0.0, 1.0],
                [0.0, 0.6, 0.8],
            ]];
            let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
            let submission = renderer.draw(
                &gpu.device,
                &gpu.queue,
                &uploaded,
                camera,
                &stats,
                RenderMode::Shaded,
                &crate::cut_plane::ClipGpu::none(),
            );
            wait(&gpu.device, submission).unwrap();
            let (pixels, _) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
            assert!(
                pixels.as_chunks::<{ 128 * 4 }>().0[46..82]
                    .iter()
                    .all(|row| {
                        row.as_chunks::<4>().0[46..82]
                            .iter()
                            .all(|&pixel| pixel != [34, 43, 50, 255])
                    }),
                "a buried body edge showed through the plate"
            );
            let seam = pixels.as_chunks::<4>().0.contains(&[20, 31, 38, 255]);
            assert_eq!(seam, visible, "seam at scene height {z} mm");
        }
    }

    #[test]
    fn a_resize_rebuilds_the_targets_and_keeps_the_pipeline() {
        let gpu = required_adapter(pollster::block_on(Gpu::headless()));
        let supports_4x = [FORMAT, DEPTH].into_iter().all(|f| {
            gpu.adapter
                .get_texture_format_features(f)
                .flags
                .sample_count_supported(4)
        });
        let samples = if supports_4x { 4 } else { 1 };
        let stats = Stats::default();
        let mut renderer =
            Renderer::with_samples(&gpu.adapter, &gpu.device, 64, 48, Some(samples), &stats)
                .unwrap();
        assert_eq!(renderer.samples, samples);
        assert_eq!(renderer.msaa.is_some(), samples == 4);
        let shaded = renderer.pipeline.shaded.clone();
        let bind = renderer.bind.clone();
        let texture = renderer.texture.clone();
        assert!(
            !renderer.resize(&gpu.device, 64, 48, &stats).unwrap(),
            "same size"
        );
        assert!(renderer.texture == texture);
        assert!(renderer.resize(&gpu.device, 96, 80, &stats).unwrap());
        assert_eq!((renderer.width, renderer.height), (96, 80));
        assert!(renderer.texture != texture, "new targets");
        assert!(
            renderer.pipeline.shaded == shaded && renderer.bind == bind,
            "same pipeline"
        );
        // The resized target draws and reads back at its new size.
        let pin = beamcraft_engine::ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"revision").unwrap(),
            1,
        );
        let snapshot = beamcraft_engine::ViewSnapshot::build(
            pin,
            beamcraft_engine::synthetic::plate_scene(1, false).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        let scene =
            Scene::from_snapshot(&snapshot, beamcraft_engine::Representation::Full).unwrap();
        let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
        let (target, extent) = scene.framing();
        let view = crate::camera::Camera::new(target, extent, 1.2)
            .unwrap()
            .view(1.2)
            .unwrap();
        let index = renderer.draw(
            &gpu.device,
            &gpu.queue,
            &uploaded,
            view,
            &stats,
            RenderMode::Shaded,
            &crate::cut_plane::ClipGpu::none(),
        );
        wait(&gpu.device, index).unwrap();
        let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
        assert_eq!(pixels.len(), row as usize * 80);
        // A bad size keeps the previous targets; a bad sample count is refused.
        assert!(renderer.resize(&gpu.device, 0, 80, &stats).is_err());
        assert_eq!((renderer.width, renderer.height), (96, 80));
        assert!(Renderer::with_samples(&gpu.adapter, &gpu.device, 8, 8, Some(2), &stats).is_err());
    }

    #[test]
    fn an_overlay_tint_reaches_the_drawn_pixels_and_white_leaves_them() {
        let gpu = required_adapter(pollster::block_on(Gpu::headless()));
        let supports_4x = [FORMAT, DEPTH].into_iter().all(|f| {
            gpu.adapter
                .get_texture_format_features(f)
                .flags
                .sample_count_supported(4)
        });
        let samples = if supports_4x { 4 } else { 1 };
        let stats = Stats::default();
        let mut renderer =
            Renderer::with_samples(&gpu.adapter, &gpu.device, 64, 48, Some(samples), &stats)
                .unwrap();
        let pin = beamcraft_engine::ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"revision").unwrap(),
            1,
        );
        let snapshot = beamcraft_engine::ViewSnapshot::build(
            pin,
            beamcraft_engine::synthetic::plate_scene(1, false).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        // Build both scenes: the plain one and the same snapshot fully coloured red.
        let plain =
            Scene::from_snapshot(&snapshot, beamcraft_engine::Representation::Full).unwrap();
        let ids: std::collections::BTreeSet<beamcraft_model::id::ElementId> =
            snapshot.elements().iter().map(|e| e.id).collect();
        let overlay = crate::colour_sets::Overlay::from_rules(vec![(ids, [1.0, 0.0, 0.0, 1.0])]);
        let coloured = Scene::from_snapshot_reusing(
            &snapshot,
            beamcraft_engine::Representation::Full,
            &std::collections::BTreeSet::new(),
            Some(&overlay),
        )
        .unwrap();
        let (target, extent) = plain.framing();
        let view = crate::camera::Camera::new(target, extent, 1.2)
            .unwrap()
            .view(1.2)
            .unwrap();
        let red_pixels = |renderer: &mut Renderer, uploaded: &Uploaded| -> usize {
            let index = renderer.draw(
                &gpu.device,
                &gpu.queue,
                uploaded,
                view,
                &stats,
                RenderMode::Shaded,
                &crate::cut_plane::ClipGpu::none(),
            );
            wait(&gpu.device, index).unwrap();
            let (pixels, row) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
            let _ = row;
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| i16::from(p[0]) > i16::from(p[2]) + 40)
                .count()
        };
        let plain_gpu = Uploaded::new(&gpu.device, &gpu.queue, &plain, &stats).unwrap();
        assert_eq!(
            red_pixels(&mut renderer, &plain_gpu),
            0,
            "the steel colours are never red-dominant"
        );
        let coloured_gpu = Uploaded::new(&gpu.device, &gpu.queue, &coloured, &stats).unwrap();
        assert!(
            red_pixels(&mut renderer, &coloured_gpu) > 0,
            "the overlay tint reaches the shaded faces"
        );
    }

    #[test]
    fn a_view_tint_colours_or_hides_the_model_and_a_hidden_kind_leaves_the_scene() {
        let gpu = required_adapter(pollster::block_on(Gpu::headless()));
        let stats = Stats::default();
        let mut renderer =
            Renderer::with_samples(&gpu.adapter, &gpu.device, 64, 48, Some(1), &stats).unwrap();
        let pin = beamcraft_engine::ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"revision").unwrap(),
            1,
        );
        let snapshot = beamcraft_engine::ViewSnapshot::build(
            pin,
            beamcraft_engine::synthetic::plate_scene(1, false).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        let scene =
            Scene::from_snapshot(&snapshot, beamcraft_engine::Representation::Full).unwrap();
        let (target, extent) = scene.framing();
        let base = crate::camera::Camera::new(target, extent, 1.2)
            .unwrap()
            .view(1.2)
            .unwrap();
        let uploaded = Uploaded::new(&gpu.device, &gpu.queue, &scene, &stats).unwrap();
        let count = |renderer: &mut Renderer,
                     uploaded: &Uploaded,
                     tint: [f32; 4],
                     keep: &dyn Fn(&[u8; 4]) -> bool| {
            let mut view = base;
            view.tint = tint;
            let index = renderer.draw(
                &gpu.device,
                &gpu.queue,
                uploaded,
                view,
                &stats,
                RenderMode::Shaded,
                &crate::cut_plane::ClipGpu::none(),
            );
            wait(&gpu.device, index).unwrap();
            let (pixels, _) = renderer.readback(&gpu.device, &gpu.queue).unwrap();
            pixels.as_chunks::<4>().0.iter().filter(|p| keep(p)).count()
        };
        let background = renderer.background;
        let bg = [background.r, background.g, background.b].map(|c| (c * 255.0).round() as i16);
        let model = |p: &[u8; 4]| {
            p.iter()
                .zip(bg)
                .take(3)
                .any(|(c, b)| (i16::from(*c) - b).abs() > 8)
        };
        let red = |p: &[u8; 4]| i16::from(p[0]) > i16::from(p[2]) + 40;
        let drawn = count(&mut renderer, &uploaded, crate::camera::NO_TINT, &model);
        assert!(drawn > 0, "the plate is drawn without a tint");
        assert_eq!(
            count(&mut renderer, &uploaded, crate::camera::NO_TINT, &red),
            0
        );
        assert!(
            count(&mut renderer, &uploaded, [1.0, 0.0, 0.0, 1.0], &red) > 0,
            "a view colour replaces the model colour"
        );
        assert_eq!(
            count(&mut renderer, &uploaded, [-1.0, 0.0, 0.0, 0.0], &model),
            0,
            "a fully transparent view draws nothing"
        );
        // A view that hides plates builds a scene without them.
        let hidden = Scene::from_snapshot_showing(
            &snapshot,
            beamcraft_engine::Representation::Full,
            &std::collections::BTreeSet::new(),
            None,
            beamcraft_engine::KindFilter::SHOW_ALL.hiding(beamcraft_engine::ElementKind::Plate),
        )
        .unwrap();
        assert_eq!(hidden.summary().origin_mm, scene.summary().origin_mm);
        let hidden_gpu = Uploaded::new(&gpu.device, &gpu.queue, &hidden, &stats).unwrap();
        assert_eq!(
            count(&mut renderer, &hidden_gpu, crate::camera::NO_TINT, &model),
            0
        );
    }
}
