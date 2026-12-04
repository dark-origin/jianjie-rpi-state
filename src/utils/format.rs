//! 格式化工具：token 数、时长、本地时钟。

use std::time::Instant;

/// 格式化 token 数：六级单位，四列预算（对齐 OMP formatNumber）。
///
/// `999` 以内原样；`999.5` 起进位；`9.95` 以下保留一位小数。
pub fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        return format!("{}", n);
    }
    let mut value = n as f64;
    let mut count = 0usize;
    let units = ["K", "M", "G", "T", "P", "E"];
    while value >= 1_000.0 && count + 1 < units.len() {
        value /= 1_000.0;
        count += 1;
    }
    let unit = count.saturating_sub(1);
    if value < 9.95 {
        format!("{:.1}{}", value, units[unit])
    } else {
        format!("{:.0}{}", value, units[unit])
    }
}

/// 会话时长 `1h11m` / `23m` / `47s`（FR-1.1.8，对齐 OMP formatDuration 分级）。
pub fn format_elapsed(start: Instant) -> String {
    let secs = start.elapsed().as_secs();
    if secs < 60 {
        return format!("{}s", secs);
    }
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m")
    }
}

/// 本地时钟 `HH:MM:SS`（秒级，配合 1s 定时刷新；UTC+8，T5.1 提供时区配置）。
pub fn format_clock() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let secs_of_day = (now + 8 * 3600) % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_formatting_six_levels() {
        assert_eq!(format_tokens(0), "0");
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(1_000), "1.0K");
        assert_eq!(format_tokens(18_000), "18K");
        assert_eq!(format_tokens(1_500_000_000), "1.5G");
        assert_eq!(format_tokens(13_000_000), "13M");
    }
}
