//! A made-up sound in place of the microphone, so that tests never listen to anyone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{RATE, Tape};

/// A 440 Hz tone that rises and falls as speech does, so that the level display has
/// something to show.
pub(super) struct Tone {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Tone {
    pub(super) fn start(tape: Arc<Tape>) -> Tone {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let began = Instant::now();
            let mut made = 0u64;
            while !stopped.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
                // As many samples as time has passed, however late this thread wakes.
                let due = (began.elapsed().as_secs_f64() * f64::from(RATE)) as u64;
                let samples: Vec<i16> = (made..due)
                    .map(|n| {
                        let t = n as f64 / f64::from(RATE);
                        // Syllables within phrases, with a breath between them.
                        let (phrase, syllable) = ((t * 2.3).sin().abs(), (t * 9.1).sin().abs());
                        let swell = 0.004 + 0.45 * phrase.powi(3) * (0.15 + 0.85 * syllable * syllable);
                        ((t * 440.0 * std::f64::consts::TAU).sin() * swell * 32_000.0) as i16
                    })
                    .collect();
                made = due;
                tape.hear(&samples);
            }
        });
        Tone { stop, thread: Some(thread) }
    }
}

impl Drop for Tone {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
