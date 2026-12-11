//! Direct2D/DirectWrite device and resources, plus off-screen PNG rendering.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, bail};
use windows::Win32::Foundation::{GENERIC_READ, HMODULE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_RECT_U, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD,
    D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_OPTIONS,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_MAP_OPTIONS_READ,
    D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1, ID2D1BitmapBrush1, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1GradientStopCollection, ID2D1Image,
    ID2D1LinearGradientBrush, ID2D1RadialGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush,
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
/// Entries kept in the text-width cache before it is cleared.
const MEASURE_CACHE_MAX: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Leading,
    Center,
    Trailing,
}

type FormatKey = (u32, i32, Align, &'static str);

pub struct Gfx {
    pub d3d: ID3D11Device,
    pub dxgi: IDXGIDevice,
    pub factory: ID2D1Factory1,
    pub device: ID2D1Device,
    pub dc: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
    brush: ID2D1SolidColorBrush,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
    /// Measured text widths per (size ×10, weight).
    widths: RefCell<HashMap<(u32, i32), HashMap<String, f32>>>,
    icons: HashMap<ItemId, ID2D1Bitmap1>,
    /// Dominant colour of each icon, for its hover glow.
    accents: HashMap<ItemId, Color>,
    /// Second context for off-screen work (shadow bitmaps), so the frame being drawn on `dc`
    /// is never interrupted.
    aux: ID2D1DeviceContext,
    /// Blurred drop shadows by (width, height, corner radius, blur ×2), in DIPs.
    shadows: RefCell<HashMap<ShadowKey, Option<ID2D1Bitmap1>>>,
    linear: RefCell<HashMap<u32, ID2D1LinearGradientBrush>>,
    radial: RefCell<HashMap<u32, ID2D1RadialGradientBrush>>,
    /// Blurred picture of what is behind the launcher.
    backdrop: Option<Backdrop>,
}

/// The blurred picture painted under glass surfaces, and where it sits in the layout.
pub struct Backdrop {
    pub brush: ID2D1BitmapBrush1,
    /// Layout DIPs covered by one pixel of the picture.
    pub dips_per_px: f32,
    /// Layout position (DIPs) of the picture's top-left corner.
    pub origin: (f32, f32),
}

/// (width, height, corner radius, blur ×2) of a cached shadow, in DIPs.
type ShadowKey = (u32, u32, u32, u32);

/// Cached shadows / gradient brushes kept before a cache starts over.
const SHADOW_CACHE_MAX: usize = 48;
const BRUSH_CACHE_MAX: usize = 96;

/// Picks the colour an icon is "about": the average of its most common vivid hue, brightened.
/// `None` for icons that are essentially grey (the default accent is used for those).
pub fn accent_of(bgra: &[u8]) -> Option<Color> {
    const BINS: usize = 12;
    let mut bins = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); BINS];
    let (mut opaque, mut total) = (0.0f32, 0.0f32);
    // Every pixel of a 256 px icon is 65k samples; a sixteenth of them is plenty.
    for p in bgra.chunks_exact(4).step_by(4) {
        let a = f32::from(p[3]) / 255.0;
        if a < 0.5 {
            continue;
        }
        // Premultiplied → straight.
        let (b, g, r) = (
            f32::from(p[0]) / 255.0 / a,
            f32::from(p[1]) / 255.0 / a,
            f32::from(p[2]) / 255.0 / a,
        );
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        opaque += 1.0;
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        if sat < 0.25 || max < 0.2 {
            continue;
        }
        let d = max - min;
        let hue = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        let w = sat * max;
        let bin = &mut bins[((hue / 6.0 * BINS as f32) as usize).min(BINS - 1)];
        *bin = (bin.0 + r * w, bin.1 + g * w, bin.2 + b * w, bin.3 + w);
        total += w;
    }
    let best = bins.iter().copied().max_by(|a, b| a.3.total_cmp(&b.3))?;
    // Too little colour overall, or no hue that stands out.
    if opaque == 0.0 || total / opaque < 0.03 || best.3 <= 0.0 {
        return None;
    }
    let (r, g, b) = (best.0 / best.3, best.1 / best.3, best.2 / best.3);
    // Full brightness, and vivid enough to read as a glow on a dark tile.
    let max = r.max(g).max(b).max(1e-3);
    let (r, g, b) = (r / max, g / max, b / max);
    let min = r.min(g).min(b);
    let keep = if 1.0 - min < 0.55 {
        0.55 / (1.0 - min).max(1e-3)
    } else {
        1.0
    };
    let vivid = |c: f32| (1.0 - (1.0 - c) * keep).clamp(0.0, 1.0);
    Some(Color {
        r: vivid(r),
        g: vivid(g),
        b: vivid(b),
        a: 1.0,
    })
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
    /// True once the D3D device is gone (driver reset, display power-off, GPU removed); it
    /// never comes back and everything must be recreated on a new `Gfx`.
    pub fn device_removed(&self) -> bool {
        // SAFETY: plain query on our own device.
        unsafe { self.d3d.GetDeviceRemovedReason() }.is_err()
    }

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
            let aux = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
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
                widths: RefCell::default(),
                icons: HashMap::new(),
                accents: HashMap::new(),
                aux,
                shadows: RefCell::default(),
                linear: RefCell::default(),
                radial: RefCell::default(),
                backdrop: None,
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
        self.font_format(FONT_FAMILY, size, weight, align)
    }

    pub fn symbol_format(&self, size: f32) -> anyhow::Result<IDWriteTextFormat> {
        self.font_format(
            "Segoe MDL2 Assets",
            size,
            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL,
            Align::Center,
        )
    }

    fn font_format(
        &self,
        family: &'static str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: Align,
    ) -> anyhow::Result<IDWriteTextFormat> {
        let key = ((size * 10.0).round() as u32, weight.0, align, family);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        // SAFETY: DirectWrite factory calls with valid strings.
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                &HSTRING::from(family),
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

    /// Width of `text` in DIPs. Memoised: layout and hit-testing ask for the same tab, chip and
    /// caption widths on every frame and mouse move, and each miss builds a DirectWrite layout.
    pub fn measure(&self, text: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> f32 {
        let key = ((size * 10.0).round() as u32, weight.0);
        if let Some(w) = self.widths.borrow().get(&key).and_then(|m| m.get(text)) {
            return *w;
        }
        let w = self.measure_uncached(text, size, weight);
        let mut widths = self.widths.borrow_mut();
        // Typed text (search, rename) adds a new string per keystroke; start over rather than
        // grow without bound.
        if widths.values().map(HashMap::len).sum::<usize>() >= MEASURE_CACHE_MAX {
            widths.clear();
        }
        widths.entry(key).or_default().insert(text.to_owned(), w);
        w
    }

    fn measure_uncached(&self, text: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> f32 {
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
        self.accents.remove(&id);
    }

    pub fn clear_icons(&mut self) {
        self.icons.clear();
        self.accents.clear();
    }

    /// The icon's own colour, when it has one.
    pub fn accent(&self, id: ItemId) -> Option<Color> {
        self.accents.get(&id).copied()
    }

    fn stops(&self, stops: &[(f32, Color)]) -> Option<ID2D1GradientStopCollection> {
        let stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|&(position, c)| D2D1_GRADIENT_STOP {
                position,
                color: c.d2d(),
            })
            .collect();
        // SAFETY: gradient stop creation on our device context.
        unsafe {
            let rt: &ID2D1RenderTarget = &self.dc;
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .ok()
        }
    }

    /// A linear gradient brush for `stops`, created once per `key` and reused; the caller
    /// positions it (start/end point, opacity) for each use.
    pub fn linear_brush(
        &self,
        key: u32,
        stops: &[(f32, Color)],
    ) -> Option<ID2D1LinearGradientBrush> {
        if let Some(b) = self.linear.borrow().get(&key) {
            return Some(b.clone());
        }
        let coll = self.stops(stops)?;
        // SAFETY: brush creation on our device context.
        let brush = unsafe {
            self.dc
                .CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default(),
                    None,
                    &coll,
                )
                .ok()?
        };
        let mut cache = self.linear.borrow_mut();
        if cache.len() >= BRUSH_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, brush.clone());
        Some(brush)
    }

    /// Like `linear_brush`, for radial gradients (centre and radii set per use).
    pub fn radial_brush(
        &self,
        key: u32,
        stops: &[(f32, Color)],
    ) -> Option<ID2D1RadialGradientBrush> {
        if let Some(b) = self.radial.borrow().get(&key) {
            return Some(b.clone());
        }
        let coll = self.stops(stops)?;
        // SAFETY: brush creation on our device context.
        let brush = unsafe {
            self.dc
                .CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES::default(),
                    None,
                    &coll,
                )
                .ok()?
        };
        let mut cache = self.radial.borrow_mut();
        if cache.len() >= BRUSH_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, brush.clone());
        Some(brush)
    }

    /// The blurred backdrop, if one is installed.
    pub fn backdrop(&self) -> Option<&Backdrop> {
        self.backdrop.as_ref()
    }

    pub fn clear_backdrop(&mut self) {
        self.backdrop = None;
    }

    /// Installs the backdrop from opaque premultiplied BGRA pixels (`w`×`h`, top-down), each
    /// covering `dips_per_px` layout DIPs, with its corner at layout `origin`, blurred by
    /// `blur_dip` DIPs.
    pub fn set_backdrop(
        &mut self,
        w: u32,
        h: u32,
        bgra: &[u8],
        dips_per_px: f32,
        origin: (f32, f32),
        blur_dip: f32,
    ) -> anyhow::Result<()> {
        if w == 0 || h == 0 || bgra.len() != (w * h * 4) as usize {
            bail!("backdrop buffer size mismatch");
        }
        // SAFETY: source buffer matches the declared size and pitch.
        let sharp = unsafe {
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
        self.install_backdrop(&sharp, dips_per_px, origin, blur_dip)
    }

    /// Installs the backdrop from a drawing: `draw` paints a `w`×`h` DIP scene, which is
    /// rendered `shrink` times smaller and blurred by `blur_dip` DIPs.
    pub fn backdrop_from(
        &mut self,
        w: f32,
        h: f32,
        shrink: f32,
        blur_dip: f32,
        draw: impl FnOnce(&ID2D1DeviceContext),
    ) -> anyhow::Result<()> {
        let shrink = shrink.max(1.0);
        // SAFETY: off-screen drawing on the auxiliary context; its target is released again.
        let sharp = unsafe {
            let aux = &self.aux;
            let sharp = aux.CreateBitmap(
                D2D_SIZE_U {
                    width: (w / shrink).ceil().max(1.0) as u32,
                    height: (h / shrink).ceil().max(1.0) as u32,
                },
                None,
                0,
                &bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, 96.0),
            )?;
            // A lower DPI on the context maps the DIP scene onto the small bitmap.
            aux.SetDpi(96.0 / shrink, 96.0 / shrink);
            aux.SetTarget(&sharp);
            aux.BeginDraw();
            aux.Clear(Some(&Color::hex(0, 1.0).d2d()));
            draw(aux);
            let drawn = aux.EndDraw(None, None);
            aux.SetTarget(None);
            aux.SetDpi(96.0, 96.0);
            drawn?;
            sharp
        };
        self.install_backdrop(&sharp, shrink, (0.0, 0.0), blur_dip)
    }

    /// Blurs `sharp` once and keeps the result as the backdrop brush.
    fn install_backdrop(
        &mut self,
        sharp: &ID2D1Bitmap1,
        dips_per_px: f32,
        origin: (f32, f32),
        blur_dip: f32,
    ) -> anyhow::Result<()> {
        let sigma = (blur_dip / dips_per_px.max(1e-3)).clamp(0.5, 60.0);
        // SAFETY: off-screen drawing on the auxiliary context; its target is released again.
        unsafe {
            let aux = &self.aux;
            aux.SetDpi(96.0, 96.0);
            let out = aux.CreateBitmap(
                sharp.GetPixelSize(),
                None,
                0,
                &bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, 96.0),
            )?;
            let blur = aux.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, sharp, true);
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sigma.to_ne_bytes(),
            )?;
            // Hard borders: the edge of the screen must not fade towards transparent.
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes(),
            )?;
            let image: ID2D1Image = blur.cast()?;
            aux.SetTarget(&out);
            aux.BeginDraw();
            aux.Clear(Some(&Color::hex(0, 1.0).d2d()));
            aux.DrawImage(
                &image,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let drawn = aux.EndDraw(None, None);
            aux.SetTarget(None);
            drawn?;
            let brush = self.dc.CreateBitmapBrush(
                &out,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                }),
                None,
            )?;
            self.backdrop = Some(Backdrop {
                brush,
                dips_per_px,
                origin,
            });
        }
        Ok(())
    }

    /// A Gaussian-blurred black rounded rect of `w`×`h` DIPs, as a bitmap that extends
    /// `pad` DIPs beyond the rect on every side. Rendered once per shape and cached.
    pub fn shadow_bitmap(
        &self,
        w: f32,
        h: f32,
        radius: f32,
        sigma: f32,
    ) -> Option<(ID2D1Bitmap1, f32)> {
        let key = (
            w.round().max(1.0) as u32,
            h.round().max(1.0) as u32,
            radius.round() as u32,
            (sigma * 2.0).round().max(1.0) as u32,
        );
        let pad = (key.3 as f32 / 2.0 * 3.0).ceil();
        if let Some(hit) = self.shadows.borrow().get(&key) {
            return hit.clone().map(|b| (b, pad));
        }
        let made = self.render_shadow(key.0 as f32, key.1 as f32, key.2 as f32, key.3 as f32 / 2.0);
        if made.is_none() {
            log::warn!("shadow bitmap {key:?} could not be rendered");
        }
        let mut cache = self.shadows.borrow_mut();
        if cache.len() >= SHADOW_CACHE_MAX {
            cache.clear();
        }
        // A failure is remembered too, so it is not retried on every frame.
        cache.insert(key, made.clone());
        made.map(|b| (b, pad))
    }

    fn render_shadow(&self, w: f32, h: f32, radius: f32, sigma: f32) -> Option<ID2D1Bitmap1> {
        let pad = (sigma * 3.0).ceil();
        let size = D2D_SIZE_U {
            width: (w + 2.0 * pad) as u32,
            height: (h + 2.0 * pad) as u32,
        };
        let clear = Color::hex(0, 0.0).d2d();
        // SAFETY: off-screen drawing on the auxiliary context; targets are released again.
        unsafe {
            let aux = &self.aux;
            aux.SetDpi(96.0, 96.0);
            let props = bitmap_props(D2D1_BITMAP_OPTIONS_TARGET, 96.0);
            let shape = aux.CreateBitmap(size, None, 0, &props).ok()?;
            let out = aux.CreateBitmap(size, None, 0, &props).ok()?;
            let black = aux
                .CreateSolidColorBrush(&Color::hex(0, 1.0).d2d(), None)
                .ok()?;
            aux.SetTarget(&shape);
            aux.BeginDraw();
            aux.Clear(Some(&clear));
            aux.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: pad,
                        top: pad,
                        right: pad + w,
                        bottom: pad + h,
                    },
                    radiusX: radius,
                    radiusY: radius,
                },
                &black,
            );
            let drawn = aux.EndDraw(None, None);
            let blur = aux.CreateEffect(&CLSID_D2D1GaussianBlur).ok()?;
            blur.SetInput(0, &shape, true);
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sigma.to_ne_bytes(),
            )
            .ok()?;
            let image: ID2D1Image = blur.cast().ok()?;
            aux.SetTarget(&out);
            aux.BeginDraw();
            aux.Clear(Some(&clear));
            aux.DrawImage(
                &image,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let blurred = aux.EndDraw(None, None);
            aux.SetTarget(None);
            drawn.and(blurred).ok()?;
            Some(out)
        }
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
        match accent_of(bgra) {
            Some(c) => self.accents.insert(id, c),
            None => self.accents.remove(&id),
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A square icon of premultiplied BGRA pixels in one colour.
    fn solid(r: u8, g: u8, b: u8, a: u8) -> Vec<u8> {
        let pm = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
        [pm(b), pm(g), pm(r), a].repeat(32 * 32)
    }

    #[test]
    fn accent_is_the_icons_vivid_colour() {
        let orange = accent_of(&solid(230, 120, 20, 255)).expect("orange icon");
        assert!(orange.r > 0.95 && orange.g > 0.3 && orange.g < 0.7 && orange.b < 0.3);
        // Dark colours are brightened, washed-out ones made more vivid.
        let navy = accent_of(&solid(20, 30, 110, 255)).expect("navy icon");
        assert!(navy.b > 0.95 && navy.r < 0.5);
        let pale = accent_of(&solid(210, 140, 140, 255)).expect("pale red icon");
        assert!(pale.r > 0.95 && pale.g < 0.5);
        // Half transparent pixels are un-premultiplied before they are judged.
        let faded = accent_of(&solid(230, 120, 20, 160)).expect("translucent icon");
        assert!((faded.g - orange.g).abs() < 0.05);
    }

    #[test]
    fn grey_and_empty_icons_have_no_accent() {
        assert_eq!(accent_of(&solid(128, 128, 128, 255)), None);
        assert_eq!(accent_of(&solid(255, 255, 255, 255)), None);
        assert_eq!(accent_of(&solid(255, 0, 0, 0)), None, "fully transparent");
        assert_eq!(accent_of(&[]), None);
    }

    #[test]
    fn the_most_common_hue_wins() {
        // Three quarters blue, one quarter red.
        let mut px = solid(30, 90, 220, 255);
        let red = solid(220, 30, 30, 255);
        let n = px.len() / 4;
        px[..n].copy_from_slice(&red[..n]);
        let c = accent_of(&px).expect("mixed icon");
        assert!(c.b > c.r, "{c:?}");
    }
}
