//! Tegning med Direct2D direkte i vinduet. Alle mål er i DIP (1/96 tomme), så skærmskalering går af sig selv.

use crate::video::{Held, Latest, create_device};
use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D11::{ID3D11Device, ID3D11Texture2D},
            DirectWrite::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Interface, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn inset(&self, d: f32) -> Self {
        rect(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

pub type Color = D2D1_COLOR_F;
pub const fn rgba(rgb: u32, a: f32) -> Color {
    Color {
        r: ((rgb >> 16) & 255) as f32 / 255.0,
        g: ((rgb >> 8) & 255) as f32 / 255.0,
        b: (rgb & 255) as f32 / 255.0,
        a,
    }
}
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
}
#[derive(Clone, Copy, PartialEq)]
pub struct Font {
    pub size: f32,
    pub weight: i32,
    pub align: Align,
    pub icon: bool,
}
pub const fn font(size: f32, weight: i32) -> Font {
    Font { size, weight, align: Align::Left, icon: false }
}
impl Font {
    pub const fn center(self) -> Self {
        Self { align: Align::Center, ..self }
    }
}

pub struct Gfx {
    device: ID3D11Device,
    factory: ID2D1Factory1,
    dc: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    fonts: HashMap<(u32, i32, Align, bool, bool), IDWriteTextFormat>,
    pictures: HashMap<usize, (IDXGIKeyedMutex, ID2D1Bitmap1)>,
    generation: u64,
    size: (u32, u32),
    dpi: f32,
}

impl Gfx {
    pub fn new(hwnd: HWND) -> Result<Self> {
        // SAFETY: COM-kald med udfyldte strukturer; hwnd ejes af kalderen og lever længere end self.
        unsafe {
            let (device, _) = create_device()?;
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc = factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let dxgi_factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let swap = dxgi_factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            let _ = dxgi_factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let brush = dc.CreateSolidColorBrush(&rgba(0, 1.0), None)?;
            let write = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self {
                device,
                factory,
                dc,
                swap,
                brush,
                write,
                fonts: HashMap::new(),
                pictures: HashMap::new(),
                generation: 0,
                size: (0, 0),
                dpi: 96.0,
            })
        }
    }

    pub fn begin(&mut self, pixels: (u32, u32), dpi: f32, clear: Color) -> Result<()> {
        // SAFETY: målet slippes, før bufferne ændrer størrelse, som DXGI kræver.
        unsafe {
            if self.size != pixels || self.dpi != dpi {
                self.dc.SetTarget(None);
                self.swap.ResizeBuffers(0, pixels.0, pixels.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                self.size = pixels;
                self.dpi = dpi;
            }
            let back: IDXGISurface = self.swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let target = self.dc.CreateBitmapFromDxgiSurface(&back, Some(&props))?;
            self.dc.SetTarget(&target);
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
            self.dc.Clear(Some(&clear));
        }
        Ok(())
    }

    pub fn end(&mut self) -> Result<()> {
        // SAFETY: afslutter det, begin() startede. Present(0) venter ikke: det nyeste billede vinder.
        unsafe {
            self.dc.EndDraw(None, None)?;
            self.dc.SetTarget(None);
            self.swap.Present(0, DXGI_PRESENT(0)).ok()
        }
    }

    fn color(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: penslen tilhører samme enhed som dc.
        unsafe { self.brush.SetColor(&c) };
        &self.brush
    }

    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        // SAFETY: kaldes mellem begin() og end().
        unsafe { self.dc.FillRoundedRectangle(&shape, self.color(c)) };
    }
    pub fn stroke(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let r = r.inset(width / 2.0);
        let radius = (radius - width / 2.0).max(0.0);
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        // SAFETY: som fill().
        unsafe { self.dc.DrawRoundedRectangle(&shape, self.color(c), width, None) };
    }
    pub fn gradient(&self, r: Rect, radius: f32, top: Color, bottom: Color) {
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: top },
            D2D1_GRADIENT_STOP { position: 1.0, color: bottom },
        ];
        let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { X: r.x, Y: r.y },
            endPoint: Vector2 { X: r.x, Y: r.y + r.h },
        };
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        // SAFETY: som fill().
        unsafe {
            let brush = self
                .dc
                .cast::<ID2D1RenderTarget>()
                .and_then(|t| Ok((t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?, t)))
                .and_then(|(s, t)| t.CreateLinearGradientBrush(&line, None, &s));
            if let Ok(brush) = brush {
                self.dc.FillRoundedRectangle(&shape, &brush);
            }
        }
    }
    /// Blød skygge af tynde lag.
    pub fn shadow(&self, r: Rect, radius: f32, spread: f32, strength: f32) {
        let layers = 10;
        for i in 0..layers {
            let d = spread * (1.0 - i as f32 / layers as f32);
            self.fill(rect(r.x - d, r.y - d + spread * 0.35, r.w + 2.0 * d, r.h + 2.0 * d), radius + d, rgba(0, strength / layers as f32));
        }
    }
    /// Glas som i de andre apps: mørk flade med lys kant foroven.
    pub fn glass(&self, r: Rect, radius: f32) {
        self.shadow(r, radius, 14.0, 0.5);
        self.fill(r, radius, rgba(0x1e1e20, 0.92));
        self.gradient(r, radius, rgba(0xffffff, 0.07), rgba(0xffffff, 0.015));
        self.stroke(r, radius, 0.75, rgba(0xffffff, 0.13));
    }
    pub fn circle(&self, x: f32, y: f32, radius: f32, c: Color) {
        self.fill(rect(x - radius, y - radius, radius * 2.0, radius * 2.0), radius, c);
    }

    fn format(&mut self, f: Font, wrap: bool) -> Result<IDWriteTextFormat> {
        let key = ((f.size * 4.0) as u32, f.weight, f.align, f.icon, wrap);
        if let Some(format) = self.fonts.get(&key) {
            return Ok(format.clone());
        }
        // SAFETY: strengene er faste og nul-afsluttede.
        let format = unsafe {
            let family = if f.icon { w!("Segoe Fluent Icons") } else { w!("Segoe UI Variable Text") };
            let format = self.write.CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT(f.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                f.size,
                w!("da-DK"),
            )?;
            format.SetTextAlignment(match f.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            })?;
            if !wrap {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let dots = self.write.CreateEllipsisTrimmingSign(&format)?;
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                format.SetTrimming(&trim, &dots)?;
            }
            format
        };
        self.fonts.insert(key, format.clone());
        Ok(format)
    }

    /// Én linje, midt i feltets højde. For lang tekst får tre prikker.
    pub fn text(&mut self, text: &str, r: Rect, f: Font, c: Color) {
        let Ok(format) = self.format(f, false) else { return };
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: som fill(); teksten lever under kaldet.
        unsafe {
            self.dc.DrawText(&wide, &format, &r.d2d(), self.color(c), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }
    pub fn icon(&mut self, glyph: char, r: Rect, size: f32, c: Color) {
        self.text(glyph.encode_utf8(&mut [0; 4]), r, Font { icon: true, ..font(size, 400).center() }, c);
    }
    /// Tekst over flere linjer. Svarer med højden. Uden farve måles der kun.
    pub fn paragraph(&mut self, text: &str, x: f32, y: f32, width: f32, f: Font, c: Option<Color>) -> f32 {
        let Ok(format) = self.format(f, true) else { return 0.0 };
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: som text().
        unsafe {
            let Ok(layout) = self.write.CreateTextLayout(&wide, &format, width, 4000.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            if let Some(c) = c {
                self.dc.DrawTextLayout(Vector2 { X: x, Y: y }, &layout, self.color(c), D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            m.height
        }
    }

    pub fn clip(&self, r: Rect) {
        // SAFETY: hvert clip() lukkes med unclip().
        unsafe { self.dc.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }
    pub fn unclip(&self) {
        // SAFETY: lukker det sidste clip().
        unsafe { self.dc.PopAxisAlignedClip() };
    }

    /// Telefonens billede med runde hjørner.
    pub fn picture(&mut self, latest: &Latest, r: Rect, radius: f32) -> Result<()> {
        if self.generation != latest.generation {
            self.pictures.clear();
            self.generation = latest.generation;
        }
        // SAFETY: den delte tekstur låses, mens den tegnes, og Flush sender tegningen af sted før låsen slippes.
        unsafe {
            if !self.pictures.contains_key(&latest.index) {
                let mut texture: Option<ID3D11Texture2D> = None;
                self.device.OpenSharedResource(latest.handle, &mut texture)?;
                let texture = texture.unwrap();
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let bitmap = self.dc.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&props))?;
                self.pictures.insert(latest.index, (texture.cast()?, bitmap));
            }
            let (mutex, bitmap) = &self.pictures[&latest.index];
            let Some(_held) = Held::take(mutex, 30) else { return Ok(()) };
            let mode = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let place = D2D1_BRUSH_PROPERTIES {
                opacity: 1.0,
                transform: Matrix3x2 {
                    M11: r.w / latest.width as f32,
                    M22: r.h / latest.height as f32,
                    M31: r.x,
                    M32: r.y,
                    ..Default::default()
                },
            };
            let brush = self.dc.CreateBitmapBrush(bitmap, Some(&mode), Some(&place))?;
            let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            self.dc.FillRoundedRectangle(&shape, &brush);
            self.dc.Flush(None, None)?;
        }
        Ok(())
    }

    /// Kurver til fluebenet m.m.
    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: Color) {
        let v = |p: (f32, f32)| Vector2 { X: p.0, Y: p.1 };
        // SAFETY: som fill().
        unsafe {
            let round = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            };
            let style = self.factory.CreateStrokeStyle(&round, None).ok();
            let style = style.and_then(|s| s.cast::<ID2D1StrokeStyle>().ok());
            self.dc.DrawLine(v(a), v(b), self.color(c), width, style.as_ref());
        }
    }
}
