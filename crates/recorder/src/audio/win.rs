//! The microphone on Windows: WASAPI hands over the sound, converted by Windows to the
//! samples that are kept, and Media Foundation encodes the finished recording. One
//! thread reads the microphone, only while recording.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSourceReader, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READER_MEDIASOURCE, MF_TRANSCODE_CONTAINERTYPE,
    MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSourceReaderFromURL, MFMediaType_Audio, MFTranscodeContainerType_MPEG4,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToUInt64;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::core::{Error, GUID, HRESULT, HSTRING, Result};

use super::{Access, BIT_RATE, HEADER, Problem, RATE, Tape};
use crate::text;
use crate::win::Media;
use crate::win::video::Output;

/// Windows' answer when there is no such device.
const NOT_FOUND: HRESULT = HRESULT(0x8007_0490_u32 as i32);
/// How much sound Windows holds while this program is busy, in units of 100 nanoseconds.
const BUFFER: i64 = 10_000_000;
/// How often the sound is collected.
const COLLECT: Duration = Duration::from_millis(20);
/// How long opening the microphone may take before it is given up.
const OPENING: Duration = Duration::from_secs(10);

/// Windows asks for no permission; a refusal is found when the microphone is opened.
pub(super) fn access() -> Access {
    Access::Allowed
}

pub(super) fn ask(then: impl FnOnce(bool) + Send + 'static) {
    then(true);
}

/// Whoever listens passes events on to its own thread.
pub(super) fn post(action: impl FnOnce() + Send + 'static) {
    action();
}

/// The default microphone, open for as long as this lives.
pub(super) struct Microphone {
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Microphone {
    pub(super) fn start(tape: Arc<Tape>) -> std::result::Result<Microphone, Problem> {
        let (stop, stopped) = channel::<()>();
        let (ready, opened) = channel();
        let thread = std::thread::Builder::new()
            .name("microphone".to_owned())
            .spawn(move || {
                // SAFETY: paired with the call at the end of this thread.
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                match open() {
                    Ok((client, capture)) => {
                        let _ = ready.send(Ok(()));
                        // SAFETY: keeps the computer awake until reset below.
                        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                        // Until told to stop, or the microphone goes away.
                        loop {
                            let ending = !matches!(stopped.recv_timeout(COLLECT), Err(RecvTimeoutError::Timeout));
                            if collect(&capture, &tape).is_err() {
                                tape.fail(text::MICROPHONE_GONE);
                                break;
                            }
                            if ending {
                                break;
                            }
                        }
                        // SAFETY: stops what `open` started and lets the computer sleep.
                        unsafe {
                            let _ = client.Stop();
                            SetThreadExecutionState(ES_CONTINUOUS);
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(problem(&error)));
                    }
                }
                if com {
                    // SAFETY: after everything made with COM here has been released.
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| Problem::Failed(e.to_string()))?;
        match opened.recv_timeout(OPENING) {
            Ok(Ok(())) => Ok(Microphone { stop, thread: Some(thread) }),
            Ok(Err(problem)) => Err(problem),
            // Giving up drops `stop`, which ends the thread if it gets going after all.
            Err(RecvTimeoutError::Timeout) => Err(Problem::Failed(text::MICROPHONE_NOT_ANSWERING.to_owned())),
            Err(RecvTimeoutError::Disconnected) => Err(Problem::Failed("Recording couldn\u{2019}t start.".to_owned())),
        }
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn problem(error: &Error) -> Problem {
    // Switched off under Privacy & security.
    if error.code() == E_ACCESSDENIED {
        Problem::Denied
    } else if error.code() == NOT_FOUND {
        Problem::Failed(text::NO_MICROPHONE.to_owned())
    } else if error.code() == AUDCLNT_E_DEVICE_IN_USE {
        Problem::Failed(text::MICROPHONE_BUSY.to_owned())
    } else {
        Problem::Failed(format!("The microphone couldn\u{2019}t be opened ({}).", reason(error)))
    }
}

/// What Windows says about an error; for many of the sound system's it has only a number.
fn reason(error: &Error) -> String {
    let message = error.message();
    if message.is_empty() { format!("error 0x{:08X}", error.code().0) } else { message }
}

/// Starts the default microphone, giving one channel of 16-bit samples at [`RATE`].
fn open() -> Result<(IAudioClient, IAudioCaptureClient)> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    // SAFETY: the documented order of calls, with a format that outlives them.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eCapture, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        // Windows resamples and mixes down from whatever the microphone gives.
        let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, convert, BUFFER, 0, &format, None)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok((client, capture))
    }
}

/// Puts everything that has arrived on the tape.
fn collect(capture: &IAudioCaptureClient, tape: &Tape) -> Result<()> {
    // SAFETY: each buffer holds `frames` samples until it is released.
    unsafe {
        while capture.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                tape.hear(&vec![0; frames as usize]);
            } else {
                tape.hear(std::slice::from_raw_parts(data.cast::<i16>(), frames as usize));
            }
            capture.ReleaseBuffer(frames)?;
        }
    }
    Ok(())
}

fn audio_type(format: &GUID, bytes_a_second: u32) -> Result<IMFMediaType> {
    // SAFETY: attributes set on a new media type.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, format)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1)?;
        kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_a_second)?;
        Ok(kind)
    }
}

pub(super) fn encode(wav: &Path, m4a: &Path) -> std::result::Result<(), String> {
    let _media = Media::start()?;
    let explain = |why: String| format!("The recording couldn\u{2019}t be saved ({why}).");
    let mut sound = File::open(wav).map_err(|e| explain(e.to_string()))?;
    sound.seek(SeekFrom::Start(HEADER)).map_err(|e| explain(e.to_string()))?;
    write(&mut sound, m4a).map_err(|e| explain(reason(&e)))
}

/// Encodes the samples read from `sound` into an M4A.
fn write(sound: &mut File, to: &Path) -> Result<()> {
    // A tenth of a second at a time.
    let mut piece = vec![0u8; RATE as usize / 10 * 2];
    // SAFETY: the writer's calls in their order, with attributes of the documented
    // types; each buffer is as long as what is copied into it.
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(Error::empty)?;
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        let file = Output::create(to)?;
        let writer = file.writer(&attributes)?;
        let stream = writer.AddStream(&audio_type(&MFAudioFormat_AAC, BIT_RATE / 8)?)?;
        let input = audio_type(&MFAudioFormat_PCM, RATE * 2)?;
        input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2)?;
        input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        writer.SetInputMediaType(stream, &input, None)?;
        writer.BeginWriting()?;
        let mut written = 0u64;
        loop {
            let mut length = 0;
            while length < piece.len() {
                match sound.read(&mut piece[length..]) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => length += read,
                }
            }
            let length = length & !1;
            if length == 0 {
                break;
            }
            let buffer = MFCreateMemoryBuffer(length as u32)?;
            let mut into = std::ptr::null_mut();
            buffer.Lock(&mut into, None, None)?;
            std::ptr::copy_nonoverlapping(piece.as_ptr(), into, length);
            buffer.Unlock()?;
            buffer.SetCurrentLength(length as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            // Times are in units of 100 nanoseconds.
            let time = |samples: u64| (samples * 10_000_000 / u64::from(RATE)) as i64;
            let samples = length as u64 / 2;
            sample.SetSampleTime(time(written))?;
            sample.SetSampleDuration(time(written + samples) - time(written))?;
            writer.WriteSample(stream, &sample)?;
            written += samples;
        }
        let finished = writer.Finalize();
        // Before the file it writes to is closed.
        drop(writer);
        finished
    }
}

pub(super) fn describe(file: &Path) -> Option<f64> {
    let _media = Media::start().ok()?;
    // SAFETY: reads a property of a local file.
    unsafe {
        let reader: IMFSourceReader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None).ok()?;
        let duration = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
        let duration = PropVariantToUInt64(&duration).ok()?;
        Some(duration as f64 / 1e7)
    }
}
