fn view_drawn(view: &mut WorldViewDrawn<'_>) {
    struct Gpu {
        device: wgpu::Device,
        format: wgpu::TextureFormat,
        linear: bool,
        layout: wgpu::BindGroupLayout,
        flat: wgpu::RenderPipeline,
        solid: wgpu::RenderPipeline,
        clear: wgpu::RenderPipeline,
        sheet: wgpu::Texture,
        sheet_view: wgpu::TextureView,
        // By the picture's own name: its matrix, what it is bound by, its corners and their room.
        views: ::std::vec::Vec<(u64, wgpu::Buffer, wgpu::BindGroup, wgpu::Buffer, u64)>,
    }
    let (device, format) = (view.device, view.color_format);
    let eye = [view.camera.x, view.camera.y, view.camera.z];
    ::mod_voxel_gore::views::draw(
        eye,
        view.view_proj.to_cols_array(),
        |kept| {
            let ready = kept
                .as_ref()
                .and_then(|k| k.downcast_ref::<Gpu>())
                .is_some_and(|g| g.format == format && g.device == *device);
            if ready {
                return false;
            }
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: ::core::option::Option::Some("voxel_gore_view"),
                source: wgpu::ShaderSource::Wgsl(::mod_voxel_gore::views::SHADER.into()),
            });
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: ::core::option::Option::Some("voxel_gore_view"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: ::core::option::Option::None,
                        },
                        count: ::core::option::Option::None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: ::core::option::Option::None,
                    },
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: ::core::option::Option::Some("voxel_gore_view"),
                bind_group_layouts: &[::core::option::Option::Some(&layout)],
                immediate_size: 0,
            });
            let attributes = [
                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 1 },
                wgpu::VertexAttribute { format: wgpu::VertexFormat::Unorm8x4, offset: 20, shader_location: 2 },
            ];
            let pipeline = |name: &str, writes: bool, off: (i32, f32)| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: ::core::option::Option::Some("voxel_gore_view"),
                    layout: ::core::option::Option::Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: ::core::option::Option::Some("corner"),
                        compilation_options: ::core::default::Default::default(),
                        buffers: &[::core::option::Option::Some(wgpu::VertexBufferLayout {
                            array_stride: ::mod_voxel_gore::views::STRIDE,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attributes,
                        })],
                    },
                    fragment: ::core::option::Option::Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: ::core::option::Option::Some(name),
                        compilation_options: ::core::default::Default::default(),
                        targets: &[::core::option::Option::Some(wgpu::ColorTargetState {
                            format,
                            blend: ::core::option::Option::Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::COLOR,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    // The far end is 0: what is nearer is greater.
                    depth_stencil: ::core::option::Option::Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: ::core::option::Option::Some(writes),
                        depth_compare: ::core::option::Option::Some(wgpu::CompareFunction::GreaterEqual),
                        stencil: ::core::default::Default::default(),
                        bias: wgpu::DepthBiasState { constant: off.0, slope_scale: off.1, clamp: 0.0 },
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: ::core::option::Option::None,
                    cache: ::core::option::Option::None,
                })
            };
            let side = ::mod_voxel_gore::views::SHEET;
            let sheet = device.create_texture(&wgpu::TextureDescriptor {
                label: ::core::option::Option::Some("voxel_gore_view_sheet"),
                size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: ::core::option::Option::None,
            });
            *kept = ::core::option::Option::Some(::std::boxed::Box::new(Gpu {
                device: device.clone(),
                format,
                linear: format != format.remove_srgb_suffix(),
                flat: pipeline("lying", false, (10, 1.0)),
                solid: pipeline("plain", true, (0, 0.0)),
                clear: pipeline("plain", false, (0, 0.0)),
                sheet_view: sheet.create_view(&::core::default::Default::default()),
                layout,
                sheet,
                views: ::std::vec::Vec::new(),
            }));
            true
        },
        |picture, kept| {
            let ::core::option::Option::Some(gpu) = kept.as_mut().and_then(|k| k.downcast_mut::<Gpu>()) else {
                return;
            };
            for tile in &picture.tiles {
                view.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &gpu.sheet,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: tile.at[0], y: tile.at[1], z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &tile.cells,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: ::core::option::Option::Some(tile.side * 4),
                        rows_per_image: ::core::option::Option::Some(tile.side),
                    },
                    wgpu::Extent3d { width: tile.side, height: tile.side, depth_or_array_layers: 1 },
                );
            }
            let need = picture.corners.len() as u64;
            let at = match gpu.views.iter().position(|v| v.0 == view.id) {
                ::core::option::Option::Some(at) => at,
                ::core::option::Option::None => {
                    if gpu.views.len() >= 16 {
                        gpu.views.remove(0);
                    }
                    let matrix = device.create_buffer(&wgpu::BufferDescriptor {
                        label: ::core::option::Option::Some("voxel_gore_view"),
                        size: 80,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    let bound = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: ::core::option::Option::Some("voxel_gore_view"),
                        layout: &gpu.layout,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: matrix.as_entire_binding() },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&gpu.sheet_view),
                            },
                        ],
                    });
                    let corners = device.create_buffer(&wgpu::BufferDescriptor {
                        label: ::core::option::Option::Some("voxel_gore_view"),
                        size: 4096,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    gpu.views.push((view.id, matrix, bound, corners, 4096));
                    gpu.views.len() - 1
                }
            };
            let slot = &mut gpu.views[at];
            if slot.4 < need {
                slot.4 = need.next_power_of_two();
                slot.3 = device.create_buffer(&wgpu::BufferDescriptor {
                    label: ::core::option::Option::Some("voxel_gore_view"),
                    size: slot.4,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            let mut matrix = [0_u8; 80];
            let light = if gpu.linear { 1.0_f32 } else { 0.0 };
            for (to, v) in matrix.chunks_exact_mut(4).zip(view.view_proj.to_cols_array().into_iter().chain([light])) {
                to.copy_from_slice(&v.to_le_bytes());
            }
            view.queue.write_buffer(&slot.1, 0, &matrix);
            view.queue.write_buffer(&slot.3, 0, &picture.corners);
            let mut pass = view.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: ::core::option::Option::Some("voxel_gore_view"),
                color_attachments: &[::core::option::Option::Some(wgpu::RenderPassColorAttachment {
                    view: view.color_view,
                    resolve_target: ::core::option::Option::None,
                    depth_slice: ::core::option::Option::None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: ::core::option::Option::Some(wgpu::RenderPassDepthStencilAttachment {
                    view: view.depth,
                    depth_ops: ::core::option::Option::Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: ::core::option::Option::None,
                }),
                ..::core::default::Default::default()
            });
            pass.set_bind_group(0, &slot.2, &[]);
            pass.set_vertex_buffer(0, slot.3.slice(..));
            let (flat, solid) = (picture.flat, picture.flat + picture.solid);
            for (pipeline, from, to) in [(&gpu.flat, 0, flat), (&gpu.solid, flat, solid), (&gpu.clear, solid, solid + picture.clear)] {
                if to > from {
                    pass.set_pipeline(pipeline);
                    pass.draw(from..to, 0..1);
                }
            }
        },
    );
}
