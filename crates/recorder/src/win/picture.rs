//! Getting pictures of the screen, and cutting and scaling them to the video's size.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_INTERPOLATION_MODE_LINEAR, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoDevice,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Error, IInspectable, Interface, Result, factory};

use crate::{Area, Request};

/// The graphics device everything draws with.
pub struct Graphics {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// A real graphics processor that can feed the video encoder directly.
    pub video: bool,
}

impl Graphics {
    fn new() -> Result<Graphics> {
        let create = |kind: D3D_DRIVER_TYPE, flags: D3D11_CREATE_DEVICE_FLAG| -> Result<Graphics> {
            let (mut device, mut context) = (None, None);
            // SAFETY: the out pointers are valid.
            unsafe {
                D3D11CreateDevice(
                    None,
                    kind,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
            }
            let (Some(device), Some(context)) = (device, context) else { return Err(Error::empty()) };
            // The encoder uses the device from its own threads.
            // SAFETY: a setting on the new device.
            unsafe { _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
            Ok(Graphics { video: false, device, context })
        };
        let hardware =
            create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT);
        match hardware {
            Ok(mut graphics) => {
                graphics.video = graphics.device.cast::<ID3D11VideoDevice>().is_ok();
                Ok(graphics)
            }
            // Virtual machines and very old drivers.
            Err(_) => create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT)
                .or_else(|_| create(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)),
        }
    }

    /// A texture of the screen's pixel format.
    pub fn texture(&self, width: u32, height: u32, bind: u32) -> Result<ID3D11Texture2D> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: a complete description and a valid out pointer.
        unsafe { self.device.CreateTexture2D(&description, None, Some(&mut texture))? };
        texture.ok_or_else(Error::empty)
    }
}

/// The screen being recorded and its newest picture.
pub struct Capture {
    pub graphics: Graphics,
    device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
    closed: Arc<AtomicBool>,
    drawing: ID2D1DeviceContext,
    area: Option<Area>,
    size: SizeInt32,
    /// A copy of the newest picture, and the same for Direct2D.
    latest: Option<(ID3D11Texture2D, ID2D1Bitmap1)>,
}

fn bitmap(
    drawing: &ID2D1DeviceContext,
    texture: &ID3D11Texture2D,
    options: D2D1_BITMAP_OPTIONS,
) -> Result<ID2D1Bitmap1> {
    let properties = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        ..Default::default()
    };
    // SAFETY: the texture was made on the same device, with matching bind flags.
    unsafe { drawing.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&properties)) }
}

impl Capture {
    pub fn new(request: &Request) -> Result<Capture> {
        // Fails on Windows before version 1903.
        if !GraphicsCaptureSession::IsSupported()? {
            return Err(Error::new(
                windows::Win32::Foundation::E_NOTIMPL,
                "Windows 10 version 1903 or later is needed",
            ));
        }
        let graphics = Graphics::new()?;
        let dxgi: IDXGIDevice = graphics.device.cast()?;
        // SAFETY: wraps the Direct3D device for the capture interface.
        let device: IInspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
        let device: IDirect3DDevice = device.cast()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let monitor = HMONITOR(request.display as usize as *mut _);
        // SAFETY: a monitor handle from the system's own list.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        let size = item.Size()?;
        let closed = Arc::new(AtomicBool::new(false));
        let gone = closed.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            gone.store(true, Ordering::SeqCst);
            Ok(())
        }))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        // Windows 11 can leave out the coloured border around what is captured.
        let _ = session.SetIsBorderRequired(false);
        // SAFETY: Direct2D drawing on the same device.
        let drawing = unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?
        };
        session.StartCapture()?;
        Ok(Capture {
            graphics,
            device,
            pool,
            session,
            _item: item,
            closed,
            drawing,
            area: request.area,
            size,
            latest: None,
        })
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Keeps the newest picture waiting, if any. True if there was one.
    pub fn take_frame(&mut self) -> Result<bool> {
        let mut newest = None;
        // An error means nothing more is waiting.
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else { return Ok(false) };
        let size = frame.ContentSize()?;
        let surface: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the frame's surface is a Direct3D texture.
        let texture: ID3D11Texture2D = unsafe { surface.GetInterface()? };
        let mut description = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: fills the structure.
        unsafe { texture.GetDesc(&mut description) };
        let fits = self.latest.as_ref().is_some_and(|(own, _)| {
            let mut own_description = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: fills the structure.
            unsafe { own.GetDesc(&mut own_description) };
            (own_description.Width, own_description.Height) == (description.Width, description.Height)
        });
        if !fits {
            let own =
                self.graphics.texture(description.Width, description.Height, D3D11_BIND_SHADER_RESOURCE.0 as u32)?;
            let picture = bitmap(&self.drawing, &own, D2D1_BITMAP_OPTIONS_NONE)?;
            self.latest = Some((own, picture));
        }
        if let Some((own, _)) = &self.latest {
            // SAFETY: both textures are the same size and format, on one device.
            unsafe { self.graphics.context.CopyResource(own, &texture) };
        }
        frame.Close()?;
        // The screen's resolution changed: take pictures at the new size.
        if size != self.size && size.Width > 0 && size.Height > 0 {
            self.size = size;
            self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        }
        Ok(true)
    }

    /// Draws the newest picture, or the chosen part of it, to fill `target`, keeping
    /// its shape.
    pub fn draw(&mut self, target: &ID3D11Texture2D, (width, height): (u32, u32)) -> Result<()> {
        let Some((_, picture)) = &self.latest else { return Ok(()) };
        let output = bitmap(&self.drawing, target, D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
        // SAFETY: drawing between bitmaps of one device, within BeginDraw and EndDraw.
        unsafe {
            let whole = picture.GetSize();
            let source = match self.area {
                Some(a) => D2D_RECT_F {
                    left: (a.x as f32).min(whole.width),
                    top: (a.y as f32).min(whole.height),
                    right: ((a.x + a.width) as f32).min(whole.width),
                    bottom: ((a.y + a.height) as f32).min(whole.height),
                },
                None => D2D_RECT_F { left: 0.0, top: 0.0, right: whole.width, bottom: whole.height },
            };
            let (from_width, from_height) =
                ((source.right - source.left).max(1.0), (source.bottom - source.top).max(1.0));
            let (width, height) = (width as f32, height as f32);
            let scale = (width / from_width).min(height / from_height);
            let (mut to_width, mut to_height) = (from_width * scale, from_height * scale);
            // A pixel of rounding is not worth a black line.
            if width - to_width < 2.0 && height - to_height < 2.0 {
                (to_width, to_height) = (width, height);
            }
            let (left, top) = ((width - to_width) / 2.0, (height - to_height) / 2.0);
            let place = D2D_RECT_F { left, top, right: left + to_width, bottom: top + to_height };
            let how = if (scale - 1.0).abs() < 0.01 {
                D2D1_INTERPOLATION_MODE_LINEAR
            } else {
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
            };
            self.drawing.SetTarget(&output);
            self.drawing.BeginDraw();
            self.drawing.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
            self.drawing.DrawBitmap(picture, Some(&place), 1.0, how, Some(&source), None);
            let drawn = self.drawing.EndDraw(None, None);
            self.drawing.SetTarget(None);
            drawn
        }
    }

    pub fn close(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
