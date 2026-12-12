//! 登录失败计数（PHP：`sha1('login_fails_' + ip)`，`Cache::put(key, $n, 3600)`）。
//!
//! 迁移到框架缓存后端（`laravel::cache`）后，计数随部署配置的 array/file/
//! database/redis store 持久化并在多实例间共享，与 PHP 默认 Cache 行为对齐。
//! PHP 用 `sha1` 只是把含 IPv6 冒号的 IP 归一成短键；这里复用已有的 SHA-256
//! 十六进制摘要做同样的键归一（缓存键不与 PHP 共享，摘要算法无需逐字节相同）。

use std::time::Duration;

use laravel::cache;

use crate::support::hash::sha256_hex;

/// 每次失败刷新的过期时间，等价 PHP `Cache::put($key, $loginFails, 3600)`。
const TTL: Duration = Duration::from_secs(3600);

fn fails_key(ip: &str) -> String {
    sha256_hex(format!("login_fails_{ip}").as_bytes())
}

/// 当前失败次数，等价 PHP `Cache::get($key, 0)`：缺失或过期都视为 0。
pub async fn count(ip: &str) -> i32 {
    if ip.is_empty() {
        return 0;
    }

    cache::get::<i32>(&fails_key(ip))
        .await
        .ok()
        .flatten()
        .unwrap_or(0)
}

/// 失败次数加一并重新计时（`get → +1 → put(3600)`）。
///
/// 刻意不用 `cache::increment`——它保留首次写入的 TTL（固定窗口），会把 PHP
/// 的「每次失败滑动 1 小时」改成「首次失败起 1 小时」，偏离原版语义。
pub async fn record(ip: &str) -> i32 {
    if ip.is_empty() {
        return 0;
    }

    let key = fails_key(ip);
    let next = count(ip).await + 1;
    if cache::put(&key, next, TTL).await.is_err() {
        return next - 1;
    }

    next
}

/// 登录成功后清零（`Cache::forget($key)`）。
pub async fn clear(ip: &str) {
    if ip.is_empty() {
        return;
    }
    let _ = cache::forget(&fails_key(ip)).await;
}

#[cfg(test)]
mod tests {
    use super::fails_key;

    #[test]
    fn key_is_stable_and_ip_scoped() {
        // 键只依赖 IP：同 IP 稳定、异 IP 不同、且不含冒号（IPv6 安全）。
        let a = fails_key("2001:db8::1");
        assert_eq!(a, fails_key("2001:db8::1"));
        assert_ne!(a, fails_key("203.0.113.7"));
        assert!(!a.contains(':'));
        assert_eq!(a.len(), 64);
    }
}
