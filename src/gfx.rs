//! The Vulkan side: one pipeline that draws rounded boxes, letters and icons as instanced quads
//! into an offscreen image, then copies it to memory the window code hands to Windows.
//!
//! There is no swapchain on purpose. The bar changes once a second, and a finished picture given
//! to the desktop once a second keeps the GPU asleep in between and keeps per-pixel transparency.

use ash::{vk, Device, Entry, Instance};
use std::ffi::c_void;

type Res<T> = Result<T, String>;
const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
pub const ATLAS: (u32, u32) = (1024, 512);
const ATLAS_BYTES: u64 = (ATLAS.0 * ATLAS.1 * 4) as u64;
const MAX_QUADS: usize = 4096;

fn e<T>(what: &str) -> impl Fn(T) -> String + '_
where
    T: std::fmt::Display,
{
    move |err| format!("{what}: {err}")
}

/// One thing to draw. Colours are 0xAARRGGBB, not premultiplied.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Quad {
    pub rect: [f32; 4],
    /// Atlas pixels: x, y, width, height.
    pub uv: [f32; 4],
    pub fill: u32,
    pub edge: u32,
    pub radius: f32,
    pub border: f32,
    pub kind: f32,
}
pub const GLYPH: f32 = 1.0;
pub const ICON: f32 = 2.0;

struct Buf {
    buf: vk::Buffer,
    mem: vk::DeviceMemory,
    ptr: *mut u8,
}

/// An offscreen picture of one window's size.
pub struct Target {
    pub w: u32,
    pub h: u32,
    img: vk::Image,
    mem: vk::DeviceMemory,
    view: vk::ImageView,
    fb: vk::Framebuffer,
    out: Buf,
}

pub struct Gfx {
    _entry: Entry,
    inst: Instance,
    pd: vk::PhysicalDevice,
    dev: Device,
    queue: vk::Queue,
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    pass: vk::RenderPass,
    layout: vk::PipelineLayout,
    pipe: vk::Pipeline,
    set: vk::DescriptorSet,
    atlas: vk::Image,
    atlas_ready: bool,
    staging: Buf,
    quads: Buf,
    pub gpu: String,
}

const COLOR: vk::ImageSubresourceRange =
    vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
const LAYER: vk::ImageSubresourceLayers =
    vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };

impl Gfx {
    pub fn new() -> Res<Gfx> {
        // Overlays (Steam, RTSS, Medal...) add themselves to every Vulkan program; a bar has no use for them.
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        // SAFETY: plain Vulkan set-up; every handle made here lives as long as the process.
        unsafe {
            let entry = Entry::load().map_err(e("Vulkan isn't installed"))?;
            let app = vk::ApplicationInfo::default().application_name(c"Top Bar Revolution").api_version(vk::API_VERSION_1_1);
            let inst = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).map_err(e("Vulkan wouldn't start"))?;
            let (pd, family, gpu) = pick(&inst)?;
            let one = [1.0];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&one)];
            let dev = inst.create_device(pd, &vk::DeviceCreateInfo::default().queue_create_infos(&queues), None).map_err(e("device"))?;
            let queue = dev.get_device_queue(family, 0);
            let pool = dev
                .create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)
                .map_err(e("command pool"))?;
            let cmd = dev.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).map_err(e("command buffer"))?[0];
            let fence = dev.create_fence(&vk::FenceCreateInfo::default(), None).map_err(e("fence"))?;
            let pass = render_pass(&dev)?;

            let (atlas, atlas_mem) = image(&inst, pd, &dev, ATLAS.0, ATLAS.1, vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)?;
            let _ = atlas_mem;
            let atlas_view = view(&dev, atlas)?;
            let sampler = dev
                .create_sampler(
                    &vk::SamplerCreateInfo::default()
                        .mag_filter(vk::Filter::LINEAR)
                        .min_filter(vk::Filter::LINEAR)
                        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                    None,
                )
                .map_err(e("sampler"))?;
            let binds = [vk::DescriptorSetLayoutBinding::default()
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
            let set_layout = dev.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&binds), None).map_err(e("set layout"))?;
            let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 1 }];
            let set_pool = dev.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes), None).map_err(e("set pool"))?;
            let layouts = [set_layout];
            let set = dev.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(set_pool).set_layouts(&layouts)).map_err(e("set"))?[0];
            let info = [vk::DescriptorImageInfo { sampler, image_view: atlas_view, image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL }];
            dev.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default().dst_set(set).descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&info)],
                &[],
            );
            let push = [vk::PushConstantRange { stage_flags: vk::ShaderStageFlags::VERTEX, offset: 0, size: 16 }];
            let layout = dev
                .create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts).push_constant_ranges(&push), None)
                .map_err(e("pipeline layout"))?;
            let pipe = pipeline(&dev, layout, pass)?;
            let staging = buffer(&inst, pd, &dev, ATLAS_BYTES, vk::BufferUsageFlags::TRANSFER_SRC, false)?;
            let quads = buffer(&inst, pd, &dev, (MAX_QUADS * size_of::<Quad>()) as u64, vk::BufferUsageFlags::VERTEX_BUFFER, false)?;
            Ok(Gfx { _entry: entry, inst, pd, dev, queue, pool, cmd, fence, pass, layout, pipe, set, atlas, atlas_ready: false, staging, quads, gpu })
        }
    }

    pub fn target(&self, w: u32, h: u32) -> Res<Target> {
        // SAFETY: the parts are freed together in `free`.
        unsafe {
            let (img, mem) = image(&self.inst, self.pd, &self.dev, w, h, vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC)?;
            let view = view(&self.dev, img)?;
            let views = [view];
            let fb = self
                .dev
                .create_framebuffer(&vk::FramebufferCreateInfo::default().render_pass(self.pass).attachments(&views).width(w).height(h).layers(1), None)
                .map_err(e("framebuffer"))?;
            let out = buffer(&self.inst, self.pd, &self.dev, (w * h * 4) as u64, vk::BufferUsageFlags::TRANSFER_DST, true)?;
            Ok(Target { w, h, img, mem, view, fb, out })
        }
    }

    pub fn free(&self, t: Target) {
        // SAFETY: `draw` waits for the GPU, so nothing of it is in use.
        unsafe {
            self.dev.destroy_framebuffer(t.fb, None);
            self.dev.destroy_image_view(t.view, None);
            self.dev.destroy_image(t.img, None);
            self.dev.free_memory(t.mem, None);
            self.dev.destroy_buffer(t.out.buf, None);
            self.dev.free_memory(t.out.mem, None);
        }
    }

    /// Draw `quads` and return the picture: premultiplied BGRA rows from the top. `atlas` is the
    /// whole glyph and icon sheet (RGBA order as stored in memory: B, G, R, A), when it changed.
    pub fn draw<'a>(&mut self, t: &'a Target, quads: &[Quad], atlas: Option<&[u8]>) -> Res<&'a [u8]> {
        let n = quads.len().min(MAX_QUADS);
        let d = &self.dev;
        // SAFETY: the mapped buffers are big enough for what is copied, and the fence is waited
        // for before anything is read or reused.
        unsafe {
            std::ptr::copy_nonoverlapping(quads.as_ptr() as *const u8, self.quads.ptr, n * size_of::<Quad>());
            d.begin_command_buffer(self.cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(e("begin"))?;
            if atlas.is_some() || !self.atlas_ready {
                match atlas {
                    Some(px) => std::ptr::copy_nonoverlapping(px.as_ptr(), self.staging.ptr, px.len().min(ATLAS_BYTES as usize)),
                    None => std::ptr::write_bytes(self.staging.ptr, 0, ATLAS_BYTES as usize),
                }
                self.barrier(vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let copy = vk::BufferImageCopy::default().image_subresource(LAYER).image_extent(vk::Extent3D { width: ATLAS.0, height: ATLAS.1, depth: 1 });
                d.cmd_copy_buffer_to_image(self.cmd, self.staging.buf, self.atlas, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[copy]);
                self.barrier(vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                self.atlas_ready = true;
            }
            let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: t.w, height: t.h } };
            let clear = [vk::ClearValue::default()];
            d.cmd_begin_render_pass(
                self.cmd,
                &vk::RenderPassBeginInfo::default().render_pass(self.pass).framebuffer(t.fb).render_area(area).clear_values(&clear),
                vk::SubpassContents::INLINE,
            );
            d.cmd_bind_pipeline(self.cmd, vk::PipelineBindPoint::GRAPHICS, self.pipe);
            d.cmd_bind_descriptor_sets(self.cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[self.set], &[]);
            let vp = vk::Viewport { x: 0.0, y: 0.0, width: t.w as f32, height: t.h as f32, min_depth: 0.0, max_depth: 1.0 };
            d.cmd_set_viewport(self.cmd, 0, &[vp]);
            d.cmd_set_scissor(self.cmd, 0, &[area]);
            let push = [t.w as f32, t.h as f32, ATLAS.0 as f32, ATLAS.1 as f32];
            d.cmd_push_constants(self.cmd, self.layout, vk::ShaderStageFlags::VERTEX, 0, std::slice::from_raw_parts(push.as_ptr() as *const u8, 16));
            d.cmd_bind_vertex_buffers(self.cmd, 0, &[self.quads.buf], &[0]);
            d.cmd_draw(self.cmd, 4, n as u32, 0, 0);
            d.cmd_end_render_pass(self.cmd);
            let copy = vk::BufferImageCopy::default().image_subresource(LAYER).image_extent(vk::Extent3D { width: t.w, height: t.h, depth: 1 });
            d.cmd_copy_image_to_buffer(self.cmd, t.img, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, t.out.buf, &[copy]);
            let to_host = [vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::TRANSFER_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ)];
            d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::HOST, vk::DependencyFlags::empty(), &to_host, &[], &[]);
            d.end_command_buffer(self.cmd).map_err(e("end"))?;
            let cmds = [self.cmd];
            d.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&cmds)], self.fence).map_err(e("submit"))?;
            d.wait_for_fences(&[self.fence], true, 2_000_000_000).map_err(e("the GPU didn't answer"))?;
            d.reset_fences(&[self.fence]).map_err(e("fence"))?;
            Ok(std::slice::from_raw_parts(t.out.ptr, (t.w * t.h * 4) as usize))
        }
    }

    unsafe fn barrier(&self, from: vk::ImageLayout, to: vk::ImageLayout) {
        let first = to == vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        let (sa, da, ss, ds) = if first {
            (vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER)
        } else {
            (vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::FRAGMENT_SHADER)
        };
        let b = [vk::ImageMemoryBarrier::default()
            .src_access_mask(sa)
            .dst_access_mask(da)
            .old_layout(from)
            .new_layout(to)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(self.atlas)
            .subresource_range(COLOR)];
        self.dev.cmd_pipeline_barrier(self.cmd, ss, ds, vk::DependencyFlags::empty(), &[], &[], &b);
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        // SAFETY: waits for the GPU first; destroying the device frees what was made from it.
        unsafe {
            let _ = self.dev.device_wait_idle();
            self.dev.destroy_command_pool(self.pool, None);
        }
    }
}

/// The least powerful GPU that can draw: built-in graphics first, else the card with the least
/// memory, so the one used for games is left alone.
unsafe fn pick(inst: &Instance) -> Res<(vk::PhysicalDevice, u32, String)> {
    let mut best: Option<(u64, vk::PhysicalDevice, u32, String)> = None;
    for pd in inst.enumerate_physical_devices().map_err(e("no GPU"))? {
        let p = inst.get_physical_device_properties(pd);
        let Some(family) = inst.get_physical_device_queue_family_properties(pd).iter().position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS)) else { continue };
        let m = inst.get_physical_device_memory_properties(pd);
        let vram: u64 = m.memory_heaps_as_slice().iter().filter(|h| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)).map(|h| h.size).sum();
        let rank = match p.device_type {
            vk::PhysicalDeviceType::INTEGRATED_GPU => 0,
            vk::PhysicalDeviceType::DISCRETE_GPU => 1 + vram,
            _ => u64::MAX,
        };
        let name = p.device_name_as_c_str().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if best.as_ref().is_none_or(|b| rank < b.0) {
            best = Some((rank, pd, family as u32, name));
        }
    }
    best.map(|(_, pd, f, n)| (pd, f, n)).ok_or_else(|| "No GPU here can draw with Vulkan.".to_string())
}

unsafe fn memory(inst: &Instance, pd: vk::PhysicalDevice, dev: &Device, req: vk::MemoryRequirements, wants: &[vk::MemoryPropertyFlags]) -> Res<vk::DeviceMemory> {
    let props = inst.get_physical_device_memory_properties(pd);
    for want in wants {
        for (i, t) in props.memory_types_as_slice().iter().enumerate() {
            if req.memory_type_bits & (1 << i) != 0 && t.property_flags.contains(*want) {
                return dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(i as u32), None).map_err(e("GPU memory"));
            }
        }
    }
    Err("The GPU has no memory of the right kind.".to_string())
}

unsafe fn buffer(inst: &Instance, pd: vk::PhysicalDevice, dev: &Device, size: u64, usage: vk::BufferUsageFlags, read_back: bool) -> Res<Buf> {
    use vk::MemoryPropertyFlags as P;
    let buf = dev.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage), None).map_err(e("buffer"))?;
    let shared = P::HOST_VISIBLE | P::HOST_COHERENT;
    let wants: &[P] = if read_back { &[P::from_raw(shared.as_raw() | P::HOST_CACHED.as_raw()), shared] } else { &[shared] };
    let mem = memory(inst, pd, dev, dev.get_buffer_memory_requirements(buf), wants)?;
    dev.bind_buffer_memory(buf, mem, 0).map_err(e("bind buffer"))?;
    let ptr = dev.map_memory(mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).map_err(e("map"))? as *mut c_void as *mut u8;
    Ok(Buf { buf, mem, ptr })
}

unsafe fn image(inst: &Instance, pd: vk::PhysicalDevice, dev: &Device, w: u32, h: u32, usage: vk::ImageUsageFlags) -> Res<(vk::Image, vk::DeviceMemory)> {
    let img = dev
        .create_image(
            &vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(FORMAT)
                .extent(vk::Extent3D { width: w, height: h, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .usage(usage),
            None,
        )
        .map_err(e("image"))?;
    let mem = memory(inst, pd, dev, dev.get_image_memory_requirements(img), &[vk::MemoryPropertyFlags::DEVICE_LOCAL, vk::MemoryPropertyFlags::empty()])?;
    dev.bind_image_memory(img, mem, 0).map_err(e("bind image"))?;
    Ok((img, mem))
}

unsafe fn view(dev: &Device, img: vk::Image) -> Res<vk::ImageView> {
    dev.create_image_view(&vk::ImageViewCreateInfo::default().image(img).view_type(vk::ImageViewType::TYPE_2D).format(FORMAT).subresource_range(COLOR), None).map_err(e("image view"))
}

unsafe fn render_pass(dev: &Device) -> Res<vk::RenderPass> {
    let color = [vk::AttachmentDescription::default()
        .format(FORMAT)
        .samples(vk::SampleCountFlags::TYPE_1)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
        .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
        .final_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)];
    let refs = [vk::AttachmentReference { attachment: 0, layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL }];
    let sub = [vk::SubpassDescription::default().color_attachments(&refs)];
    let deps = [vk::SubpassDependency::default()
        .src_subpass(0)
        .dst_subpass(vk::SUBPASS_EXTERNAL)
        .src_stage_mask(vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)
        .dst_stage_mask(vk::PipelineStageFlags::TRANSFER)
        .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
        .dst_access_mask(vk::AccessFlags::TRANSFER_READ)];
    dev.create_render_pass(&vk::RenderPassCreateInfo::default().attachments(&color).subpasses(&sub).dependencies(&deps), None).map_err(e("render pass"))
}

unsafe fn pipeline(dev: &Device, layout: vk::PipelineLayout, pass: vk::RenderPass) -> Res<vk::Pipeline> {
    let load = |bytes: &[u8]| -> Res<vk::ShaderModule> {
        let code = ash::util::read_spv(&mut std::io::Cursor::new(bytes)).map_err(e("shader"))?;
        dev.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).map_err(e("shader"))
    };
    let vs = load(include_bytes!("../shaders/quad.vert.spv"))?;
    let fs = load(include_bytes!("../shaders/quad.frag.spv"))?;
    let stages = [
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(vs).name(c"main"),
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(fs).name(c"main"),
    ];
    let binds = [vk::VertexInputBindingDescription { binding: 0, stride: size_of::<Quad>() as u32, input_rate: vk::VertexInputRate::INSTANCE }];
    let at = |location, format, offset| vk::VertexInputAttributeDescription { location, binding: 0, format, offset };
    let attrs = [
        at(0, vk::Format::R32G32B32A32_SFLOAT, 0),
        at(1, vk::Format::R32G32B32A32_SFLOAT, 16),
        at(2, FORMAT, 32),
        at(3, FORMAT, 36),
        at(4, vk::Format::R32G32B32_SFLOAT, 40),
    ];
    let input = vk::PipelineVertexInputStateCreateInfo::default().vertex_binding_descriptions(&binds).vertex_attribute_descriptions(&attrs);
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
    let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let blend = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(true)
        .src_color_blend_factor(vk::BlendFactor::ONE)
        .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let blending = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend);
    let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamics = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
    let info = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&input)
        .input_assembly_state(&assembly)
        .viewport_state(&viewport)
        .rasterization_state(&raster)
        .multisample_state(&samples)
        .color_blend_state(&blending)
        .dynamic_state(&dynamics)
        .layout(layout)
        .render_pass(pass);
    let pipe = dev.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None).map_err(|(_, err)| format!("pipeline: {err}"))?[0];
    dev.destroy_shader_module(vs, None);
    dev.destroy_shader_module(fs, None);
    Ok(pipe)
}
