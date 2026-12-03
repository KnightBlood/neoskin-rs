//! 登录失败计数（PHP：`sha1('login_fails_' + ip)`，Cache 3600 秒）。
//!
//! 这里用进程内计数而不是缓存表：失败计数只影响「是否要求验证码」，
//! 单实例下语义与 PHP 一致；多实例部署时应换成 `laravel::cache`。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(3600);

static FAILS: LazyLock<Mutex<HashMap<String, (i32, Instant)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lookup(ip: &str) -> i32 {
    let mut guard = FAILS.lock().unwrap_or_else(|error| error.into_inner());
    match guard.get(ip) {
        Some((count, at)) if at.elapsed() < TTL => *count,
        Some(_) => {
            guard.remove(ip);
            0
        }
        None => 0,
    }
}

pub fn count(ip: &str) -> i32 {
    lookup(ip)
}

pub fn record(ip: &str) -> i32 {
    let mut guard = FAILS.lock().unwrap_or_else(|error| error.into_inner());
    let next = match guard.get(ip) {
        Some((count, at)) if at.elapsed() < TTL => count + 1,
        _ => 1,
    };
    guard.insert(ip.to_string(), (next, Instant::now()));

    next
}

pub fn clear(ip: &str) {
    let mut guard = FAILS.lock().unwrap_or_else(|error| error.into_inner());
    guard.remove(ip);
}

#[cfg(test)]
mod tests {
    use super::{clear, count, record};

    #[test]
    fn counts_and_clears() {
        let ip = "203.0.113.9";
        clear(ip);
        assert_eq!(count(ip), 0);
        assert_eq!(record(ip), 1);
        assert_eq!(record(ip), 2);
        assert_eq!(count(ip), 2);
        clear(ip);
        assert_eq!(count(ip), 0);
    }
}
