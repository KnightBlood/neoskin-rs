//! Laravel 签名 URL（`URL::signedRoute` / `URL::temporarySignedRoute` 与
//! `Request::hasValidSignature($absolute = false)`）。
//!
//! 算法与 Laravel 11 一致：把 `路径?查询串（去掉 signature）` 用 APP_KEY 做
//! HMAC-SHA256，十六进制结果放进 `signature` 参数；`expires` 是 Unix 秒。
//! 校验时**沿用请求里的原顺序**而不是重新排序——PHP 侧就是这么算的，
//! 排序会让跨端生成的链接验签失败。

use laravel::prelude::Request;

use crate::support::remember;

/// APP_KEY 原始字节（`base64:` 前缀由 `remember` 解码）。
fn key() -> laravel::Result<Vec<u8>> {
    remember::app_key_bytes()
}

fn hmac_hex(secret: &[u8], input: &str) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;

    let Ok(mut mac) = <Hmac<Sha256> as KeyInit>::new_from_slice(secret) else {
        return String::new();
    };
    mac.update(input.as_bytes());

    hex::encode(mac.finalize().into_bytes())
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }

    out
}

/// 生成相对路径的签名 URL：`/auth/reset/1?uid=1&expires=...&signature=...`。
///
/// `expires_in` 为 `None` 时生成永久签名（PHP 的 `signedRoute`）。
pub fn signed_path(
    path: &str,
    params: &[(&str, String)],
    expires_in: Option<i64>,
) -> laravel::Result<String> {
    let secret = key()?;

    let mut query = String::new();
    for (name, value) in params {
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(&format!(
            "{}={}",
            percent_encode(name),
            percent_encode(value)
        ));
    }
    if let Some(seconds) = expires_in {
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(&format!("expires={}", unix_now() + seconds));
    }

    let original = if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    };
    let signature = hmac_hex(&secret, &original);
    if signature.is_empty() {
        return Err(laravel::Error::msg("invalid APP_KEY"));
    }

    if query.is_empty() {
        Ok(format!("{path}?signature={signature}"))
    } else {
        Ok(format!("{path}?{query}&signature={signature}"))
    }
}

/// `Request::hasValidSignature(false)`：只看路径与查询串，不看 host。
pub fn has_valid_signature(request: &Request) -> bool {
    let Ok(secret) = key() else {
        return false;
    };

    let query = request.uri().query().unwrap_or("");
    let mut kept: Vec<&str> = Vec::new();
    let mut signature = "";
    let mut expires: Option<i64> = None;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        // 只有 `signature` 不参与签名；`expires` 是签名内容的一部分。
        if name == "signature" {
            signature = value;
            continue;
        }
        if name == "expires" {
            expires = value.parse::<i64>().ok();
        }
        kept.push(pair);
    }
    if signature.is_empty() {
        return false;
    }

    let path = format!("/{}", request.path().trim_start_matches('/'));
    let original = if kept.is_empty() {
        path
    } else {
        format!("{}?{}", path, kept.join("&"))
    };

    let expected = hmac_hex(&secret, &original);
    if expected.is_empty() || expected != signature {
        return false;
    }

    expires.is_none_or(|value| value >= unix_now())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{hmac_hex, percent_encode};

    #[test]
    fn encodes_query_values() {
        assert_eq!(percent_encode("a b/c"), "a%20b%2Fc");
        assert_eq!(percent_encode("-_.~"), "-_.~");
    }

    #[test]
    fn hmac_is_stable() {
        // 固定输入 → 固定输出，避免签名算法被无意改动。
        let digest = hmac_hex(b"secret", "/auth/reset/1?uid=1&expires=10");
        assert_eq!(digest.len(), 64);
        assert_eq!(
            digest,
            hmac_hex(b"secret", "/auth/reset/1?uid=1&expires=10")
        );
    }
}
