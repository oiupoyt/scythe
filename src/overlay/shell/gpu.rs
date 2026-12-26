//! One OpenGL ES context for as long as the overlay is loaded. Making it
//! takes longer than anything else, so it outlives the windows.

use khronos_egl as egl;
use std::ffi::c_void;
use std::sync::Arc;

type Egl = egl::DynamicInstance<egl::EGL1_5>;

/// Which window system the native handles belong to (EGL_KHR_platform_*).
#[derive(Debug, Clone, Copy)]
pub(super) enum Platform {
    Wayland = 0x31D8,
    #[allow(dead_code)] // For the X11 window, which is being written.
    X11 = 0x31D5,
}

pub(super) struct Gpu {
    egl: Egl,
    display: egl::Display,
    config: egl::Config,
    context: egl::Context,
    gl: Arc<glow::Context>,
}

impl Gpu {
    /// # Safety
    /// `native_display` must be a live display of `platform` that outlives
    /// the returned value.
    pub(super) unsafe fn new(platform: Platform, native_display: *mut c_void) -> Result<Self, String> {
        unsafe { Self::preferring(platform, native_display, None) }
    }

    /// Like `new`, taking the first pixel format whose native visual is
    /// `preferred`, if there is one. On X11, drivers list formats with alpha
    /// for visuals without it, and only a 32 bit visual shows the alpha.
    ///
    /// # Safety
    /// As for `new`.
    pub(super) unsafe fn preferring(
        platform: Platform,
        native_display: *mut c_void,
        preferred: Option<&dyn Fn(egl::Int) -> bool>,
    ) -> Result<Self, String> {
        let what = |what: &'static str| move |e: egl::Error| format!("{}: {}", what, e);
        let egl = unsafe { Egl::load_required() }.map_err(|e| format!("no EGL 1.5: {}", e))?;
        let display = unsafe { egl.get_platform_display(platform as egl::Enum, native_display, &[egl::ATTRIB_NONE]) }
            .map_err(what("no display for drawing"))?;
        egl.initialize(display).map_err(what("EGL did not start"))?;
        egl.bind_api(egl::OPENGL_ES_API).map_err(what("no OpenGL ES"))?;
        let config = [
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES3_BIT,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::ALPHA_SIZE,
            8,
            egl::NONE,
        ];
        let mut configs = Vec::with_capacity(64);
        egl.choose_config(display, &config, &mut configs).map_err(what("no pixel format"))?;
        let visual = |config: &egl::Config| egl.get_config_attrib(display, *config, egl::NATIVE_VISUAL_ID).unwrap_or(0);
        let config = preferred
            .and_then(|preferred| configs.iter().find(|config| preferred(visual(config))))
            .or(configs.first())
            .copied()
            .ok_or("the GPU driver has no transparent windows")?;
        let context = egl
            .create_context(display, config, None, &[egl::CONTEXT_MAJOR_VERSION, 3, egl::NONE])
            .map_err(what("no OpenGL ES 3"))?;
        egl.make_current(display, None, None, Some(context)).map_err(what("cannot draw without a window"))?;
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                egl.get_proc_address(name).map_or(std::ptr::null(), |function| function as *const c_void)
            })
        };
        Ok(Self { egl, display, config, context, gl: Arc::new(gl) })
    }

    pub(super) fn gl(&self) -> &Arc<glow::Context> {
        &self.gl
    }

    /// The native visual windows have to be made with, 0 if it has none.
    pub(super) fn visual(&self) -> egl::Int {
        self.egl.get_config_attrib(self.display, self.config, egl::NATIVE_VISUAL_ID).unwrap_or(0)
    }

    /// Starts drawing to a native window.
    ///
    /// # Safety
    /// `window` must be a live window of the display given to `new`, and has
    /// to outlive the returned target.
    pub(super) unsafe fn target(self: &std::rc::Rc<Self>, window: *mut c_void) -> Result<Target, String> {
        let surface = unsafe { self.egl.create_platform_window_surface(self.display, self.config, window, &[egl::ATTRIB_NONE]) }
            .map_err(|e| format!("cannot draw to the window: {}", e))?;
        let target = Target { gpu: self.clone(), surface };
        target.make_current()?;
        // Frames are paced by the compositor. Waiting here as well would
        // block for as long as the window is not visible.
        let _ = self.egl.swap_interval(self.display, 0);
        Ok(target)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_context(self.display, self.context);
        let _ = self.egl.terminate(self.display);
    }
}

/// A window that can be drawn to.
pub(super) struct Target {
    gpu: std::rc::Rc<Gpu>,
    surface: egl::Surface,
}

impl Target {
    pub(super) fn make_current(&self) -> Result<(), String> {
        self.gpu
            .egl
            .make_current(self.gpu.display, Some(self.surface), Some(self.surface), Some(self.gpu.context))
            .map_err(|e| format!("cannot draw to the window: {}", e))
    }

    pub(super) fn present(&self) -> Result<(), String> {
        self.gpu.egl.swap_buffers(self.gpu.display, self.surface).map_err(|e| format!("cannot show the frame: {}", e))
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        // The context stays usable without a window.
        let _ = self.gpu.egl.make_current(self.gpu.display, None, None, Some(self.gpu.context));
        let _ = self.gpu.egl.destroy_surface(self.gpu.display, self.surface);
    }
}
