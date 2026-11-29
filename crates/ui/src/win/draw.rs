//! Drawing with Direct2D and DirectWrite into ordinary window device contexts.

use std::cell::RefCell;

use blankr_core::theme::Rgba;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget,
    ID2D1Factory, ID2D1GeometrySink, ID2D1PathGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, HDC, SRCCOPY, SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppPBGRA,
    IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_END, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};
use windows::core::{HSTRING, Interface, w};
use windows_numerics::Vector2;

struct Factories {
    shapes: ID2D1Factory,
    /// Lines with rounded ends and corners.
    rounded: Option<ID2D1StrokeStyle>,
    write: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    icons: &'static str,
}

thread_local! {
    static FACTORIES: Factories = Factories::new();
    static IMAGING: RefCell<Option<IWICImagingFactory>> = const { RefCell::new(None) };
}

impl Factories {
    fn new() -> Factories {
        // SAFETY: standard factory and render target creation.
        unsafe {
            let d2d: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("Direct2D is part of Windows");
            let write: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite is part of Windows");
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    // Transparency is kept, for the parts of a window that sit on glass.
                    // Elsewhere Windows ignores it, and everything is painted opaque.
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                // One unit is one pixel; callers scale for the display themselves.
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let target = d2d.CreateDCRenderTarget(&properties).expect("a Direct2D render target");
            // Windows 11 has the newer icon font; both share the code points used here.
            let mut collection = None;
            let _ = write.GetSystemFontCollection(&mut collection, false);
            let fluent = collection.is_some_and(|fonts| {
                let (mut index, mut exists) = (0, Default::default());
                fonts.FindFamilyName(w!("Segoe Fluent Icons"), &mut index, &mut exists).is_ok() && exists.into()
            });
            let icons = if fluent { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
            let line = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            };
            let rounded = d2d.CreateStrokeStyle(&line, None).ok();
            Factories { shapes: d2d, rounded, write, target, icons }
        }
    }
}

/// The font that holds the toolbar symbols.
pub fn icon_font(size: f64) -> Font {
    Font { family: FACTORIES.with(|f| f.icons), size, weight: 400, italic: false }
}

#[derive(Debug, Clone, Copy)]
pub struct Font {
    pub family: &'static str,
    /// In pixels.
    pub size: f64,
    pub weight: i32,
    pub italic: bool,
}

impl Font {
    pub fn ui(size: f64) -> Font {
        Font { family: "Segoe UI", size, weight: 400, italic: false }
    }

    pub fn medium(size: f64) -> Font {
        Font { weight: 500, ..Font::ui(size) }
    }

    pub fn semibold(size: f64) -> Font {
        Font { weight: 600, ..Font::ui(size) }
    }

    pub fn mono(size: f64) -> Font {
        Font { family: "Consolas", ..Font::ui(size) }
    }

    fn format(&self, factory: &IDWriteFactory) -> Option<IDWriteTextFormat> {
        // SAFETY: valid strings and enumeration values.
        unsafe {
            factory
                .CreateTextFormat(
                    &HSTRING::from(self.family),
                    None,
                    DWRITE_FONT_WEIGHT(self.weight),
                    if self.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
                    DWRITE_FONT_STRETCH_NORMAL,
                    self.size.max(1.0) as f32,
                    w!("en-us"),
                )
                .ok()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

fn measure(text: &str, font: &Font, width: f64, wrap: bool) -> (f64, f64) {
    FACTORIES.with(|f| {
        let Some(format) = font.format(&f.write) else { return (0.0, 0.0) };
        let units: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the layout is measured immediately.
        unsafe {
            let _ = format.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            let Ok(layout) = f.write.CreateTextLayout(&units, &format, width as f32, 100_000.0) else {
                return (0.0, 0.0);
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_err() {
                return (0.0, 0.0);
            }
            (f64::from(metrics.widthIncludingTrailingWhitespace).ceil(), f64::from(metrics.height).ceil())
        }
    })
}

/// The width of one line of text.
pub fn text_width(text: &str, font: &Font) -> f64 {
    measure(text, font, 100_000.0, false).0
}

/// The height of text wrapped to `width`.
pub fn text_height(text: &str, font: &Font, width: f64) -> f64 {
    measure(text, font, width, true).1
}

/// A decoded picture.
#[derive(Clone)]
pub struct Image {
    source: IWICBitmapSource,
    pub width: u32,
    pub height: u32,
}

fn imaging() -> Option<IWICImagingFactory> {
    IMAGING.with(|slot| {
        if slot.borrow().is_none() {
            // SAFETY: COM is initialised by `start_up`.
            *slot.borrow_mut() = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
        }
        slot.borrow().clone()
    })
}

impl Image {
    /// Reads a PNG (or any format Windows knows).
    pub fn decode(data: &[u8]) -> Option<Image> {
        let factory = imaging()?;
        // SAFETY: the stream reads from `data`, which outlives the conversion below
        // because the pixels are copied into a bitmap before returning.
        unsafe {
            let stream = factory.CreateStream().ok()?;
            stream.InitializeFromMemory(data).ok()?;
            let decoder =
                factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let converter = factory.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeMedianCut,
                )
                .ok()?;
            let copy = factory
                .CreateBitmapFromSource(&converter, windows::Win32::Graphics::Imaging::WICBitmapCacheOnLoad)
                .ok()?;
            let source: IWICBitmapSource = copy.cast().ok()?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height).ok()?;
            Some(Image { source, width, height })
        }
    }
}

/// The picture formats [`convert_image`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Png,
    Bmp,
}

/// Rewrites a picture (any format Windows reads) as PNG or BMP, shrunk to fit inside
/// `limit` if given. Returns the new file and the original's size in pixels.
pub fn convert_image(data: &[u8], encoding: Encoding, limit: Option<(u32, u32)>) -> Option<(Vec<u8>, (u32, u32))> {
    let factory = imaging()?;
    // SAFETY: every stream reads from or writes to memory that outlives it here.
    unsafe {
        let input = factory.CreateStream().ok()?;
        input.InitializeFromMemory(data).ok()?;
        let decoder = factory.CreateDecoderFromStream(&input, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let mut source: IWICBitmapSource = frame.cast().ok()?;
        if let Some((most_wide, most_high)) = limit {
            let scale = (f64::from(most_wide) / f64::from(width)).min(f64::from(most_high) / f64::from(height));
            if scale < 1.0 {
                let shrunk = |side: u32| (f64::from(side) * scale).round().max(1.0) as u32;
                let scaler = factory.CreateBitmapScaler().ok()?;
                scaler.Initialize(&source, shrunk(width), shrunk(height), WICBitmapInterpolationModeFant).ok()?;
                source = scaler.cast().ok()?;
            }
        }
        let output = SHCreateMemStream(None)?;
        let container = match encoding {
            Encoding::Png => &GUID_ContainerFormatPng,
            Encoding::Bmp => &GUID_ContainerFormatBmp,
        };
        let encoder = factory.CreateEncoder(container, std::ptr::null()).ok()?;
        encoder.Initialize(&output, WICBitmapEncoderNoCache).ok()?;
        let mut target = None;
        encoder.CreateNewFrame(&mut target, std::ptr::null_mut()).ok()?;
        let target = target?;
        target.Initialize(None).ok()?;
        target.WriteSource(&source, std::ptr::null()).ok()?;
        target.Commit().ok()?;
        encoder.Commit().ok()?;
        let mut length = 0;
        output.Seek(0, STREAM_SEEK_END, Some(&mut length)).ok()?;
        output.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut out = vec![0u8; usize::try_from(length).ok()?];
        let mut read = 0;
        output.Read(out.as_mut_ptr().cast(), u32::try_from(out.len()).ok()?, Some(&mut read)).ok().ok()?;
        out.truncate(read as usize);
        Some((out, (width, height)))
    }
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: f32::from(c.r) / 255.0, g: f32::from(c.g) / 255.0, b: f32::from(c.b) / 255.0, a: c.a }
}

fn area(r: RECT) -> D2D_RECT_F {
    D2D_RECT_F { left: r.left as f32, top: r.top as f32, right: r.right as f32, bottom: r.bottom as f32 }
}

fn point((x, y): (f64, f64)) -> Vector2 {
    Vector2::new(x as f32, y as f32)
}

/// What is being drawn. Coordinates are pixels from the painted area's top left.
pub struct Canvas {
    target: ID2D1DCRenderTarget,
    shapes: ID2D1Factory,
    rounded: Option<ID2D1StrokeStyle>,
    write: IDWriteFactory,
    pub width: i32,
    pub height: i32,
    /// Window icons are drawn by GDI, after Direct2D is done.
    icons: RefCell<Vec<(HICON, RECT)>>,
}

impl Canvas {
    /// Draws into `area` of a device context, all at once to avoid flicker.
    pub fn paint(dc: HDC, bounds: RECT, draw: impl FnOnce(&Canvas)) {
        let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        if width <= 0 || height <= 0 {
            return;
        }
        let (target, write, shapes, rounded) =
            FACTORIES.with(|f| (f.target.clone(), f.write.clone(), f.shapes.clone(), f.rounded.clone()));
        // SAFETY: GDI objects are created, used and released within this call.
        unsafe {
            let memory = CreateCompatibleDC(Some(dc));
            // 32 bits with a transparency channel, top row first, starting out clear.
            let format = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &format, DIB_RGB_COLORS, &mut pixels, None, 0) else {
                let _ = DeleteDC(memory);
                return;
            };
            let previous = SelectObject(memory, bitmap.into());
            let local = RECT { left: 0, top: 0, right: width, bottom: height };
            if target.BindDC(memory, &local).is_ok() {
                target.BeginDraw();
                target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                let canvas =
                    Canvas { target: target.clone(), shapes, rounded, write, width, height, icons: RefCell::default() };
                draw(&canvas);
                let _ = target.EndDraw(None, None);
                for (icon, r) in canvas.icons.take() {
                    let _ =
                        DrawIconEx(memory, r.left, r.top, icon, r.right - r.left, r.bottom - r.top, 0, None, DI_NORMAL);
                }
                let _ = BitBlt(dc, bounds.left, bounds.top, width, height, Some(memory), 0, 0, SRCCOPY);
            }
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
        }
    }

    pub fn bounds(&self) -> RECT {
        RECT { left: 0, top: 0, right: self.width, bottom: self.height }
    }

    fn brush(&self, c: Rgba) -> Option<ID2D1SolidColorBrush> {
        // SAFETY: a brush for the current target.
        unsafe { self.target.CreateSolidColorBrush(&color(c), None).ok() }
    }

    pub fn fill(&self, r: RECT, c: Rgba) {
        if let Some(brush) = self.brush(c) {
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.FillRectangle(&area(r), &brush) };
        }
    }

    pub fn round(&self, r: RECT, radius: f64, c: Rgba) {
        if let Some(brush) = self.brush(c) {
            let shape = D2D1_ROUNDED_RECT { rect: area(r), radiusX: radius as f32, radiusY: radius as f32 };
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.FillRoundedRectangle(&shape, &brush) };
        }
    }

    pub fn outline(&self, r: RECT, radius: f64, c: Rgba, width: f64) {
        if let Some(brush) = self.brush(c) {
            let mut inner = area(r);
            let half = (width / 2.0) as f32;
            inner.left += half;
            inner.top += half;
            inner.right -= half;
            inner.bottom -= half;
            let shape = D2D1_ROUNDED_RECT { rect: inner, radiusX: radius as f32, radiusY: radius as f32 };
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.DrawRoundedRectangle(&shape, &brush, width as f32, None) };
        }
    }

    /// Part of a circle's outline, clockwise from the top, with rounded ends. A
    /// `fraction` of 1 draws the whole circle.
    pub fn arc(&self, center: (f64, f64), radius: f64, width: f64, fraction: f64, c: Rgba) {
        if fraction <= 0.0 || radius <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(c) else { return };
        if fraction >= 0.999 {
            let circle = D2D1_ELLIPSE { point: point(center), radiusX: radius as f32, radiusY: radius as f32 };
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.DrawEllipse(&circle, &brush, width as f32, None) };
            return;
        }
        let at = |angle: f64| point((center.0 + radius * angle.sin(), center.1 - radius * angle.cos()));
        let segment = D2D1_ARC_SEGMENT {
            point: at(fraction * std::f64::consts::TAU),
            size: D2D_SIZE_F { width: radius as f32, height: radius as f32 },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if fraction > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        };
        // SAFETY: a figure begun and ended within this call, then drawn.
        let shape = self.path(at(0.0), false, |sink| unsafe { sink.AddArc(&segment) });
        if let Some(shape) = shape {
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.DrawGeometry(&shape, &brush, width as f32, self.rounded.as_ref()) };
        }
    }

    /// A line through the points, with rounded corners and ends.
    pub fn polyline(&self, points: &[(f64, f64)], c: Rgba, width: f64) {
        let [first, rest @ ..] = points else { return };
        let Some(brush) = self.brush(c) else { return };
        let rest: Vec<Vector2> = rest.iter().map(|&p| point(p)).collect();
        // SAFETY: lines added to an open figure.
        let shape = self.path(point(*first), false, |sink| unsafe { sink.AddLines(&rest) });
        if let Some(shape) = shape {
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.DrawGeometry(&shape, &brush, width as f32, self.rounded.as_ref()) };
        }
    }

    /// The area inside the points.
    pub fn polygon(&self, points: &[(f64, f64)], c: Rgba) {
        let [first, rest @ ..] = points else { return };
        let Some(brush) = self.brush(c) else { return };
        let rest: Vec<Vector2> = rest.iter().map(|&p| point(p)).collect();
        // SAFETY: lines added to an open figure.
        let shape = self.path(point(*first), true, |sink| unsafe { sink.AddLines(&rest) });
        if let Some(shape) = shape {
            // SAFETY: drawing between BeginDraw and EndDraw.
            unsafe { self.target.FillGeometry(&shape, &brush, None) };
        }
    }

    /// A shape made of one figure.
    fn path(&self, start: Vector2, closed: bool, add: impl FnOnce(&ID2D1GeometrySink)) -> Option<ID2D1PathGeometry> {
        // SAFETY: the sink is opened, filled and closed before the shape is used.
        unsafe {
            let shape = self.shapes.CreatePathGeometry().ok()?;
            let sink = shape.Open().ok()?;
            sink.BeginFigure(start, D2D1_FIGURE_BEGIN_FILLED);
            add(&sink);
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close().ok()?;
            Some(shape)
        }
    }

    fn draw_text(&self, text: &str, r: RECT, font: &Font, c: Rgba, align: Align, wrap: bool) {
        let (Some(format), Some(brush)) = (font.format(&self.write), self.brush(c)) else { return };
        let units: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: drawing between BeginDraw and EndDraw.
        unsafe {
            let _ = format.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = format.SetParagraphAlignment(if wrap {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            });
            let _ = format.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            if !wrap {
                let trimming =
                    DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                if let Ok(sign) = self.write.CreateEllipsisTrimmingSign(&format) {
                    let _ = format.SetTrimming(&trimming, &sign);
                }
            }
            self.target.DrawText(
                &units,
                &format,
                &area(r),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// One line, centered vertically, cut off with "…".
    pub fn text(&self, text: &str, r: RECT, font: &Font, c: Rgba, align: Align) {
        self.draw_text(text, r, font, c, align, false);
    }

    /// Several lines from the top.
    pub fn paragraph(&self, text: &str, r: RECT, font: &Font, c: Rgba, align: Align) {
        self.draw_text(text, r, font, c, align, true);
    }

    /// Fits a picture inside `r`, keeping its shape.
    pub fn image(&self, image: &Image, r: RECT) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let (w, h) = (f64::from(r.right - r.left), f64::from(r.bottom - r.top));
        let scale = (w / f64::from(image.width)).min(h / f64::from(image.height));
        let (iw, ih) = (f64::from(image.width) * scale, f64::from(image.height) * scale);
        let left = f64::from(r.left) + (w - iw) / 2.0;
        let top = f64::from(r.top) + (h - ih) / 2.0;
        let to =
            D2D_RECT_F { left: left as f32, top: top as f32, right: (left + iw) as f32, bottom: (top + ih) as f32 };
        // SAFETY: drawing between BeginDraw and EndDraw.
        unsafe {
            if let Ok(bitmap) = self.target.CreateBitmapFromWicBitmap(&image.source, None) {
                self.target.DrawBitmap(&bitmap, Some(&to), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }

    /// A Windows icon, such as another program's.
    pub fn icon(&self, icon: HICON, r: RECT) {
        self.icons.borrow_mut().push((icon, r));
    }
}
