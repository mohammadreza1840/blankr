//! Numbers as people read them.

/// How many bytes make the next unit up. macOS counts disks in thousands and memory in
/// 1024s; Windows counts both in 1024s. Both write "GB".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    Decimal,
    Binary,
}

pub const MEMORY: Base = Base::Binary;
pub const DISK: Base = if cfg!(target_os = "macos") { Base::Decimal } else { Base::Binary };

pub fn bytes(count: f64, base: Base) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let step = match base {
        Base::Decimal => 1000.0,
        Base::Binary => 1024.0,
    };
    let mut value = count.max(0.0);
    let mut unit = 0;
    // Anything that would print as "1000" moves up.
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= step;
        unit += 1;
    }
    if unit == 0 {
        return format!("{value:.0} {}", UNITS[unit]);
    }
    let places = if value < 9.95 { 1 } else { 0 };
    let text = format!("{value:.places$}");
    format!("{} {}", text.strip_suffix(".0").unwrap_or(&text), UNITS[unit])
}

pub fn speed(bytes_per_second: f64) -> String {
    format!("{}/s", bytes(bytes_per_second, Base::Decimal))
}

pub fn percent(value: f64) -> String {
    format!("{:.0}%", value.clamp(0.0, 100.0))
}

/// "3 d 4 h", "5 h 12 min", "8 min".
pub fn duration(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3_600 % 24, seconds / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(bytes(0.0, Base::Binary), "0 bytes");
        assert_eq!(bytes(1536.0, Base::Binary), "1.5 KB");
        assert_eq!(bytes(16.0 * 1073741824.0, Base::Binary), "16 GB");
        assert_eq!(bytes(494_384_795_648.0, Base::Decimal), "494 GB");
        assert_eq!(bytes(999_600.0, Base::Decimal), "1 MB");
        assert_eq!(speed(2_500_000.0), "2.5 MB/s");
    }

    #[test]
    fn times_and_percentages_read_naturally() {
        assert_eq!(duration(500), "8 min");
        assert_eq!(duration(5 * 3600 + 12 * 60), "5 h 12 min");
        assert_eq!(duration(3 * 86_400 + 4 * 3600 + 59), "3 d 4 h");
        assert_eq!(percent(104.0), "100%");
        assert_eq!(percent(12.4), "12%");
    }
}
