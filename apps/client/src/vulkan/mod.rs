mod context;
mod frame;
mod pipeline;
mod swapchain;

use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ash::vk;
use glam::Mat4;
use winit::{dpi::PhysicalSize, window::Window};

use self::{
    context::{DeviceContext, InstanceContext},
    frame::Frame,
    swapchain::Swapchain,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
    pub surface: u32,
}

#[derive(Default)]
pub struct UploadProfile {
    pub bytes: usize,
    pub ms: f64,
    pub vertex_buffer_allocated: bool,
    pub gpu_ms_previous: Option<f64>,
}

pub struct Renderer {
    swapchain: Option<Swapchain>,
    frame: Frame,
    device: DeviceContext,
    instance: InstanceContext,
    needs_rebuild: bool,
    frame_aborted: bool,
}

impl Renderer {
    pub fn new(window: &Window, validation: bool, profile: bool) -> Result<Self> {
        let instance = InstanceContext::new(window, validation)?;
        let device = DeviceContext::new(&instance)?;
        let frame = Frame::new(&device, profile)?;
        let mut renderer = Self {
            swapchain: None,
            frame,
            device,
            instance,
            needs_rebuild: true,
            frame_aborted: false,
        };
        let size = window.inner_size();
        if size.width != 0 && size.height != 0 {
            renderer.rebuild(size)?;
        }
        Ok(renderer)
    }

    pub fn upload_profile(&self) -> &UploadProfile {
        &self.frame.profile
    }

    pub fn draw(
        &mut self,
        window: &Window,
        world: (&Rc<[Vertex]>, &[Vertex]),
        viewmodel: &[Vertex],
        hud: &[Vertex],
        view_projection: Mat4,
        viewmodel_projection: Mat4,
    ) -> Result<bool> {
        ensure!(
            !self.frame_aborted,
            "Vulkan renderer cannot continue after an interrupted frame"
        );
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.needs_rebuild = true;
            return Ok(false);
        }
        if self.needs_rebuild
            || self
                .swapchain
                .as_ref()
                .is_none_or(|swapchain| swapchain.window_size != size)
        {
            self.rebuild(size)?;
        }
        let Some(swapchain) = self.swapchain.as_mut() else {
            return Ok(false);
        };
        let counts = self.frame.prepare(&self.device, world, viewmodel, hud)?;
        let (index, suboptimal) = match self.frame.acquire(&swapchain.targets) {
            Ok(acquired) => acquired,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.needs_rebuild = true;
                return Ok(false);
            }
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => return Ok(false),
            Err(error) => return Err(error).context("acquire Vulkan swapchain image"),
        };

        self.frame_aborted = true;
        self.frame.wait_for_acquire()?;
        let framebuffer = swapchain.targets.images[index as usize].framebuffer;
        self.frame.record(
            swapchain,
            framebuffer,
            counts,
            view_projection,
            viewmodel_projection,
        )?;

        let targets = &mut swapchain.targets;
        let image = &mut targets.images[index as usize];
        image.prepare_presentation()?;
        self.frame.submit(self.device.graphics_queue, image.ready)?;
        window.pre_present_notify();
        match targets.present(self.device.present_queue, index) {
            Ok(present_suboptimal) => {
                self.frame_aborted = false;
                self.needs_rebuild = suboptimal || present_suboptimal;
                Ok(true)
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.frame_aborted = false;
                self.needs_rebuild = true;
                Ok(false)
            }
            Err(error) => Err(error).context("present Vulkan swapchain image"),
        }
    }

    fn rebuild(&mut self, size: PhysicalSize<u32>) -> Result<()> {
        self.needs_rebuild = true;
        if self.swapchain.is_some() {
            self.wait_idle()?;
            self.swapchain = None;
        }
        match Swapchain::new(&self.instance, &self.device, size) {
            Ok(swapchain) => {
                self.needs_rebuild = swapchain.is_none();
                self.swapchain = swapchain;
                Ok(())
            }
            Err(error)
                if error.downcast_ref::<vk::Result>()
                    == Some(&vk::Result::ERROR_OUT_OF_DATE_KHR) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn wait_idle(&mut self) -> Result<()> {
        unsafe { self.device.device.device_wait_idle() }.context("wait for Vulkan device idle")?;
        self.frame.wait_for_acquire()?;
        if let Some(swapchain) = &mut self.swapchain {
            swapchain.targets.wait_for_presentation()?;
        }
        Ok(())
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if let Err(error) = self.wait_idle() {
            log::warn!("Vulkan shutdown: {error:#}");
        }
    }
}
