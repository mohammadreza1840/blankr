//! What a panel does with the recorder: one recording at a time, of the screen or of
//! sound, what to show about it, and how the last one ended. Both systems' panels draw
//! this.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::{
    Area, Clock, Display, Event, Recording, Request, UNFINISHED, VIDEO, audio, audio_stem, file_stem, free_path,
    local_time, unfinished_path, video_size,
};

/// What is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Screen,
    Audio,
}

/// Where recordings are kept while they are made, and where they end up.
#[derive(Debug, Clone, PartialEq)]
pub struct Folders {
    pub work: PathBuf,
    pub desktop: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
    /// Waiting for the first picture or sound.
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
    /// Saved, but it ended by itself, for this reason.
    CutShort(PathBuf, String),
    Failed(String),
    /// It never began, for this reason.
    NotStarted(String),
    /// macOS has to allow recording the screen first.
    Permission,
    /// The system has to allow the microphone first.
    MicrophonePermission,
}

impl Notice {
    /// Whether this is about starting a recording, and so of no interest once
    /// something else is chosen.
    pub fn about_starting(&self) -> bool {
        matches!(self, Notice::NotStarted(_) | Notice::Permission | Notice::MicrophonePermission)
    }
}

/// The recording under way.
enum Current {
    Screen(Recording),
    Audio(audio::Recording),
}

impl Current {
    fn pause(&self) {
        match self {
            Current::Screen(recording) => recording.pause(),
            Current::Audio(recording) => recording.pause(),
        }
    }

    fn resume(&self) {
        match self {
            Current::Screen(recording) => recording.resume(),
            Current::Audio(recording) => recording.resume(),
        }
    }

    fn stop(&self) {
        match self {
            Current::Screen(recording) => recording.stop(),
            Current::Audio(recording) => recording.stop(),
        }
    }

    fn stop_now(&self) -> Result<PathBuf, String> {
        match self {
            Current::Screen(recording) => recording.stop_now(),
            Current::Audio(recording) => recording.stop_now(),
        }
    }
}

pub struct Session {
    current: Option<Current>,
    /// What is being recorded, or was last.
    kind: Kind,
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
            kind: Kind::Screen,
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

    /// What is being recorded, or was last.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// How loud the sound being recorded was lately, oldest first, from 0 to 1.
    pub fn levels(&self) -> Vec<f32> {
        match &self.current {
            Some(Current::Audio(recording)) => recording.levels(),
            _ => Vec::new(),
        }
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
            finished: free_path(&folders.desktop, &stem, VIDEO),
        };
        (self.kind, self.size, self.area, self.notice) = (Kind::Screen, size, area.is_some(), None);
        match Recording::start(&request, on_event) {
            Ok(recording) => self.began(Current::Screen(recording)),
            Err(message) => self.notice = Some(Notice::NotStarted(message)),
        }
    }

    /// Records the default microphone. Ask for the permission first, where
    /// [`audio::access`] says to.
    pub fn start_audio(&mut self, product: &str, folders: &Folders, on_event: impl Fn(Event) + Send + Sync + 'static) {
        if self.busy() {
            return;
        }
        let stem = audio_stem(product, local_time());
        let unfinished = unfinished_path(&folders.work, &stem, audio::UNFINISHED);
        let finished = free_path(&folders.desktop, &stem, audio::EXTENSION);
        (self.kind, self.notice) = (Kind::Audio, None);
        match audio::Recording::start(&unfinished, &finished, on_event) {
            Ok(recording) => self.began(Current::Audio(recording)),
            Err(audio::Problem::Denied) => self.notice = Some(Notice::MicrophonePermission),
            Err(audio::Problem::Failed(message)) => self.notice = Some(Notice::NotStarted(message)),
        }
    }

    fn began(&mut self, recording: Current) {
        self.current = Some(recording);
        self.phase = Phase::Starting;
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

    /// Ends the recording; the file arrives as an event.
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
            Event::Stopping => {
                if self.current.is_some() && self.phase != Phase::Saving {
                    if self.phase == Phase::Starting {
                        self.clock = Clock::start(Instant::now());
                    }
                    self.clock.pause(Instant::now());
                    self.phase = Phase::Saving;
                }
            }
            Event::Saved(file) => self.end(Notice::Saved(file)),
            Event::CutShort(file, why) => self.end(Notice::CutShort(file, why)),
            Event::Failed(message) => self.end(Notice::Failed(message)),
            Event::Recovered(file) => {
                if !self.busy() {
                    self.notice = Some(Notice::Recovered(file));
                }
            }
            Event::NotRecovered(why) => {
                if !self.busy() {
                    self.notice = Some(Notice::Failed(why));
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
                Ok(file) => Notice::Saved(file),
                Err(message) => Notice::Failed(message),
            };
            self.end(notice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_a_recording_ended_is_said() {
        let mut session = Session::default();
        let file = PathBuf::from("a.m4a");
        session.handle(Event::CutShort(file.clone(), "Unplugged.".to_owned()));
        assert_eq!(session.notice(), Some(&Notice::CutShort(file, "Unplugged.".to_owned())));
        assert!(!session.busy());
        session.handle(Event::NotRecovered("Unreadable.".to_owned()));
        assert_eq!(session.notice(), Some(&Notice::Failed("Unreadable.".to_owned())));
        // With nothing under way, there is nothing to stop.
        session.handle(Event::Stopping);
        assert_eq!(session.phase(), Phase::Ready);
    }
}
