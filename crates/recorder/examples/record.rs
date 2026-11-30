//! Makes real recordings and checks what comes out, for automated tests:
//!
//! ```text
//! record <folder> screen     six seconds of the main screen, two of them paused
//! record <folder> area       the same for a 640 × 360 part of it
//! record <folder> die        starts recording, then dies without saving
//! record <folder> recover    saves what `die` left behind
//! record <folder> audio      eight seconds of the microphone, two of them paused
//!                            (`BLANKR_TEST_MICROPHONE=real`, or a tone is recorded)
//! record <video> describe    prints "width height seconds"
//! record <video> pixel <seconds> <x> <y>
//!                            prints "red,green,blue" there (Windows test builds)
//! ```
//!
//! Recordings go to `<folder>/Desktop`. Exits with 0 on success, 2 if this program may
//! not record the screen, 3 if it may not use the microphone, 4 if the microphone
//! couldn't be started, and 1 otherwise.

use std::path::Path;
use std::process::exit;
use std::thread::sleep;
use std::time::Duration;

use blankr_recorder::{
    Area, Event, LocalTime, Recording, Request, UNFINISHED, VIDEO, allowed, audio, describe, displays, file_stem,
    free_path, leftovers, local_time, recover, recover_files, unfinished_path, video_size, work_folder,
};

fn fail(message: String) -> ! {
    eprintln!("FAILED: {message}");
    exit(1);
}

/// Checks that `video` plays and is the size and about the length expected.
fn check(video: &Path, size: (u32, u32), seconds: std::ops::Range<f64>) {
    let Some((width, height, length)) = describe(video) else { fail(format!("{} can't be read", video.display())) };
    let bytes = std::fs::metadata(video).map_or(0, |m| m.len());
    println!("{}: {width}x{height}, {length:.2} s, {bytes} bytes", video.display());
    if (width, height) != size {
        fail(format!("expected {}x{}", size.0, size.1));
    }
    if !seconds.contains(&length) {
        fail(format!("expected between {} and {} seconds", seconds.start, seconds.end));
    }
}

/// The names of an MP4's outermost parts, for saying what a file left behind holds.
fn parts(file: &Path) -> String {
    let Ok(bytes) = std::fs::read(file) else { return "unreadable".to_owned() };
    let (mut at, mut names) = (0usize, Vec::new());
    while let Some(header) = bytes.get(at..at + 8) {
        names.push(String::from_utf8_lossy(&header[4..]).into_owned());
        let mut size = u64::from(u32::from_be_bytes([header[0], header[1], header[2], header[3]]));
        if size == 1 {
            let Some(long) = bytes.get(at + 8..at + 16).and_then(|b| b.try_into().ok()) else { break };
            size = u64::from_be_bytes(long);
        }
        if size < 8 {
            break;
        }
        at = at.saturating_add(usize::try_from(size).unwrap_or(usize::MAX));
    }
    format!("{} bytes: {}", bytes.len(), names.join(" "))
}

/// Windows reports screens in their real pixels only to programs that ask.
#[cfg(windows)]
fn real_pixels() {
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    // SAFETY: a setting of this program, made before anything else.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

#[cfg(all(windows, feature = "test-hooks"))]
fn pixel(video: &Path, mut numbers: impl Iterator<Item = String>) {
    let mut next = || numbers.next().and_then(|n| n.parse::<f64>().ok());
    let (Some(seconds), Some(x), Some(y)) = (next(), next(), next()) else {
        fail("usage: record <video> pixel <seconds> <x> <y>".into())
    };
    let color = blankr_recorder::pixel_at(video, seconds, x, y);
    let Some((red, green, blue)) = color else { fail("the video can't be read".into()) };
    println!("{red},{green},{blue}");
}

/// Records the microphone as the panel does.
fn sound(work: &Path, desktop: &Path) {
    let unfinished = unfinished_path(work, "test audio", audio::UNFINISHED);
    let finished = free_path(desktop, "test audio", audio::EXTENSION);
    let recording = match audio::Recording::start(&unfinished, &finished, |_| {}) {
        Ok(recording) => recording,
        Err(audio::Problem::Denied) => {
            println!("This program may not use the microphone.");
            exit(3);
        }
        Err(audio::Problem::Failed(why)) => {
            println!("{why}");
            exit(4);
        }
    };
    sleep(Duration::from_secs(4));
    recording.pause();
    sleep(Duration::from_secs(2));
    recording.resume();
    sleep(Duration::from_secs(2));
    let loudest = recording.levels().into_iter().fold(0.0_f32, f32::max);
    let file = recording.stop_now().unwrap_or_else(|e| fail(e));
    let Some(seconds) = audio::describe(&file) else { fail(format!("{} can't be read", file.display())) };
    let bytes = std::fs::metadata(&file).map_or(0, |m| m.len());
    println!("{}: {seconds:.2} s, {bytes} bytes, loudest {loudest:.2}", file.display());
    // Six seconds were recorded, less the moment it takes to start.
    if !(4.0..6.8).contains(&seconds) {
        fail("expected about six seconds".into());
    }
    if unfinished.exists() {
        fail("the unfinished file was left behind".into());
    }
}

fn main() {
    #[cfg(windows)]
    real_pixels();
    let mut arguments = std::env::args().skip(1);
    let (Some(folder), Some(what)) = (arguments.next(), arguments.next()) else {
        fail("usage: record <folder> screen|area|die|recover".into())
    };
    let folder = std::path::PathBuf::from(folder);
    if what == "describe" {
        let Some((width, height, seconds)) = describe(&folder) else { fail("the video can't be read".into()) };
        println!("{width} {height} {seconds:.2}");
        return;
    }
    #[cfg(all(windows, feature = "test-hooks"))]
    if what == "pixel" {
        return pixel(&folder, arguments);
    }
    let (work, desktop) = (work_folder(&folder), folder.join("Desktop"));
    std::fs::create_dir_all(&desktop).unwrap_or_else(|e| fail(e.to_string()));

    if what == "recover" {
        let found = leftovers(&work);
        for file in &found {
            println!("left behind: {} ({})", file.display(), parts(file));
            // Saving what was left keeps quiet about why it couldn't, so ask first.
            if let Err(error) = recover(file, &folder.join("trial.mp4")) {
                println!("{error}");
            }
        }
        let saved: Vec<_> = recover_files(found, &desktop, recover).into_iter().flatten().collect();
        let [video] = &saved[..] else { fail(format!("expected one recovered video, found {}", saved.len())) };
        let Some((_, _, length)) = describe(video) else { fail("the recovered video can't be read".into()) };
        println!("recovered {}: {length:.2} s", video.display());
        if length < 2.0 {
            fail("too little of the recording survived".into());
        }
        return;
    }

    if what == "audio" {
        return sound(&work, &desktop);
    }

    let screens = displays();
    for screen in &screens {
        println!("{}{}", screen.label(), if screen.main { ", main" } else { "" });
    }
    if !allowed() {
        println!("This program may not record the screen.");
        exit(2);
    }
    let Some(screen) = screens.iter().find(|s| s.main) else { fail("no screen".into()) };
    let area = (what == "area").then(|| {
        Area::between((40.0, 40.0), (680.0, 400.0), (screen.width, screen.height))
            .unwrap_or_else(|| fail("the screen is too small".into()))
    });
    let size = area.map_or_else(|| video_size(screen.width, screen.height), |a| video_size(a.width, a.height));
    let now = local_time();
    println!("{now:?}");
    let stem = file_stem("test", LocalTime { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5 });
    let request = Request {
        display: screen.id,
        area,
        size,
        unfinished: unfinished_path(&work, &stem, UNFINISHED),
        finished: free_path(&desktop, &stem, VIDEO),
    };
    let recording = Recording::start(&request, |event| {
        if let Event::Failed(message) = event {
            eprintln!("{message}");
        }
    })
    .unwrap_or_else(|e| fail(e));
    if what == "die" {
        sleep(Duration::from_secs(8));
        std::process::abort();
    }
    sleep(Duration::from_secs(3));
    recording.pause();
    sleep(Duration::from_secs(2));
    recording.resume();
    sleep(Duration::from_secs(1));
    let video = recording.stop_now().unwrap_or_else(|e| fail(e));
    if video.parent() != Some(desktop.as_path()) {
        fail(format!("saved to {}", video.display()));
    }
    // Four seconds were recorded, less the moment it takes to start.
    check(&video, size, 2.0..4.6);
    if request.unfinished.exists() {
        fail("the unfinished file was left behind".into());
    }
}
