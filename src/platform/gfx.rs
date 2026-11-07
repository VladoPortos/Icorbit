//! Direct2D/DirectWrite device and resources, plus off-screen PNG rendering.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, bail};
use windows::Win32::Foundation::{GENERIC_READ, HMODULE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_U, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_MAP_OPTIONS_READ,
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteInlineObject, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface, w};

use crate::model::item::ItemId;

/// Straight-alpha RGBA colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn hex(rgb: u32, a: f32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a,
        }
    }
    pub fn alpha(self, k: f32) -> Self {
        Self {
            a: self.a * k,
            ..self
        }
    }
    pub fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

const FONT_FAMILY: &str = "Segoe UI Variable Text";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Leading,
    Center,
    Trailing,
}

pub struct Gfx {
    pub d3d: ID3D11Device,
    pub dxgi: IDXGIDevice,
    pub factory: ID2D1Factory1,
    pub device: ID2D1Device,
    pub dc: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
    brush: ID2D1SolidColorBrush,
    formats: RefCell<HashMap<(u32, i32, Align), IDWriteTextFormat>>,
    icons: HashMap<ItemId, ID2D1Bitmap1>,
}

fn bitmap_props(options: D2D1_BITMAP_OPTIONS, dpi: f32) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: dpi,
        dpiY: dpi,
        bitmapOptions: options,
        ..Default::default()
    }
}

impl Gfx {
    /// Requires COM initialised on the calling thread.
    pub fn new() -> anyhow::Result<Gfx> {
        // SAFETY: device creation with valid out-pointers; all objects are reference counted.
        unsafe {
            let mut d3d = None;
            let hw = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            );
            if hw.is_err() {
                log::warn!("hardware D3D11 device unavailable ({hw:?}), using WARP");
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    None,
                )
                .context("D3D11CreateDevice")?;
            }
            let d3d: ID3D11Device = d3d.context("no D3D device")?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let device = factory.CreateDevice(&dxgi)?;
            let dc = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let brush = dc.CreateSolidColorBrush(&Color::hex(0xFFFFFF, 1.0).d2d(), None)?;
            Ok(Gfx {
                d3d,
                dxgi,
                factory,
                device,
                dc,
                dwrite,
                wic,
                brush,
                formats: RefCell::default(),
                icons: HashMap::new(),
            })
        }
    }

    /// The shared solid brush, set to `c`.
    pub fn brush(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: SetColor on our own brush.
        unsafe { self.brush.SetColor(&c.d2d()) };
        &self.brush
    }

    /// Single-line, vertically centred, ellipsis-trimmed text format.
    pub fn text_format(
        &self,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: Align,
    ) -> anyhow::Result<IDWriteTextFormat> {
        let key = ((size * 10.0).round() as u32, weight.0, align);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        // SAFETY: DirectWrite factory calls with valid strings.
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                &HSTRING::from(FONT_FAMILY),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )?;
            f.SetTextAlignment(match align {
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let sign: IDWriteInlineObject = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trim = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            f.SetTrimming(&trim, &sign)?;
            f
        };
        self.formats.borrow_mut().insert(key, f.clone());
        Ok(f)
    }

    /// Width of `text` in DIPs.
    pub fn measure(&self, text: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> f32 {
        let Ok(f) = self.text_format(size, weight, Align::Leading) else {
            return text.len() as f32 * size * 0.5;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: layout over our own buffer.
        unsafe {
            match self.dwrite.CreateTextLayout(&wide, &f, 10_000.0, 1000.0) {
                Ok(l) => {
                    let mut m = Default::default();
                    if l.GetMetrics(&mut m).is_ok() {
                        m.widthIncludingTrailingWhitespace
                    } else {
                        0.0
                    }
                }
                Err(_) => 0.0,
            }
        }
    }

    pub fn icon(&self, id: ItemId) -> Option<&ID2D1Bitmap1> {
        self.icons.get(&id)
    }

    pub fn has_icon(&self, id: ItemId) -> bool {
        self.icons.contains_key(&id)
    }

    pub fn forget_icon(&mut self, id: ItemId) {
        self.icons.remove(&id);
    }

    pub fn clear_icons(&mut self) {
        self.icons.clear();
    }

    /// Uploads premultiplied BGRA pixels as a drawable bitmap.
    pub fn upload_icon(&mut self, id: ItemId, w: u32, h: u32, bgra: &[u8]) -> anyhow::Result<()> {
        if bgra.len() != (w * h * 4) as usize {
            bail!("icon buffer size mismatch");
        }
        // SAFETY: source buffer matches the declared size and pitch.
        let bmp = unsafe {
            self.dc.CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                Some(bgra.as_ptr().cast()),
                w * 4,
                &bitmap_props(D2D1_BITMAP_OPTIONS_NONE, 96.0),
            )?
        };
        self.icons.insert(id, bmp);
        Ok(())
    }

    /// Decodes an image file into a drawable bitmap.
    pub fn load_image(&self, path: &Path) -> anyhow::Result<ID2D1Bitmap1> {
        // SAFETY: WIC decode + conversion to premultiplied BGRA for D2D.
        unsafe {
            let dec = self.wic.CreateDecoderFromFilename(
                &HSTRING::from(path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = dec.GetFrame(0)?;
            let conv = self.wic.CreateFormatConverter()?;
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            Ok(self.dc.CreateBitmapFromWicBitmap(
                &conv,
                Some(&bitmap_props(D2D1_BITMAP_OPTIONS_NONE, 96.0)),
            )?)
        }
    }

    /// Renders into an off-screen bitmap of `w`×`h` pixels at `dpi` and saves it as PNG.
    pub fn render_to_png(
        &self,
        w: u32,
        h: u32,
        dpi: f32,
        out: &Path,
        draw: impl FnOnce(&Gfx),
    ) -> anyhow::Result<()> {
        // SAFETY: off-screen D2D rendering; the CPU copy is mapped read-only and unmapped.
        unsafe {
            let size = D2D_SIZE_U {
                width: w,
                height: h,
            };
            let target = self.dc.CreateBitmap(
                size,
                None,
                0,
                &bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, dpi),
            )?;
            let cpu = self.dc.CreateBitmap(
                size,
                None,
                0,
                &bitmap_props(
                    D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    dpi,
                ),
            )?;
            self.dc.SetTarget(&target);
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
            self.dc.Clear(Some(&Color::hex(0, 0.0).d2d()));
            draw(self);
            self.dc.EndDraw(None, None)?;
            self.dc.SetTarget(None);
            cpu.CopyFromBitmap(
                None,
                &target,
                Some(&D2D_RECT_U {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                }),
            )?;
            let map = cpu.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut pixels = Vec::with_capacity((w * h * 4) as usize);
            for row in 0..h {
                let line = std::slice::from_raw_parts(
                    map.bits.add((row * map.pitch) as usize),
                    (w * 4) as usize,
                );
                pixels.extend_from_slice(line);
            }
            cpu.Unmap()?;
            crate::platform::icons::write_png_file(&self.wic, out, w, h, &pixels)
        }
    }
}
