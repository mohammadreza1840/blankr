//! The panel's System tab: what the computer is doing, read from the operating system,
//! and how it is laid out. macOS and Windows differ only in where the numbers come from
//! and in who paints the shapes.
//!
//! Nothing runs on its own. A [`Monitor`] reads the machine when asked, which the panel
//! only does while the tab is in view.

pub mod format;
pub mod scene;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

use std::collections::VecDeque;
use std::time::Instant;

#[cfg(target_os = "macos")]
use mac::Source;
#[cfg(windows)]
use win::Source;

/// Seconds between readings while the tab is open.
pub const INTERVAL: f64 = 2.0;
/// Readings kept for the charts: two minutes.
pub const HISTORY: usize = 60;
/// Readings between looks at things that change slowly (disk space, battery).
const SLOW_EVERY: u32 = 15;

/// Facts that don't change while the computer is on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Machine {
    /// "macOS 26.2", "Windows 11 24H2 (build 26100)".
    pub system: String,
    /// The maker's model name or identifier.
    pub model: String,
    pub processor: String,
    /// "8 cores (4 performance, 4 efficiency)" or "6 cores, 12 threads".
    pub cores: String,
    pub memory_total: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
    /// Space in use in the swap or page file.
    pub swap: Option<u64>,
}

impl Memory {
    pub fn available(&self) -> u64 {
        self.total.saturating_sub(self.used)
    }
}

/// The disk the system is installed on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Storage {
    pub name: String,
    pub total: u64,
    pub available: u64,
}

impl Storage {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    Charging,
    /// Plugged in and not charging: full, or being held.
    PluggedIn,
    OnBattery,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Battery {
    /// 0 to 100.
    pub charge: f64,
    pub power: Power,
    /// Until empty, or until full while charging.
    pub minutes_left: Option<u32>,
    /// What it holds now against what it held new, 0 to 100.
    pub health: Option<f64>,
    pub cycles: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    /// 0 to 100.
    pub usage: Option<f64>,
    pub memory_used: Option<u64>,
    /// Its own memory, if it has any apart from the computer's.
    pub memory_total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Temperature {
    pub name: String,
    pub celsius: f64,
}

/// One reading of the computer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// 0 to 100; unknown on the very first reading, which has nothing to compare with.
    pub cpu: Option<f64>,
    pub memory: Option<Memory>,
    pub storage: Option<Storage>,
    pub battery: Option<Battery>,
    /// Bytes per second received and sent.
    pub network: Option<(f64, f64)>,
    pub gpu: Option<Gpu>,
    pub temperatures: Vec<Temperature>,
    /// The system's own word for how it is coping with heat.
    pub thermal: Option<&'static str>,
    pub uptime_seconds: u64,
}

/// Totals that only grow; two of them a moment apart give a rate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Counters {
    /// Processor time spent working, and in all.
    cpu_busy: u64,
    cpu_total: u64,
    received: u64,
    sent: u64,
}

fn cpu_percent(before: Counters, now: Counters) -> Option<f64> {
    let total = now.cpu_total.checked_sub(before.cpu_total).filter(|t| *t > 0)?;
    let busy = now.cpu_busy.saturating_sub(before.cpu_busy);
    Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

/// Bytes per second. A total that went backwards (an adapter was removed) counts as
/// nothing rather than as a huge number.
fn rate(before: u64, now: u64, seconds: f64) -> f64 {
    if seconds <= 0.0 { 0.0 } else { now.saturating_sub(before) as f64 / seconds }
}

/// Recent readings, oldest first, for the charts.
#[derive(Debug, Clone, Default)]
pub struct History {
    pub cpu: VecDeque<f64>,
    pub gpu: VecDeque<f64>,
    pub received: VecDeque<f64>,
    pub sent: VecDeque<f64>,
}

impl History {
    fn add(&mut self, snapshot: &Snapshot) {
        let push = |series: &mut VecDeque<f64>, value: Option<f64>| {
            let Some(value) = value else { return };
            if series.len() == HISTORY {
                series.pop_front();
            }
            series.push_back(value);
        };
        push(&mut self.cpu, snapshot.cpu);
        push(&mut self.gpu, snapshot.gpu.as_ref().and_then(|g| g.usage));
        push(&mut self.received, snapshot.network.map(|n| n.0));
        push(&mut self.sent, snapshot.network.map(|n| n.1));
    }
}

/// Reads the computer and remembers enough to turn totals into rates.
pub struct Monitor {
    source: Source,
    pub machine: Machine,
    pub history: History,
    pub latest: Snapshot,
    previous: Option<(Instant, Counters)>,
    readings: u32,
}

impl Monitor {
    /// Notes the facts that don't change.
    pub fn new() -> Monitor {
        let mut source = Source::new();
        let machine = source.machine();
        Monitor {
            source,
            machine,
            history: History::default(),
            latest: Snapshot::default(),
            previous: None,
            readings: 0,
        }
    }

    /// Forgets the charts and totals, so a long gap isn't drawn as one moment.
    pub fn pause(&mut self) {
        self.history = History::default();
        self.previous = None;
        self.readings = 0;
    }

    /// Takes one reading.
    pub fn sample(&mut self) {
        let now = Instant::now();
        let counters = self.source.counters();
        let mut snapshot = Snapshot {
            memory: self.source.memory(),
            gpu: self.source.gpu(),
            uptime_seconds: self.source.uptime_seconds(),
            ..Snapshot::default()
        };
        if let Some((then, before)) = self.previous {
            let seconds = now.duration_since(then).as_secs_f64();
            snapshot.cpu = cpu_percent(before, counters);
            snapshot.network =
                Some((rate(before.received, counters.received, seconds), rate(before.sent, counters.sent, seconds)));
        }
        self.previous = Some((now, counters));
        if self.readings.is_multiple_of(SLOW_EVERY) {
            snapshot.storage = self.source.storage();
            snapshot.battery = self.source.battery();
        } else {
            snapshot.storage = self.latest.storage.take();
            snapshot.battery = self.latest.battery.take();
        }
        // Temperatures move slowly too, but more than disk space does.
        if self.readings.is_multiple_of(3) {
            (snapshot.temperatures, snapshot.thermal) = self.source.temperatures();
        } else {
            snapshot.temperatures = std::mem::take(&mut self.latest.temperatures);
            snapshot.thermal = self.latest.thermal;
        }
        self.readings = self.readings.wrapping_add(1);
        self.history.add(&snapshot);
        self.latest = snapshot;
    }
}

impl Default for Monitor {
    fn default() -> Monitor {
        Monitor::new()
    }
}

/// Stands in on systems the panel doesn't run on, so the rest can still be tested there.
#[cfg(not(any(target_os = "macos", windows)))]
struct Source;

#[cfg(not(any(target_os = "macos", windows)))]
impl Source {
    fn new() -> Source {
        Source
    }
    fn machine(&mut self) -> Machine {
        Machine::default()
    }
    fn counters(&mut self) -> Counters {
        Counters::default()
    }
    fn memory(&mut self) -> Option<Memory> {
        None
    }
    fn storage(&mut self) -> Option<Storage> {
        None
    }
    fn battery(&mut self) -> Option<Battery> {
        None
    }
    fn gpu(&mut self) -> Option<Gpu> {
        None
    }
    fn temperatures(&mut self) -> (Vec<Temperature>, Option<&'static str>) {
        (Vec::new(), None)
    }
    fn uptime_seconds(&mut self) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_come_from_the_difference_between_totals() {
        let before = Counters { cpu_busy: 100, cpu_total: 1000, received: 5000, sent: 100 };
        let now = Counters { cpu_busy: 350, cpu_total: 2000, received: 9000, sent: 50 };
        assert_eq!(cpu_percent(before, now), Some(25.0));
        assert_eq!(cpu_percent(now, now), None);
        assert_eq!(rate(before.received, now.received, 2.0), 2000.0);
        assert_eq!(rate(before.sent, now.sent, 2.0), 0.0);
    }

    #[test]
    fn charts_keep_only_recent_readings() {
        let mut history = History::default();
        for i in 0..HISTORY + 5 {
            history.add(&Snapshot { cpu: Some(i as f64), ..Snapshot::default() });
        }
        assert_eq!(history.cpu.len(), HISTORY);
        assert_eq!(history.cpu.front(), Some(&5.0));
        assert!(history.gpu.is_empty());
    }

    /// Runs on the computers the panel supports, including in CI.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn reads_this_computer() {
        let mut monitor = Monitor::new();
        monitor.sample();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let started = Instant::now();
        monitor.sample();
        eprintln!("a reading took {:?}", started.elapsed());
        let (machine, now) = (&monitor.machine, &monitor.latest);
        eprintln!("{machine:?}\n{now:?}");
        assert!(!machine.system.is_empty() && !machine.processor.is_empty() && !machine.model.is_empty());
        assert!(machine.memory_total > 1 << 30);
        assert!(now.cpu.is_some_and(|c| (0.0..=100.0).contains(&c)));
        assert!(now.network.is_some() && now.uptime_seconds > 0);
        let memory = now.memory.expect("memory use is readable");
        assert!(memory.used > 0 && memory.used < memory.total);
        let storage = now.storage.as_ref().expect("the system disk is readable");
        assert!(storage.total > 0 && storage.available <= storage.total);
    }
}
