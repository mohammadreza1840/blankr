//! Reading videos back: turning an unfinished recording into an ordinary MP4, and
//! saying what a video holds.

use std::path::Path;

#[cfg(feature = "test-hooks")]
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFSinkWriter, IMFSourceReader, MF_ACCESSMODE_READWRITE, MF_FILEFLAGS_NONE,
    MF_MT_FRAME_SIZE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_OPENMODE_DELETE_IF_EXIST,
    MF_PD_DURATION, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_TRANSCODE_CONTAINERTYPE, MFCreateAttributes, MFCreateFile, MFCreateSinkWriterFromURL,
    MFCreateSourceReaderFromURL, MFTranscodeContainerType_MPEG4, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT709,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToUInt64;
use windows::core::{Error, HSTRING, PCWSTR, Result};

use super::Media;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// A file being written. Writers don't let go of a file they opened themselves when
/// they are released, so the program opens each one and closes it. Whatever writes
/// to it must be dropped first.
pub(crate) struct Output(IMFByteStream);

impl Output {
    pub(crate) fn create(path: &Path) -> Result<Output> {
        let path = HSTRING::from(path.as_os_str());
        // SAFETY: creates a local file.
        let file =
            unsafe { MFCreateFile(MF_ACCESSMODE_READWRITE, MF_OPENMODE_DELETE_IF_EXIST, MF_FILEFLAGS_NONE, &path)? };
        Ok(Output(file))
    }

    /// A writer into this file; `attributes` say what kind of file to make.
    pub(crate) fn writer(&self, attributes: &IMFAttributes) -> Result<IMFSinkWriter> {
        // SAFETY: the stream stays open until this is dropped.
        unsafe { MFCreateSinkWriterFromURL(PCWSTR::null(), &self.0, attributes) }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: nothing is written after this.
        let _ = unsafe { self.0.Close() };
    }
}

/// Says which step of handling a video failed, in test builds.
fn step<T>(name: &str, result: Result<T>) -> Result<T> {
    #[cfg(feature = "test-hooks")]
    if let Err(error) = &result {
        eprintln!("video: {name}: {error}");
    }
    #[cfg(not(feature = "test-hooks"))]
    let _ = name;
    result
}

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

fn copy(from: &Path, to: &Path) -> Result<()> {
    let reader = step("opening the recording", open(from))?;
    // SAFETY: the source's own format is used for the stream on both sides, so the
    // writer copies the samples as they are.
    unsafe {
        let kind = step("reading its format", reader.GetNativeMediaType(VIDEO, 0))?;
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        // The index goes at the end. Asking for it at the front gives a file whose
        // index points to the wrong places.
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        // The colour space the pictures were encoded in, which the copy would lose.
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        let file = step("creating the video", Output::create(to))?;
        let writer = step("creating the writer", file.writer(&attributes))?;
        let stream = step("adding the pictures", writer.AddStream(&kind))?;
        step("describing them", writer.SetInputMediaType(stream, &kind, None))?;
        step("beginning", writer.BeginWriting())?;
        let mut copied = 0u32;
        loop {
            let (mut flags, mut sample) = (0u32, None);
            if let Err(error) = reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample)) {
                // A recording cut off by a crash ends in an incomplete piece.
                if copied == 0 {
                    return step("reading a picture", Err(error));
                }
                break;
            }
            if let Some(sample) = sample {
                step("writing a picture", writer.WriteSample(stream, &sample))?;
                copied += 1;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        if copied == 0 {
            return Err(Error::empty());
        }
        let finished = step("finishing", writer.Finalize());
        // Before the file it writes to is closed.
        drop(writer);
        finished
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
    let _media = Media::start().ok()?;
    step("reading a pixel", read_pixel(video, seconds, x, y)).ok()
}

#[cfg(feature = "test-hooks")]
fn read_pixel(video: &Path, seconds: f64, x: f64, y: f64) -> Result<(u8, u8, u8)> {
    use windows::Win32::Media::MediaFoundation::{
        IMF2DBuffer, MF_MT_DEFAULT_STRIDE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MFCreateMediaType, MFMediaType_Video, MFVideoFormat_RGB32,
    };
    use windows::core::Interface;

    // SAFETY: asks the reader to decode to RGB32 and reads within the locked picture.
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let path = HSTRING::from(video.as_os_str());
        let reader = step("opening", MFCreateSourceReaderFromURL(&path, &attributes))?;
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        step("asking for colours", reader.SetCurrentMediaType(VIDEO, None, &kind))?;
        let decoded = reader.GetCurrentMediaType(VIDEO)?;
        let size = decoded.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (width, height) = ((size >> 32) as u32, size as u32);
        // The last picture that begins no later than the moment asked for.
        let until = (seconds * 1e7) as i64;
        let mut shown = None;
        loop {
            let (mut flags, mut at, mut sample) = (0u32, 0i64, None);
            step("decoding", reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)))?;
            if let Some(sample) = sample {
                if at > until && shown.is_some() {
                    break;
                }
                shown = Some(sample);
                if at > until {
                    break;
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        let failed = |why: String| Error::new(E_FAIL, why);
        let shown = shown.ok_or_else(|| failed("no picture could be decoded".to_owned()))?;
        let buffer = step("gathering the picture", shown.ConvertToContiguousBuffer())?;
        let (column, row) = ((x * f64::from(width - 1)) as isize, (y * f64::from(height - 1)) as isize);
        let color = |at: *const u8| (*at.add(2), *at.add(1), *at);
        // Through the two-dimensional interface the first row is the top one.
        if let Ok(picture) = buffer.cast::<IMF2DBuffer>() {
            let (mut start, mut pitch) = (std::ptr::null_mut(), 0i32);
            picture.Lock2D(&mut start, &mut pitch)?;
            let found = color(start.offset(row * pitch as isize + column * 4));
            picture.Unlock2D()?;
            return Ok(found);
        }
        // Plain memory: a negative stride says the rows run from the bottom up.
        let stride = decoded.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(width as i32 * 4, |s| s as i32);
        let from_top = if stride < 0 { height as isize - 1 - row } else { row };
        let place = from_top * (stride as isize).abs() + column * 4;
        let (mut start, mut room, mut length) = (std::ptr::null_mut(), 0u32, 0u32);
        buffer.Lock(&mut start, Some(&mut room), Some(&mut length))?;
        let found = (place >= 0 && place + 4 <= room as isize).then(|| color(start.offset(place)));
        buffer.Unlock()?;
        found.ok_or_else(|| {
            failed(format!("byte {place} of {length} (room {room}), {width} x {height}, rows {stride} apart"))
        })
    }
}
