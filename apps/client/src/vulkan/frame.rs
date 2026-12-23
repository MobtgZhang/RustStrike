use std::{ptr, ptr::NonNull, rc::Rc, time::Instant};

use anyhow::{Context, Result, ensure};
use ash::vk;
use glam::{Mat4, Vec4};

use super::{
    UploadProfile, Vertex,
    context::DeviceContext,
    swapchain::{Swapchain, Targets},
};

const ACQUIRE_TIMEOUT_NS: u64 = 25_000_000;
const HUD_TRANSFORM: Mat4 = Mat4::from_cols(Vec4::X, Vec4::Y, Vec4::ZERO, Vec4::W);

pub(super) struct Frame {
    device: ash::Device,
    pool: vk::CommandPool,
    commands: vk::CommandBuffer,
    acquired: vk::Fence,
    acquire_pending: bool,
    finished: vk::Fence,
    pending: bool,
    vertices: Option<VertexBuffer>,
    uploaded_world: Option<Rc<[Vertex]>>,
    timestamps: vk::QueryPool,
    pub(super) profile: UploadProfile,
}

impl Frame {
    pub(super) fn new(context: &DeviceContext, profile: bool) -> Result<Self> {
        let device = &context.device;
        let mut frame = Self {
            device: device.clone(),
            pool: vk::CommandPool::null(),
            commands: vk::CommandBuffer::null(),
            acquired: vk::Fence::null(),
            acquire_pending: false,
            finished: vk::Fence::null(),
            pending: false,
            vertices: None,
            uploaded_world: None,
            timestamps: vk::QueryPool::null(),
            profile: UploadProfile::default(),
        };
        let pool = vk::CommandPoolCreateInfo::default().queue_family_index(context.graphics_family);
        frame.pool = unsafe { device.create_command_pool(&pool, None) }
            .context("create Vulkan command pool")?;
        let commands = vk::CommandBufferAllocateInfo::default()
            .command_pool(frame.pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        frame.commands = unsafe { device.allocate_command_buffers(&commands) }
            .context("allocate Vulkan command buffer")?[0];
        let fence = vk::FenceCreateInfo::default();
        frame.acquired =
            unsafe { device.create_fence(&fence, None) }.context("create Vulkan acquire fence")?;
        frame.finished = unsafe { device.create_fence(&fence, None) }
            .context("create Vulkan submission fence")?;
        if profile && context.timestamp_bits > 0 {
            let query = vk::QueryPoolCreateInfo::default()
                .query_type(vk::QueryType::TIMESTAMP)
                .query_count(2);
            frame.timestamps = unsafe { device.create_query_pool(&query, None) }
                .context("create Vulkan timestamp queries")?;
        }
        Ok(frame)
    }

    pub(super) fn prepare(
        &mut self,
        context: &DeviceContext,
        world: (&Rc<[Vertex]>, &[Vertex]),
        viewmodel: &[Vertex],
        hud: &[Vertex],
    ) -> Result<[u32; 3]> {
        self.profile = UploadProfile::default();
        if self.pending {
            unsafe {
                self.device
                    .wait_for_fences(&[self.finished], true, u64::MAX)
            }
            .context("wait for Vulkan frame submission")?;
            self.pending = false;
            if self.timestamps != vk::QueryPool::null() {
                let mut ticks = [0_u64; 2];
                unsafe {
                    self.device.get_query_pool_results(
                        self.timestamps,
                        0,
                        &mut ticks,
                        vk::QueryResultFlags::TYPE_64,
                    )
                }
                .context("read Vulkan timestamp queries")?;
                let bits = context.timestamp_bits;
                let mask = if bits >= 64 {
                    u64::MAX
                } else {
                    (1_u64 << bits) - 1
                };
                let elapsed = ticks[1].wrapping_sub(ticks[0]) & mask;
                self.profile.gpu_ms_previous =
                    Some(elapsed as f64 * f64::from(context.timestamp_period) / 1_000_000.0);
            }
        }
        let (fixed, dynamic) = world;
        let world_count = fixed
            .len()
            .checked_add(dynamic.len())
            .context("world vertex count overflow")?;
        let count = world_count
            .checked_add(viewmodel.len())
            .and_then(|count| count.checked_add(hud.len()))
            .context("vertex count overflow")?;
        u32::try_from(count).context("frame contains too many Vulkan vertices")?;
        if count != 0 {
            let started = Instant::now();
            let bytes = count
                .checked_mul(size_of::<Vertex>())
                .context("vertex buffer size overflow")?;
            ensure!(
                bytes <= isize::MAX as usize,
                "Vulkan vertex buffer exceeds addressable memory"
            );
            if self
                .vertices
                .as_ref()
                .is_none_or(|buffer| buffer.capacity < bytes)
            {
                let capacity = bytes
                    .checked_next_power_of_two()
                    .filter(|&capacity| capacity <= isize::MAX as usize)
                    .unwrap_or(bytes)
                    .max(4096);
                self.vertices = Some(VertexBuffer::new(context, capacity)?);
                self.uploaded_world = None;
                self.profile.vertex_buffer_allocated = true;
            }
            let fixed_bytes = size_of_val(fixed.as_ref());
            let cached = self
                .uploaded_world
                .as_ref()
                .is_some_and(|mesh| Rc::ptr_eq(mesh, fixed));
            let offset = if cached { fixed_bytes } else { 0 };
            let new_fixed = if cached { &[][..] } else { fixed.as_ref() };
            self.vertices
                .as_ref()
                .expect("vertex buffer allocated")
                .upload(offset, [new_fixed, dynamic, viewmodel, hud])?;
            if !cached {
                self.uploaded_world = Some(Rc::clone(fixed));
            }
            self.profile.bytes = bytes - offset;
            self.profile.ms = started.elapsed().as_secs_f64() * 1000.0;
        }
        unsafe {
            self.device
                .reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())
        }
        .context("reset Vulkan command pool")?;
        unsafe { self.device.reset_fences(&[self.acquired]) }
            .context("reset Vulkan acquire fence")?;
        Ok([world_count as u32, viewmodel.len() as u32, hud.len() as u32])
    }

    pub(super) fn acquire(&mut self, targets: &Targets) -> Result<(u32, bool), vk::Result> {
        let acquired = unsafe {
            targets.api.acquire_next_image(
                targets.handle,
                ACQUIRE_TIMEOUT_NS,
                vk::Semaphore::null(),
                self.acquired,
            )
        };
        self.acquire_pending = acquired.is_ok();
        acquired
    }

    pub(super) fn wait_for_acquire(&mut self) -> Result<()> {
        if self.acquire_pending {
            unsafe {
                self.device
                    .wait_for_fences(&[self.acquired], true, u64::MAX)
            }
            .context("wait for Vulkan image acquisition")?;
            self.acquire_pending = false;
        }
        Ok(())
    }

    pub(super) fn record(
        &self,
        swapchain: &Swapchain,
        framebuffer: vk::Framebuffer,
        counts: [u32; 3],
        view_projection: Mat4,
        viewmodel_projection: Mat4,
    ) -> Result<()> {
        let device = &self.device;
        let commands = self.commands;
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { device.begin_command_buffer(commands, &begin) }
            .context("begin Vulkan frame commands")?;
        if self.timestamps != vk::QueryPool::null() {
            unsafe {
                device.cmd_reset_query_pool(commands, self.timestamps, 0, 2);
                device.cmd_write_timestamp(
                    commands,
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    self.timestamps,
                    0,
                );
            }
        }

        let clear = [
            vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: [0.02, 0.025, 0.035, 1.0],
                },
            },
            vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 1.0,
                    stencil: 0,
                },
            },
        ];
        let rect = vk::Rect2D::default().extent(swapchain.extent);
        let pass = vk::RenderPassBeginInfo::default()
            .render_pass(swapchain.pipelines.render_pass)
            .framebuffer(framebuffer)
            .render_area(rect)
            .clear_values(&clear);
        let height = swapchain.extent.height as f32;
        let viewport = vk::Viewport {
            x: 0.0,
            y: height,
            width: swapchain.extent.width as f32,
            height: -height,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        unsafe {
            device.cmd_begin_render_pass(commands, &pass, vk::SubpassContents::INLINE);
            device.cmd_set_viewport(commands, 0, &[viewport]);
            device.cmd_set_scissor(commands, 0, &[rect]);
        }
        let [world, viewmodel, hud] = counts;
        if world != 0 || viewmodel != 0 || hud != 0 {
            let vertices = self.vertices.as_ref().expect("frame vertices uploaded");
            unsafe { device.cmd_bind_vertex_buffers(commands, 0, &[vertices.buffer], &[0]) };
        }
        let pipelines = &swapchain.pipelines;
        if world != 0 {
            self.draw(pipelines.layout, pipelines.world, view_projection, world, 0);
        }
        if viewmodel != 0 {
            let attachment = vk::ClearAttachment::default()
                .aspect_mask(vk::ImageAspectFlags::DEPTH)
                .clear_value(clear[1]);
            let region = vk::ClearRect::default().rect(rect).layer_count(1);
            unsafe { device.cmd_clear_attachments(commands, &[attachment], &[region]) };
            self.draw(
                pipelines.layout,
                pipelines.world,
                viewmodel_projection,
                viewmodel,
                world,
            );
        }
        if hud != 0 {
            self.draw(
                pipelines.layout,
                pipelines.hud,
                HUD_TRANSFORM,
                hud,
                world + viewmodel,
            );
        }
        unsafe { device.cmd_end_render_pass(commands) };
        if self.timestamps != vk::QueryPool::null() {
            unsafe {
                device.cmd_write_timestamp(
                    commands,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    self.timestamps,
                    1,
                )
            };
        }
        unsafe { device.end_command_buffer(commands) }.context("end Vulkan frame commands")
    }

    fn draw(
        &self,
        layout: vk::PipelineLayout,
        pipeline: vk::Pipeline,
        transform: Mat4,
        count: u32,
        first: u32,
    ) {
        let mut matrix = [0_f32; 20];
        matrix[..16].copy_from_slice(&transform.to_cols_array());
        // Perspective projection maps the optical center to (0,0,z,0).
        if transform != HUD_TRANSFORM {
            let eye = transform.inverse().z_axis;
            matrix[16..].copy_from_slice(&(eye / eye.w).to_array());
        }
        unsafe {
            self.device
                .cmd_bind_pipeline(self.commands, vk::PipelineBindPoint::GRAPHICS, pipeline);
            self.device.cmd_push_constants(
                self.commands,
                layout,
                vk::ShaderStageFlags::VERTEX,
                0,
                bytemuck::bytes_of(&matrix),
            );
            self.device.cmd_draw(self.commands, count, 1, first, 0);
        }
    }

    pub(super) fn submit(&mut self, queue: vk::Queue, ready: vk::Semaphore) -> Result<()> {
        let commands = [self.commands];
        let signals = [ready];
        let submit = vk::SubmitInfo::default()
            .command_buffers(&commands)
            .signal_semaphores(&signals);
        unsafe { self.device.reset_fences(&[self.finished]) }
            .context("reset Vulkan submission fence")?;
        unsafe { self.device.queue_submit(queue, &[submit], self.finished) }
            .context("submit Vulkan frame")?;
        self.pending = true;
        Ok(())
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_fence(self.finished, None);
            self.device.destroy_fence(self.acquired, None);
            self.device.destroy_query_pool(self.timestamps, None);
        }
    }
}

struct VertexBuffer {
    device: ash::Device,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    mapped: Option<NonNull<u8>>,
    capacity: usize,
    coherent: bool,
}

impl VertexBuffer {
    fn new(context: &DeviceContext, capacity: usize) -> Result<Self> {
        let device = &context.device;
        let mut buffer = Self {
            device: device.clone(),
            buffer: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            mapped: None,
            capacity,
            coherent: false,
        };
        let info = vk::BufferCreateInfo::default()
            .size(capacity as u64)
            .usage(vk::BufferUsageFlags::VERTEX_BUFFER)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        buffer.buffer =
            unsafe { device.create_buffer(&info, None) }.context("create Vulkan vertex buffer")?;
        let requirements = unsafe { device.get_buffer_memory_requirements(buffer.buffer) };
        let (index, flags) = context.memory_type(
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        buffer.coherent = flags.contains(vk::MemoryPropertyFlags::HOST_COHERENT);
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(index);
        buffer.memory = unsafe { device.allocate_memory(&info, None) }
            .context("allocate Vulkan vertex memory")?;
        unsafe { device.bind_buffer_memory(buffer.buffer, buffer.memory, 0) }
            .context("bind Vulkan vertex memory")?;
        let mapped = unsafe {
            device.map_memory(
                buffer.memory,
                0,
                vk::WHOLE_SIZE,
                vk::MemoryMapFlags::empty(),
            )
        }
        .context("map Vulkan vertex memory")?;
        buffer.mapped = Some(
            NonNull::new(mapped.cast()).context("Vulkan vertex mapping returned a null pointer")?,
        );
        Ok(buffer)
    }

    fn upload(&self, mut offset: usize, draws: [&[Vertex]; 4]) -> Result<()> {
        let mapped = self.mapped.expect("vertex memory mapped").as_ptr();
        for vertices in draws {
            let bytes = bytemuck::cast_slice::<_, u8>(vertices);
            debug_assert!(offset + bytes.len() <= self.capacity);
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.add(offset), bytes.len()) };
            offset += bytes.len();
        }
        if !self.coherent {
            let range = vk::MappedMemoryRange::default()
                .memory(self.memory)
                .size(vk::WHOLE_SIZE);
            unsafe { self.device.flush_mapped_memory_ranges(&[range]) }
                .context("flush Vulkan vertex writes")?;
        }
        Ok(())
    }
}

impl Drop for VertexBuffer {
    fn drop(&mut self) {
        unsafe {
            if self.mapped.is_some() {
                self.device.unmap_memory(self.memory);
            }
            self.device.destroy_buffer(self.buffer, None);
            self.device.free_memory(self.memory, None);
        }
    }
}
