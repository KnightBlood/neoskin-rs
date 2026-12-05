//! 摘要与随机串辅助。
//!
//! 密码哈希本身走框架的 `laravel::hash`（bcrypt，输出 `$2y$`，校验兼容
//! `$2a$`/`$2b$`，与 PHP 的 `password_hash()` 互认），不在这里重复实现。

use sha2::{Digest, Sha256};

/// 纹理 hash：SHA-256 小写十六进制。
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// 随机字节的小写十六进制（`bin2hex(random_bytes($bytes))`）。
pub fn random_hex(bytes: usize) -> String {
    use rsa::rand_core::{OsRng, RngCore};

    let mut buffer = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buffer);

    hex::encode(buffer)
}

/// 随机 UUID v4（Laravel 通知表的主键形态）。
pub fn random_uuid() -> String {
    use rsa::rand_core::{OsRng, RngCore};

    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    // 版本 4 与 RFC 4122 变体位。
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    format!(
        "{}-{}-{}-{}-{}",
        hex::encode(&bytes[0..4]),
        hex::encode(&bytes[4..6]),
        hex::encode(&bytes[6..8]),
        hex::encode(&bytes[8..10]),
        hex::encode(&bytes[10..16])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_lowercase_hex_and_salts_differ() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(random_hex(16).len(), 32);
        assert_ne!(random_hex(16), random_hex(16));
        assert_eq!(random_uuid().len(), 36);
    }
}
