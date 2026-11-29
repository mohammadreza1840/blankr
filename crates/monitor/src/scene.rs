//! Where everything on the System tab goes, as a list of shapes. Each platform only has
//! to paint cards, text, rings, bars and charts, so both show the same page.
//!
//! Coordinates are points from the top left.

use crate::format::{self, DISK, MEMORY};
use crate::{HISTORY, History, Machine, Power, Snapshot};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a color means; the platform picks the color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Text,
    Quiet,
    Accent,
    Good,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// The outline that groups a section.
    Card(Rect),
    Text {
        at: Rect,
        text: String,
        size: f64,
        strong: bool,
        tone: Tone,
        align: Align,
    },
    /// A circular gauge, filled clockwise from the top.
    Ring {
        center: (f64, f64),
        radius: f64,
        thickness: f64,
        fraction: f64,
        tone: Tone,
    },
    Bar {
        at: Rect,
        fraction: f64,
        tone: Tone,
    },
    /// A line over recent readings, newest at the right edge, each from 0 to 1.
    Chart {
        at: Rect,
        values: Vec<f64>,
        capacity: usize,
        tone: Tone,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub items: Vec<Item>,
    pub height: f64,
    /// The same information in a sentence, for screen readers.
    pub summary: String,
}

/// Said in place of a number the computer doesn't offer.
pub const UNAVAILABLE: &str = "Not available";

const MARGIN: f64 = 12.0;
const PADDING: f64 = 12.0;
const GAP: f64 = 8.0;
const LINE: f64 = 16.0;

/// Green until three quarters full, then orange, then red.
fn load_tone(percent: f64) -> Tone {
    if percent >= 90.0 {
        Tone::Danger
    } else if percent >= 75.0 {
        Tone::Warning
    } else {
        Tone::Accent
    }
}

struct Page {
    scene: Scene,
    width: f64,
    y: f64,
}

impl Page {
    fn inner(&self) -> f64 {
        self.width - 2.0 * (MARGIN + PADDING)
    }

    fn text(&mut self, at: Rect, text: impl Into<String>, size: f64, strong: bool, tone: Tone, align: Align) {
        self.scene.items.push(Item::Text { at, text: text.into(), size, strong, tone, align });
    }

    /// A card with a title on the left and a figure on the right. `body` adds rows
    /// below and moves down past them.
    fn card(&mut self, title: &str, figure: &str, body: impl FnOnce(&mut Page)) {
        let top = self.y;
        let at = self.scene.items.len();
        self.y += PADDING - 2.0;
        let (x, inner) = (MARGIN + PADDING, self.inner());
        let head = Rect { x, y: self.y, width: inner, height: LINE };
        self.text(head, title, 12.0, true, Tone::Text, Align::Left);
        if !figure.is_empty() {
            self.text(head, figure, 12.0, true, Tone::Text, Align::Right);
        }
        self.y += LINE + 4.0;
        body(self);
        self.y += PADDING - 4.0;
        let card = Rect { x: MARGIN, y: top, width: self.width - 2.0 * MARGIN, height: self.y - top };
        self.scene.items.insert(at, Item::Card(card));
        self.y += GAP;
    }

    /// A name on the left and its value on the right.
    fn row(&mut self, name: &str, value: impl Into<String>) {
        let at = Rect { x: MARGIN + PADDING, y: self.y, width: self.inner(), height: LINE };
        self.text(at, name, 11.0, false, Tone::Quiet, Align::Left);
        self.text(at, value, 11.0, false, Tone::Text, Align::Right);
        self.y += LINE;
    }

    /// A line of small print across the card.
    fn caption(&mut self, text: impl Into<String>) {
        let at = Rect { x: MARGIN + PADDING, y: self.y, width: self.inner(), height: LINE };
        self.text(at, text, 11.0, false, Tone::Quiet, Align::Left);
        self.y += LINE;
    }

    fn bar(&mut self, percent: f64, tone: Tone) {
        let at = Rect { x: MARGIN + PADDING, y: self.y + 2.0, width: self.inner(), height: 6.0 };
        self.scene.items.push(Item::Bar { at, fraction: (percent / 100.0).clamp(0.0, 1.0), tone });
        self.y += 14.0;
    }

    fn chart(&mut self, values: Vec<f64>, height: f64, tone: Tone) {
        let at = Rect { x: MARGIN + PADDING, y: self.y + 2.0, width: self.inner(), height };
        self.scene.items.push(Item::Chart { at, values, capacity: HISTORY, tone });
        self.y += height + 8.0;
    }

    /// The three gauges across the top.
    fn gauges(&mut self, gauges: [(&str, Option<f64>, Tone); 3]) {
        let column = (self.width - 2.0 * MARGIN) / 3.0;
        for (index, (name, value, tone)) in gauges.into_iter().enumerate() {
            let center = (MARGIN + column * (index as f64 + 0.5), self.y + 36.0);
            let fraction = value.map_or(0.0, |v| (v / 100.0).clamp(0.0, 1.0));
            self.scene.items.push(Item::Ring { center, radius: 32.0, thickness: 6.0, fraction, tone });
            let figure = value.map_or_else(|| "\u{2013}".to_owned(), format::percent);
            let middle = Rect { x: center.0 - 28.0, y: center.1 - 9.0, width: 56.0, height: 18.0 };
            self.text(middle, figure, 14.0, true, Tone::Text, Align::Center);
            let below = Rect { x: center.0 - column / 2.0, y: center.1 + 38.0, width: column, height: LINE };
            self.text(below, name, 11.0, false, Tone::Quiet, Align::Center);
        }
        self.y += 98.0;
    }
}

fn share(series: impl IntoIterator<Item = f64>, most: f64) -> Vec<f64> {
    series.into_iter().map(|v| (v / most).clamp(0.0, 1.0)).collect()
}

/// The whole tab for one reading, `width` points wide.
pub fn layout(machine: &Machine, now: &Snapshot, history: &History, width: f64) -> Scene {
    let mut page = Page { scene: Scene::default(), width, y: MARGIN };

    let memory_percent = now.memory.filter(|m| m.total > 0).map(|m| m.used as f64 / m.total as f64 * 100.0);
    let disk_percent = now.storage.as_ref().filter(|s| s.total > 0).map(|s| s.used() as f64 / s.total as f64 * 100.0);
    // The third gauge is the battery where there is one, and the disk where there isn't.
    let third = match &now.battery {
        Some(b) => ("Battery", Some(b.charge), if b.charge <= 20.0 { Tone::Danger } else { Tone::Good }),
        None => ("Disk", disk_percent, load_tone(disk_percent.unwrap_or(0.0))),
    };
    page.gauges([
        ("Processor", now.cpu, load_tone(now.cpu.unwrap_or(0.0))),
        ("Memory", memory_percent, load_tone(memory_percent.unwrap_or(0.0))),
        third,
    ]);

    page.card("Processor", &now.cpu.map_or_else(String::new, format::percent), |page| {
        page.caption(machine.processor.clone());
        page.caption(machine.cores.clone());
        page.chart(share(history.cpu.iter().copied(), 100.0), 34.0, Tone::Accent);
    });

    page.card("Memory", &memory_percent.map_or_else(String::new, format::percent), |page| match now.memory {
        Some(memory) => {
            let percent = memory_percent.unwrap_or(0.0);
            page.bar(percent, load_tone(percent));
            page.row("Used", format::bytes(memory.used as f64, MEMORY));
            page.row("Available", format::bytes(memory.available() as f64, MEMORY));
            page.row("Total", format::bytes(memory.total as f64, MEMORY));
            if let Some(swap) = memory.swap {
                page.row("Swapped to disk", format::bytes(swap as f64, MEMORY));
            }
        }
        None => page.caption(UNAVAILABLE),
    });

    page.card("Network", "", |page| match now.network {
        Some((received, sent)) => {
            // One scale for both, so they can be compared; quiet traffic stays low.
            let most = history.received.iter().chain(&history.sent).fold(10_000.0_f64, |m, &v| m.max(v));
            page.row("\u{2193} Download", format::speed(received));
            page.chart(share(history.received.iter().copied(), most), 24.0, Tone::Accent);
            page.row("\u{2191} Upload", format::speed(sent));
            page.chart(share(history.sent.iter().copied(), most), 24.0, Tone::Good);
        }
        None => page.caption("Measuring\u{2026}"),
    });

    page.card("Storage", &disk_percent.map_or_else(String::new, format::percent), |page| match &now.storage {
        Some(disk) => {
            let percent = disk_percent.unwrap_or(0.0);
            page.caption(disk.name.clone());
            page.bar(percent, load_tone(percent));
            page.row("Used", format::bytes(disk.used() as f64, DISK));
            page.row("Available", format::bytes(disk.available as f64, DISK));
            page.row("Total", format::bytes(disk.total as f64, DISK));
        }
        None => page.caption(UNAVAILABLE),
    });

    let usage = now.gpu.as_ref().and_then(|g| g.usage);
    page.card("Graphics", &usage.map_or_else(String::new, format::percent), |page| match &now.gpu {
        Some(gpu) => {
            if !gpu.name.is_empty() {
                page.caption(gpu.name.clone());
            }
            if usage.is_some() {
                page.chart(share(history.gpu.iter().copied(), 100.0), 24.0, Tone::Accent);
            } else {
                page.row("Utilization", UNAVAILABLE);
            }
            let used = gpu.memory_used.map(|b| format::bytes(b as f64, MEMORY));
            let total = gpu.memory_total.map(|b| format::bytes(b as f64, MEMORY));
            let memory = match (used, total) {
                (Some(used), Some(total)) => format!("{used} of {total}"),
                (Some(used), None) => format!("{used}, shared with the system"),
                (None, Some(total)) => total,
                (None, None) => UNAVAILABLE.to_owned(),
            };
            page.row("Memory in use", memory);
        }
        None => page.caption(UNAVAILABLE),
    });

    if let Some(battery) = &now.battery {
        page.card("Battery", &format::percent(battery.charge), |page| {
            page.bar(battery.charge, if battery.charge <= 20.0 { Tone::Danger } else { Tone::Good });
            let state = match battery.power {
                Power::Charging => "Charging",
                Power::PluggedIn => "Plugged in, not charging",
                Power::OnBattery => "On battery",
            };
            page.row("Status", state);
            if let Some(minutes) = battery.minutes_left {
                let name = if battery.power == Power::Charging { "Full in" } else { "Time left" };
                page.row(name, format::duration(u64::from(minutes) * 60));
            }
            page.row("Health", battery.health.map_or_else(|| UNAVAILABLE.to_owned(), format::percent));
            if let Some(cycles) = battery.cycles {
                page.row("Charge cycles", cycles.to_string());
            }
        });
    }

    page.card("Temperature", "", |page| {
        for reading in &now.temperatures {
            page.row(&reading.name, format!("{:.0} \u{00B0}C", reading.celsius));
        }
        if let Some(state) = now.thermal {
            page.row("Thermal state", state);
        }
        if now.temperatures.is_empty() && now.thermal.is_none() {
            page.caption("This computer doesn't report temperatures.");
        }
    });

    page.card("System", "", |page| {
        page.row("Software", machine.system.clone());
        page.row("Model", machine.model.clone());
        page.row("Memory installed", format::bytes(machine.memory_total as f64, MEMORY));
        page.row("Up for", format::duration(now.uptime_seconds));
    });

    let unknown = || "unknown".to_owned();
    page.scene.summary = format!(
        "Processor {}, memory {}, {} {}.",
        now.cpu.map_or_else(unknown, format::percent),
        memory_percent.map_or_else(unknown, format::percent),
        third.0.to_lowercase(),
        third.1.map_or_else(unknown, format::percent),
    );
    page.scene.height = page.y - GAP + MARGIN;
    page.scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Battery, Gpu, Memory, Storage, Temperature};

    fn full() -> (Machine, Snapshot, History) {
        let machine = Machine {
            system: "macOS 26.2".into(),
            model: "Mac15,3".into(),
            processor: "Apple M3".into(),
            cores: "8 cores".into(),
            memory_total: 16 << 30,
        };
        let now = Snapshot {
            cpu: Some(93.0),
            memory: Some(Memory { used: 12 << 30, total: 16 << 30, swap: Some(0) }),
            storage: Some(Storage { name: "Macintosh HD".into(), total: 500, available: 100 }),
            battery: Some(Battery {
                charge: 15.0,
                power: Power::OnBattery,
                minutes_left: Some(90),
                health: Some(97.0),
                cycles: Some(12),
            }),
            network: Some((1000.0, 20.0)),
            gpu: Some(Gpu {
                name: "Apple M3".into(),
                usage: Some(20.0),
                memory_used: Some(1 << 30),
                memory_total: None,
            }),
            temperatures: vec![Temperature { name: "Processor".into(), celsius: 48.2 }],
            thermal: Some("Normal"),
            uptime_seconds: 4000,
        };
        let history = History { cpu: [10.0, 93.0].into(), received: [1000.0].into(), ..History::default() };
        (machine, now, history)
    }

    fn texts(scene: &Scene) -> Vec<&str> {
        scene
            .items
            .iter()
            .filter_map(|i| if let Item::Text { text, .. } = i { Some(text.as_str()) } else { None })
            .collect()
    }

    fn inside(scene: &Scene, width: f64) {
        for item in &scene.items {
            let r = match item {
                Item::Card(r) | Item::Text { at: r, .. } | Item::Bar { at: r, .. } | Item::Chart { at: r, .. } => *r,
                Item::Ring { center, radius, .. } => {
                    Rect { x: center.0 - radius, y: center.1 - radius, width: 2.0 * radius, height: 2.0 * radius }
                }
            };
            assert!(r.x >= 0.0 && r.x + r.width <= width, "{item:?}");
            assert!(r.y >= 0.0 && r.y + r.height <= scene.height, "{item:?}");
        }
    }

    #[test]
    fn shows_every_section_within_the_panel() {
        let (machine, now, history) = full();
        let scene = layout(&machine, &now, &history, 380.0);
        inside(&scene, 380.0);
        let texts = texts(&scene);
        for wanted in [
            "Processor",
            "Memory",
            "Network",
            "Storage",
            "Graphics",
            "Battery",
            "Temperature",
            "System",
            "93%",
            "Apple M3",
            "48 \u{00B0}C",
            "1 h 30 min",
        ] {
            assert!(texts.contains(&wanted), "{wanted} in {texts:?}");
        }
        assert!(scene.items.iter().any(|i| matches!(i, Item::Ring { tone: Tone::Danger, .. })));
        assert_eq!(scene.summary, "Processor 93%, memory 75%, battery 15%.");
    }

    #[test]
    fn says_what_a_computer_does_not_offer() {
        let scene = layout(&Machine::default(), &Snapshot::default(), &History::default(), 380.0);
        inside(&scene, 380.0);
        let texts = texts(&scene);
        assert!(texts.contains(&UNAVAILABLE) && texts.contains(&"This computer doesn't report temperatures."));
        // No battery: the third gauge shows the disk, and there is no battery card.
        assert!(texts.contains(&"Disk") && !texts.contains(&"Battery"));
    }
}
