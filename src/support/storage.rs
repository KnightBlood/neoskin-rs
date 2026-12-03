//! 纹理文件存储（对应 PHP `Storage::disk('textures')`）。
//!
//! 根目录优先级：`TEXTURES_DIR` → `NEOSKIN_STORAGE_ROOT/textures` → `storage/textures`。
//! 文件名即 SHA-256 十六进制 hash，因此只要校验字符集就能避免路径穿越。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::time::Dates;
use laravel::{Error, Result, abort};

/// 测试装配注入的存储根目录；进程内只设置一次。
///
/// 框架的 `Env` 是应用内部的，不会写进进程环境变量，所以 `TEXTURES_DIR`
/// 这类变量在 `#[laravel::test]` 里读不到；测试改为显式覆盖。
static ROOT_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// 覆盖存储根目录（仅供测试装配调用，重复调用以第一次为准）。
pub fn set_root_override(root: impl Into<PathBuf>) {
    let _ = ROOT_OVERRIDE.set(root.into());
}

/// 纹理目录。
pub fn textures_dir() -> PathBuf {
    storage_root().join("textures")
}

/// `NEOSKIN_STORAGE_ROOT` 指定的应用存储根目录（默认 `storage/`）。
pub fn storage_root() -> PathBuf {
    if let Some(root) = ROOT_OVERRIDE.get() {
        return root.clone();
    }

    if let Ok(dir) = std::env::var("TEXTURES_DIR")
        && !dir.trim().is_empty()
    {
        // `TEXTURES_DIR` 直接指定纹理目录时，其父目录视为存储根。
        return PathBuf::from(dir)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("storage"));
    }

    let root = std::env::var("NEOSKIN_STORAGE_ROOT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "storage".to_string());

    PathBuf::from(root)
}

/// `storage/install.lock`：与 PHP `CheckInstallation` 中间件一致。
pub fn install_lock_path() -> PathBuf {
    storage_root().join("install.lock")
}

/// 只接受 SHA-256 十六进制，避免路径穿越与子目录。
pub fn is_valid_hash(hash: &str) -> bool {
    !hash.is_empty()
        && hash.len() <= 128
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-' || byte == b'_')
}

/// 解析为磁盘路径；非法 hash 视为 404。
pub fn path(hash: &str) -> Result<PathBuf> {
    if !is_valid_hash(hash) {
        return Err(abort(404));
    }

    Ok(textures_dir().join(hash))
}

pub fn exists(hash: &str) -> bool {
    path(hash).map(|path| path.is_file()).unwrap_or(false)
}

pub fn read(hash: &str) -> Result<Vec<u8>> {
    let path = path(hash)?;
    std::fs::read(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => abort(404),
        _ => Error::msg(format!("无法读取纹理 {hash}: {error}")),
    })
}

pub fn write(hash: &str, data: &[u8]) -> Result<()> {
    let path = path(hash)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::msg(format!("无法创建纹理目录: {error}")))?;
    }

    std::fs::write(&path, data).map_err(|error| Error::msg(format!("无法写入纹理 {hash}: {error}")))
}

/// 删除纹理文件；不存在时视为成功。
pub fn delete(hash: &str) -> Result<()> {
    let Ok(path) = path(hash) else {
        return Ok(());
    };

    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::msg(format!("无法删除纹理 {hash}: {error}"))),
    }
}

pub fn modified(hash: &str) -> Option<SystemTime> {
    let path = path(hash).ok()?;
    std::fs::metadata(path).ok()?.modified().ok()
}

pub fn size(hash: &str) -> Option<u64> {
    let path = path(hash).ok()?;
    std::fs::metadata(path).ok().map(|meta| meta.len())
}

/// HTTP 的 `Last-Modified`（IMF-fixdate，GMT）。
pub fn last_modified(value: SystemTime) -> String {
    let seconds = value
        .duration_since(UNIX_EPOCH)
        .map(|delta| delta.as_secs() as i64)
        .unwrap_or(0);

    http_date(seconds)
}

/// 把 Unix 秒格式化成 `Wed, 21 Oct 2015 07:28:00 GMT`。
pub fn http_date(seconds: i64) -> String {
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];

    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);

    let weekday = WEEKDAYS[days.rem_euclid(7) as usize];
    let month_name = MONTHS[(month - 1) as usize];

    format!(
        "{weekday}, {day:02} {month_name} {year} {:02}:{:02}:{:02} GMT",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// PHP 统一的日期时间格式 `Y-m-d H:i:s`（四端 JSON 里的时间字段都用它）。
/// 当前时间（与库里的 `date_time` 同格式、同时区）。
pub fn now_datetime() -> laravel::time::civil::DateTime {
    let text = laravel::now().format("%Y-%m-%dT%H:%M:%S");
    text.parse()
        .unwrap_or_else(|_| laravel::time::civil::DateTime::new(2026, 1, 1, 0, 0, 0, 0).unwrap())
}

pub fn datetime_string(value: laravel::time::civil::DateTime) -> String {
    let date = value.date();
    let time = value.time();

    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.year(),
        date.month(),
        date.day(),
        time.hour(),
        time.minute(),
        time.second()
    )
}

/// 公历年月日 → 「1970-01-01 起的天数」（Howard Hinnant 的 days_from_civil）。
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;

    era * 146_097 + doe - 719_468
}

/// 由「1970-01-01 起的天数」反推公历年月日（Howard Hinnant 的 civil_from_days）。
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };

    (y, m, d)
}

/// 公历星期名（Carbon `isoFormat('l')` 的英文输出，用于 `/admin/chart` 的 x 轴）。
const WEEKDAY_NAMES: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

/// 「1970-01-01 起的天数」→ 星期名。
pub fn weekday_name(days: i64) -> &'static str {
    WEEKDAY_NAMES[days.rem_euclid(7) as usize]
}

#[cfg(test)]
mod tests {
    use super::{datetime_string, http_date, is_valid_hash};

    #[test]
    fn names_weekdays() {
        assert_eq!(super::weekday_name(0), "Thursday");
        assert_eq!(super::weekday_name(1), "Friday");
        // 2026-12-01 是星期二。
        assert_eq!(
            super::weekday_name(super::days_from_civil(2026, 12, 1)),
            "Tuesday"
        );
    }

    #[test]
    fn formats_php_datetime() {
        let value =
            laravel::time::civil::DateTime::new(2026, 12, 1, 8, 30, 0, 0).expect("datetime");

        assert_eq!(datetime_string(value), "2026-12-01 08:30:00");
    }

    #[test]
    fn accepts_sha256_hex_and_refuses_traversal() {
        assert!(is_valid_hash(
            "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        ));
        assert!(!is_valid_hash(""));
        assert!(!is_valid_hash("../etc/passwd"));
        assert!(!is_valid_hash("a/b"));
        assert!(!is_valid_hash("a b"));
    }

    #[test]
    fn converts_civil_dates_to_epoch_days() {
        assert_eq!(super::days_from_civil(1970, 1, 1), 0);
        assert_eq!(super::days_from_civil(2025, 12, 12), 20_434);
        assert_eq!(super::days_from_civil(2000, 3, 1), 11_017);
    }

    #[test]
    fn formats_imf_fixdate() {
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(1_446_417_600), "Sun, 01 Nov 2015 22:40:00 GMT");
        assert_eq!(http_date(1_765_497_600), "Fri, 12 Dec 2025 00:00:00 GMT");
        assert_eq!(http_date(1_766_000_000), "Wed, 17 Dec 2025 19:33:20 GMT");
    }

    #[test]
    fn install_lock_path_ends_with_lock_name() {
        assert!(
            super::install_lock_path()
                .to_string_lossy()
                .ends_with("install.lock")
        );
    }
}
