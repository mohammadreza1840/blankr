//! Recording on Windows: Windows Graphics Capture takes the pictures, Direct2D crops
//! and scales them, and Media Foundation encodes them, in hardware where the computer
//! can. One thread does all of it, only while recording.

mod encode;
mod picture;
pub(crate) mod video;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFShutdown, MFStartup};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::BOOL;

use self::encode::Encoder;
use self::picture::Capture;
#[cfg(feature = "test-hooks")]
pub use self::video::pixel_at;
pub use self::video::{describe, recover};
use crate::{Clock, Display, Event, FRAME_RATE, LocalTime, Request, deliver};

/// A fragmented MP4, which stays readable if the program dies while writing it.
pub const UNFINISHED: &str = "mp4";

/// A still screen sends no pictures; the last one is written again this often.
const HEARTBEAT: Duration = Duration::from_secs(1);
/// How long saving may hold up quitting.
const PATIENCE: Duration = Duration::from_secs(60);
/// MONITORINFOF_PRIMARY.
const PRIMARY: u32 = 1;

pub fn local_time() -> LocalTime {
    // SAFETY: a query.
    let t = unsafe { GetLocalTime() };
    LocalTime {
        year: i32::from(t.wYear),
        month: u32::from(t.wMonth),
        day: u32::from(t.wDay),
        hour: u32::from(t.wHour),
        minute: u32::from(t.wMinute),
        second: u32::from(t.wSecond),
    }
}

/// Windows asks for no permission; whether it can record at all is found out on start.
pub fn allowed() -> bool {
    true
}

pub fn ask_permission() {}

/// The screens, in their real pixels (the program is aware of each screen's scaling).
pub fn displays() -> Vec<Display> {
    unsafe extern "system" fn add(monitor: HMONITOR, _dc: HDC, _area: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector below, which outlives the enumeration.
        let list = unsafe { &mut *(list.0 as *mut Vec<Display>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the structure's size is set, as the call requires.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.as_bool() {
            let area = info.monitorInfo.rcMonitor;
            // "\\.\DISPLAY2" is "Display 2".
            let device = String::from_utf16_lossy(&info.szDevice);
            let number: String = device.trim_end_matches('\0').chars().filter(char::is_ascii_digit).collect();
            list.push(Display {
                id: monitor.0 as usize as u64,
                name: format!("Display {number}"),
                width: (area.right - area.left).unsigned_abs(),
                height: (area.bottom - area.top).unsigned_abs(),
                main: info.monitorInfo.dwFlags & PRIMARY != 0,
            });
        }
        TRUE
    }
    let mut list: Vec<Display> = Vec::new();
    // SAFETY: the callback only runs during this call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize)) };
    list.sort_by(|a, b| (!a.main, &a.name).cmp(&(!b.main, &b.name)));
    list
}

/// COM and Media Foundation, for as long as this value lives, on this thread.
pub(crate) struct Media {
    uninitialize: bool,
}

impl Media {
    pub(crate) fn start() -> Result<Media, String> {
        // SAFETY: paired with the calls in `drop`. A thread that already uses COM
        // another way, as the panel's does, keeps its own and is left alone.
        unsafe {
            let uninitialize = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                if uninitialize {
                    CoUninitialize();
                }
                return Err(format!("Windows\u{2019} video features aren\u{2019}t available: {}", error.message()));
            }
            Ok(Media { uninitialize })
        }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: undoes `start` on the same thread.
        unsafe {
            let _ = MFShutdown();
            if self.uninitialize {
                CoUninitialize();
            }
        }
    }
}

enum Command {
    Pause,
    Resume,
    Stop,
}

#[derive(Default)]
struct Outcome {
    result: Mutex<Option<Result<PathBuf, String>>>,
    ready: Condvar,
    /// Someone is waiting for the result, so no event is wanted.
    awaited: AtomicBool,
}

/// A recording under way. Dropping it does not end it; call [`Recording::stop`].
pub struct Recording {
    commands: Sender<Command>,
    outcome: Arc<Outcome>,
}

impl Recording {
    pub fn start(request: &Request, on_event: impl Fn(Event) + Send + Sync + 'static) -> Result<Recording, String> {
        let (commands, inbox) = channel();
        let (started, start) = channel();
        let outcome = Arc::new(Outcome::default());
        let shared = outcome.clone();
        let request = request.clone();
        std::thread::Builder::new()
            .name("recorder".to_owned())
            .spawn(move || {
                let session = Media::start().and_then(|media| Ok((Worker::new(&request)?, media)));
                // `media` must outlive the worker, so it is named first and dropped last.
                let (mut worker, _media) = match session {
                    Ok(ready) => ready,
                    Err(error) => {
                        let _ = std::fs::remove_file(&request.unfinished);
                        let _ = started.send(Err(error));
                        return;
                    }
                };
                let _ = started.send(Ok(()));
                // SAFETY: keeps the computer and screen awake until reset below.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
                let ran = worker.run(&inbox, &on_event);
                // Why it ended, if that wasn't asked for.
                let trouble = ran.as_ref().err().cloned();
                let result = worker.finish(ran, &request);
                // SAFETY: lets the computer sleep again.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
                *shared.result.lock().unwrap_or_else(PoisonError::into_inner) = Some(result.clone());
                shared.ready.notify_all();
                if !shared.awaited.load(Ordering::SeqCst) {
                    on_event(match (result, trouble) {
                        (Ok(video), Some(why)) => Event::CutShort(video, why),
                        (Ok(video), None) => Event::Saved(video),
                        (Err(error), _) => Event::Failed(error),
                    });
                }
            })
            .map_err(|e| e.to_string())?;
        start.recv().map_err(|_| "Recording couldn\u{2019}t start.".to_owned())??;
        Ok(Recording { commands, outcome })
    }

    pub fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    pub fn resume(&self) {
        let _ = self.commands.send(Command::Resume);
    }

    /// Ends the recording. The video arrives as an event.
    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    /// Ends the recording and waits for the video, for when the program is quitting.
    pub fn stop_now(&self) -> Result<PathBuf, String> {
        self.outcome.awaited.store(true, Ordering::SeqCst);
        self.stop();
        let result = self.outcome.result.lock().unwrap_or_else(PoisonError::into_inner);
        let (result, _) = self
            .outcome
            .ready
            .wait_timeout_while(result, PATIENCE, |r| r.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        result.clone().unwrap_or_else(|| Err("Saving took too long.".to_owned()))
    }
}

/// What the recording thread works with.
struct Worker {
    capture: Capture,
    encoder: Encoder,
    clock: Option<Clock>,
    paused: bool,
    /// When the last picture was written.
    written: Instant,
}

impl Worker {
    fn new(request: &Request) -> Result<Worker, String> {
        let explain = |what: &str, error: windows::core::Error| format!("{what} ({})", error.message());
        let capture = Capture::new(request)
            .map_err(|e| explain("This computer\u{2019}s screen couldn\u{2019}t be captured", e))?;
        if let Some(folder) = request.unfinished.parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        let encoder = Encoder::new(&capture.graphics, &request.unfinished, request.size)
            .map_err(|e| explain("This computer couldn\u{2019}t create the video", e))?;
        Ok(Worker { capture, encoder, clock: None, paused: false, written: Instant::now() })
    }

    /// Records until told to stop, or until the screen goes away.
    fn run(&mut self, inbox: &Receiver<Command>, on_event: &impl Fn(Event)) -> Result<(), String> {
        let tick = Duration::from_secs(1) / FRAME_RATE;
        let mut next = Instant::now();
        loop {
            next += tick;
            let wait = next.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                // Behind: carry on from now instead of catching up.
                next = Instant::now();
            }
            let mut show = false;
            match inbox.recv_timeout(wait) {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(Command::Pause) => {
                    self.paused = true;
                    if let Some(clock) = &mut self.clock {
                        clock.pause(Instant::now());
                    }
                }
                Ok(Command::Resume) => {
                    self.paused = false;
                    if let Some(clock) = &mut self.clock {
                        clock.resume(Instant::now());
                        // Show the screen as it is now, even if nothing on it moves.
                        show = true;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.capture.closed() {
                return Err("The display was disconnected.".to_owned());
            }
            let fresh = self.capture.take_frame().map_err(|e| e.message())?;
            let now = Instant::now();
            if self.clock.is_none() {
                if !fresh {
                    continue;
                }
                let mut clock = Clock::start(now);
                if self.paused {
                    clock.pause(now);
                }
                self.clock = Some(clock);
                self.write(now)?;
                on_event(Event::Started);
            } else if !self.paused && (fresh || show || now - self.written >= HEARTBEAT) {
                self.write(now)?;
            }
        }
    }

    fn write(&mut self, now: Instant) -> Result<(), String> {
        let Some(clock) = self.clock else { return Ok(()) };
        self.encoder.add(&mut self.capture, clock.elapsed(now)).map_err(|e| e.message())?;
        self.written = now;
        Ok(())
    }

    /// Closes the file and puts the video on the Desktop.
    fn finish(self, ran: Result<(), String>, request: &Request) -> Result<PathBuf, String> {
        let Worker { mut capture, mut encoder, clock, .. } = self;
        capture.close();
        let Some(clock) = clock else {
            drop(encoder);
            let _ = std::fs::remove_file(&request.unfinished);
            return Err(ran.err().unwrap_or_else(|| "It ended before the first picture was taken.".to_owned()));
        };
        // Even if closing fails, as on a full disk, the beginning stays readable.
        let closed = encoder.finish(clock.elapsed(Instant::now()));
        // The writer keeps the file to itself until it is released.
        drop(encoder);
        deliver(&request.unfinished, &request.finished, |from: &Path, to: &Path| recover(from, to))
            .map_err(|error| crate::kept(ran.err().or_else(|| closed.err().map(|e| e.message())).unwrap_or(error)))
    }
}
