//! Makes real recordings and checks what comes out, for automated tests:
//!
//! ```text
//! record <folder> screen     six seconds of the main screen, two of them paused
//! record <folder> area       the same for a 640 × 360 part of it
//! record <folder> die        starts recording, then dies without saving
//! record <folder> recover    saves what `die` left behind
//! ```
//!
//! Videos go to `<folder>/Desktop`. Exits with 0 on success, 2 if this program may
//! not record the screen, and 1 otherwise.

use std::path::Path;
use std::process::exit;
use std::thread::sleep;
use std::time::Duration;

use blankr_recorder::{
    Area, Event, LocalTime, Recording, Request, UNFINISHED, allowed, describe, displays, file_stem, free_path,
    leftovers, local_time, recover, recover_files, unfinished_path, video_size, work_folder,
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

fn main() {
    let mut arguments = std::env::args().skip(1);
    let (Some(folder), Some(what)) = (arguments.next(), arguments.next()) else {
        fail("usage: record <folder> screen|area|die|recover".into())
    };
    let folder = std::path::PathBuf::from(folder);
    let (work, desktop) = (work_folder(&folder), folder.join("Desktop"));
    std::fs::create_dir_all(&desktop).unwrap_or_else(|e| fail(e.to_string()));

    if what == "recover" {
        let saved = recover_files(leftovers(&work), &desktop, recover);
        let [video] = &saved[..] else { fail(format!("expected one recovered video, found {}", saved.len())) };
        let Some((_, _, length)) = describe(video) else { fail("the recovered video can't be read".into()) };
        println!("recovered {}: {length:.2} s", video.display());
        if length < 2.0 {
            fail("too little of the recording survived".into());
        }
        return;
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
        finished: free_path(&desktop, &stem),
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
