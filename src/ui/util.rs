//! Small helpers shared by the UI pages.

use std::path::Path;

pub const MIN_PW: usize = 8;

pub fn fmt_secs(s: u64) -> String {
    if s >= 3600 {
        format!("{}h {}m", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// Keep the end of a long path: "…/Holiday/IMG_2041.jpg".
pub fn truncate_start(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= n { s.to_string() } else { format!("…{}", c[c.len() - n..].iter().collect::<String>()) }
}

pub fn truncate_end(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= n { s.to_string() } else { format!("{}…", c[..n.saturating_sub(1)].iter().collect::<String>()) }
}

pub fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

pub fn date(unix: u64) -> String {
    chrono::DateTime::from_timestamp(unix as i64, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%d %b %Y, %H:%M").to_string())
        .unwrap_or_else(|| "unknown date".into())
}

pub fn ago(unix: u64) -> String {
    let now = crate::core::now_unix();
    let d = now.saturating_sub(unix);
    let plural = |n: u64, w: &str| format!("{n} {w}{} ago", if n == 1 { "" } else { "s" });
    match d {
        0..=59 => "just now".into(),
        60..=3599 => plural(d / 60, "minute"),
        3600..=86399 => plural(d / 3600, "hour"),
        86400..=2_591_999 => plural(d / 86400, "day"),
        _ => plural(d / 2_592_000, "month"),
    }
}

/// 0 = too short, 1 = weak, 2 = okay, 3 = strong.
pub fn strength(pw: &str) -> (u8, &'static str) {
    let classes = [pw.chars().any(|c| c.is_lowercase()), pw.chars().any(|c| c.is_uppercase()), pw.chars().any(|c| c.is_ascii_digit()), pw.chars().any(|c| !c.is_alphanumeric())]
        .iter()
        .filter(|b| **b)
        .count();
    let n = pw.chars().count();
    if n < MIN_PW {
        (0, "Too short")
    } else if n >= 14 || (n >= 10 && classes >= 3) {
        (3, "Strong")
    } else if classes >= 2 {
        (2, "Okay. Longer is better")
    } else {
        (1, "Weak. Mix letters, numbers and symbols")
    }
}

pub fn reveal(p: &Path) {
    #[cfg(windows)]
    {
        let _ = if p.is_file() {
            std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn()
        } else {
            std::process::Command::new("explorer").arg(p).spawn()
        };
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = if p.is_file() { p.parent().unwrap_or(p) } else { p };
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

fn short_path_with_home(p: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home
        && let Ok(rest) = p.strip_prefix(h)
    {
        if rest.as_os_str().is_empty() {
            return "~".into();
        }
        return format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display());
    }
    p.display().to_string()
}

pub fn short_path(p: &Path) -> String {
    short_path_with_home(p, dirs::home_dir().as_deref())
}

pub fn os_name(os: &str) -> &'static str {
    match os {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        _ => "another system",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_path_respects_directory_boundaries() {
        let home = Path::new("/home/al");
        assert_eq!(short_path_with_home(Path::new("/home/al"), Some(home)), "~");
        assert_eq!(short_path_with_home(Path::new("/home/al/Docs"), Some(home)), format!("~{}Docs", std::path::MAIN_SEPARATOR));
        assert_eq!(short_path_with_home(Path::new("/home/alice/Docs"), Some(home)), "/home/alice/Docs");
    }
}
