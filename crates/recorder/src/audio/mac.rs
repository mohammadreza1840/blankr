//! The microphone on macOS: AVCaptureSession hands over the sound, already as the
//! samples that are kept, and AVAudioFile encodes the finished recording.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection,
    AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVMediaTypeAudio, AVURLAsset,
};
use objc2_avf_audio::{
    AVAudioFile, AVAudioPCMBuffer, AVEncoderBitRateKey, AVFormatIDKey, AVLinearPCMBitDepthKey,
    AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey, AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey,
    AVSampleRateKey,
};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{NSActivityOptions, NSDictionary, NSError, NSNumber, NSProcessInfo, NSString};

use super::{Access, BIT_RATE, Problem, RATE, Tape};
use crate::{mac, text};

/// Core Audio's names for plain samples, "lpcm", and for AAC, "aac ".
const LINEAR_PCM: u32 = 0x6C70_636D;
const AAC: u32 = 0x6161_6320;

pub(super) fn access() -> Access {
    // SAFETY: the framework's own media type; a query.
    let status = unsafe { AVMediaTypeAudio.map(|audio| AVCaptureDevice::authorizationStatusForMediaType(audio)) };
    match status {
        Some(AVAuthorizationStatus::Authorized) => Access::Allowed,
        Some(AVAuthorizationStatus::NotDetermined) => Access::Ask,
        _ => Access::Denied,
    }
}

pub(super) fn ask(then: impl FnOnce(bool) + Send + 'static) {
    let then = Mutex::new(Some(then));
    let answer = RcBlock::new(move |granted: Bool| {
        let then = then.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(then) = then {
            let granted = granted.as_bool();
            post(move || then(granted));
        }
    });
    // SAFETY: the framework's own media type, and a block taking the argument the method
    // passes. The panel's Info.plist says why it asks, as the system requires.
    unsafe {
        if let Some(audio) = AVMediaTypeAudio {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &answer);
        }
    }
}

/// Events are heard on the main thread.
pub(super) fn post(action: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(action);
}

/// The capture, used from its own queue only.
struct Capture(Retained<AVCaptureSession>);

// SAFETY: a capture session may be started and stopped from any one queue.
unsafe impl Send for Capture {}
// SAFETY: it is only touched on the serial queue in `Microphone`.
unsafe impl Sync for Capture {}

/// The default microphone, open for as long as this lives.
pub(super) struct Microphone {
    capture: Arc<Capture>,
    /// Starting and stopping take a moment, and happen here in order.
    control: DispatchRetained<DispatchQueue>,
    /// Kept because the output does not keep it.
    _receiver: Retained<Receiver>,
    /// Keeps the Mac from sleeping on its own and this program responsive.
    activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

// SAFETY: the objects are only used through the serial queue, or are not used at all
// until this is dropped, which happens once.
unsafe impl Send for Microphone {}

impl Microphone {
    pub(super) fn start(tape: Arc<Tape>) -> Result<Microphone, Problem> {
        if access() != Access::Allowed {
            return Err(Problem::Denied);
        }
        let none = || Problem::Failed(text::NO_MICROPHONE.to_owned());
        // SAFETY: plain calls on the framework's objects, with arguments of their
        // documented types.
        unsafe {
            let audio = AVMediaTypeAudio.ok_or_else(none)?;
            let device = AVCaptureDevice::defaultDeviceWithMediaType(audio).ok_or_else(none)?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
                .map_err(|e| Problem::Failed(e.localizedDescription().to_string()))?;
            let session = AVCaptureSession::new();
            let output = AVCaptureAudioDataOutput::new();
            let settings = settings().ok_or_else(none)?;
            output.setAudioSettings(Some(&settings));
            let receiver = Receiver::new(tape);
            let samples = DispatchQueue::new("blankr.microphone.samples", None);
            output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*receiver)), Some(&samples));
            if !session.canAddInput(&input) || !session.canAddOutput(&output) {
                return Err(Problem::Failed("This microphone can\u{2019}t be recorded.".to_owned()));
            }
            session.addInput(&input);
            session.addOutput(&output);
            let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiated | NSActivityOptions::IdleSystemSleepDisabled,
                &NSString::from_str("Recording sound"),
            );
            let capture = Arc::new(Capture(session));
            let control = DispatchQueue::new("blankr.microphone", None);
            let starting = capture.clone();
            control.exec_async(move || starting.0.startRunning());
            Ok(Microphone { capture, control, _receiver: receiver, activity })
        }
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        let capture = self.capture.clone();
        // SAFETY: stops what `start` started, after it has started.
        self.control.exec_sync(move || unsafe { capture.0.stopRunning() });
        // SAFETY: this is the object `beginActivity` returned, ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.activity) };
    }
}

/// Asks for one channel of 16-bit samples, whatever the microphone gives.
fn settings() -> Option<Retained<NSDictionary<NSString, AnyObject>>> {
    // SAFETY: the framework's own keys.
    let keys = unsafe {
        [
            AVFormatIDKey?,
            AVSampleRateKey?,
            AVNumberOfChannelsKey?,
            AVLinearPCMBitDepthKey?,
            AVLinearPCMIsFloatKey?,
            AVLinearPCMIsBigEndianKey?,
            AVLinearPCMIsNonInterleaved?,
        ]
    };
    let values = [
        NSNumber::new_u32(LINEAR_PCM),
        NSNumber::new_f64(f64::from(RATE)),
        NSNumber::new_u32(1),
        NSNumber::new_u32(16),
        NSNumber::new_bool(false),
        NSNumber::new_bool(false),
        NSNumber::new_bool(false),
    ];
    Some(dictionary(&keys, &values))
}

fn dictionary(keys: &[&NSString], values: &[Retained<NSNumber>]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let values: Vec<&AnyObject> = values.iter().map(|v| -> &AnyObject { v }).collect();
    NSDictionary::from_slices(keys, &values)
}

define_class!(
    /// Receives the microphone's sound.
    // SAFETY: NSObject has no subclassing requirements, and this does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "BlankrMicrophoneReceiver"]
    #[ivars = Arc<Tape>]
    struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for Receiver {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(&self, _output: &AVCaptureOutput, buffer: &CMSampleBuffer, _from: &AVCaptureConnection) {
            // SAFETY: reads the buffer's bytes into memory of the size asked for.
            unsafe {
                let Some(block) = buffer.data_buffer() else { return };
                let mut samples = vec![0i16; block.data_length() / 2];
                let Some(to) = NonNull::new(samples.as_mut_ptr().cast::<c_void>()) else { return };
                if !samples.is_empty() && block.copy_data_bytes(0, samples.len() * 2, to) == 0 {
                    self.ivars().hear(&samples);
                }
            }
        }
    }
);

impl Receiver {
    fn new(tape: Arc<Tape>) -> Retained<Receiver> {
        let this = Receiver::alloc().set_ivars(tape);
        // SAFETY: calls NSObject's initialiser on a newly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

pub(super) fn encode(wav: &Path, m4a: &Path) -> Result<(), String> {
    // SAFETY: the framework's own keys.
    let keys = unsafe { [AVFormatIDKey, AVSampleRateKey, AVNumberOfChannelsKey, AVEncoderBitRateKey] };
    let keys: Option<Vec<&NSString>> = keys.into_iter().map(|key| key.map(|k| -> &NSString { k })).collect();
    let values =
        [NSNumber::new_u32(AAC), NSNumber::new_f64(f64::from(RATE)), NSNumber::new_u32(1), NSNumber::new_u32(BIT_RATE)];
    let settings = dictionary(&keys.ok_or("This Mac cannot encode sound.")?, &values);
    // A file is finished when it is let go of, which the pool makes sure happens here.
    autoreleasepool(|_| {
        write(wav, m4a, &settings)
            .map_err(|e| format!("The recording couldn\u{2019}t be saved ({}).", e.localizedDescription()))
    })
}

fn write(wav: &Path, m4a: &Path, settings: &NSDictionary<NSString, AnyObject>) -> Result<(), Retained<NSError>> {
    // SAFETY: the buffer is made in the format the first file reads, which is also what
    // the second takes: 32-bit samples, as many a second and as many channels.
    unsafe {
        let from = AVAudioFile::initForReading_error(AVAudioFile::alloc(), &mac::file_url(wav))?;
        let to = AVAudioFile::initForWriting_settings_error(AVAudioFile::alloc(), &mac::file_url(m4a), settings)?;
        let piece = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(
            AVAudioPCMBuffer::alloc(),
            &from.processingFormat(),
            RATE / 2,
        )
        .expect("room for half a second of sound");
        while from.framePosition() < from.length() {
            from.readIntoBuffer_error(&piece)?;
            if piece.frameLength() == 0 {
                break;
            }
            to.writeFromBuffer_error(&piece)?;
        }
    }
    Ok(())
}

pub(super) fn describe(file: &Path) -> Option<f64> {
    // SAFETY: reads a property of a local file.
    #[allow(deprecated)]
    let seconds = unsafe { AVURLAsset::URLAssetWithURL_options(&mac::file_url(file), None).duration().seconds() };
    (seconds > 0.0).then_some(seconds)
}
