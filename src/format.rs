//! Numbers as the interface shows them.

pub fn bytes(n: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut n, mut unit) = (n, 0);
    while n >= 1000. && unit < UNITS.len() - 1 {
        n /= 1024.;
        unit += 1;
    }
    let digits = if unit == 0 || n >= 100. { 0 } else { 1 };
    format!("{n:.digits$} {}", UNITS[unit])
}

/// A change, with its direction.
pub fn change(n: i64) -> String {
    let sign = match n {
        0 => "",
        1.. => "+",
        _ => "−",
    };
    sign.to_string() + &bytes(n.unsigned_abs() as f64)
}

pub fn rate(n: f64) -> String {
    if n < 1. { "0 B/s".into() } else { format!("{}/s", bytes(n)) }
}

pub fn percent(p: f32) -> String {
    if p < 0.05 {
        "0%".into()
    } else if p < 10. {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

/// 12897 as "12,897".
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn duration(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 { format!("{d}:{h:02}:{m:02}:{s:02}") } else { format!("{h}:{m:02}:{s:02}") }
}

/// The next 1/2/5 step at or above `max`, so a chart scale stays readable and calm.
pub fn nice_scale(max: f64) -> f64 {
    let mut step = 100. * 1024.;
    loop {
        for m in [1., 2., 5.] {
            if step * m >= max {
                return step * m;
            }
        }
        step *= 10.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(512.), "512 B");
        assert_eq!(bytes(1023.), "1.0 KB");
        assert_eq!(bytes(1.5 * 1024. * 1024.), "1.5 MB");
        assert_eq!([change(0), change(2048), change(-1 << 20)], ["0 B", "+2.0 KB", "−1.0 MB"]);
        assert_eq!(percent(0.01), "0%");
        assert_eq!(percent(9.96), "10.0%");
        assert_eq!([count(7), count(1000), count(12_345_678)], ["7", "1,000", "12,345,678"]);
        assert_eq!(duration(90061), "1:01:01:01");
        assert_eq!(nice_scale(0.), 102400.);
        assert_eq!(nice_scale(300_000.), 512000.);
    }
}
