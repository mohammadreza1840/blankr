//! Writing H.264 into a fragmented MP4 with Media Foundation. Pictures go to the
//! encoder as graphics textures where the computer supports it, and as memory
//! otherwise.

use std::path::Path;
use std::time::Duration;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncVideoForceKeyFrame, ICodecAPI, IMF2DBuffer, IMFAttributes, IMFDXGIBuffer, IMFDXGIDeviceManager,
    IMFMediaType, IMFSample, IMFSinkWriter, IMFVideoSampleAllocatorEx, MF_E_SAMPLEALLOCATOR_EMPTY, MF_LOW_LATENCY,
    MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MAX_KEYFRAME_SPACING, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SA_D3D11_BINDFLAGS, MF_SA_D3D11_USAGE, MF_SINK_WRITER_D3D_MANAGER,
    MF_TRANSCODE_CONTAINERTYPE, MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateVideoSampleAllocatorEx, MFMediaType_Video, MFTranscodeContainerType_FMPEG4,
    MFVideoFormat_ARGB32, MFVideoFormat_H264, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
    MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, eAVEncH264VProfile_High,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, Interface, Result};

use super::picture::{Capture, Graphics};
use super::video::Output;
use crate::{FRAME_RATE, bit_rate};

/// How pictures reach the encoder.
enum Route {
    /// Textures from a pool; nothing leaves the graphics processor.
    Textures(IMFVideoSampleAllocatorEx),
    /// Copied to memory, for computers without that.
    Memory { drawn: ID3D11Texture2D, readable: ID3D11Texture2D },
}

/// How often a complete picture is asked for, in units of 100 nanoseconds. A recording
/// cut off by a crash survives up to the last one, however still the screen was.
const KEY_FRAME_EVERY: i64 = 20_000_000;

pub struct Encoder {
    writer: IMFSinkWriter,
    /// The encoder's own controls, where it offers them.
    controls: Option<ICodecAPI>,
    /// When a complete picture was last asked for.
    key_frame: i64,
    route: Route,
    size: (u32, u32),
    /// The picture not yet written, because how long it lasts is not yet known.
    held: Option<(IMFSample, i64)>,
    /// Closed last: fields are dropped in this order.
    _file: Output,
}

fn pair(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn video_type(format: &GUID, (width, height): (u32, u32)) -> Result<IMFMediaType> {
    // SAFETY: attributes set on a new media type.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, format)?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(FRAME_RATE, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        Ok(kind)
    }
}

fn writer(path: &Path, manager: Option<&IMFDXGIDeviceManager>) -> Result<(Output, IMFSinkWriter)> {
    // SAFETY: attributes of the documented types.
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 4)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        // Pictures reach the file as they come, instead of waiting inside the encoder.
        attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
        // Written in pieces: what is on disk plays even if the program dies.
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_FMPEG4)?;
        if let Some(manager) = manager {
            attributes.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, manager)?;
        }
        let file = Output::create(path)?;
        let writer = file.writer(&attributes)?;
        Ok((file, writer))
    }
}

/// Sets up the one video stream, taking pictures in `input` format.
fn stream(writer: &IMFSinkWriter, input: &IMFMediaType, size: (u32, u32)) -> Result<()> {
    let output = video_type(&MFVideoFormat_H264, size)?;
    // SAFETY: attributes of the documented types, then the writer's setup calls in
    // their order.
    unsafe {
        output.SetUINT32(&MF_MT_AVG_BITRATE, bit_rate(size))?;
        output.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, 2 * FRAME_RATE)?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        output.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        output.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        output.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        writer.AddStream(&output)?;
        writer.SetInputMediaType(0, input, None)?;
        writer.BeginWriting()
    }
}

/// A writer ready for pictures, the file it writes and how pictures reach it. The
/// file comes first so that, if setting up fails part way, the writer goes before it.
type Ready = (Output, IMFSinkWriter, Route);

fn textures(graphics: &Graphics, path: &Path, size: (u32, u32)) -> Result<Ready> {
    // SAFETY: the manager is given the device it will share; the allocator is created,
    // given the manager and initialised before use.
    unsafe {
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(Error::empty)?;
        manager.ResetDevice(&graphics.device, token)?;
        let (file, writer) = writer(path, Some(&manager))?;
        let input = video_type(&MFVideoFormat_ARGB32, size)?;
        stream(&writer, &input, size)?;
        let mut allocator = std::ptr::null_mut();
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut allocator)?;
        let allocator = IMFVideoSampleAllocatorEx::from_raw(allocator);
        allocator.SetDirectXManager(&manager)?;
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 2)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        attributes.SetUINT32(&MF_SA_D3D11_BINDFLAGS, D3D11_BIND_RENDER_TARGET.0 as u32)?;
        attributes.SetUINT32(&MF_SA_D3D11_USAGE, 0)?;
        allocator.InitializeSampleAllocatorEx(2, 12, &attributes, &input)?;
        Ok((file, writer, Route::Textures(allocator)))
    }
}

fn memory(graphics: &Graphics, path: &Path, (width, height): (u32, u32)) -> Result<Ready> {
    let (file, writer) = writer(path, None)?;
    let input = video_type(&MFVideoFormat_RGB32, (width, height))?;
    // SAFETY: attributes of the documented types.
    unsafe {
        // Rows run from the top down.
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, width * 4)?;
        input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
    }
    stream(&writer, &input, (width, height))?;
    let drawn = graphics.texture(width, height, D3D11_BIND_RENDER_TARGET.0 as u32)?;
    let mut description = D3D11_TEXTURE2D_DESC::default();
    let mut readable = None;
    // SAFETY: a copy of the texture's description, made readable by the processor.
    unsafe {
        drawn.GetDesc(&mut description);
        description.Usage = D3D11_USAGE_STAGING;
        description.BindFlags = 0;
        description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        graphics.device.CreateTexture2D(&description, None, Some(&mut readable))?;
    }
    let readable = readable.ok_or_else(Error::empty)?;
    Ok((file, writer, Route::Memory { drawn, readable }))
}

fn controls(writer: &IMFSinkWriter) -> Option<ICodecAPI> {
    let mut found = std::ptr::null_mut();
    // SAFETY: asks for the encoder of the one stream; a pointer returned is owned.
    unsafe {
        writer.GetServiceForStream(0, &GUID::zeroed(), &ICodecAPI::IID, &mut found).ok()?;
        Some(ICodecAPI::from_raw(found))
    }
}

impl Encoder {
    pub fn new(graphics: &Graphics, path: &Path, size: (u32, u32)) -> Result<Encoder> {
        let direct = if graphics.video { textures(graphics, path, size).ok() } else { None };
        let (file, writer, route) = match direct {
            Some(ready) => ready,
            None => memory(graphics, path, size)?,
        };
        let controls = controls(&writer);
        Ok(Encoder { writer, controls, key_frame: 0, route, size, held: None, _file: file })
    }

    /// Adds the newest picture at `at` from the start.
    pub fn add(&mut self, capture: &mut Capture, at: Duration) -> Result<()> {
        let Some(sample) = self.sample(capture)? else { return Ok(()) };
        // Times are in units of 100 nanoseconds and must move forward.
        let mut time = (at.as_nanos() / 100) as i64;
        if let Some((_, before)) = &self.held {
            time = time.max(before + 10_000);
        }
        // SAFETY: setting a new sample's time.
        unsafe { sample.SetSampleTime(time)? };
        self.write_held(time)?;
        self.held = Some((sample, time));
        Ok(())
    }

    fn write_held(&mut self, until: i64) -> Result<()> {
        if let Some((sample, from)) = self.held.take() {
            if from - self.key_frame >= KEY_FRAME_EVERY
                && let Some(controls) = &self.controls
            {
                self.key_frame = from;
                // SAFETY: a documented setting taking this type. An encoder that refuses
                // it still makes complete pictures at its own pace.
                let _ = unsafe { controls.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) };
            }
            // SAFETY: the sample is complete, and the writer has begun.
            unsafe {
                sample.SetSampleDuration((until - from).max(1))?;
                self.writer.WriteSample(0, &sample)?;
            }
        }
        Ok(())
    }

    /// The newest picture as a sample; nothing if the encoder still holds all textures.
    fn sample(&mut self, capture: &mut Capture) -> Result<Option<IMFSample>> {
        let (width, height) = self.size;
        match &self.route {
            Route::Textures(allocator) => {
                // SAFETY: the allocator was initialised for textures of this size.
                unsafe {
                    let sample = match allocator.AllocateSample() {
                        Ok(sample) => sample,
                        Err(error) if error.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
                        Err(error) => return Err(error),
                    };
                    let buffer = sample.GetBufferByIndex(0)?;
                    let mut texture = std::ptr::null_mut();
                    buffer.cast::<IMFDXGIBuffer>()?.GetResource(&ID3D11Texture2D::IID, &mut texture)?;
                    let texture = ID3D11Texture2D::from_raw(texture);
                    capture.draw(&texture, self.size)?;
                    let length = buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
                    buffer.SetCurrentLength(length)?;
                    Ok(Some(sample))
                }
            }
            Route::Memory { drawn, readable } => {
                capture.draw(drawn, self.size)?;
                let row = width as usize * 4;
                let bytes = row * height as usize;
                // SAFETY: the mapped rows are `RowPitch` apart and at least `row` long;
                // the buffer holds `bytes`.
                unsafe {
                    let context = &capture.graphics.context;
                    context.CopyResource(readable, drawn);
                    let buffer = MFCreateMemoryBuffer(bytes as u32)?;
                    let mut to = std::ptr::null_mut();
                    buffer.Lock(&mut to, None, None)?;
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    if let Err(error) = context.Map(readable, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) {
                        let _ = buffer.Unlock();
                        return Err(error);
                    }
                    for y in 0..height as usize {
                        let from = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                        std::ptr::copy_nonoverlapping(from, to.add(y * row), row);
                    }
                    context.Unmap(readable, 0);
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(bytes as u32)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    Ok(Some(sample))
                }
            }
        }
    }

    /// Writes the last picture, lasting until `end`, and closes the file.
    pub fn finish(&mut self, end: Duration) -> Result<()> {
        let end = (end.as_nanos() / 100) as i64;
        self.write_held(end)?;
        // SAFETY: nothing is written after this.
        unsafe { self.writer.Finalize() }
    }
}
