//! The two zoom levels and the display-aware base zoom.
//!
//! - `ui_scale` enlarges the whole app (tabs, panel and notes) on top of the display default.
//! - `reading` sizes only the text of Markdown and code tabs.

pub const UI_RANGE: (f64, f64) = (0.5, 2.5);
pub const READING_RANGE: (f64, f64) = (0.5, 3.0);
const STEP: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom {
    pub ui_scale: f64,
    pub reading: f64,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom { ui_scale: 1.0, reading: 1.0 }
    }
}

fn clamp(v: f64, (lo, hi): (f64, f64)) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { 1.0 }
}

impl Zoom {
    pub fn new(ui_scale: f64, reading: f64) -> Self {
        Zoom { ui_scale: clamp(ui_scale, UI_RANGE), reading: clamp(reading, READING_RANGE) }
    }

    /// Zooming acts on whatever is showing: reading text for Markdown and code, else the app.
    fn target(&mut self, reading: bool) -> (&mut f64, (f64, f64)) {
        if reading { (&mut self.reading, READING_RANGE) } else { (&mut self.ui_scale, UI_RANGE) }
    }

    /// One keyboard step, landing on whole tens: 87% then zoom in goes to 90%, not 97%.
    pub fn step(&mut self, reading: bool, zoom_in: bool) {
        let (value, range) = self.target(reading);
        let steps = *value / STEP;
        let next = if zoom_in { (steps + 0.001).floor() + 1.0 } else { (steps - 0.001).ceil() - 1.0 };
        *value = clamp((next * STEP * 100.0).round() / 100.0, range);
    }

    pub fn reset(&mut self, reading: bool) {
        *self.target(reading).0 = 1.0;
    }

    /// One step of a trackpad pinch; on release, snap to a round 5% if it is close to one.
    pub fn pinch(&mut self, reading: bool, magnification: f64, ended: bool) {
        let (value, range) = self.target(reading);
        let mut v = (*value * (1.0 + magnification) * 1000.0).round() / 1000.0;
        if ended {
            let snapped = (v * 20.0).round() / 20.0;
            if (snapped - v).abs() < 0.02 {
                v = snapped;
            }
        }
        *value = clamp(v, range);
    }

    /// Display default × user zoom, kept within readable bounds.
    pub fn app_scale(&self, display_factor: f64) -> f64 {
        (display_factor * self.ui_scale).clamp(0.5, 3.0)
    }

    pub fn percent(value: f64) -> i32 {
        (value * 100.0).round() as i32
    }
}

/// How much to enlarge so text looks the size it would on a laptop at arm's length.
/// External displays are assumed to sit further away.
pub fn comfortable_factor(width_points: f64, width_mm: f64, built_in: bool) -> f64 {
    // Projectors, AirPlay and some adapters report no size: leave it to the user.
    if width_mm <= 50.0 || width_points <= 0.0 {
        return 1.0;
    }
    let points_per_inch = width_points / (width_mm / 25.4);
    let viewing_distance = if built_in { 20.0 } else { 26.0 };
    let raw = (points_per_inch / 123.0) * (viewing_distance / 20.0);
    let mut snapped = (raw * 20.0).round() / 20.0;
    if built_in {
        snapped = snapped.max(1.0);
    }
    snapped.clamp(0.85, 1.6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_land_on_tens_and_clamp() {
        let mut z = Zoom { ui_scale: 0.87, reading: 1.0 };
        z.step(false, true);
        assert_eq!(z.ui_scale, 0.9);
        z.step(false, false);
        assert_eq!(z.ui_scale, 0.8);
        for _ in 0..60 {
            z.step(true, true);
        }
        assert_eq!(z.reading, 3.0);
        for _ in 0..60 {
            z.step(true, false);
        }
        assert_eq!(z.reading, 0.5);
        z.reset(true);
        assert_eq!(z.reading, 1.0);
        assert_eq!(z.ui_scale, 0.8);
    }

    #[test]
    fn pinch_snaps_only_on_release() {
        let mut z = Zoom::default();
        z.pinch(true, 0.012, false);
        assert_eq!(z.reading, 1.012);
        z.pinch(true, 0.0, true);
        assert_eq!(z.reading, 1.0);
        z.pinch(true, 10.0, true);
        assert_eq!(z.reading, 3.0);
    }

    #[test]
    fn rejects_corrupt_stored_values() {
        assert_eq!(Zoom::new(f64::NAN, 99.0), Zoom { ui_scale: 1.0, reading: 3.0 });
    }

    #[test]
    fn picks_a_factor_per_display() {
        assert_eq!(comfortable_factor(1440.0, 286.0, true), 1.05);
        assert_eq!(comfortable_factor(1470.0, 290.0, true), 1.05);
        assert_eq!(comfortable_factor(1920.0, 0.0, false), 1.0);
        let external = comfortable_factor(2560.0, 597.0, false);
        assert!((0.85..=1.6).contains(&external));
    }
}
