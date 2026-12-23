use anyhow::{Context, Result, ensure};
use ash::{khr, vk};
use winit::dpi::PhysicalSize;

use super::{
    context::{DeviceContext, InstanceContext},
    pipeline::Pipelines,
};

pub(super) struct Swapchain {
    pub(super) targets: Targets,
    pub(super) pipelines: Pipelines,
    pub(super) extent: vk::Extent2D,
    pub(super) window_size: PhysicalSize<u32>,
}

impl Swapchain {
    pub(super) fn new(
        instance: &InstanceContext,
        context: &DeviceContext,
        size: PhysicalSize<u32>,
    ) -> Result<Option<Self>> {
        let capabilities = unsafe {
            instance
                .surface_api
                .get_physical_device_surface_capabilities(context.physical_device, instance.surface)
        }
        .context("query Vulkan swapchain capabilities")?;
        let extent = if capabilities.current_extent.width != u32::MAX {
            capabilities.current_extent
        } else {
            vk::Extent2D {
                width: size.width.clamp(
                    capabilities.min_image_extent.width,
                    capabilities.max_image_extent.width,
                ),
                height: size.height.clamp(
                    capabilities.min_image_extent.height,
                    capabilities.max_image_extent.height,
                ),
            }
        };
        if extent.width == 0 || extent.height == 0 {
            return Ok(None);
        }

        let format = instance
            .surface_format(context.physical_device)?
            .context("no Vulkan swapchain format supports color attachment blending")?;
        let composite_alpha = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::INHERIT,
        ]
        .into_iter()
        .find(|flag| capabilities.supported_composite_alpha.contains(*flag))
        .context("Vulkan surface does not support any composite alpha mode")?;
        ensure!(
            capabilities
                .supported_usage_flags
                .contains(vk::ImageUsageFlags::COLOR_ATTACHMENT),
            "Vulkan surface cannot be used as a color attachment"
        );
        let desired_count = capabilities.min_image_count.saturating_add(1);
        let image_count = if capabilities.max_image_count == 0 {
            desired_count
        } else {
            desired_count.min(capabilities.max_image_count)
        };
        let families = [context.graphics_family, context.present_family];
        let mut info = vk::SwapchainCreateInfoKHR::default()
            .surface(instance.surface)
            .min_image_count(image_count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(capabilities.current_transform)
            .composite_alpha(composite_alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        if context.graphics_family != context.present_family {
            info = info
                .image_sharing_mode(vk::SharingMode::CONCURRENT)
                .queue_family_indices(&families);
        }

        let requested = std::env::var("RUSTSTRIKE_MSAA").unwrap_or_default();
        let wanted = match requested.as_str() {
            "4" => vk::SampleCountFlags::TYPE_4,
            "2" => vk::SampleCountFlags::TYPE_2,
            _ => vk::SampleCountFlags::TYPE_1,
        };
        let supported = |format, usage| {
            unsafe {
                instance
                    .instance
                    .get_physical_device_image_format_properties(
                        context.physical_device,
                        format,
                        vk::ImageType::TYPE_2D,
                        vk::ImageTiling::OPTIMAL,
                        usage,
                        vk::ImageCreateFlags::empty(),
                    )
            }
            .is_ok_and(|props| props.sample_counts.contains(wanted))
        };
        let samples = if supported(format.format, vk::ImageUsageFlags::COLOR_ATTACHMENT)
            && supported(
                context.depth_format,
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            ) {
            wanted
        } else {
            vk::SampleCountFlags::TYPE_1
        };
        log::info!("Vulkan samples per pixel {}", samples.as_raw());
        let pipelines = Pipelines::new(
            &context.device,
            format.format,
            context.depth_format,
            samples,
        )?;
        let targets = Targets::new(instance, context, &info, pipelines.render_pass, samples)?;
        Ok(Some(Self {
            targets,
            pipelines,
            extent,
            window_size: size,
        }))
    }
}

pub(super) struct Targets {
    pub(super) api: khr::swapchain::Device,
    pub(super) handle: vk::SwapchainKHR,
    pub(super) images: Vec<PresentImage>,
    depth: Attachment,
    color: Option<Attachment>,
}

impl Targets {
    fn new(
        instance: &InstanceContext,
        context: &DeviceContext,
        info: &vk::SwapchainCreateInfoKHR<'_>,
        render_pass: vk::RenderPass,
        samples: vk::SampleCountFlags,
    ) -> Result<Self> {
        let extent = info.image_extent;
        let device = &context.device;
        let mut targets = Self {
            api: khr::swapchain::Device::new(&instance.instance, device),
            handle: vk::SwapchainKHR::null(),
            images: Vec::new(),
            depth: Attachment::new(context, extent, samples, None)?,
            color: (samples != vk::SampleCountFlags::TYPE_1)
                .then(|| Attachment::new(context, extent, samples, Some(info.image_format)))
                .transpose()?,
        };
        targets.handle = unsafe { targets.api.create_swapchain(info, None) }
            .context("create Vulkan swapchain")?;
        let images = unsafe { targets.api.get_swapchain_images(targets.handle) }
            .context("get Vulkan swapchain images")?;
        ensure!(!images.is_empty(), "Vulkan swapchain has no images");
        for image in images {
            let mut target =
                PresentImage::new(device, image, info.image_format, context.present_fences)?;
            let views = if let Some(color) = &targets.color {
                vec![color.view, targets.depth.view, target.view]
            } else {
                vec![target.view, targets.depth.view]
            };
            let info = vk::FramebufferCreateInfo::default()
                .render_pass(render_pass)
                .attachments(&views)
                .width(extent.width)
                .height(extent.height)
                .layers(1);
            target.framebuffer = unsafe { device.create_framebuffer(&info, None) }
                .context("create Vulkan framebuffer")?;
            targets.images.push(target);
        }
        Ok(targets)
    }

    pub(super) fn present(&mut self, queue: vk::Queue, index: u32) -> Result<bool, vk::Result> {
        let image = &mut self.images[index as usize];
        let waits = [image.ready];
        let swapchains = [self.handle];
        let indices = [index];
        let fences = [image.present_fence];
        let mut fence_info = vk::SwapchainPresentFenceInfoEXT::default().fences(&fences);
        let mut info = vk::PresentInfoKHR::default()
            .wait_semaphores(&waits)
            .swapchains(&swapchains)
            .image_indices(&indices);
        if image.present_fence != vk::Fence::null() {
            info = info.push_next(&mut fence_info);
        }
        let result = unsafe { self.api.queue_present(queue, &info) };
        image.present_pending = image.present_fence != vk::Fence::null()
            && matches!(
                result,
                Ok(_) | Err(vk::Result::ERROR_OUT_OF_DATE_KHR | vk::Result::ERROR_SURFACE_LOST_KHR)
            );
        result
    }

    pub(super) fn wait_for_presentation(&mut self) -> Result<()> {
        for image in &mut self.images {
            image.wait_for_presentation()?;
        }
        Ok(())
    }
}

impl Drop for Targets {
    fn drop(&mut self) {
        self.images.clear();
        unsafe { self.api.destroy_swapchain(self.handle, None) };
    }
}

pub(super) struct PresentImage {
    device: ash::Device,
    view: vk::ImageView,
    pub(super) framebuffer: vk::Framebuffer,
    pub(super) ready: vk::Semaphore,
    present_fence: vk::Fence,
    present_pending: bool,
}

impl PresentImage {
    fn new(
        device: &ash::Device,
        image: vk::Image,
        format: vk::Format,
        present_fences: bool,
    ) -> Result<Self> {
        let mut target = Self {
            device: device.clone(),
            view: vk::ImageView::null(),
            framebuffer: vk::Framebuffer::null(),
            ready: vk::Semaphore::null(),
            present_fence: vk::Fence::null(),
            present_pending: false,
        };
        target.view = image_view(device, image, format, vk::ImageAspectFlags::COLOR)?;
        target.ready =
            unsafe { device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }
                .context("create Vulkan presentation semaphore")?;
        if present_fences {
            target.present_fence =
                unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) }
                    .context("create Vulkan presentation fence")?;
        }
        Ok(target)
    }

    pub(super) fn prepare_presentation(&mut self) -> Result<()> {
        self.wait_for_presentation()?;
        if self.present_fence != vk::Fence::null() {
            unsafe { self.device.reset_fences(&[self.present_fence]) }
                .context("reset Vulkan presentation fence")?;
        }
        Ok(())
    }

    fn wait_for_presentation(&mut self) -> Result<()> {
        if self.present_pending {
            let fences = [self.present_fence];
            unsafe { self.device.wait_for_fences(&fences, true, u64::MAX) }
                .context("wait for Vulkan presentation")?;
            self.present_pending = false;
        }
        Ok(())
    }
}

impl Drop for PresentImage {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_framebuffer(self.framebuffer, None);
            self.device.destroy_image_view(self.view, None);
            self.device.destroy_semaphore(self.ready, None);
            self.device.destroy_fence(self.present_fence, None);
        }
    }
}

struct Attachment {
    device: ash::Device,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

impl Attachment {
    fn new(
        context: &DeviceContext,
        extent: vk::Extent2D,
        samples: vk::SampleCountFlags,
        color: Option<vk::Format>,
    ) -> Result<Self> {
        let device = &context.device;
        let mut depth = Self {
            device: device.clone(),
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
        };
        let format = color.unwrap_or(context.depth_format);
        let image_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(samples)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(if color.is_some() {
                vk::ImageUsageFlags::COLOR_ATTACHMENT
            } else {
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
            })
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        depth.image = unsafe { device.create_image(&image_info, None) }
            .context("create Vulkan attachment image")?;
        let requirements = unsafe { device.get_image_memory_requirements(depth.image) };
        let (index, _) = context.memory_type(
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::empty(),
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let allocation = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(index);
        depth.memory = unsafe { device.allocate_memory(&allocation, None) }
            .context("allocate Vulkan attachment memory")?;
        unsafe { device.bind_image_memory(depth.image, depth.memory, 0) }
            .context("bind Vulkan attachment memory")?;
        let mut aspect = if color.is_some() {
            vk::ImageAspectFlags::COLOR
        } else {
            vk::ImageAspectFlags::DEPTH
        };
        if format == vk::Format::D24_UNORM_S8_UINT {
            aspect |= vk::ImageAspectFlags::STENCIL;
        }
        depth.view = image_view(device, depth.image, format, aspect)?;
        Ok(depth)
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_image_view(self.view, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

fn image_view(
    device: &ash::Device,
    image: vk::Image,
    format: vk::Format,
    aspect: vk::ImageAspectFlags,
) -> Result<vk::ImageView> {
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(aspect)
        .level_count(1)
        .layer_count(1);
    let info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .subresource_range(range);
    unsafe { device.create_image_view(&info, None) }.context("create Vulkan image view")
}
