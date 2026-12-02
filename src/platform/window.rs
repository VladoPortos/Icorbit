//! Topmost, transparent host window rendered through DirectComposition with a flip-model
//! swapchain (premultiplied alpha). Frames are only presented when the app asks for one.

use std::ffi::c_void;

use anyhow::Context;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    ID2D1Bitmap1,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1, IDXGIFactory2,
    IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, LoadCursorW, LoadIconW,
    RegisterClassExW, SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetWindowPos, WNDCLASSEXW, WNDPROC, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_POPUP,
    WS_SYSMENU,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::platform::gfx::{Color, Gfx};

pub const SETTINGS_CLASS: PCWSTR = w!("OrbitSettings");

/// HRESULTs meaning the graphics device is gone and everything must be recreated.
pub fn is_device_loss(hr: i32) -> bool {
    const D2DERR_RECREATE_TARGET: u32 = 0x8899_000C;
    const DXGI_ERROR_DEVICE_REMOVED: u32 = 0x887A_0005;
    const DXGI_ERROR_DEVICE_HUNG: u32 = 0x887A_0006;
    const DXGI_ERROR_DEVICE_RESET: u32 = 0x887A_0007;
    matches!(
        hr as u32,
        D2DERR_RECREATE_TARGET
            | DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DEVICE_RESET
    )
}

/// True when a failed graphics call (`hr`, if it carried one) means the device must be
/// recreated. Once the device is removed, objects that depended on it fail with unrelated codes
/// (a swapchain whose resize failed answers DXGI_ERROR_INVALID_CALL), so the device's own
/// removed state decides as well.
pub fn is_gfx_loss(hr: Option<i32>, device_removed: bool) -> bool {
    device_removed || hr.is_some_and(is_device_loss)
}

pub struct HostWindow {
    pub hwnd: HWND,
    swapchain: IDXGISwapChain1,
    target: Option<ID2D1Bitmap1>,
    dcomp: IDCompositionDevice,
    _ctarget: Option<IDCompositionTarget>,
    _visual: IDCompositionVisual,
    size: (u32, u32),
    pub rect: RECT,
    /// On top of other windows (while the launcher is in use) instead of at desktop level.
    raised: bool,
}

fn make_swapchain(gfx: &Gfx, w: u32, h: u32) -> anyhow::Result<IDXGISwapChain1> {
    // SAFETY: DXGI factory lookup from our device and swapchain creation with a valid desc.
    unsafe {
        let adapter = gfx.dxgi.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w.max(1),
            Height: h.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        Ok(factory.CreateSwapChainForComposition(&gfx.d3d, &desc, None)?)
    }
}

impl HostWindow {
    /// Creates the (hidden) host window. `user` is passed as the creation parameter.
    pub fn create(
        gfx: &Gfx,
        class: &HSTRING,
        wndproc: WNDPROC,
        user: *const c_void,
    ) -> anyhow::Result<HostWindow> {
        // SAFETY: window class registration and creation with valid parameters; DComp objects are
        // reference counted and kept alive by the returned struct.
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: wndproc,
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                // Not topmost: at rest the node lives at desktop level, under every window.
                WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                class,
                w!("Orbit"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst.into()),
                Some(user),
            )
            .context("CreateWindowExW")?;
            // One frame of latency keeps Present(1) paced to the display's refresh.
            if let Ok(d1) = gfx.dxgi.cast::<IDXGIDevice1>() {
                let _ = d1.SetMaximumFrameLatency(1);
            }
            let swapchain = make_swapchain(gfx, 1, 1)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&gfx.dxgi)?;
            let ctarget = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            ctarget.SetRoot(&visual)?;
            dcomp.Commit()?;
            Ok(HostWindow {
                hwnd,
                swapchain,
                target: None,
                dcomp,
                _ctarget: Some(ctarget),
                _visual: visual,
                size: (1, 1),
                rect: RECT::default(),
                raised: false,
            })
        }
    }

    /// Creates the settings window: a normal captioned window (dark title bar) whose client area
    /// is rendered by the same composition swapchain. `client` and `center` are pixels.
    pub fn create_settings(
        gfx: &Gfx,
        wndproc: WNDPROC,
        client: (i32, i32),
        center: (i32, i32),
        dpi: u32,
    ) -> anyhow::Result<HostWindow> {
        // SAFETY: as in `create`; DWM attributes are best-effort cosmetics.
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: wndproc,
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default(),
                lpszClassName: SETTINGS_CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW;
            let mut r = RECT {
                left: 0,
                top: 0,
                right: client.0,
                bottom: client.1,
            };
            let _ = AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let hwnd = CreateWindowExW(
                ex,
                SETTINGS_CLASS,
                w!("Orbit settings"),
                style,
                center.0 - w / 2,
                center.1 - h / 2,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .context("CreateWindowExW (settings)")?;
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as *const c_void,
                4,
            );
            let caption: u32 = 0x0019_1612; // COLORREF 0x00BBGGRR → #121619
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &caption as *const _ as *const c_void,
                4,
            );
            let swapchain = make_swapchain(gfx, client.0 as u32, client.1 as u32)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&gfx.dxgi)?;
            let ctarget = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            ctarget.SetRoot(&visual)?;
            dcomp.Commit()?;
            Ok(HostWindow {
                hwnd,
                swapchain,
                target: None,
                dcomp,
                _ctarget: Some(ctarget),
                _visual: visual,
                size: (client.0 as u32, client.1 as u32),
                rect: RECT::default(),
                raised: false,
            })
        }
    }

    /// Recreates the swapchain and composition objects on a new graphics device for the same
    /// window (after device loss). Everything registered on the HWND stays valid.
    pub fn rebuild(&mut self, gfx: &Gfx) -> anyhow::Result<()> {
        self.target = None;
        // An HWND can have only one composition target: release the old one first.
        self._ctarget = None;
        let swapchain = make_swapchain(gfx, self.size.0, self.size.1)?;
        // SAFETY: composition setup for our own window, as in `create`.
        unsafe {
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&gfx.dxgi)?;
            let ctarget = dcomp.CreateTargetForHwnd(self.hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            ctarget.SetRoot(&visual)?;
            dcomp.Commit()?;
            if let Ok(d1) = gfx.dxgi.cast::<IDXGIDevice1>() {
                let _ = d1.SetMaximumFrameLatency(1);
            }
            self.swapchain = swapchain;
            self.dcomp = dcomp;
            self._ctarget = Some(ctarget);
            self._visual = visual;
        }
        Ok(())
    }

    /// Resizes the swapchain to a new client size (pixels), e.g. on WM_SIZE.
    pub fn resize(&mut self, gfx: &Gfx, w: u32, h: u32) -> anyhow::Result<()> {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == self.size {
            return Ok(());
        }
        self.target = None;
        // SAFETY: no target references the buffers while resizing.
        unsafe {
            gfx.dc.SetTarget(None);
            self.swapchain
                .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.size = (w, h);
        Ok(())
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Moves/resizes the window (pixels) and resizes the swapchain if needed.
    fn z_order(&self) -> HWND {
        if self.raised {
            HWND_TOPMOST
        } else {
            HWND_BOTTOM
        }
    }

    pub fn raised(&self) -> bool {
        self.raised
    }

    /// Puts the launcher above all windows (`true`, while it is in use) or back at desktop
    /// level beneath every other window (`false`, at rest).
    pub fn set_raised(&mut self, raised: bool) {
        if self.raised == raised {
            return;
        }
        self.raised = raised;
        // SAFETY: z-order change of our own window; position, size and activation untouched.
        unsafe {
            if !raised {
                // Leave the topmost band first; HWND_BOTTOM alone keeps topmost windows topmost.
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let _ = SetWindowPos(
                self.hwnd,
                Some(self.z_order()),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_bounds(&mut self, gfx: &Gfx, r: RECT, visible: bool) -> anyhow::Result<()> {
        let (w, h) = (
            ((r.right - r.left).max(1)) as u32,
            ((r.bottom - r.top).max(1)) as u32,
        );
        let show = if visible {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        };
        // SAFETY: window positioning and swapchain resize while no target references the buffers.
        unsafe {
            if (w, h) != self.size {
                self.target = None;
                gfx.dc.SetTarget(None);
                self.swapchain.ResizeBuffers(
                    0,
                    w,
                    h,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
                self.size = (w, h);
            }
            SetWindowPos(
                self.hwnd,
                Some(self.z_order()),
                r.left,
                r.top,
                w as i32,
                h as i32,
                SWP_NOACTIVATE | show | SET_WINDOW_POS_FLAGS(0),
            )?;
        }
        self.rect = r;
        Ok(())
    }

    /// Renders one frame at `dpi` and presents it (blocks until the next vsync slot).
    pub fn render(&mut self, gfx: &Gfx, dpi: f32, draw: impl FnOnce(&Gfx)) -> anyhow::Result<()> {
        // SAFETY: D2D drawing into the swapchain back buffer; target released before resize.
        unsafe {
            if self.target.is_none() {
                let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                };
                self.target = Some(gfx.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?);
            }
            if let Some(t) = &self.target {
                gfx.dc.SetTarget(t);
            }
            gfx.dc.SetDpi(dpi, dpi);
            gfx.dc.BeginDraw();
            gfx.dc.Clear(Some(&Color::hex(0, 0.0).d2d()));
            draw(gfx);
            let r = gfx.dc.EndDraw(None, None);
            gfx.dc.SetTarget(None);
            r?;
            self.swapchain.Present(1, DXGI_PRESENT(0)).ok()?;
            Ok(())
        }
    }

    /// Drops the cached render target (e.g. after a DPI change).
    pub fn invalidate_target(&mut self) {
        self.target = None;
    }

    pub fn commit(&self) {
        // SAFETY: committing pending DComp changes.
        unsafe {
            let _ = self.dcomp.Commit();
        }
    }
}
