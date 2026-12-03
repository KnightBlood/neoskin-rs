//! PHP/Laravel 兼容的密码与哈希工具。
//!
//! PHP `password_hash()` 默认输出 `$2y$` 前缀，而 `bcrypt` crate 只认
//! `$2a$`/`$2b$`。算法本体相同，因此写入时统一成 `$2y$`，校验前再归一化，
//! 保证同一份 `users.password` 在四端之间可以互相登录。

use std::borrow::Cow;

use sha2::{Digest, Sha256};

/// Laravel 默认 bcrypt cost。
pub const DEFAULT_BCRYPT_COST: u32 = 10;

/// 把 PHP 的 `$2y$` 归一化成 `bcrypt` crate 认识的 `$2a$`。
pub fn normalize_bcrypt_hash(hash: &str) -> Cow<'_, str> {
    if let Some(rest) = hash.strip_prefix("$2y$") {
        return Cow::Owned(format!("$2a${rest}"));
    }

    Cow::Borrowed(hash)
}

/// 验证 PHP `password_hash()` 生成的密码（支持 `$2y$` / `$2a$` / `$2b$`）。
pub fn verify_password(hash: &str, password: &str) -> bool {
    bcrypt::verify(password, normalize_bcrypt_hash(hash).as_ref()).unwrap_or(false)
}

/// 生成与 PHP 兼容的 bcrypt 哈希（输出 `$2y$` 前缀）。
pub fn hash_password(password: &str, cost: Option<u32>) -> Result<String, bcrypt::BcryptError> {
    let hash = bcrypt::hash(password, cost.unwrap_or(DEFAULT_BCRYPT_COST))?;
    // `bcrypt` 输出 `$2b$` / `$2a$`；统一成 PHP/Laravel 常见的 `$2y$`。
    let body = hash
        .strip_prefix("$2b$")
        .or_else(|| hash.strip_prefix("$2a$"))
        .unwrap_or(&hash);

    Ok(format!("$2y${body}"))
}

/// 纹理 hash：SHA-256 小写十六进制。
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_php_2y_hash() {
        let hash = hash_password("secret123", Some(4)).expect("hash");
        assert!(hash.starts_with("$2y$"));
        assert!(verify_password(&hash, "secret123"));
        assert!(!verify_password(&hash, "wrong"));
    }

    #[test]
    fn accepts_2a_and_2b_prefixes() {
        let hash = hash_password("secret123", Some(4)).expect("hash");
        let as_2a = hash.replacen("$2y$", "$2a$", 1);
        let as_2b = hash.replacen("$2y$", "$2b$", 1);
        assert!(verify_password(&as_2a, "secret123"));
        assert!(verify_password(&as_2b, "secret123"));
    }

    #[test]
    fn hashes_are_salted_and_stable() {
        let first = hash_password("secret123", Some(4)).expect("hash");
        let second = hash_password("secret123", Some(4)).expect("hash");
        assert_ne!(first, second);
        assert_eq!(first.len(), 60);
        assert!(verify_password(&first, "secret123") && verify_password(&second, "secret123"));
    }
}
