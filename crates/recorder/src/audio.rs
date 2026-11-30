//! Audio recording: one M4A of the default microphone on the Desktop, with nothing to
//! set up.
//!
//! The sound is written to a WAV file in the app's own folder as it arrives, so that it
//! survives the program dying; when the recording ends it is encoded to AAC and put on
//! the Desktop. `mac` and `win` open the microphone and encode with the system's own
//! parts. Nothing is held while nothing records, and the microphone is only open while
//! a recording is under way.
//!
//! Test builds make a tone instead of opening the microphone, unless
//! `BLANKR_TEST_MICROPHONE` is `real` (or `denied`, to see what a refusal looks like).

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as system;
#[cfg(any(test, feature = "test-hooks"))]
mod tone;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as system;

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::{Event, deliver, text};

/// Samples a second. One channel of 16-bit samples is what is kept.
pub const RATE: u32 = 48_000;
/// The extension of a recording still being made.
pub const UNFINISHED: &str = "wav";
/// The extension of a finished one.
pub const EXTENSION: &str = "m4a";
/// The finished file's bits a second: clear speech and music in one channel, about
/// 43 MB an hour.
const BIT_RATE: u32 = 96_000;
/// How many bars of the level history are kept for the panel to draw.
pub const BARS: usize = 40;
/// The sound each bar stands for: a twentieth of a second.
const SLICE: u32 = RATE / 20;
/// Quieter than this, in decibels below the loudest sound, draws as silence.
const FLOOR: f32 = 48.0;
/// A microphone that stops sending anything for this long is taken to be gone.
const SILENCE: Duration = Duration::from_secs(5);
/// How long its first sound may take: wireless ones are slow to wake.
const FIRST_SOUND: Duration = Duration::from_secs(15);
/// How long quitting waits for a recording to be saved.
const QUIT_PATIENCE: Duration = Duration::from_secs(50);
/// The WAV header's length.
const HEADER: u64 = 44;
/// A recording this long or shorter has no sound in it.
pub(crate) const EMPTY: u64 = HEADER;
/// A WAV file can't say it is longer than 4 GB, which is about eleven hours.
const LONGEST: u64 = 4_000_000_000;

/// Whether this program may use the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Allowed,
    /// Not asked yet: [`ask`] shows the system's request.
    Ask,
    Denied,
}

/// Why a recording did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The system doesn't allow this program to use the microphone.
    Denied,
    Failed(String),
}

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pretend {
    Tone,
    Denied,
}

/// What a test build uses in place of the microphone.
#[cfg(any(test, feature = "test-hooks"))]
fn pretend() -> Option<Pretend> {
    // Unit tests never open the microphone, whatever the environment says.
    if cfg!(test) {
        return Some(Pretend::Tone);
    }
    match std::env::var("BLANKR_TEST_MICROPHONE").as_deref() {
        Ok("real") => None,
        Ok("denied") => Some(Pretend::Denied),
        _ => Some(Pretend::Tone),
    }
}

pub fn access() -> Access {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(pretend) = pretend() {
        return if pretend == Pretend::Denied { Access::Denied } else { Access::Allowed };
    }
    system::access()
}

/// Shows the system's request for the microphone (macOS asks once), then calls `then`
/// with the answer on the main thread.
pub fn ask(then: impl FnOnce(bool) + Send + 'static) {
    system::ask(then);
}

/// An M4A's length in seconds.
pub fn describe(file: &Path) -> Option<f64> {
    system::describe(file)
}

/// Turns an unfinished recording into an M4A at `to`.
pub fn convert(unfinished: &Path, to: &Path) -> Result<(), String> {
    let data = repair(unfinished).map_err(|e| format!("The recording couldn\u{2019}t be read ({e})."))?;
    system::encode(unfinished, to)?;
    // The unfinished file is removed once this one is safe, so all of it must be there.
    let seconds = data as f64 / f64::from(RATE * 2);
    if describe(to).is_none_or(|made| made + 0.5 < seconds) {
        return Err("The recording couldn\u{2019}t be saved completely.".to_owned());
    }
    Ok(())
}

/// The header of a WAV file holding `data` bytes of sound.
fn header(data: u32) -> [u8; HEADER as usize] {
    let mut bytes = [0; HEADER as usize];
    let parts: [&[u8]; 13] = [
        b"RIFF",
        &data.saturating_add(HEADER as u32 - 8).to_le_bytes(),
        b"WAVE",
        b"fmt ",
        &16u32.to_le_bytes(),
        // Plain samples, one channel.
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &RATE.to_le_bytes(),
        &(RATE * 2).to_le_bytes(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
        b"data",
        &data.to_le_bytes(),
    ];
    let mut at = 0;
    for part in parts {
        bytes[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    bytes
}

/// Makes the header of a recording say how long the file really is: one that was cut off
/// still says it is empty. Returns the bytes of sound in it.
fn repair(path: &Path) -> std::io::Result<u64> {
    let mut file = File::options().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    let mut start = [0; 4];
    std::io::Read::read_exact(&mut file, &mut start)?;
    // Whole samples only.
    let data = length.saturating_sub(HEADER).min(LONGEST) & !1;
    if &start != b"RIFF" || data == 0 {
        return Err(std::io::Error::other("there is no sound in it"));
    }
    file.set_len(HEADER + data)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header(data as u32))?;
    Ok(data)
}

/// How loud a slice of sound was, from 0 (silence) to 1, as the ear would judge it.
fn level(peak: u16) -> f32 {
    let decibels = 20.0 * (f32::from(peak.max(1)) / 32_768.0).log10();
    ((decibels + FLOOR) / FLOOR).clamp(0.0, 1.0)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The file being written, and what is known about the sound going into it.
struct Take {
    /// `None` once the recording is ending.
    file: Option<File>,
    /// Bytes of sound written.
    data: u64,
    paused: bool,
    /// When sound last arrived, kept or not.
    heard: Option<Instant>,
    /// Why no more can be written.
    trouble: Option<String>,
    levels: VecDeque<f32>,
    /// The loudest sample of the slice being gathered, and its length so far.
    peak: u16,
    counted: u32,
}

/// Where the microphone's sound goes.
pub(crate) struct Tape(Mutex<Take>);

impl Tape {
    /// Starts a file at `path`, which must not exist yet.
    fn create(path: &Path) -> std::io::Result<Tape> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut file = File::create_new(path)?;
        file.write_all(&header(0))?;
        Ok(Tape(Mutex::new(Take {
            file: Some(file),
            data: 0,
            paused: false,
            heard: None,
            trouble: None,
            levels: VecDeque::with_capacity(BARS),
            peak: 0,
            counted: 0,
        })))
    }

    /// Takes the next samples from the microphone.
    pub(crate) fn hear(&self, samples: &[i16]) {
        let mut take = lock(&self.0);
        take.heard = Some(Instant::now());
        if take.paused || take.trouble.is_some() {
            return;
        }
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        if take.data + bytes.len() as u64 > LONGEST {
            take.trouble = Some("The recording reached its longest length.".to_owned());
            return;
        }
        let Some(file) = &mut take.file else { return };
        // Handed to the system at once, so nothing waits in this program to be lost.
        if let Err(error) = file.write_all(&bytes) {
            take.trouble = Some(format!("The recording couldn\u{2019}t be written: {error}"));
            return;
        }
        take.data += bytes.len() as u64;
        for sample in samples {
            take.peak = take.peak.max(sample.unsigned_abs());
            take.counted += 1;
            if take.counted == SLICE {
                if take.levels.len() == BARS {
                    take.levels.pop_front();
                }
                let loudness = level(take.peak);
                take.levels.push_back(loudness);
                (take.peak, take.counted) = (0, 0);
            }
        }
    }

    /// The microphone stopped working. Where the system doesn't say so, its silence
    /// does.
    #[cfg(windows)]
    pub(crate) fn fail(&self, why: &str) {
        lock(&self.0).trouble.get_or_insert_with(|| why.to_owned());
    }

    fn set_paused(&self, paused: bool) {
        lock(&self.0).paused = paused;
    }

    /// Whether any sound has arrived, and why the recording can't go on, if it can't.
    fn state(&self, since: Instant) -> (bool, Option<String>) {
        let take = lock(&self.0);
        let quiet = match take.heard {
            Some(last) => last.elapsed() > SILENCE,
            None => since.elapsed() > FIRST_SOUND,
        };
        let trouble = take.trouble.clone().or_else(|| quiet.then(|| text::MICROPHONE_SILENT.to_owned()));
        (take.heard.is_some(), trouble)
    }

    fn levels(&self) -> Vec<f32> {
        lock(&self.0).levels.iter().copied().collect()
    }

    /// Closes the file, and says how many bytes of sound are in it.
    fn close(&self) -> u64 {
        let mut take = lock(&self.0);
        take.file = None;
        take.data
    }
}

/// What feeds the tape. Dropping it stops it, and nothing arrives afterwards.
enum Source {
    Microphone(#[allow(dead_code)] system::Microphone),
    #[cfg(any(test, feature = "test-hooks"))]
    Tone(#[allow(dead_code)] tone::Tone),
}

fn open(tape: Arc<Tape>) -> Result<Source, Problem> {
    #[cfg(any(test, feature = "test-hooks"))]
    match pretend() {
        Some(Pretend::Tone) => return Ok(Source::Tone(tone::Tone::start(tape))),
        Some(Pretend::Denied) => return Err(Problem::Denied),
        None => {}
    }
    system::Microphone::start(tape).map(Source::Microphone)
}

type Listener = Box<dyn Fn(Event) + Send + Sync>;

struct Shared {
    tape: Arc<Tape>,
    unfinished: PathBuf,
    finished: PathBuf,
    source: Mutex<Option<Source>>,
    ending: AtomicBool,
    /// Someone is waiting for the outcome, so no event is wanted.
    awaited: AtomicBool,
    outcome: Mutex<Option<Result<PathBuf, String>>>,
    done: Condvar,
    on_event: Listener,
}

/// A recording under way. Dropping it does not end it; call [`Recording::stop`].
pub struct Recording {
    shared: Arc<Shared>,
}

impl Recording {
    /// Records into `unfinished`, to become `finished`. `on_event` hears how it goes, on
    /// the same threads as for a screen recording.
    pub fn start(
        unfinished: &Path,
        finished: &Path,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Recording, Problem> {
        let tape = Tape::create(unfinished)
            .map_err(|e| Problem::Failed(format!("The recording couldn\u{2019}t be created: {e}")))?;
        let tape = Arc::new(tape);
        let source = open(tape.clone()).inspect_err(|_| {
            let _ = std::fs::remove_file(unfinished);
        })?;
        let shared = Arc::new(Shared {
            tape,
            unfinished: unfinished.to_owned(),
            finished: finished.to_owned(),
            source: Mutex::new(Some(source)),
            ending: AtomicBool::new(false),
            awaited: AtomicBool::new(false),
            outcome: Mutex::new(None),
            done: Condvar::new(),
            on_event: Box::new(on_event),
        });
        watch(Arc::downgrade(&shared));
        Ok(Recording { shared })
    }

    pub fn pause(&self) {
        self.shared.tape.set_paused(true);
    }

    pub fn resume(&self) {
        self.shared.tape.set_paused(false);
    }

    /// How loud the last moments were, oldest first, at most [`BARS`] of them.
    pub fn levels(&self) -> Vec<f32> {
        self.shared.tape.levels()
    }

    /// Ends the recording. The file arrives as an event.
    pub fn stop(&self) {
        stop_in_background(self.shared.clone(), None);
    }

    /// Ends the recording and waits for the file, for when the program is quitting.
    pub fn stop_now(&self) -> Result<PathBuf, String> {
        // No event follows: the answer is given here.
        self.shared.awaited.store(true, Ordering::SeqCst);
        // Saved elsewhere, so that a long wait can be given up: the next start saves it.
        self.stop();
        let outcome = lock(&self.shared.outcome);
        let (outcome, _) = self
            .shared
            .done
            .wait_timeout_while(outcome, QUIT_PATIENCE, |o| o.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        outcome.clone().unwrap_or_else(|| Err(crate::kept("Saving took too long.".to_owned())))
    }
}

/// Says when sound starts to arrive, and ends a recording that can't go on.
fn watch(shared: Weak<Shared>) {
    std::thread::spawn(move || {
        let since = Instant::now();
        let mut started = false;
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let Some(shared) = shared.upgrade() else { return };
            if shared.ending.load(Ordering::SeqCst) {
                return;
            }
            let (heard, trouble) = shared.tape.state(since);
            if heard && !started {
                started = true;
                report(&shared, Event::Started);
            }
            if let Some(why) = trouble {
                report(&shared, Event::Stopping);
                stop_in_background(shared, Some(why));
                return;
            }
        }
    });
}

fn report(shared: &Arc<Shared>, event: Event) {
    let shared = shared.clone();
    system::post(move || (shared.on_event)(event));
}

fn stop_in_background(shared: Arc<Shared>, why: Option<String>) {
    std::thread::spawn(move || {
        if let Some(outcome) = finish(&shared, why.clone()) {
            if shared.awaited.load(Ordering::SeqCst) {
                return;
            }
            let event = match (outcome, why) {
                (Ok(file), Some(why)) => Event::CutShort(file, why),
                (Ok(file), None) => Event::Saved(file),
                (Err(error), Some(why)) if error != why => Event::Failed(format!("{why}\n{error}")),
                (Err(error), _) => Event::Failed(error),
            };
            report(&shared, event);
        }
    });
}

/// Closes the microphone and makes the file. `None` if that is already happening
/// elsewhere. `why` says why it ended, if the user didn't ask for it.
fn finish(shared: &Arc<Shared>, why: Option<String>) -> Option<Result<PathBuf, String>> {
    if shared.ending.swap(true, Ordering::SeqCst) {
        return None;
    }
    let source = lock(&shared.source).take();
    drop(source);
    let outcome = if shared.tape.close() == 0 {
        let _ = std::fs::remove_file(&shared.unfinished);
        Err(why.unwrap_or_else(|| "No sound was recorded.".to_owned()))
    } else {
        deliver(&shared.unfinished, &shared.finished, convert).map_err(crate::kept)
    };
    *lock(&shared.outcome) = Some(outcome.clone());
    shared.done.notify_all();
    Some(outcome)
}

#[cfg(test)]
mod tests {
    use std::thread::sleep;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::current_exe().unwrap().with_file_name(format!("audio-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Desktop")).unwrap();
        folder
    }

    #[test]
    fn loudness_follows_the_ear() {
        assert_eq!(level(0), 0.0);
        assert_eq!(level(100), 0.0);
        assert!((level(32_768) - 1.0).abs() < 1e-6);
        assert!(level(3_000) > 0.5 && level(3_000) < 0.65);
    }

    #[test]
    fn pauses_are_left_out_and_levels_kept() {
        let root = folder("tape");
        let path = root.join("take.wav");
        let tape = Tape::create(&path).unwrap();
        let loud = vec![16_000i16; SLICE as usize];
        for _ in 0..BARS + 3 {
            tape.hear(&loud);
        }
        tape.set_paused(true);
        tape.hear(&loud);
        tape.set_paused(false);
        tape.hear(&vec![0; SLICE as usize]);
        let levels = tape.levels();
        assert_eq!(levels.len(), BARS);
        assert!(levels[BARS - 2] > 0.8 && levels[BARS - 1] == 0.0);
        let data = tape.close();
        assert_eq!(data, (BARS as u64 + 4) * u64::from(SLICE) * 2);
        // A file that was never closed properly says it is empty until it is repaired.
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes[40..44], [0; 4]);
        assert_eq!(bytes.len() as u64, HEADER + data);
        repair(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes[40..44], (data as u32).to_le_bytes());
        assert_eq!(bytes[4..8], (data as u32 + 36).to_le_bytes());
        // Nothing there is already a recording.
        assert!(Tape::create(&path).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_recording_becomes_an_m4a_without_the_pause() {
        let root = folder("recording");
        let (unfinished, finished) = (root.join("work").join("a.wav"), root.join("Desktop").join("a.m4a"));
        let recording = Recording::start(&unfinished, &finished, |_| {}).unwrap();
        sleep(Duration::from_millis(1500));
        recording.pause();
        sleep(Duration::from_millis(1500));
        recording.resume();
        sleep(Duration::from_millis(500));
        assert!(!recording.levels().is_empty());
        let file = recording.stop_now().unwrap();
        assert_eq!(file, finished);
        assert!(!unfinished.exists());
        let seconds = describe(&file).unwrap();
        assert!((1.5..2.7).contains(&seconds), "{seconds} seconds");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_recording_left_behind_is_saved_at_the_next_start() {
        let root = folder("recover");
        let (work, desktop) = (root.join("work"), root.join("Desktop"));
        let tape = Tape::create(&work.join("left.wav")).unwrap();
        for _ in 0..40 {
            tape.hear(&vec![4_000; SLICE as usize]);
        }
        // Never closed, as when the program dies.
        drop(tape);
        let saved = crate::recover_files(crate::leftovers(&work), &desktop, crate::recover_either);
        let file = desktop.join("left.m4a");
        assert_eq!(saved, vec![Ok(file.clone())]);
        let seconds = describe(&file).unwrap();
        assert!((1.8..2.3).contains(&seconds), "{seconds} seconds");
        assert!(crate::leftovers(&work).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
