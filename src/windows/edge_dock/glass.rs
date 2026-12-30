//! The blurred glass behind the dock. Windows blurs nothing behind a window that brings its own
//! picture, so the glass is a window of its own just below the dock, cut to the same outline.

use crate::windows::surface::Rect;
use std::ffi::c_void;
use std::sync::OnceLock;
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionPath, Compositor, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_WINDING,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory, ID2D1Geometry,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, RegisterClassW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WM_NCHITTEST, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, Interface, Ref, Result, implement, w};
use windows_numerics::Vector2;

/// The points around one part of the dock.
pub(super) type Outline = Vec<[f32; 2]>;

pub(super) struct Glass {
    window: HWND,
    compositor: Compositor,
    visual: SpriteVisual,
    factory: ID2D1Factory,
    outlines: Vec<Outline>,
    size: [i32; 2],
    // Both have to live as long as the window shows something.
    _target: DesktopWindowTarget,
    _queue: Option<DispatcherQueueController>,
}

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct Shape(ID2D1Geometry);

impl IGeometrySource2D_Impl for Shape_Impl {}

impl IGeometrySource2DInterop_Impl for Shape_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }

    fn TryGetGeometryUsingFactory(&self, _: Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    if message == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(window, message, wide, long) }
}

fn point([x, y]: [f32; 2]) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl Glass {
    /// `None` where Windows has no such glass, which is before Windows 11.
    pub(super) fn open() -> Option<Self> {
        Self::create().ok()
    }

    fn create() -> Result<Self> {
        static REGISTERED: OnceLock<u16> = OnceLock::new();
        let class = w!("TokenMonitorRustDockGlass");
        unsafe {
            let instance = GetModuleHandleW(None)?;
            REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance.into(),
                    lpszClassName: class,
                    ..Default::default()
                })
            });
            // A thread that has a queue already refuses a second one.
            let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            })
            .ok();
            let compositor = Compositor::new()?;
            let factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let window = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT,
                class,
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            let made = Self::fill(&compositor, window);
            let (target, visual) = made.inspect_err(|_| _ = DestroyWindow(window))?;
            Ok(Self {
                window,
                visual,
                factory,
                compositor,
                outlines: Vec::new(),
                size: [0; 2],
                _target: target,
                _queue: queue,
            })
        }
    }

    fn fill(compositor: &Compositor, window: HWND) -> Result<(DesktopWindowTarget, SpriteVisual)> {
        unsafe {
            let on = BOOL::from(true);
            let size = size_of::<BOOL>() as u32;
            let on = std::ptr::from_ref(&on).cast();
            DwmSetWindowAttribute(window, DWMWA_USE_HOSTBACKDROPBRUSH, on, size)?;
            let interop: ICompositorDesktopInterop = compositor.cast()?;
            let target = interop.CreateDesktopWindowTarget(window, false)?;
            let visual = compositor.CreateSpriteVisual()?;
            visual.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
            target.SetRoot(&visual)?;
            Ok((target, visual))
        }
    }

    /// Shows the glass just below the dock, with the same outline.
    pub(super) fn place(&mut self, dock: *mut c_void, at: Rect, outlines: Vec<Outline>) -> bool {
        self.cut(at, outlines).is_ok()
            && unsafe {
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                SetWindowPos(
                    self.window,
                    Some(HWND(dock)),
                    at.x,
                    at.y,
                    at.width,
                    at.height,
                    flags,
                )
            }
            .is_ok()
    }

    fn cut(&mut self, at: Rect, outlines: Vec<Outline>) -> Result<()> {
        let size = [at.width, at.height];
        if size != self.size {
            self.visual.SetSize(point(size.map(|side| side as f32)))?;
            self.size = size;
        }
        if outlines == self.outlines {
            return Ok(());
        }
        unsafe {
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            for outline in &outlines {
                let points: Vec<_> = outline.iter().copied().map(point).collect();
                let Some((first, rest)) = points.split_first() else {
                    continue;
                };
                sink.BeginFigure(*first, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(rest);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close()?;
            let shape: IGeometrySource2D = Shape(path.cast()?).into();
            let geometry = self.compositor.CreatePathGeometry()?;
            geometry.SetPath(&CompositionPath::Create(&shape)?)?;
            let clip = self.compositor.CreateGeometricClipWithGeometry(&geometry)?;
            self.visual.SetClip(&clip)?;
        }
        self.outlines = outlines;
        Ok(())
    }

    pub(super) fn hide(&self) {
        unsafe { _ = ShowWindow(self.window, SW_HIDE) };
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        unsafe { _ = DestroyWindow(self.window) };
    }
}
