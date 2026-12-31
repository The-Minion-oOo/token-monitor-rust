//! A graphics context without a window, for pictures that nobody sees while they are made.

use eframe::glow;
use glutin::config::{Config, ConfigTemplateBuilder};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentContext, PossiblyCurrentContext,
};
use glutin::display::Display;
use glutin::prelude::*;
use raw_window_handle::RawWindowHandle;
use std::sync::Arc;

pub(super) struct Screen {
    pub gl: Arc<glow::Context>,
    _context: PossiblyCurrentContext,
    #[cfg(windows)]
    _surface: glutin::surface::Surface<glutin::surface::WindowSurface>,
    #[cfg(windows)]
    _window: hidden::Window,
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// A context for full OpenGL, or for the smaller one where there is no other.
fn context(
    display: &Display,
    template: ConfigTemplateBuilder,
    window: Option<RawWindowHandle>,
) -> Result<NotCurrentContext, String> {
    // SAFETY: The window, where one is needed, outlives the context.
    unsafe {
        let mut configs = display.find_configs(template.build()).map_err(text)?;
        let config: Config = configs.next().ok_or("No fitting pixel format")?;
        let full = ContextAttributesBuilder::new().build(window);
        let small = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(None))
            .build(window);
        display
            .create_context(&config, &full)
            .or_else(|_| display.create_context(&config, &small))
            .map_err(text)
    }
}

fn functions(display: &Display) -> Arc<glow::Context> {
    // SAFETY: The context these functions belong to is current.
    let gl =
        unsafe { glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name)) };
    Arc::new(gl)
}

#[cfg(windows)]
mod hidden {
    use raw_window_handle::{RawWindowHandle, Win32WindowHandle};
    use std::num::NonZeroIsize;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE,
    };
    use windows_sys::core::w;

    /// OpenGL needs a window on Windows. This one gets no messages and is never seen.
    pub(super) struct Window(HWND);

    impl Window {
        pub(super) fn new() -> Result<(Self, RawWindowHandle), String> {
            // SAFETY: The class is one of Windows' own.
            let (window, module) = unsafe {
                let module = GetModuleHandleW(std::ptr::null());
                let window = CreateWindowExW(
                    0,
                    w!("STATIC"),
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    16,
                    16,
                    HWND_MESSAGE,
                    std::ptr::null_mut(),
                    module,
                    std::ptr::null(),
                );
                (window, module)
            };
            let handle = NonZeroIsize::new(window as isize)
                .ok_or_else(|| std::io::Error::last_os_error().to_string())?;
            let mut raw = Win32WindowHandle::new(handle);
            raw.hinstance = NonZeroIsize::new(module as isize);
            Ok((Self(window), RawWindowHandle::Win32(raw)))
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: It belongs to this thread and is destroyed once.
            unsafe { DestroyWindow(self.0) };
        }
    }
}

#[cfg(windows)]
impl Screen {
    pub(super) fn new() -> Result<Self, String> {
        use glutin::config::GetGlConfig;
        use glutin::display::DisplayApiPreference::Wgl;
        use raw_window_handle::{RawDisplayHandle, WindowsDisplayHandle};

        let (window, handle) = hidden::Window::new()?;
        let raw = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
        // SAFETY: The window outlives the display and the context.
        let display = unsafe { Display::new(raw, Wgl(Some(handle))) }.map_err(text)?;
        let template = ConfigTemplateBuilder::new().compatible_with_native_window(handle);
        let context = context(&display, template, Some(handle))?;
        let side = std::num::NonZeroU32::MIN;
        let about =
            glutin::surface::SurfaceAttributesBuilder::<glutin::surface::WindowSurface>::new()
                .build(handle, side, side);
        // SAFETY: As above.
        let surface = unsafe { display.create_window_surface(&context.config(), &about) };
        let surface = surface.map_err(text)?;
        let context = context.make_current(&surface).map_err(text)?;
        Ok(Self {
            gl: functions(&display),
            _context: context,
            _surface: surface,
            _window: window,
        })
    }
}

#[cfg(target_os = "macos")]
impl Screen {
    pub(super) fn new() -> Result<Self, String> {
        use glutin::display::DisplayApiPreference::Cgl;
        use raw_window_handle::{AppKitDisplayHandle, RawDisplayHandle};

        let raw = RawDisplayHandle::AppKit(AppKitDisplayHandle::new());
        // SAFETY: There is no window that could go away.
        let display = unsafe { Display::new(raw, Cgl) }.map_err(text)?;
        let context = context(&display, ConfigTemplateBuilder::new(), None)?;
        let NotCurrentContext::Cgl(context) = context;
        let context = context.make_current_surfaceless().map_err(text)?;
        Ok(Self {
            gl: functions(&display),
            _context: PossiblyCurrentContext::Cgl(context),
        })
    }
}

#[cfg(target_os = "linux")]
impl Screen {
    /// The first graphics card that can draw. The one in software comes last.
    pub(super) fn new() -> Result<Self, String> {
        use glutin::api::egl::{device::Device, display::Display as Egl};
        use glutin::config::ConfigSurfaceTypes;

        let mut last = "No graphics card".to_owned();
        for device in Device::query_devices().map_err(text)? {
            let made = (|| {
                // SAFETY: No display of a desktop is involved.
                let display = unsafe { Egl::with_device(&device, None) }.map_err(text)?;
                let display = Display::Egl(display);
                let template =
                    ConfigTemplateBuilder::new().with_surface_type(ConfigSurfaceTypes::empty());
                let NotCurrentContext::Egl(context) = context(&display, template, None)? else {
                    return Err("Another kind of context".to_owned());
                };
                let context = context.make_current_surfaceless().map_err(text)?;
                Ok(Self {
                    gl: functions(&display),
                    _context: PossiblyCurrentContext::Egl(context),
                })
            })();
            match made {
                Ok(screen) => return Ok(screen),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}
