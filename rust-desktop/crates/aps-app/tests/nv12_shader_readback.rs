//! ADR 0044 readback gate: the WGSL fragment shader's BT.709 limited-range
//! NV12→RGB conversion must match the yuvutils CPU path it replaces within
//! rounding (≤4 per channel).
//!
//! The test hand-builds the same pipeline the wgpu renderer creates for
//! `Nv12Sprite` (shared `shaders.wgsl` + storage instance transport, R8Unorm Y
//! plane + Rg8Unorm interleaved UV plane) against standalone textures, so the
//! color matrix is validated in isolation from atlas placement. The dynamic
//! tile upload path itself is exercised on-device by the mirror verification
//! (ADR 0044) and the atlas unit tests.
//!
//! Runs on the patched rendering stack (vendored gpui-pre / gpui-pre-wgpu);
//! macOS keeps the CPU conversion path and has no NV12 pipeline.

#[cfg(not(target_os = "macos"))]
mod nv12_readback {
    use yuvutils_rs::{YuvBiPlanarImage, YuvConversionMode, YuvRange, YuvStandardMatrix};

    const W: u32 = 64;
    const H: u32 = 32;
    /// Rounding tolerance shared with the repo's color-comparison gates
    /// (`nv12_check`: max channel delta 4 against ffmpeg swscale).
    const TOLERANCE: i32 = 4;

    /// Builds a uniform buffer from plain words (no bytemuck dependency).
    fn words_to_bytes(words: &[u32]) -> Vec<u8> {
        words
            .iter()
            .flat_map(|word| word.to_ne_bytes())
            .collect::<Vec<u8>>()
    }

    /// Writes one `AtlasTile` record (32 bytes) in the WGSL instance layout.
    fn push_tile(bytes: &mut Vec<u8>, index: u32, kind: u32, size: [i32; 2]) {
        bytes.extend_from_slice(&index.to_ne_bytes());
        bytes.extend_from_slice(&kind.to_ne_bytes());
        bytes.extend_from_slice(&0u32.to_ne_bytes()); // tile id
        bytes.extend_from_slice(&0u32.to_ne_bytes()); // padding
        bytes.extend_from_slice(&0i32.to_ne_bytes()); // origin x
        bytes.extend_from_slice(&0i32.to_ne_bytes()); // origin y
        bytes.extend_from_slice(&size[0].to_ne_bytes());
        bytes.extend_from_slice(&size[1].to_ne_bytes());
    }

    /// Rust-side instance layout — must match the WGSL `Nv12Sprite` struct
    /// byte for byte (112 bytes: order/pad + two 32-byte tiles + opacity/pad
    /// + bounds + content mask).
    fn nv12_instance_bytes(
        y_size: [i32; 2],
        uv_size: [i32; 2],
        bounds_size: [f32; 2],
        opacity: f32,
    ) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(112);
        bytes.extend_from_slice(&0u32.to_ne_bytes()); // order
        bytes.extend_from_slice(&0u32.to_ne_bytes()); // pad
        push_tile(&mut bytes, 0, 3, y_size); // AtlasTextureKind::Nv12Y = 3
        push_tile(&mut bytes, 0, 4, uv_size); // AtlasTextureKind::Nv12Uv = 4
        bytes.extend_from_slice(&opacity.to_ne_bytes());
        bytes.extend_from_slice(&0u32.to_ne_bytes()); // pad2
        // bounds + content mask: origin (0, 0), size = full frame.
        for value in [0.0f32, 0.0, bounds_size[0], bounds_size[1], 0.0, 0.0, bounds_size[0], bounds_size[1]] {
            bytes.extend_from_slice(&value.to_ne_bytes());
        }
        assert_eq!(bytes.len(), 112, "instance layout must match WGSL Nv12Sprite");
        bytes
    }

    /// The shader conversion must track the CPU reference across the whole
    /// synthetic frame, not just at sampled points. Chroma changes by ≤2 per
    /// texel so the GPU's bilinear resampling of subsampled chroma (what
    /// scrcpy's display path does too) cannot dominate the matrix comparison.
    #[test]
    fn nv12_shader_conversion_matches_the_cpu_reference_within_rounding() {
        use wgpu::util::DeviceExt;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        });
        let adapter = spin_block(async {
            instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .expect("adapter")
        });
        let (device, queue) = spin_block(async {
            adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("nv12_readback_device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults()
                        .using_resolution(adapter.limits())
                        .using_alignment(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                })
                .await
                .expect("device")
        });

        // Deterministic synthetic frame, kept off the limited-range clipping
        // rails.
        let mut y_plane = Vec::with_capacity((W * H) as usize);
        for row in 0..H {
            for col in 0..W {
                y_plane.push(20 + ((col * 2 + row) % 216) as u8);
            }
        }
        let (uw, uh) = (W / 2, H / 2);
        // Packed interleaved UV: `uw * 2` bytes per row, matching the decoder
        // output the atlas tile upload consumes (no stride padding).
        let mut uv_plane = Vec::with_capacity((uw * uh * 2) as usize);
        for row in 0..uh {
            for _col in 0..uw {
                uv_plane.push((40 + (row * 2) % 176) as u8);
                uv_plane.push((40 + (row * 3) % 176) as u8);
            }
        }

        let y_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nv12_y"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &y_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &y_plane,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(W),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        let uv_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nv12_uv"),
            size: wgpu::Extent3d {
                width: uw,
                height: uh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &uv_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &uv_plane,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(uw * 2),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: uw,
                height: uh,
                depth_or_array_layers: 1,
            },
        );
        let y_view = y_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let uv_view = uv_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nv12_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let globals_bytes = words_to_bytes(&[
            (W as f32).to_bits(),
            (H as f32).to_bits(),
            0,
            0,
        ]);
        let globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: &globals_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        // Gamma parameters are unused by the NV12 shader; zeros keep the
        // shared globals layout satisfied.
        let gamma_bytes = words_to_bytes(&[0; 8]);
        let gamma = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gamma"),
            contents: &gamma_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let instance_bytes = nv12_instance_bytes(
            [W as i32, H as i32],
            [uw as i32, uh as i32],
            [W as f32, H as f32],
            1.0,
        );
        let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nv12_instances"),
            contents: &instance_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals_layout"),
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
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let instances_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let nv12_texture_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("nv12_texture_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bind_group"),
            layout: &globals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: gamma.as_entire_binding(),
                },
            ],
        });
        let instances_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("instances_bind_group"),
            layout: &instances_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: instances.as_entire_binding(),
            }],
        });
        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nv12_texture_bind_group"),
            layout: &nv12_texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&y_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&uv_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let shader_source = format!(
            "{}{}",
            include_str!("../../../../third_party/gpui-pre-wgpu/src/shaders.wgsl"),
            include_str!("../../../../third_party/gpui-pre-wgpu/src/shaders_storage.wgsl"),
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nv12_readback_shaders"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nv12_pipeline_layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&instances_layout), Some(&nv12_texture_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("nv12_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_nv12_sprite"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_nv12_sprite"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nv12_target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("nv12_readback_encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("nv12_readback_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &globals_bind_group, &[]);
            pass.set_bind_group(1, &instances_bind_group, &[]);
            pass.set_bind_group(2, &texture_bind_group, &[]);
            pass.draw(0..4, 0..1);
        }
        // 64 * 4 bytes per row — already 256-aligned, matching the copy rule.
        let bytes_per_row = W * 4;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nv12_readback"),
            size: u64::from(bytes_per_row) * u64::from(H),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        let submission = queue.submit(std::iter::once(encoder.finish()));
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .expect("gpu poll");
        receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("map callback")
            .expect("readback map");
        let shader_rgba = {
            let slice = readback.slice(..);
            let mapped = slice.get_mapped_range().expect("readback range");
            mapped.to_vec()
        };
        readback.unmap();

        // CPU reference: the yuvutils conversion the promotion path used
        // before ADR 0044 (BT.709 limited, same as the decoder emits).
        let mut nv12 = Vec::with_capacity((W * H * 3 / 2) as usize);
        nv12.extend_from_slice(&y_plane);
        nv12.extend_from_slice(&uv_plane);
        let mut bgra = vec![0u8; (W * H * 4) as usize];
        let plane = YuvBiPlanarImage {
            y_plane: &nv12[..(W * H) as usize],
            y_stride: W,
            uv_plane: &nv12[(W * H) as usize..],
            // Packed interleaved UV rows carry `uw * 2` bytes each.
            uv_stride: uw * 2,
            width: W,
            height: H,
        };
        yuvutils_rs::yuv_nv12_to_bgra(
            &plane,
            &mut bgra,
            W * 4,
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
            YuvConversionMode::Balanced,
        )
        .expect("reference buffers sized by construction");

        let mut worst = (0i32, 0u32, 0u32, "R");
        for y in 0..H {
            for x in 0..W {
                let i = ((y * W + x) * 4) as usize;
                let expected = [bgra[i + 2], bgra[i + 1], bgra[i]];
                let pixel = &shader_rgba[i..i + 4];
                for (channel, (actual, reference)) in
                    ["R", "G", "B"].into_iter().zip(pixel[..3].iter().zip(expected))
                {
                    let delta = i32::from(*actual) - i32::from(reference);
                    if delta.abs() > worst.0 {
                        worst = (delta.abs(), x, y, channel);
                    }
                    assert!(
                        delta.abs() <= TOLERANCE,
                        "pixel ({x}, {y}) {channel}: shader {actual} vs cpu {reference} (delta {delta}); rgb out {:?}",
                        &pixel[..3]
                    );
                }
            }
        }
        eprintln!(
            "nv12 shader vs yuvutils: {W}x{H}, worst |delta| {} at ({}, {}) channel {}",
            worst.0, worst.1, worst.2, worst.3
        );
    }

    /// Minimal async block helper: the adapter/device futures resolve without
    /// a runtime once polled on a side thread (wgpu only needs the poll to be
    /// awaited, not a full executor).
    fn spin_block<T>(future: impl Future<Output = T>) -> T {
        use std::task::{Context, Poll, Waker};
        let mut future = Box::pin(future);
        let noop_waker = Waker::noop();
        let mut cx = Context::from_waker(noop_waker);
        loop {
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(value) => return value,
                Poll::Pending => std::thread::sleep(std::time::Duration::from_millis(1)),
            }
        }
    }
}
