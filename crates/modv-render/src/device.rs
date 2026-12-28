//! wgpu instance/device/queue creation.
//!
//! [`Engine`] owns the instance's only device and queue. A single device is
//! shared by every surface/output window of the process.

use std::fmt;

/// Configuration for [`Engine::new`].
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Force the fallback (software) adapter instead of the default
    /// high-performance hardware adapter. Useful for CI and headless sandboxes.
    pub force_fallback_adapter: bool,
}

impl Default for EngineConfig {
    /// Defaults to the high-performance hardware adapter.
    fn default() -> Self {
        Self {
            force_fallback_adapter: false,
        }
    }
}

/// Errors produced by engine setup and headless read-back.
///
/// Implemented manually (no `thiserror`) to keep `modv-render` dependency-light.
#[derive(Debug)]
pub enum EngineError {
    /// No adapter matching the request was found.
    NoAdapter,
    /// Requesting the device failed.
    RequestDevice(String),
    /// The surface reported no supported texture formats.
    NoSurfaceFormats,
    /// Creating the surface failed.
    CreateSurface(String),
    /// Mapping a read-back buffer failed.
    Map(String),
    /// Polling the device failed.
    Poll(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter => write!(f, "no compatible GPU adapter found"),
            Self::RequestDevice(message) => write!(f, "failed to request device: {message}"),
            Self::NoSurfaceFormats => {
                write!(f, "surface reports no supported texture formats")
            }
            Self::CreateSurface(message) => write!(f, "failed to create surface: {message}"),
            Self::Map(message) => write!(f, "failed to map read-back buffer: {message}"),
            Self::Poll(message) => write!(f, "failed to poll device: {message}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// Minimal `std`-only `block_on` for wgpu's setup futures.
///
/// On the native (`wgpu-core`) backends, `request_adapter` and
/// `request_device` resolve synchronously when first polled, so a simple
/// poll loop suffices. The no-op waker never needs to be woken on that
/// path; a pending future would be re-polled after a yield.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll};

    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

/// Clamp unsupported default requests to the adapter when requested.
/// Better adapter limits never raise the request above wgpu's defaults.
fn required_limits(adapter_limits: &wgpu::Limits, clamp_to_adapter: bool) -> wgpu::Limits {
    let defaults = wgpu::Limits::default();
    if clamp_to_adapter {
        defaults.or_worse_values_from(adapter_limits)
    } else {
        defaults
    }
}

/// wgpu device/queue plus the adapter they were created from.
pub struct Engine {
    /// The wgpu device owned by this engine.
    pub device: wgpu::Device,
    /// The wgpu queue owned by this engine.
    pub queue: wgpu::Queue,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    adapter_info: wgpu::AdapterInfo,
}

impl Engine {
    /// Create the instance, request an adapter and then a device.
    ///
    /// Adapter selection uses [`wgpu::PowerPreference::HighPerformance`] unless
    /// `config.force_fallback_adapter` is set. Compatible surfaces are not
    /// required, so this may be called before any window exists.
    pub fn new(config: &EngineConfig) -> Result<Self, EngineError> {
        let instance = wgpu::Instance::default();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: config.force_fallback_adapter,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|_| EngineError::NoAdapter)?;
        let adapter_info = adapter.get_info();
        let required_limits = required_limits(&adapter.limits(), cfg!(target_arch = "aarch64"));
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("modv-engine"),
            required_features: wgpu::Features::empty(),
            required_limits,
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| EngineError::RequestDevice(e.to_string()))?;
        Ok(Self {
            device,
            queue,
            instance,
            adapter,
            adapter_info,
        })
    }

    /// Information about the adapter the device was requested from.
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    /// The wgpu instance this engine was created from.
    pub(crate) fn instance(&self) -> &wgpu::Instance {
        &self.instance
    }

    /// The adapter the device was requested from.
    pub(crate) fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }
}

#[cfg(test)]
mod tests {
    use super::required_limits;

    #[test]
    fn arm64_clamps_unsupported_device_limits_to_the_adapter() {
        let adapter_limits = wgpu::Limits {
            max_texture_dimension_2d: 4096,
            max_inter_stage_shader_variables: 15,
            min_uniform_buffer_offset_alignment: 512,
            ..wgpu::Limits::default()
        };

        let required = required_limits(&adapter_limits, true);

        assert_eq!(required.max_texture_dimension_2d, 4096);
        assert_eq!(required.max_inter_stage_shader_variables, 15);
        assert_eq!(required.min_uniform_buffer_offset_alignment, 512);
        assert!(required.check_limits(&adapter_limits));
    }

    #[test]
    fn arm64_does_not_raise_limits_above_the_defaults() {
        let adapter_limits = wgpu::Limits {
            max_texture_dimension_2d: 16384,
            max_inter_stage_shader_variables: 32,
            min_uniform_buffer_offset_alignment: 128,
            ..wgpu::Limits::default()
        };

        assert_eq!(
            required_limits(&adapter_limits, true),
            wgpu::Limits::default()
        );
    }

    #[test]
    fn non_arm64_keeps_the_existing_default_request() {
        let adapter_limits = wgpu::Limits {
            max_texture_dimension_2d: 4096,
            max_inter_stage_shader_variables: 15,
            ..wgpu::Limits::default()
        };

        assert_eq!(
            required_limits(&adapter_limits, false),
            wgpu::Limits::default()
        );
    }
}
