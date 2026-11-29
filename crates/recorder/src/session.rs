//! What a panel does with the recorder: one recording at a time, what to show about
//! it, and how the last one ended. Both systems' panels draw this.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::{
    Area, Clock, Display, Event, Recording, Request, UNFINISHED, file_stem, free_path, local_time, unfinished_path,
    video_size,
};

/// Where videos are kept while they are made, and where they end up.
#[derive(Debug, Clone, PartialEq)]
pub struct Folders {
    pub work: PathBuf,
    pub desktop: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
    /// Waiting for the first picture.
    Starting,
    Recording,
    Paused,
    Saving,
}

/// What to tell the user, until the next recording.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    Saved(PathBuf),
    /// A recording an earlier run didn't finish, saved now.
    Recovered(PathBuf),
    Failed(String),
    /// macOS has to allow recording first.
    Permission,
}

pub struct Session {
    current: Option<Recording>,
    phase: Phase,
    clock: Clock,
    notice: Option<Notice>,
    /// The size of the video being recorded.
    size: (u32, u32),
    area: bool,
}

impl Default for Session {
    fn default() -> Session {
        Session {
            current: None,
            phase: Phase::Ready,
            clock: Clock::start(Instant::now()),
            notice: None,
            size: (0, 0),
            area: false,
        }
    }
}

impl Session {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Whether a recording is under way or being saved.
    pub fn busy(&self) -> bool {
        self.phase != Phase::Ready
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn set_notice(&mut self, notice: Option<Notice>) {
        self.notice = notice;
    }

    /// The video's size, and whether only an area of the screen is in it.
    pub fn picture(&self) -> ((u32, u32), bool) {
        (self.size, self.area)
    }

    pub fn elapsed(&self) -> Duration {
        match self.phase {
            Phase::Ready | Phase::Starting => Duration::ZERO,
            _ => self.clock.elapsed(Instant::now()),
        }
    }

    /// Records `display`, or only `area` of it. `on_event` hears how it goes; pass what
    /// it receives to [`Session::handle`] on the main thread.
    pub fn start(
        &mut self,
        product: &str,
        folders: &Folders,
        display: &Display,
        area: Option<Area>,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) {
        if self.busy() {
            return;
        }
        let size = area.map_or_else(|| video_size(display.width, display.height), |a| video_size(a.width, a.height));
        let stem = file_stem(product, local_time());
        let request = Request {
            display: display.id,
            area,
            size,
            unfinished: unfinished_path(&folders.work, &stem, UNFINISHED),
            finished: free_path(&folders.desktop, &stem),
        };
        (self.size, self.area, self.notice) = (size, area.is_some(), None);
        match Recording::start(&request, on_event) {
            Ok(recording) => {
                self.current = Some(recording);
                self.phase = Phase::Starting;
            }
            Err(message) => self.notice = Some(Notice::Failed(message)),
        }
    }

    pub fn pause_or_resume(&mut self) {
        let Some(recording) = &self.current else { return };
        match self.phase {
            Phase::Recording => {
                recording.pause();
                self.clock.pause(Instant::now());
                self.phase = Phase::Paused;
            }
            Phase::Paused => {
                recording.resume();
                self.clock.resume(Instant::now());
                self.phase = Phase::Recording;
            }
            _ => {}
        }
    }

    /// Ends the recording; the video arrives as an event.
    pub fn stop(&mut self) {
        if let Some(recording) = &self.current
            && self.phase != Phase::Saving
        {
            recording.stop();
            self.clock.pause(Instant::now());
            self.phase = Phase::Saving;
        }
    }

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Started => {
                if self.phase == Phase::Starting {
                    self.clock = Clock::start(Instant::now());
                    self.phase = Phase::Recording;
                }
            }
            Event::Saved(video) => self.end(Notice::Saved(video)),
            Event::Failed(message) => self.end(Notice::Failed(message)),
            Event::Recovered(video) => {
                if !self.busy() {
                    self.notice = Some(Notice::Recovered(video));
                }
            }
        }
    }

    fn end(&mut self, notice: Notice) {
        self.current = None;
        self.phase = Phase::Ready;
        self.notice = Some(notice);
    }

    /// Saves any recording before the program ends, which can take a moment.
    pub fn finish_before_quitting(&mut self) {
        if let Some(recording) = self.current.take() {
            let notice = match recording.stop_now() {
                Ok(video) => Notice::Saved(video),
                Err(message) => Notice::Failed(message),
            };
            self.end(notice);
        }
    }
}
