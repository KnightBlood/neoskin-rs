//! 原始查询串解析。
//!
//! 框架没有把 `$_GET` 交给处理器（也没有 `query::<T>()` 之类的提取器），
//! 所以统一在这里按 PHP 的语义解析：**出现但无值**（`?3d`）算空串，
//! **未出现**算 `None`，`+` 视作空格，`%XX` 做一次百分号解码。

use laravel::prelude::Request;

/// `?key=value` 中的值（已解码）。
pub fn param(request: &Request, key: &str) -> Option<String> {
    let query = request.uri().query()?;

    for pair in query.split('&') {
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (pair, None),
        };
        if name == key {
            return Some(value.map(percent_decode).unwrap_or_default());
        }
    }

    None
}

/// 只在参数出现时返回 true（`?3d` 与 `?3d=1` 都算）。
pub fn has(request: &Request, key: &str) -> bool {
    param(request, key).is_some()
}

/// 解析成正整数，否则取 `fallback`。
pub fn positive(value: Option<String>, fallback: i64) -> i64 {
    value
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

/// 页码类参数：取正整数。
pub fn page(request: &Request, fallback: i64) -> i64 {
    positive(param(request, "page"), fallback)
}

/// 尺寸类参数：取正整数并夹到 `1..=2048`。
pub fn size(request: &Request, key: &str, fallback: u32) -> u32 {
    param(request, key)
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
        .clamp(1, 2048)
}

/// 管理端列表的 `q`：返回 `(关键字, LIKE 模式)`。
///
/// PHP 的搜索 DSL（`SearchString`：`email=xx`、`nickname~xx` 之类）未移植，
/// 四端统一退化成子串匹配；`WHERE ({keyword} = '' OR ... LIKE {pattern})`
/// 的写法让「关键字为空」也能走同一条 SQL。
pub fn keyword(request: &Request) -> (String, String) {
    let text = param(request, "q").unwrap_or_default().trim().to_string();
    let pattern = format!("%{text}%");

    (text, pattern)
}

pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::percent_decode;

    #[test]
    fn decodes_percent_and_plus() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("a+b"), "a b");
        // 非法的 %XX 原样保留，不能吞字符。
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
