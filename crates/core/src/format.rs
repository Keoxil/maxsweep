use std::time::{Duration, SystemTime};

/// Decimal units, like Finder ("56.2 GB").
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1000.0;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{:.0} {}", v, UNITS[i])
    } else {
        format!("{:.1} {}", v, UNITS[i])
    }
}

/// "TODAY", "2 DAYS AGO", "1 WEEK AGO", "4 MONTHS AGO"...
pub fn age(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "UNKNOWN".into() };
    let d = SystemTime::now().duration_since(t).unwrap_or(Duration::ZERO);
    let days = d.as_secs() / 86_400;
    let plural = |n: u64, unit: &str| {
        if n == 1 {
            format!("1 {unit} AGO")
        } else {
            format!("{n} {unit}S AGO")
        }
    };
    match days {
        0 => "TODAY".into(),
        1 => "YESTERDAY".into(),
        2..=6 => plural(days, "DAY"),
        7..=29 => plural(days / 7, "WEEK"),
        30..=364 => plural(days / 30, "MONTH"),
        _ => plural(days / 365, "YEAR"),
    }
}

/// Thousands separators: 686109 -> "686,109".
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Replace the home directory prefix with "~".
pub fn tilde(path: &std::path::Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rest) = path.strip_prefix(&home) {
            let r = rest.to_string_lossy();
            return if r.is_empty() { "~".into() } else { format!("~/{r}") };
        }
    }
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        assert_eq!(size(56_200_000_000), "56.2 GB");
        assert_eq!(size(370_000_000_000), "370 GB");
        assert_eq!(size(512), "512 B");
        assert_eq!(count(686109), "686,109");
        assert_eq!(count(12), "12");
    }
}
