//! Reading videos back: turning an unfinished recording into an ordinary MP4, and
//! saying what a video holds.

use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_SHARING_VIOLATION};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSourceReader, MF_MPEG4SINK_MOOV_BEFORE_MDAT, MF_MT_FRAME_SIZE, MF_PD_DURATION,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_TRANSCODE_CONTAINERTYPE, MFCreateAttributes, MFCreateSinkWriterFromURL, MFCreateSourceReaderFromURL,
    MFTranscodeContainerType_MPEG4,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToUInt64;
use windows::core::{Error, HSTRING, Result};

use super::Media;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn open(path: &Path) -> Result<IMFSourceReader> {
    // SAFETY: opens a local file.
    unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None) }
}

/// Copies the pictures of an unfinished recording into an ordinary MP4 without
/// encoding them again.
pub fn recover(unfinished: &Path, video: &Path) -> std::result::Result<(), String> {
    let _media = Media::start()?;
    copy(unfinished, video).map_err(|e| format!("The recording couldn\u{2019}t be read ({}).", e.message()))
}

/// Opens a recording just written, giving whatever still holds it a moment to let go.
fn open_when_free(path: &Path) -> Result<IMFSourceReader> {
    let busy = [E_ACCESSDENIED, ERROR_SHARING_VIOLATION.to_hresult()];
    for _ in 0..30 {
        match open(path) {
            Err(error) if busy.contains(&error.code()) => std::thread::sleep(Duration::from_millis(100)),
            other => return other,
        }
    }
    open(path)
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    let reader = open_when_free(from)?;
    // SAFETY: the source's own format is used for the stream on both sides, so the
    // writer copies the samples as they are.
    unsafe {
        let kind = reader.GetNativeMediaType(VIDEO, 0)?;
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 2)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        // The index at the front, so the video starts at once when sent over the web.
        attributes.SetUINT32(&MF_MPEG4SINK_MOOV_BEFORE_MDAT, 1)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(to.as_os_str()), None, &attributes)?;
        let stream = writer.AddStream(&kind)?;
        writer.SetInputMediaType(stream, &kind, None)?;
        writer.BeginWriting()?;
        let mut copied = 0u32;
        loop {
            let (mut flags, mut sample) = (0u32, None);
            if let Err(error) = reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample)) {
                // A recording cut off by a crash ends in an incomplete piece.
                if copied == 0 {
                    return Err(error);
                }
                break;
            }
            if let Some(sample) = sample {
                writer.WriteSample(stream, &sample)?;
                copied += 1;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        if copied == 0 {
            return Err(Error::empty());
        }
        writer.Finalize()
    }
}

/// A video's width, height and length in seconds.
pub fn describe(video: &Path) -> Option<(u32, u32, f64)> {
    let _media = Media::start().ok()?;
    let reader = open(video).ok()?;
    // SAFETY: reads properties of the opened file.
    unsafe {
        let size = reader.GetNativeMediaType(VIDEO, 0).ok()?.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let duration = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
        let duration = PropVariantToUInt64(&duration).ok()?;
        Some(((size >> 32) as u32, size as u32, duration as f64 / 1e7))
    }
}

/// The colour, as red, green and blue, at a place in the picture shown `seconds` into a
/// video; the place is given as fractions of its width and height. For tests, which
/// check that what was on screen is in the video, the right way up.
#[cfg(feature = "test-hooks")]
pub fn pixel_at(video: &Path, seconds: f64, x: f64, y: f64) -> Option<(u8, u8, u8)> {
    use windows::Win32::Media::MediaFoundation::{
        IMF2DBuffer, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MFCreateMediaType,
        MFMediaType_Video, MFVideoFormat_RGB32,
    };
    use windows::core::Interface;

    let _media = Media::start().ok()?;
    // SAFETY: asks the reader to decode to RGB32 and reads within the locked picture.
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1).ok()?;
        let attributes = attributes?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).ok()?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(video.as_os_str()), &attributes).ok()?;
        let kind = MFCreateMediaType().ok()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
        reader.SetCurrentMediaType(VIDEO, None, &kind).ok()?;
        let size = reader.GetCurrentMediaType(VIDEO).ok()?.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let (width, height) = ((size >> 32) as u32, size as u32);
        // The last picture that begins no later than the moment asked for.
        let until = (seconds * 1e7) as i64;
        let mut shown = None;
        loop {
            let (mut flags, mut at, mut sample) = (0u32, 0i64, None);
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)).ok()?;
            let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            if let Some(sample) = sample {
                if at > until && shown.is_some() {
                    break;
                }
                shown = Some(sample);
                if at > until {
                    break;
                }
            }
            if ended {
                break;
            }
        }
        let buffer = shown?.ConvertToContiguousBuffer().ok()?;
        // Through the two-dimensional interface the first row is the top one.
        let picture: IMF2DBuffer = buffer.cast().ok()?;
        let (mut start, mut pitch) = (std::ptr::null_mut(), 0i32);
        picture.Lock2D(&mut start, &mut pitch).ok()?;
        let (column, row) = ((x * f64::from(width - 1)) as isize, (y * f64::from(height - 1)) as isize);
        let at = start.offset(row * pitch as isize + column * 4);
        let color = (*at.add(2), *at.add(1), *at);
        picture.Unlock2D().ok()?;
        Some(color)
    }
}
