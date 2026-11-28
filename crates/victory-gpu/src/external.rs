//! Host work that a host library records into a title's command list in
//! place of a console one (the host's FidelityFX upscaler, say): the host
//! device, a title texture's host copy in the state the library is told,
//! and the host list itself.

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};

use crate::object::This;

/// The separate graphics status view is opt-in and starts closed.
pub fn graphics_panel_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| crate::switch::on("VICTORY_GRAPHICS_PANEL"))
}

static GRAPHICS_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn toggle_graphics_panel() {
    toggle_graphics_flag(&GRAPHICS_SHOWN, graphics_panel_enabled());
}

fn toggle_graphics_flag(flag: &std::sync::atomic::AtomicBool, enabled: bool) {
    if enabled {
        flag.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub(crate) fn graphics_panel_shown() -> bool {
    graphics_panel_enabled() && GRAPHICS_SHOWN.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn test_toggle_graphics() {
    toggle_graphics_flag(&GRAPHICS_SHOWN, true);
}

/// Last successfully recorded host temporal dispatch, not a presentation size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpscaleObservation {
    pub context: usize,
    pub provider: String,
    pub render: [u32; 2],
    pub output: Option<[u32; 2]>,
}

static UPSCALE: std::sync::Mutex<Option<UpscaleObservation>> = std::sync::Mutex::new(None);

/// A newly selected context has not recorded a dispatch yet.
pub fn reset_upscale() {
    *UPSCALE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Called only after the host provider accepts the recording.
pub fn observe_upscale(context: usize, provider: &str, render: [u32; 2], output: Option<[u32; 2]>) {
    let mut last = UPSCALE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(last) = last.as_mut()
        && last.context == context && last.provider == provider
    {
        last.render = render;
        last.output = output;
        return;
    }
    *last = Some(UpscaleObservation { context, provider: provider.to_owned(), render, output });
}

/// Clear an observation only if it belongs to the context being destroyed.
pub fn forget_upscale(context: usize) {
    let mut last = UPSCALE.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_ref().is_some_and(|last| last.context == context) {
        *last = None;
    }
}

pub(crate) fn upscale_observation() -> Option<UpscaleObservation> {
    UPSCALE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The host D3D12 device, created on first use; `None` without a host GPU.
pub fn host_device() -> Option<ID3D12Device> {
    crate::host::host().map(|h| h.device.clone())
}

/// The active host list for one synchronous external recording call.
pub struct Recording<'a>(&'a crate::host::HostList);

impl Recording<'_> {
    /// Move a title texture to the state the provider will see. The list
    /// holds the backing resource through submission.
    pub fn texture(&self, resource: This, state: u32) -> Option<(ID3D12Resource, u32)> {
        let texture = crate::resource::host_resource(resource)?.clone();
        crate::list::ensure_state(self.0, resource, state);
        let state = crate::host::legal_state(&texture, state);
        Some((texture, state))
    }

    /// Prepare aliases, mip uploads and depth twins like a compute SRV.
    pub fn prepare_input(&self, resource: This) -> Option<()> {
        let texture = crate::resource::host_resource(resource)?;
        let aliased = crate::resource::alias_of(resource)
            .is_some_and(|source| crate::texture::alias(self.0, resource, source));
        if !aliased && crate::texture::title_written(texture) {
            crate::texture::upload_from(self.0, resource, 0);
        }
        self.0.twin_use(resource, false, false);
        Some(())
    }

    /// Access flushes any pending host barriers before the provider runs.
    pub fn commands(&self) -> &ID3D12GraphicsCommandList {
        &self.0.list
    }
}

/// The producer recorded its output on the host's command list.
pub fn output_written(resource: This) {
    crate::texture::host_written(resource);
}

/// Settle submitted title work before releasing a provider's private GPU resources.
pub fn finish_submitted() {
    crate::queue::before_sync();
    crate::host::settle_for_fence();
}

/// Runs `f` with the host list behind the title list `list` (open for
/// recording); `None` without one. What `f` binds (descriptor heaps, root
/// signatures, pipeline) is replaced before the list's next draw or
/// dispatch.
pub fn record<R>(list: This, f: impl FnOnce(&Recording<'_>) -> R) -> Option<R> {
    let list = crate::list::thin::for_external(list)?;
    let mut out = None;
    crate::list::with_state(list, |host, state| {
        out = Some(f(&Recording(host)));
        state.external_compute();
    });
    out
}

#[cfg(test)]
mod observation_tests {
    use super::*;

    #[test]
    fn graphics_visibility_is_separate_and_opt_in() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let graphics = AtomicBool::new(false);
        let f3 = AtomicBool::new(true);
        toggle_graphics_flag(&graphics, false);
        assert!(!graphics.load(Ordering::Relaxed));
        toggle_graphics_flag(&graphics, true);
        assert!(graphics.load(Ordering::Relaxed));
        assert!(f3.load(Ordering::Relaxed));
        toggle_graphics_flag(&graphics, true);
        assert!(!graphics.load(Ordering::Relaxed));
        assert!(f3.load(Ordering::Relaxed));
    }

    #[test]
    fn upscale_observation_tracks_success_and_context_lifetime() {
        reset_upscale();
        assert_eq!(upscale_observation(), None);
        observe_upscale(1, "FSR 3.1", [1280, 720], None);
        assert_eq!(upscale_observation().unwrap().output, None);
        observe_upscale(2, "FSR 4", [1920, 1080], Some([3840, 2160]));
        forget_upscale(1);
        let last = upscale_observation().unwrap();
        assert_eq!((last.provider.as_str(), last.render, last.output),
            ("FSR 4", [1920, 1080], Some([3840, 2160])));
        forget_upscale(2);
        assert_eq!(upscale_observation(), None);
        observe_upscale(1, "FSR 3.1", [1280, 720], None);
        reset_upscale();
        assert_eq!(upscale_observation(), None);
    }
}
