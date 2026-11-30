//! Recording on macOS: ScreenCaptureKit takes the pictures, leaving this program's own
//! windows out, and AVAssetWriter encodes them in hardware. The system scales the
//! picture before it arrives.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::NSScreen;
use objc2_av_foundation::{
    AVAssetExportPresetPassthrough, AVAssetExportSession, AVAssetExportSessionStatus, AVAssetWriter,
    AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus, AVFileTypeMPEG4,
    AVFileTypeQuickTimeMovie, AVMediaTypeVideo, AVURLAsset, AVVideoAverageBitRateKey, AVVideoCodecKey,
    AVVideoCodecTypeH264, AVVideoColorPrimaries_ITU_R_709_2, AVVideoColorPrimariesKey, AVVideoColorPropertiesKey,
    AVVideoCompressionPropertiesKey, AVVideoExpectedSourceFrameRateKey, AVVideoHeightKey,
    AVVideoMaxKeyFrameIntervalDurationKey, AVVideoProfileLevelH264HighAutoLevel, AVVideoProfileLevelKey,
    AVVideoTransferFunction_ITU_R_709_2, AVVideoTransferFunctionKey, AVVideoWidthKey, AVVideoYCbCrMatrix_ITU_R_709_2,
    AVVideoYCbCrMatrixKey,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID, CGPreflightScreenCaptureAccess,
    CGRequestScreenCaptureAccess, kCGColorSpaceSRGB, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{CVPixelBuffer, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{NSActivityOptions, NSArray, NSDictionary, NSError, NSNumber, NSProcessInfo, NSString, NSURL};
use objc2_screen_capture_kit::{
    SCContentFilter, SCFrameStatus, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};

use crate::{Clock, Display, Event, FRAME_RATE, LocalTime, Request, bit_rate, deliver};

/// A QuickTime movie, which can be written in readable pieces.
pub const UNFINISHED: &str = "mov";

pub fn local_time() -> LocalTime {
    // SAFETY: both calls fill or read the structure passed to them.
    let t = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut t);
        t
    };
    LocalTime {
        year: t.tm_year + 1900,
        month: t.tm_mon as u32 + 1,
        day: t.tm_mday as u32,
        hour: t.tm_hour as u32,
        minute: t.tm_min as u32,
        second: t.tm_sec as u32,
    }
}

/// How long the system gets to stop capturing, and to finish a file.
const PATIENCE: Duration = Duration::from_secs(20);
/// A still screen sends no pictures; the last one is written again this often, so the
/// file on disk keeps up with the clock.
const HEARTBEAT: Duration = Duration::from_secs(1);

type Listener = Box<dyn Fn(Event) + Send + Sync>;

pub fn displays() -> Vec<Display> {
    let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
    let main = CGMainDisplayID();
    let key = NSString::from_str("NSScreenNumber");
    NSScreen::screens(mtm)
        .iter()
        .filter_map(|screen| {
            let number = screen.deviceDescription().objectForKey(&key)?;
            let id = number.downcast::<NSNumber>().ok()?.unsignedIntValue();
            let (width, height) = pixels(id)?;
            Some(Display {
                id: u64::from(id),
                name: screen.localizedName().to_string(),
                width,
                height,
                main: id == main,
            })
        })
        .collect()
}

/// A screen's size in its own pixels.
fn pixels(display: u32) -> Option<(u32, u32)> {
    let mode = CGDisplayCopyDisplayMode(display)?;
    let width = CGDisplayMode::pixel_width(Some(&mode));
    let height = CGDisplayMode::pixel_height(Some(&mode));
    Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
}

pub fn allowed() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Shows the system's request, which also adds this program to the list in Settings.
/// The system asks only once; afterwards the answer is changed in Settings.
pub fn ask_permission() {
    CGRequestScreenCaptureAccess();
}

/// The capture and the file, used from whichever thread holds the lock.
struct State {
    clock: Option<Clock>,
    paused: bool,
    stream: Option<Retained<SCStream>>,
    /// Kept because the stream does not keep it.
    receiver: Option<Retained<Receiver>>,
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    /// The newest picture, for a still screen and for resuming.
    latest: Option<CFRetained<CVPixelBuffer>>,
    /// When the newest picture in the file belongs, and when it was written.
    written: Option<(Duration, Instant)>,
    /// Keeps the Mac awake and this program responsive.
    activity: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    ending: bool,
}

// SAFETY: these objects may be used from any thread, one at a time, which the mutex
// around `State` ensures.
unsafe impl Send for State {}

struct Shared {
    request: Request,
    state: Mutex<State>,
    outcome: Mutex<Option<Result<PathBuf, String>>>,
    finished: Condvar,
    on_event: Listener,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A recording under way. Dropping it does not end it; call [`Recording::stop`].
pub struct Recording {
    shared: Arc<Shared>,
}

impl Recording {
    pub fn start(request: &Request, on_event: impl Fn(Event) + Send + Sync + 'static) -> Result<Recording, String> {
        let (writer, input, adaptor) = create_writer(&request.unfinished, request.size)?;
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled,
            &NSString::from_str("Recording the screen"),
        );
        let shared = Arc::new(Shared {
            request: request.clone(),
            state: Mutex::new(State {
                clock: None,
                paused: false,
                stream: None,
                receiver: None,
                writer,
                input,
                adaptor,
                latest: None,
                written: None,
                activity: Some(activity),
                ending: false,
            }),
            outcome: Mutex::new(None),
            finished: Condvar::new(),
            on_event: Box::new(on_event),
        });
        begin_capture(&shared);
        keep_beating(Arc::downgrade(&shared));
        Ok(Recording { shared })
    }

    pub fn pause(&self) {
        let mut state = lock(&self.shared.state);
        state.paused = true;
        if let Some(clock) = &mut state.clock {
            clock.pause(Instant::now());
        }
    }

    pub fn resume(&self) {
        let mut state = lock(&self.shared.state);
        state.paused = false;
        let now = Instant::now();
        let Some(clock) = &mut state.clock else { return };
        clock.resume(now);
        // Show the screen as it is now, even if nothing on it moves.
        append(&mut state, now);
    }

    /// Ends the recording. The video arrives as an event.
    pub fn stop(&self) {
        stop_in_background(self.shared.clone());
    }

    /// Ends the recording and waits for the video, for when the program is quitting.
    pub fn stop_now(&self) -> Result<PathBuf, String> {
        finish(&self.shared).unwrap_or_else(|| {
            let outcome = lock(&self.shared.outcome);
            let (outcome, _) = self
                .shared
                .finished
                .wait_timeout_while(outcome, PATIENCE * 2, |o| o.is_none())
                .unwrap_or_else(PoisonError::into_inner);
            outcome.clone().unwrap_or_else(|| Err("Saving took too long.".to_owned()))
        })
    }
}

fn report(shared: &Arc<Shared>, event: Event) {
    let shared = shared.clone();
    DispatchQueue::main().exec_async(move || (shared.on_event)(event));
}

fn stop_in_background(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        if let Some(outcome) = finish(&shared) {
            let event = match outcome {
                Ok(path) => Event::Saved(path),
                Err(error) => Event::Failed(error),
            };
            report(&shared, event);
        }
    });
}

/// Ends capture and makes the video. `None` if that is already happening elsewhere.
fn finish(shared: &Arc<Shared>) -> Option<Result<PathBuf, String>> {
    let stream = {
        let mut state = lock(&shared.state);
        if state.ending {
            return None;
        }
        state.ending = true;
        state.receiver = None;
        state.stream.take()
    };
    // The lock is free while capture stops: its last pictures may be on their way.
    if let Some(stream) = stream {
        let (done, wait) = channel();
        let handler = completion(done);
        // SAFETY: the block takes the argument the method passes.
        unsafe { stream.stopCaptureWithCompletionHandler(Some(&handler)) };
        let _ = wait.recv_timeout(Duration::from_secs(5));
    }
    let outcome = close_file(shared);
    if let Some(activity) = lock(&shared.state).activity.take() {
        // SAFETY: this is the object `beginActivity` returned, ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&activity) };
    }
    *lock(&shared.outcome) = Some(outcome.clone());
    shared.finished.notify_all();
    Some(outcome)
}

fn close_file(shared: &Arc<Shared>) -> Result<PathBuf, String> {
    let (done, wait) = channel();
    {
        let mut state = lock(&shared.state);
        let Some((last, _)) = state.written else {
            // SAFETY: nothing else uses the writer once the recording is ending.
            unsafe { state.writer.cancelWriting() };
            let _ = std::fs::remove_file(&shared.request.unfinished);
            return Err("It ended before the first picture was taken.".to_owned());
        };
        let now = Instant::now();
        let end = state.clock.map_or(last, |clock| clock.elapsed(now)).max(last);
        // The last picture stays until the end.
        if !state.paused && end > last + frame_time() {
            write_picture(&mut state, end - frame_time(), now);
        }
        // SAFETY: the writer is only used under the lock.
        if unsafe { state.writer.status() } == AVAssetWriterStatus::Writing {
            let handler = RcBlock::new(move || {
                let _ = done.send(());
            });
            // SAFETY: the session was started, nothing more is appended, and the block
            // takes no arguments, as the method expects.
            unsafe {
                state.input.markAsFinished();
                state.writer.endSessionAtSourceTime(time(end.max(frame_time())));
                state.writer.finishWritingWithCompletionHandler(&handler);
            }
        } else {
            // A writer that has failed will never say it is done.
            drop(done);
        }
    }
    // A writer that failed, as on a full disk, still leaves a readable beginning.
    let _ = wait.recv_timeout(PATIENCE);
    deliver(&shared.request.unfinished, &shared.request.finished, recover).map_err(crate::kept)
}

fn frame_time() -> Duration {
    Duration::from_secs(1) / FRAME_RATE
}

fn time(at: Duration) -> CMTime {
    // SAFETY: a plain value constructor.
    unsafe { CMTime::new(at.as_micros() as i64, 1_000_000) }
}

/// Writes the newest picture at the clock's time, unless paused or not started.
fn append(state: &mut State, now: Instant) {
    let Some(clock) = state.clock else { return };
    if state.paused || state.ending {
        return;
    }
    let mut at = clock.elapsed(now);
    if let Some((last, _)) = state.written {
        // Times in the file must always move forward.
        at = at.max(last + Duration::from_millis(1));
    }
    write_picture(state, at, now);
}

fn write_picture(state: &mut State, at: Duration, now: Instant) {
    let Some(picture) = &state.latest else { return };
    // SAFETY: the writer was started, and `at` is later than anything written.
    let appended = unsafe {
        state.input.isReadyForMoreMediaData() && state.adaptor.appendPixelBuffer_withPresentationTime(picture, time(at))
    };
    if appended {
        state.written = Some((at, now));
    }
}

/// Writes the still picture now and then, and notices a writer that has given up.
fn keep_beating(shared: Weak<Shared>) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(HEARTBEAT / 2);
            let Some(shared) = shared.upgrade() else { return };
            let failed = {
                let mut state = lock(&shared.state);
                if state.ending {
                    return;
                }
                let now = Instant::now();
                if state.written.is_some_and(|(_, when)| now - when >= HEARTBEAT) {
                    append(&mut state, now);
                }
                // SAFETY: the writer is only used under the lock.
                unsafe { state.writer.status() == AVAssetWriterStatus::Failed }
            };
            if failed {
                stop_in_background(shared);
                return;
            }
        }
    });
}

type Writer = (Retained<AVAssetWriter>, Retained<AVAssetWriterInput>, Retained<AVAssetWriterInputPixelBufferAdaptor>);

pub(crate) fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn dictionary(entries: &[(Option<&'static NSString>, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let (keys, values): (Vec<&NSString>, Vec<&AnyObject>) =
        entries.iter().filter_map(|(key, value)| key.map(|k| (k, *value))).unzip();
    NSDictionary::from_slices(&keys, &values)
}

/// A QuickTime file written in pieces: whatever has been written stays playable if the
/// program dies.
fn create_writer(path: &Path, (width, height): (u32, u32)) -> Result<Writer, String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // SAFETY: the constants are the framework's own, and the settings hold the types
    // each key documents.
    unsafe {
        let (Some(movie), Some(video), Some(h264)) = (AVFileTypeQuickTimeMovie, AVMediaTypeVideo, AVVideoCodecTypeH264)
        else {
            return Err("This Mac cannot write video.".to_owned());
        };
        let writer = AVAssetWriter::initWithURL_fileType_error(AVAssetWriter::alloc(), &file_url(path), movie)
            .map_err(|e| e.localizedDescription().to_string())?;
        writer.setMovieFragmentInterval(CMTime::new(2, 1));
        let rate = NSNumber::new_u32(bit_rate((width, height)));
        let frames = NSNumber::new_u32(FRAME_RATE);
        let key_frames = NSNumber::new_u32(2);
        let compression = dictionary(&[
            (AVVideoAverageBitRateKey, &rate),
            (AVVideoExpectedSourceFrameRateKey, &frames),
            (AVVideoMaxKeyFrameIntervalDurationKey, &key_frames),
            (AVVideoProfileLevelKey, AVVideoProfileLevelH264HighAutoLevel.ok_or("No H.264 profile.")?),
        ]);
        let colour = dictionary(&[
            (AVVideoColorPrimariesKey, AVVideoColorPrimaries_ITU_R_709_2.ok_or("No colour space.")?),
            (AVVideoTransferFunctionKey, AVVideoTransferFunction_ITU_R_709_2.ok_or("No colour space.")?),
            (AVVideoYCbCrMatrixKey, AVVideoYCbCrMatrix_ITU_R_709_2.ok_or("No colour space.")?),
        ]);
        let (w, h) = (NSNumber::new_u32(width), NSNumber::new_u32(height));
        let settings = dictionary(&[
            (AVVideoCodecKey, h264),
            (AVVideoWidthKey, &w),
            (AVVideoHeightKey, &h),
            (AVVideoCompressionPropertiesKey, &compression),
            (AVVideoColorPropertiesKey, &colour),
        ]);
        let input =
            AVAssetWriterInput::initWithMediaType_outputSettings(AVAssetWriterInput::alloc(), video, Some(&settings));
        input.setExpectsMediaDataInRealTime(true);
        let adaptor =
            AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
                &input, None,
            );
        if !writer.canAddInput(&input) {
            return Err("This Mac cannot encode a video of this size.".to_owned());
        }
        writer.addInput(&input);
        if !writer.startWriting() {
            return Err(writer.error().map_or_else(
                || "The video file couldn\u{2019}t be created.".to_owned(),
                |e| e.localizedDescription().to_string(),
            ));
        }
        writer.startSessionAtSourceTime(time(Duration::ZERO));
        Ok((writer, input, adaptor))
    }
}

fn completion(done: Sender<Option<String>>) -> RcBlock<dyn Fn(*mut NSError)> {
    RcBlock::new(move |error: *mut NSError| {
        // SAFETY: the framework passes a valid error or nothing.
        let error = unsafe { error.as_ref() };
        let _ = done.send(error.map(|e| e.localizedDescription().to_string()));
    })
}

/// Asks what can be captured, then starts. Both steps answer on other threads.
fn begin_capture(shared: &Arc<Shared>) {
    let shared = shared.clone();
    let found = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: the framework passes valid objects or nothing.
        let (content, error) = unsafe { (content.as_ref(), error.as_ref()) };
        let started = match content {
            Some(content) => open_stream(&shared, content),
            None => Err(error.map_or_else(
                || "The screen couldn\u{2019}t be captured.".to_owned(),
                |e| e.localizedDescription().to_string(),
            )),
        };
        if let Err(message) = started {
            fail(&shared, message);
        }
    });
    // SAFETY: the block takes the arguments the method passes.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, false, &found,
        );
    }
}

/// The capture could not start, or never produced anything.
fn fail(shared: &Arc<Shared>, message: String) {
    let shared = shared.clone();
    std::thread::spawn(move || {
        if let Some(outcome) = finish(&shared) {
            let event = match outcome {
                Ok(path) => Event::CutShort(path, message),
                // What there is is kept, and why it couldn't be saved matters too.
                Err(error) if error.ends_with(crate::text::KEPT) => Event::Failed(format!("{message}\n{error}")),
                Err(_) => Event::Failed(message),
            };
            report(&shared, event);
        }
    });
}

fn open_stream(shared: &Arc<Shared>, content: &SCShareableContent) -> Result<(), String> {
    let request = &shared.request;
    // SAFETY: plain calls on the framework's objects, with arguments of their
    // documented types.
    unsafe {
        let display = content
            .displays()
            .iter()
            .find(|d| u64::from(d.displayID()) == request.display)
            .ok_or("That display is no longer connected.")?;
        let own = std::process::id() as i32;
        let applications = content.applications();
        let filter = if desktop_only_for_tests() {
            let desktop: Vec<_> = applications
                .iter()
                .filter(|a| {
                    ["com.apple.dock", "com.apple.wallpaper.agent"].contains(&&*a.bundleIdentifier().to_string())
                })
                .collect();
            SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::from_retained_slice(&desktop),
                &NSArray::new(),
            )
        } else {
            // The panel and its overlays never appear in recordings.
            let ours: Vec<_> = applications.iter().filter(|a| a.processID() == own).collect();
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::from_retained_slice(&ours),
                &NSArray::new(),
            )
        };
        let config = SCStreamConfiguration::new();
        config.setWidth(request.size.0 as usize);
        config.setHeight(request.size.1 as usize);
        config.setScalesToFit(true);
        config.setShowsCursor(true);
        config.setQueueDepth(5);
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        config.setColorSpaceName(kCGColorSpaceSRGB);
        config.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        config.setMinimumFrameInterval(CMTime::new(1, FRAME_RATE as i32));
        if let Some(area) = request.area {
            // The system takes the area in points.
            let (width, _) = pixels(display.displayID()).ok_or("That display is no longer connected.")?;
            let scale = f64::from(width) / display.width() as f64;
            config.setSourceRect(CGRect::new(
                CGPoint::new(f64::from(area.x) / scale, f64::from(area.y) / scale),
                CGSize::new(f64::from(area.width) / scale, f64::from(area.height) / scale),
            ));
        }
        let receiver = Receiver::new(Arc::downgrade(shared));
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &config,
            Some(ProtocolObject::from_ref(&*receiver)),
        );
        let queue: DispatchRetained<DispatchQueue> = DispatchQueue::new("blankr.recorder", None);
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*receiver),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
            .map_err(|e| e.localizedDescription().to_string())?;
        let mut state = lock(&shared.state);
        if state.ending {
            return Ok(());
        }
        state.receiver = Some(receiver);
        state.stream = Some(stream.clone());
        drop(state);
        let weak = Arc::downgrade(shared);
        let started = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: the framework passes a valid error or nothing.
            if let (Some(error), Some(shared)) = (error.as_ref(), weak.upgrade()) {
                fail(&shared, error.localizedDescription().to_string());
            }
        });
        stream.startCaptureWithCompletionHandler(Some(&started));
    }
    Ok(())
}

/// Automated tests on someone's computer record only the wallpaper and Dock, so that
/// nobody's windows are captured.
fn desktop_only_for_tests() -> bool {
    cfg!(feature = "test-hooks") && std::env::var_os("BLANKR_TEST_DESKTOP_ONLY").is_some()
}

/// Whether this buffer holds a new picture; the system also sends notes about a still
/// screen.
fn is_picture(buffer: &CMSampleBuffer) -> bool {
    // SAFETY: reads the buffer's attachments, which are an array of dictionaries.
    unsafe {
        let Some(array) = buffer.sample_attachments_array(false) else { return true };
        let array: &NSArray<NSDictionary<NSString, AnyObject>> = &*(CFRetained::as_ptr(&array).as_ptr() as *const _);
        let status = array
            .firstObject()
            .and_then(|d| d.objectForKey(SCStreamFrameInfoStatus))
            .and_then(|n| n.downcast::<NSNumber>().ok())
            .map(|n| SCFrameStatus(n.integerValue()));
        status.is_none_or(|s| s == SCFrameStatus::Complete || s == SCFrameStatus::Started)
    }
}

impl Shared {
    fn picture(self: &Arc<Shared>, picture: CFRetained<CVPixelBuffer>) {
        let mut state = lock(&self.state);
        if state.ending {
            return;
        }
        state.latest = Some(picture);
        let now = Instant::now();
        let first = state.clock.is_none();
        if first {
            let mut clock = Clock::start(now);
            if state.paused {
                clock.pause(now);
            }
            state.clock = Some(clock);
            // The file starts with a picture even if paused before it arrived.
            write_picture(&mut state, Duration::ZERO, now);
        } else {
            append(&mut state, now);
        }
        drop(state);
        if first {
            report(self, Event::Started);
        }
    }
}

define_class!(
    /// Receives pictures and news from the stream.
    // SAFETY: NSObject has no subclassing requirements, and this does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "BlankrScreenReceiver"]
    #[ivars = Weak<Shared>]
    struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}

    unsafe impl SCStreamOutput for Receiver {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Screen || !is_picture(buffer) {
                return;
            }
            // SAFETY: reading the buffer's picture.
            let picture = unsafe { buffer.image_buffer() };
            if let (Some(picture), Some(shared)) = (picture, self.ivars().upgrade()) {
                shared.picture(picture);
            }
        }
    }

    unsafe impl SCStreamDelegate for Receiver {
        /// The display was unplugged, the user stopped it from the menu bar, or
        /// capture broke. What was recorded is saved.
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            if let Some(shared) = self.ivars().upgrade() {
                fail(&shared, error.localizedDescription().to_string());
            }
        }
    }
);

impl Receiver {
    fn new(shared: Weak<Shared>) -> Retained<Receiver> {
        let this = Receiver::alloc().set_ivars(shared);
        // SAFETY: calls NSObject's initialiser on a newly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// Copies the pictures of an unfinished recording into an MP4 without encoding them
/// again.
pub fn recover(unfinished: &Path, video: &Path) -> Result<(), String> {
    // SAFETY: the framework's own preset and file type, and a block taking no
    // arguments, as the method expects.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&file_url(unfinished), None);
        let session = AVAssetExportSession::exportSessionWithAsset_presetName(&asset, AVAssetExportPresetPassthrough)
            .ok_or("The recording couldn\u{2019}t be read.")?;
        session.setOutputURL(Some(&file_url(video)));
        // Asking for a kind of file this one can't become would end the program.
        let mp4 = AVFileTypeMPEG4.ok_or("This Mac cannot write video.")?;
        if !session.supportedFileTypes().containsObject(mp4) {
            return Err("The recording couldn\u{2019}t be read.".to_owned());
        }
        session.setOutputFileType(Some(mp4));
        session.setShouldOptimizeForNetworkUse(true);
        let (done, wait) = channel();
        let handler = RcBlock::new(move || {
            let _ = done.send(());
        });
        session.exportAsynchronouslyWithCompletionHandler(&handler);
        // Copying is quick even for hours of video.
        wait.recv_timeout(Duration::from_secs(600)).map_err(|_| "Saving took too long.")?;
        if session.status() == AVAssetExportSessionStatus::Completed {
            return Ok(());
        }
        Err(session.error().map_or_else(
            || "The recording couldn\u{2019}t be read.".to_owned(),
            |e| e.localizedDescription().to_string(),
        ))
    }
}

/// A video's width, height and length in seconds.
pub fn describe(video: &Path) -> Option<(u32, u32, f64)> {
    // SAFETY: reads properties of a local file.
    #[allow(deprecated)]
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&file_url(video), None);
        let track = asset.tracksWithMediaType(AVMediaTypeVideo?).firstObject()?;
        let size = track.naturalSize();
        Some((size.width as u32, size.height as u32, asset.duration().seconds()))
    }
}
