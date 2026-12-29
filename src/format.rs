//! Sizes, numbers and dates, the way the user's region writes them.

use crate::loc::{Language, language};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::{
    Win32::{Foundation::FILETIME, Foundation::SYSTEMTIME, Globalization::*, System::Time::*},
    core::PCWSTR,
};

/// With so many digits after the point, or after the comma.
pub fn decimal(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if language() == Language::German {
        text.replace('.', ",")
    } else {
        text
    }
}

/// "1.4 GB": three digits are enough to compare by eye.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 1023.95 would be written as 1024.
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let text = decimal(value, if value < 9.95 { 1 } else { 0 });
    format!("{text} {}", UNITS[unit])
}

pub fn percent(zoom: f64) -> String {
    let value = zoom * 100.0;
    let text = decimal(value, if value < 9.95 { 1 } else { 0 });
    match language() {
        Language::German => format!("{text} %"),
        Language::English => format!("{text}%"),
    }
}

/// "1/250 s", as it is written on a camera.
pub fn exposure(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 0.3 {
        format!("1/{:.0} s", 1.0 / seconds)
    } else {
        let digits = if seconds.fract() < 0.05 { 0 } else { 1 };
        format!("{} s", decimal(seconds, digits))
    }
}

/// 48.8583, 2.2945 as "48.8583° N, 2.2945° E".
pub fn place((north, east): (f64, f64)) -> String {
    let german = language() == Language::German;
    let ns = if north < 0.0 { "S" } else { "N" };
    let ew = match (east < 0.0, german) {
        (true, _) => "W",
        (false, true) => "O",
        (false, false) => "E",
    };
    let (north, east) = (decimal(north.abs(), 4), decimal(east.abs(), 4));
    format!("{north}° {ns}  {east}° {ew}")
}

/// Day and time in the short form set in Windows.
pub fn date(time: SystemTime) -> Option<String> {
    /// From 1601, where Windows begins to count, to 1970, in steps of 100 nanoseconds.
    const UNIX: u64 = 116_444_736_000_000_000;
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    let ticks = UNIX + (since.as_nanos() / 100) as u64;
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    clock(&local)
}

/// The same for the text in a photo, "2026:12:29 14:03:59".
pub fn taken(text: &str) -> Option<String> {
    let mut numbers = text
        .split([':', ' ', '-', 'T'])
        .map_while(|part| part.parse::<u16>().ok());
    let mut next = || numbers.next();
    clock(&SYSTEMTIME {
        wYear: next()?,
        wMonth: next()?,
        wDay: next()?,
        wHour: next()?,
        wMinute: next()?,
        ..Default::default()
    })
}

fn clock(time: &SYSTEMTIME) -> Option<String> {
    let mut text = [0u16; 64];
    let here = PCWSTR::null();
    unsafe {
        let day = GetDateFormatEx(
            here,
            DATE_SHORTDATE,
            Some(time),
            here,
            Some(&mut text),
            here,
        );
        let mut out = String::from_utf16_lossy(text.get(..(day - 1).try_into().ok()?)?);
        let clock = GetTimeFormatEx(here, TIME_NOSECONDS, Some(time), here, Some(&mut text));
        out += "  ";
        out += &String::from_utf16_lossy(text.get(..(clock - 1).try_into().ok()?)?);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sizes_have_at_most_three_digits() {
        let text = |bytes| size(bytes).replace(',', ".");
        assert_eq!(text(0), "0 B");
        assert_eq!(text(1023), "1023 B");
        assert_eq!(text(1024), "1.0 KB");
        assert_eq!(text(10_189), "10 KB");
        assert_eq!(text(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(text(1_500_000_000), "1.4 GB");
        assert_eq!(text(u64::MAX), "16 EB");
    }

    #[test]
    fn cameras_write_short_times_as_fractions() {
        assert_eq!(exposure(0.004), "1/250 s");
        assert_eq!(exposure(2.0), "2 s");
        assert_eq!(exposure(1.6).replace(',', "."), "1.6 s");
    }

    #[test]
    fn times_are_read_from_files_and_from_photos() {
        let time = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        assert!(date(time).unwrap().contains("27"));
        assert!(taken("2026:12:29 14:03:59").unwrap().contains("29"));
        assert_eq!(taken("0000:00:00 00:00:00"), None);
        assert_eq!(taken("yesterday"), None);
    }
}
