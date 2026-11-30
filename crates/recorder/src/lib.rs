//! The panel's Recorder: the screen to an MP4, or the microphone to an M4A, saved on the
//! Desktop, with nothing to set up. Sound is [`audio`]'s work; the rest of this
//! description is about the screen.
//!
//! This file holds what both systems share: what can be recorded, how large the picture
//! is, where files go, timing, and the words on screen. `mac` and `win` do the capturing
//! and encoding with the system's own parts, and offer the same functions:
//!
//! ```text
//! displays() -> Vec<Display>                  what can be recorded
//! allowed() -> bool                           whether the system lets this program record
//! ask_permission()                            the system's own request (macOS)
//! Recording::start(&Request, on_event)        -> Result<Recording, String>
//! recording.pause() / .resume()
//! recording.stop()                            the file arrives as an Event
//! recording.stop_now()                        -> Result<PathBuf, String>, for quitting
//! recover(unfinished, video)                  -> Result<(), String>
//! describe(file) -> Option<(u32, u32, f64)>   width, height, seconds
//! local_time() -> LocalTime
//! UNFINISHED: &str                            the unfinished file's extension
//! ```
//!
//! On macOS events arrive on the main thread. On Windows they arrive on the recording
//! or saving thread, and whoever listens passes them on. [`session::Session`] holds
//! what a panel needs on top of this. A recording is written to an unfinished file in the
//! app's own folder, in a form that stays readable if the program dies, and becomes an
//! ordinary MP4 on the Desktop when it ends. Nothing is held while nothing records.

pub mod audio;
pub mod session;
pub mod text;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{Recording, UNFINISHED, allowed, ask_permission, describe, displays, local_time, recover};
#[cfg(windows)]
mod win;
#[cfg(all(windows, feature = "test-hooks"))]
pub use win::pixel_at;
#[cfg(windows)]
pub use win::{Recording, UNFINISHED, allowed, ask_permission, describe, displays, local_time, recover};

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Frames a second: smooth for screens, and kind to the battery.
pub const FRAME_RATE: u32 = 30;
/// The extension of a finished screen recording.
pub const VIDEO: &str = "mp4";
/// "1440p": the shorter side of the video is at most this.
pub const SHORT_SIDE: u32 = 1440;
/// The widest picture hardware H.264 encoders take; only very wide screens reach it.
pub const LONG_SIDE: u32 = 4096;
/// The smallest area worth recording, in pixels each way.
pub const SMALLEST: u32 = 64;

/// A screen that can be recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// The system's identifier, stable while the screen stays connected.
    pub id: u64,
    pub name: String,
    /// In the screen's own pixels.
    pub width: u32,
    pub height: u32,
    pub main: bool,
}

impl Display {
    /// "Built-in Display (3024 × 1964)".
    pub fn label(&self) -> String {
        format!("{} ({} \u{d7} {})", self.name, self.width, self.height)
    }
}

/// Part of a screen, in its pixels, from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    /// The area between two dragged corners, kept on the screen. `None` if it is too
    /// small to be meant.
    pub fn between(from: (f64, f64), to: (f64, f64), screen: (u32, u32)) -> Option<Area> {
        let clamp = |value: f64, limit: u32| value.round().clamp(0.0, f64::from(limit)) as u32;
        let (left, right) = (clamp(from.0.min(to.0), screen.0), clamp(from.0.max(to.0), screen.0));
        let (top, bottom) = (clamp(from.1.min(to.1), screen.1), clamp(from.1.max(to.1), screen.1));
        // Video encoders need even sizes.
        let (width, height) = ((right - left) & !1, (bottom - top) & !1);
        (width >= SMALLEST && height >= SMALLEST).then_some(Area { x: left, y: top, width, height })
    }
}

/// What to record and where to put it.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub display: u64,
    /// `None` records the whole screen.
    pub area: Option<Area>,
    /// The video's size, from [`video_size`].
    pub size: (u32, u32),
    pub unfinished: PathBuf,
    pub finished: PathBuf,
}

/// What a recording reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The first picture, or the first sound, has arrived.
    Started,
    /// It is ending by itself; [`Event::CutShort`] or [`Event::Failed`] follows.
    Stopping,
    /// The file is on the Desktop.
    Saved(PathBuf),
    /// The file is on the Desktop, but the recording ended by itself, for this reason: as
    /// when its screen or microphone is unplugged.
    CutShort(PathBuf, String),
    /// It ended and no file could be made; what there is stays for [`recover_either`].
    Failed(String),
    /// A recording that an earlier run didn't finish is now on the Desktop.
    Recovered(PathBuf),
    /// One of those couldn't be saved, for this reason. It is kept.
    NotRecovered(String),
}

/// The video's size for a picture of `width` × `height` pixels: the same shape, scaled
/// down to 1440p if larger, never scaled up, and even each way.
pub fn video_size(width: u32, height: u32) -> (u32, u32) {
    let (short, long) = (width.min(height).max(1), width.max(height).max(1));
    let scale = (f64::from(SHORT_SIDE) / f64::from(short)).min(f64::from(LONG_SIDE) / f64::from(long)).min(1.0);
    let even = |side: u32| (((f64::from(side) * scale).round() as u32) & !1).max(2);
    (even(width), even(height))
}

/// Bits a second for H.264 at this size: sharp text without large files.
pub fn bit_rate((width, height): (u32, u32)) -> u32 {
    let per_second = u64::from(width) * u64::from(height) * u64::from(FRAME_RATE);
    (per_second / 10).clamp(2_000_000, 16_000_000) as u32
}

/// The computer's local date and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// "blankr. recording 2026-11-30 at 09.05.07", without the extension.
pub fn file_stem(product: &str, t: LocalTime) -> String {
    named(product, "recording", t)
}

/// "blankr. audio 2026-11-30 at 09.05.07", without the extension.
pub fn audio_stem(product: &str, t: LocalTime) -> String {
    named(product, "audio", t)
}

fn named(product: &str, what: &str, t: LocalTime) -> String {
    format!(
        "{product} {what} {:04}-{:02}-{:02} at {:02}.{:02}.{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// `folder/stem.extension`, or with " 2", " 3"… if that name is taken. Nothing is
/// overwritten.
pub fn free_path(folder: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("{stem}.{extension}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| folder.join(format!("{stem} {n}.{extension}")))
        .find(|path| !path.exists())
        .expect("a free name exists")
}

/// The folder for recordings that are still being written.
pub fn work_folder(data_folder: &Path) -> PathBuf {
    data_folder.join("Recordings in progress")
}

/// Where a recording is written until it ends. `extension` is the platform's choice.
pub fn unfinished_path(work_folder: &Path, stem: &str, extension: &str) -> PathBuf {
    work_folder.join(format!("{stem}.{extension}"))
}

/// How a file's name ends while it is being put together beside the unfinished one.
const PARTS: [&str; 2] = [".part.mp4", ".part.m4a"];

/// The extensions unfinished recordings have, on either system.
const UNFINISHED_KINDS: [&str; 3] = ["mov", "mp4", audio::UNFINISHED];

/// Turns an unfinished recording into the file at `finished`: `write` makes it beside
/// the unfinished one and it is then moved into place, so the Desktop never holds half
/// a file. The unfinished file is removed once the new one is safe. Returns where it
/// went, which is another name if `finished` has been taken meanwhile.
pub(crate) fn deliver(
    unfinished: &Path,
    finished: &Path,
    write: impl FnOnce(&Path, &Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let extension = finished.extension().unwrap_or_default().to_string_lossy();
    let part = unfinished.with_extension(format!("part.{extension}"));
    let _ = std::fs::remove_file(&part);
    if let Err(error) = write(unfinished, &part) {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    let placed = place(&part, finished);
    let _ = std::fs::remove_file(&part);
    let finished = placed?;
    let _ = std::fs::remove_file(unfinished);
    Ok(finished)
}

/// What to say when [`deliver`] failed: why, and that nothing is lost.
pub(crate) fn kept(why: String) -> String {
    format!("{why}\n{}", text::KEPT)
}

/// Puts a copy of `made` at `wanted`, or at the next free name. Neither way of doing
/// it can replace a file that is already there.
fn place(made: &Path, wanted: &Path) -> Result<PathBuf, String> {
    let folder = wanted.parent().ok_or("There is nowhere to save the recording.")?;
    let stem = wanted.file_stem().unwrap_or_default().to_string_lossy();
    let extension = wanted.extension().unwrap_or_default().to_string_lossy();
    loop {
        let path = free_path(folder, &stem, &extension);
        // A second name for the same data, where the disk allows it, else a copy.
        match std::fs::hard_link(made, &path).or_else(|_| copy_new(made, &path)) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("The recording couldn\u{2019}t be saved: {error}")),
        }
    }
}

/// Copies `from` to a file that must not exist yet, leaving nothing if it fails.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut target = std::fs::File::create_new(to)?;
    let copied = std::io::copy(&mut source, &mut target).and_then(|_| target.sync_all());
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// Recordings an earlier run left behind, because it died or the computer lost power.
pub fn leftovers(work_folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(work_folder) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    // A half-made file is made again from its recording.
    found.retain(|path| {
        let part = PARTS.iter().any(|end| path.to_string_lossy().ends_with(end));
        if part {
            let _ = std::fs::remove_file(path);
        }
        !part
    });
    // Anything else, such as the Finder's notes on the folder, is not a recording.
    found.retain(|path| path.extension().is_some_and(|e| UNFINISHED_KINDS.iter().any(|kind| e == *kind)));
    found.sort();
    found
}

/// Saves each of `unfinished`, as [`leftovers`] found them, to `desktop`. A file that
/// can't be saved is left where it is; an empty one is removed. Returns where each of
/// the others went, or why it couldn't be saved.
pub fn recover_files(
    unfinished: Vec<PathBuf>,
    desktop: &Path,
    recover: impl Fn(&Path, &Path) -> Result<(), String>,
) -> Vec<Result<PathBuf, String>> {
    unfinished
        .into_iter()
        .filter_map(|unfinished| {
            // A recording of sound begins with a description of itself.
            let (extension, nothing) =
                if is_audio(&unfinished) { (audio::EXTENSION, audio::EMPTY) } else { (VIDEO, 0) };
            if std::fs::metadata(&unfinished).is_ok_and(|m| m.len() <= nothing) {
                let _ = std::fs::remove_file(&unfinished);
                return None;
            }
            let stem = unfinished.file_stem()?.to_string_lossy().into_owned();
            Some(deliver(&unfinished, &free_path(desktop, &stem, extension), &recover))
        })
        .collect()
}

fn is_audio(unfinished: &Path) -> bool {
    unfinished.extension().is_some_and(|e| e == audio::UNFINISHED)
}

/// Saves an unfinished recording of either kind, which its extension tells apart.
pub fn recover_either(unfinished: &Path, to: &Path) -> Result<(), String> {
    if is_audio(unfinished) { audio::convert(unfinished, to) } else { recover(unfinished, to) }
}

/// Saves what an earlier run left behind, without holding anything up. Call it once,
/// before recording; `on_event` hears of each file, off the main thread.
pub fn recover_later(folders: &session::Folders, on_event: impl Fn(Event) + Send + 'static) {
    // Looked for now, so that a recording started meanwhile isn't taken for one.
    let unfinished = leftovers(&folders.work);
    if unfinished.is_empty() {
        return;
    }
    let desktop = folders.desktop.clone();
    std::thread::spawn(move || {
        for outcome in recover_files(unfinished, &desktop, recover_either) {
            on_event(match outcome {
                Ok(saved) => Event::Recovered(saved),
                Err(why) => Event::NotRecovered(kept(why)),
            });
        }
    });
}

/// How long a recording has run, not counting pauses.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    /// Time counted before the current run.
    counted: Duration,
    /// When the current run began; `None` while paused.
    since: Option<Instant>,
}

impl Clock {
    pub fn start(now: Instant) -> Clock {
        Clock { counted: Duration::ZERO, since: Some(now) }
    }

    pub fn pause(&mut self, now: Instant) {
        if let Some(since) = self.since.take() {
            self.counted += now.saturating_duration_since(since);
        }
    }

    pub fn resume(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    pub fn paused(&self) -> bool {
        self.since.is_none()
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.counted + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }
}

/// "00:07", "12:30", "1:02:03".
pub fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes:02}:{seconds:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_are_at_most_1440p_in_the_same_shape_and_never_enlarged() {
        assert_eq!(video_size(2560, 1440), (2560, 1440));
        assert_eq!(video_size(3840, 2160), (2560, 1440));
        assert_eq!(video_size(5120, 2880), (2560, 1440));
        assert_eq!(video_size(3024, 1964), (2216, 1440));
        assert_eq!(video_size(1920, 1080), (1920, 1080));
        assert_eq!(video_size(801, 601), (800, 600));
        // Portrait screens and very wide ones.
        assert_eq!(video_size(2160, 3840), (1440, 2560));
        assert_eq!(video_size(3440, 1440), (3440, 1440));
        assert_eq!(video_size(7680, 2160), (4096, 1152));
    }

    #[test]
    fn dragged_areas_stay_on_the_screen() {
        let screen = (1920, 1080);
        let area = Area::between((300.0, 200.0), (100.4, 50.0), screen).unwrap();
        assert_eq!(area, Area { x: 100, y: 50, width: 200, height: 150 });
        let area = Area::between((-50.0, -50.0), (5000.0, 131.0), screen).unwrap();
        assert_eq!(area, Area { x: 0, y: 0, width: 1920, height: 130 });
        assert!(Area::between((10.0, 10.0), (40.0, 400.0), screen).is_none());
    }

    #[test]
    fn bit_rates_stay_sensible() {
        assert_eq!(bit_rate((64, 64)), 2_000_000);
        assert_eq!(bit_rate((2560, 1440)), 11_059_200);
        assert_eq!(bit_rate((4096, 2160)), 16_000_000);
    }

    #[test]
    fn names_say_when_and_never_overwrite() {
        let t = LocalTime { year: 2026, month: 11, day: 3, hour: 9, minute: 5, second: 7 };
        let stem = file_stem("blankr.", t);
        assert_eq!(stem, "blankr. recording 2026-11-03 at 09.05.07");
        let folder = std::env::current_exe().unwrap().with_file_name(format!("recorder-names-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let first = free_path(&folder, &stem, VIDEO);
        assert_eq!(first, folder.join(format!("{stem}.mp4")));
        std::fs::write(&first, b"x").unwrap();
        assert_eq!(free_path(&folder, &stem, VIDEO), folder.join(format!("{stem} 2.mp4")));
        // Sound is named apart from the screen, and counted apart.
        let sound = audio_stem("blankr.", t);
        assert_eq!(sound, "blankr. audio 2026-11-03 at 09.05.07");
        assert_eq!(free_path(&folder, &stem, audio::EXTENSION), folder.join(format!("{stem}.m4a")));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn leftovers_are_saved_once_and_kept_if_unreadable() {
        let root =
            std::env::current_exe().unwrap().with_file_name(format!("recorder-leftovers-{}", std::process::id()));
        let (work, desktop) = (work_folder(&root), root.join("Desktop"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::write(unfinished_path(&work, "good", "mov"), b"video").unwrap();
        std::fs::write(unfinished_path(&work, "broken", "mov"), b"??").unwrap();
        std::fs::write(unfinished_path(&work, "empty", "mov"), b"").unwrap();
        std::fs::write(work.join("good.part.mp4"), b"half").unwrap();
        std::fs::write(work.join("sound.part.m4a"), b"half").unwrap();
        // Sound that never arrived: a description with nothing after it.
        std::fs::write(unfinished_path(&work, "silent", audio::UNFINISHED), [0; 44]).unwrap();
        std::fs::write(work.join(".DS_Store"), b"not a recording").unwrap();
        let saved = recover_files(leftovers(&work), &desktop, |from, to| {
            if from.ends_with("broken.mov") {
                return Err("unreadable".into());
            }
            std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string())
        });
        // In the order of their names.
        let good = desktop.join("good.mp4");
        assert_eq!(saved, vec![Err("unreadable".to_owned()), Ok(good.clone())]);
        assert_eq!(leftovers(&work), vec![work.join("broken.mov")]);
        assert_eq!(std::fs::read(&good).unwrap(), b"video");
        // A name taken meanwhile is left alone.
        let again = unfinished_path(&work, "good", "mov");
        std::fs::write(&again, b"second").unwrap();
        let second = deliver(&again, &good, |from, to| std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string()));
        assert_eq!(second, Ok(desktop.join("good 2.mp4")));
        assert!(!again.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_clock_leaves_out_pauses() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut clock = Clock::start(start);
        clock.pause(at(10));
        clock.pause(at(12));
        assert!(clock.paused());
        assert_eq!(clock.elapsed(at(100)), Duration::from_secs(10));
        clock.resume(at(100));
        clock.resume(at(104));
        assert_eq!(clock.elapsed(at(105)), Duration::from_secs(15));
        assert_eq!(format_elapsed(clock.elapsed(at(105))), "00:15");
        assert_eq!(format_elapsed(Duration::from_secs(3723)), "1:02:03");
    }
}
