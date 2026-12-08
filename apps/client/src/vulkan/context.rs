use std::{ffi::CStr, os::raw::c_void};

use anyhow::{Context, Result, ensure};
use ash::{Entry, khr, vk};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::Window;

const VALIDATION_LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";
const PORTABILITY_SUBSET: &CStr = c"VK_KHR_portability_subset";

pub(super) struct InstanceContext {
    pub(super) instance: ash::Instance,
    pub(super) surface_api: khr::surface::Instance,
    pub(super) surface: vk::SurfaceKHR,
    surface_maintenance: bool,
    debug: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    entry: Entry,
}

impl InstanceContext {
    pub(super) fn new(window: &Window, validation: bool) -> Result<Self> {
        let display = window
            .display_handle()
            .context("get window display handle")?;
        let handle = window.window_handle().context("get native window handle")?;
        let entry = unsafe { Entry::load() }.context("load Vulkan loader")?;
        let api_version = unsafe { entry.try_enumerate_instance_version() }
            .context("query Vulkan loader version")?
            .unwrap_or(vk::API_VERSION_1_0);
        ensure!(api_version >= vk::API_VERSION_1_1, "Vulkan 1.1 is required");

        let available_extensions = unsafe { entry.enumerate_instance_extension_properties(None) }
            .context("enumerate Vulkan instance extensions")?;
        let mut extensions = ash_window::enumerate_required_extensions(display.as_raw())
            .context("get window surface extensions")?
            .to_vec();
        let mut flags = vk::InstanceCreateFlags::empty();
        if has_extension(&available_extensions, khr::portability_enumeration::NAME) {
            extensions.push(khr::portability_enumeration::NAME.as_ptr());
            flags |= vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR;
        }
        let surface_maintenance =
            has_extension(&available_extensions, khr::get_surface_capabilities2::NAME)
                && has_extension(&available_extensions, ash::ext::surface_maintenance1::NAME);
        if surface_maintenance {
            extensions.extend([
                khr::get_surface_capabilities2::NAME.as_ptr(),
                ash::ext::surface_maintenance1::NAME.as_ptr(),
            ]);
        }
        let debug_enabled =
            validation && has_extension(&available_extensions, ash::ext::debug_utils::NAME);
        if debug_enabled {
            extensions.push(ash::ext::debug_utils::NAME.as_ptr());
        }

        let mut layers = Vec::new();
        if validation {
            let available_layers = unsafe { entry.enumerate_instance_layer_properties() }
                .context("enumerate Vulkan validation layers")?;
            if available_layers.iter().any(|layer| {
                layer
                    .layer_name_as_c_str()
                    .is_ok_and(|name| name == VALIDATION_LAYER)
            }) {
                layers.push(VALIDATION_LAYER.as_ptr());
            } else {
                log::warn!(
                    "Vulkan validation requested, but VK_LAYER_KHRONOS_validation is unavailable"
                );
            }
        }

        let app_info = vk::ApplicationInfo::default()
            .application_name(c"RustStrike")
            .api_version(vk::API_VERSION_1_1);
        let mut debug_info = debug_create_info();
        let mut create_info = vk::InstanceCreateInfo::default()
            .application_info(&app_info)
            .enabled_extension_names(&extensions)
            .enabled_layer_names(&layers)
            .flags(flags);
        if debug_enabled {
            create_info = create_info.push_next(&mut debug_info);
        }
        let instance = unsafe { entry.create_instance(&create_info, None) }
            .context("create Vulkan instance")?;
        let mut context = Self {
            surface_api: khr::surface::Instance::new(&entry, &instance),
            instance,
            surface: vk::SurfaceKHR::null(),
            surface_maintenance,
            debug: None,
            entry,
        };
        if debug_enabled {
            let api = ash::ext::debug_utils::Instance::new(&context.entry, &context.instance);
            let messenger = unsafe { api.create_debug_utils_messenger(&debug_create_info(), None) }
                .context("create Vulkan debug messenger")?;
            context.debug = Some((api, messenger));
        }
        context.surface = unsafe {
            ash_window::create_surface(
                &context.entry,
                &context.instance,
                display.as_raw(),
                handle.as_raw(),
                None,
            )
        }
        .context("create Vulkan window surface")?;
        Ok(context)
    }

    pub(super) fn surface_format(
        &self,
        physical_device: vk::PhysicalDevice,
    ) -> Result<Option<vk::SurfaceFormatKHR>> {
        let mut formats = unsafe {
            self.surface_api
                .get_physical_device_surface_formats(physical_device, self.surface)
        }
        .context("enumerate Vulkan swapchain formats")?;
        if let [format] = formats.as_mut_slice() {
            if format.format == vk::Format::UNDEFINED {
                format.format = vk::Format::B8G8R8A8_SRGB;
            }
        }
        Ok(formats
            .into_iter()
            .filter(|format| {
                unsafe {
                    self.instance
                        .get_physical_device_format_properties(physical_device, format.format)
                }
                .optimal_tiling_features
                .contains(
                    vk::FormatFeatureFlags::COLOR_ATTACHMENT
                        | vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND,
                )
            })
            .max_by_key(|format| {
                let nonlinear = format.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR;
                match format.format {
                    vk::Format::B8G8R8A8_SRGB if nonlinear => 4,
                    vk::Format::R8G8B8A8_SRGB if nonlinear => 3,
                    vk::Format::B8G8R8A8_UNORM if nonlinear => 2,
                    vk::Format::R8G8B8A8_UNORM if nonlinear => 1,
                    _ => 0,
                }
            }))
    }
}

impl Drop for InstanceContext {
    fn drop(&mut self) {
        unsafe {
            self.surface_api.destroy_surface(self.surface, None);
            if let Some((api, messenger)) = &self.debug {
                api.destroy_debug_utils_messenger(*messenger, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

fn debug_create_info() -> vk::DebugUtilsMessengerCreateInfoEXT<'static> {
    vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(
            vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
        )
        .message_type(
            vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
        )
        .pfn_user_callback(Some(debug_callback))
}

unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _message_type: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user_data: *mut c_void,
) -> vk::Bool32 {
    let _ = std::panic::catch_unwind(|| {
        let Some(data) = (unsafe { data.as_ref() }) else {
            return;
        };
        if data.p_message.is_null() {
            return;
        }
        let message = unsafe { CStr::from_ptr(data.p_message) }.to_string_lossy();
        if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            log::error!(target: "ruststrike::vulkan", "{message}");
        } else {
            log::warn!(target: "ruststrike::vulkan", "{message}");
        }
    });
    vk::FALSE
}

pub(super) struct DeviceContext {
    pub(super) device: ash::Device,
    pub(super) physical_device: vk::PhysicalDevice,
    pub(super) graphics_family: u32,
    pub(super) present_family: u32,
    pub(super) graphics_queue: vk::Queue,
    pub(super) present_queue: vk::Queue,
    pub(super) depth_format: vk::Format,
    pub(super) memory_properties: vk::PhysicalDeviceMemoryProperties,
    pub(super) present_fences: bool,
    pub(super) timestamp_bits: u32,
    pub(super) timestamp_period: f32,
}

impl DeviceContext {
    pub(super) fn new(context: &InstanceContext) -> Result<Self> {
        let selected = select_device(context)?;
        let instance = &context.instance;
        let mut families = vec![selected.graphics_family];
        if selected.present_family != selected.graphics_family {
            families.push(selected.present_family);
        }
        let queues: Vec<_> = families
            .into_iter()
            .map(|family| {
                vk::DeviceQueueCreateInfo::default()
                    .queue_family_index(family)
                    .queue_priorities(&[1.0])
            })
            .collect();

        let mut extensions = vec![khr::swapchain::NAME.as_ptr()];
        if selected.portability_subset {
            extensions.push(PORTABILITY_SUBSET.as_ptr());
        }
        if selected.present_fences {
            extensions.push(ash::ext::swapchain_maintenance1::NAME.as_ptr());
        }
        let mut maintenance = vk::PhysicalDeviceSwapchainMaintenance1FeaturesEXT::default()
            .swapchain_maintenance1(true);
        let mut info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(&extensions);
        if selected.present_fences {
            info = info.push_next(&mut maintenance);
        }
        let device = unsafe { instance.create_device(selected.physical_device, &info, None) }
            .context("create Vulkan device")?;
        let device_context = Self {
            physical_device: selected.physical_device,
            graphics_family: selected.graphics_family,
            present_family: selected.present_family,
            graphics_queue: unsafe { device.get_device_queue(selected.graphics_family, 0) },
            present_queue: unsafe { device.get_device_queue(selected.present_family, 0) },
            depth_format: selected.depth_format,
            memory_properties: unsafe {
                instance.get_physical_device_memory_properties(selected.physical_device)
            },
            present_fences: selected.present_fences,
            timestamp_bits: unsafe {
                instance.get_physical_device_queue_family_properties(selected.physical_device)
            }[selected.graphics_family as usize]
                .timestamp_valid_bits,
            timestamp_period: selected.properties.limits.timestamp_period,
            device,
        };
        let name = selected
            .properties
            .device_name_as_c_str()
            .unwrap_or(c"unknown");
        log::info!(
            "Vulkan device {} ({:?})",
            name.to_string_lossy(),
            selected.properties.device_type
        );
        log::debug!(
            "Vulkan presentation fences enabled: {}",
            selected.present_fences
        );
        Ok(device_context)
    }

    pub(super) fn memory_type(
        &self,
        bits: u32,
        required: vk::MemoryPropertyFlags,
        preferred: vk::MemoryPropertyFlags,
    ) -> Result<(u32, vk::MemoryPropertyFlags)> {
        let properties = &self.memory_properties;
        let types = properties.memory_types[..properties.memory_type_count as usize]
            .iter()
            .enumerate()
            .filter(|(index, info)| {
                bits & (1 << index) != 0 && info.property_flags.contains(required)
            });
        types
            .max_by_key(|(_, info)| info.property_flags.contains(preferred))
            .map(|(index, info)| (index as u32, info.property_flags))
            .with_context(|| format!("no Vulkan memory type satisfies {required:?}"))
    }
}

impl Drop for DeviceContext {
    fn drop(&mut self) {
        unsafe { self.device.destroy_device(None) };
    }
}

struct DeviceCandidate {
    physical_device: vk::PhysicalDevice,
    properties: vk::PhysicalDeviceProperties,
    graphics_family: u32,
    present_family: u32,
    depth_format: vk::Format,
    portability_subset: bool,
    present_fences: bool,
}

fn select_device(context: &InstanceContext) -> Result<DeviceCandidate> {
    let instance = &context.instance;
    let devices =
        unsafe { instance.enumerate_physical_devices() }.context("enumerate Vulkan devices")?;
    let mut candidates = Vec::new();
    for physical_device in devices {
        let properties = unsafe { instance.get_physical_device_properties(physical_device) };
        if properties.api_version < vk::API_VERSION_1_1 {
            continue;
        }
        let extensions = unsafe { instance.enumerate_device_extension_properties(physical_device) }
            .context("enumerate Vulkan device extensions")?;
        if !has_extension(&extensions, khr::swapchain::NAME) {
            continue;
        }
        let Some((graphics_family, present_family)) = queue_families(context, physical_device)?
        else {
            continue;
        };
        let Some(depth_format) = [
            vk::Format::D32_SFLOAT,
            vk::Format::D16_UNORM,
            vk::Format::D24_UNORM_S8_UINT,
        ]
        .into_iter()
        .find(|&format| {
            unsafe { instance.get_physical_device_format_properties(physical_device, format) }
                .optimal_tiling_features
                .contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT)
        }) else {
            continue;
        };
        let surface_api = &context.surface_api;
        let capabilities = unsafe {
            surface_api.get_physical_device_surface_capabilities(physical_device, context.surface)
        }
        .context("query Vulkan surface capabilities")?;
        if context.surface_format(physical_device)?.is_none()
            || !capabilities
                .supported_usage_flags
                .contains(vk::ImageUsageFlags::COLOR_ATTACHMENT)
        {
            continue;
        }
        let mut maintenance = vk::PhysicalDeviceSwapchainMaintenance1FeaturesEXT::default();
        if context.surface_maintenance
            && has_extension(&extensions, ash::ext::swapchain_maintenance1::NAME)
        {
            let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut maintenance);
            unsafe { instance.get_physical_device_features2(physical_device, &mut features) };
        }
        candidates.push(DeviceCandidate {
            physical_device,
            properties,
            graphics_family,
            present_family,
            depth_format,
            portability_subset: has_extension(&extensions, PORTABILITY_SUBSET),
            present_fences: maintenance.swapchain_maintenance1 == vk::TRUE,
        });
    }
    candidates
        .into_iter()
        .max_by_key(|candidate| match candidate.properties.device_type {
            vk::PhysicalDeviceType::DISCRETE_GPU => 4,
            vk::PhysicalDeviceType::INTEGRATED_GPU => 3,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
            vk::PhysicalDeviceType::CPU => 1,
            _ => 0,
        })
        .context("no Vulkan 1.1 device supports graphics, depth, and presentation to this window")
}

fn queue_families(
    context: &InstanceContext,
    physical_device: vk::PhysicalDevice,
) -> Result<Option<(u32, u32)>> {
    let families = unsafe {
        context
            .instance
            .get_physical_device_queue_family_properties(physical_device)
    };
    let mut graphics = None;
    let mut present = None;
    for (index, family) in families
        .iter()
        .enumerate()
        .filter(|(_, family)| family.queue_count != 0)
    {
        let index = index as u32;
        let has_graphics = family.queue_flags.contains(vk::QueueFlags::GRAPHICS);
        let has_present = unsafe {
            context.surface_api.get_physical_device_surface_support(
                physical_device,
                index,
                context.surface,
            )
        }
        .context("query Vulkan queue presentation support")?;
        if has_graphics && has_present {
            return Ok(Some((index, index)));
        }
        if has_graphics {
            graphics.get_or_insert(index);
        }
        if has_present {
            present.get_or_insert(index);
        }
    }
    Ok(graphics.zip(present))
}

fn has_extension(available: &[vk::ExtensionProperties], name: &CStr) -> bool {
    available.iter().any(|extension| {
        extension
            .extension_name_as_c_str()
            .is_ok_and(|extension| extension == name)
    })
}
