//! 极简 semver 约束判定，只覆盖插件 `package.json` 里会出现的写法。
//!
//! PHP 用 `composer/semver` 的 `Semver::satisfies()`。这里实现了插件清单
//! 常用的子集：`^`、`~`、`>=`、`>`、`<=`、`<`、`=`、精确版本、`*`，
//! 以及用空格分隔的「与」和 `||` 分隔的「或」。预发布标签（`-beta.1`）
//! 不参与比较——插件清单里极少出现，且 PHP 端的比较规则本身就不一致。

/// 版本号三元组。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

fn parse_version(raw: &str) -> Version {
    let text = raw.trim().trim_start_matches(['v', 'V']);
    // `6.0.11_patch`、`1.2.3-beta.1`、`1.2.3+build` 都按前三段数字比较。
    let text = text.split(['-', '+', '_']).next().unwrap_or_default();

    let mut parts = text.split('.');
    let mut next = || -> u64 {
        parts
            .next()
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .and_then(|digits| digits.parse::<u64>().ok())
            .unwrap_or(0)
    };

    Version {
        major: next(),
        minor: next(),
        patch: next(),
    }
}

/// `version` 是否满足 `constraint`（格式非法时按不满足处理）。
#[must_use]
pub fn satisfies(version: &str, constraint: &str) -> bool {
    let version = parse_version(version);
    let constraint = constraint.trim();

    if constraint.is_empty() {
        return true;
    }

    constraint
        .split("||")
        .any(|alternative| matches_all(version, alternative.trim()))
}

/// 空格分隔的多个比较式必须同时成立。
fn matches_all(version: Version, alternative: &str) -> bool {
    let alternative = alternative.trim();
    if alternative.is_empty() || alternative == "*" || alternative == "x" {
        return true;
    }

    // `>= 1.0` 这种把运算符和版本拆开写的情况，先合起来。
    let joined = alternative.replace("> =", ">=").replace("< =", "<=");

    merge_operators(joined.split_whitespace())
        .iter()
        .all(|part| matches_one(version, part))
}

/// 纯运算符 token（`>= 1.0` 里的 `>=`）与紧随其后的版本合并；
/// 两个独立比较式之间的空格照常保留分隔。
fn merge_operators<'a>(fields: impl Iterator<Item = &'a str>) -> Vec<String> {
    const OPERATORS: [&str; 7] = [">=", "<=", ">", "<", "=", "^", "~"];
    let fields: Vec<&str> = fields.filter(|p| !p.is_empty()).collect();
    let mut merged = Vec::with_capacity(fields.len());
    let mut i = 0;
    while i < fields.len() {
        if OPERATORS.contains(&fields[i]) && i + 1 < fields.len() {
            merged.push(format!("{}{}", fields[i], fields[i + 1]));
            i += 2;
            continue;
        }
        merged.push(fields[i].to_string());
        i += 1;
    }
    merged
}

fn matches_one(version: Version, part: &str) -> bool {
    if part == "*" || part == "x" {
        return true;
    }

    for (prefix, kind) in [
        (">=", Kind::AtLeast),
        ("<=", Kind::AtMost),
        (">", Kind::Greater),
        ("<", Kind::Less),
        ("=", Kind::Equal),
        ("^", Kind::Caret),
        ("~", Kind::Tilde),
    ] {
        if let Some(rest) = part.strip_prefix(prefix) {
            return compare(version, parse_version(rest), kind);
        }
    }

    compare(version, parse_version(part), Kind::Equal)
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    AtLeast,
    AtMost,
    Greater,
    Less,
    Equal,
    /// `^1.2.3`：主版本相同（主版本为 0 时退到次版本）。
    Caret,
    /// `~1.2.3`：主次版本相同。
    Tilde,
}

fn compare(version: Version, target: Version, kind: Kind) -> bool {
    match kind {
        Kind::AtLeast => version >= target,
        Kind::AtMost => version <= target,
        Kind::Greater => version > target,
        Kind::Less => version < target,
        Kind::Equal => version == target,
        Kind::Caret => {
            if target.major > 0 {
                version.major == target.major && version >= target
            } else if target.minor > 0 {
                version.major == 0 && version.minor == target.minor && version >= target
            } else {
                version == target
            }
        }
        Kind::Tilde => {
            version.major == target.major && version.minor == target.minor && version >= target
        }
    }
}

#[cfg(test)]
mod tests {
    use super::satisfies;

    #[test]
    fn exact_and_star() {
        assert!(satisfies("1.2.3", "1.2.3"));
        assert!(!satisfies("1.2.4", "1.2.3"));
        assert!(satisfies("1.2.3", "*"));
    }

    #[test]
    fn caret_keeps_major() {
        assert!(satisfies("1.9.0", "^1.2.3"));
        assert!(!satisfies("2.0.0", "^1.2.3"));
        // 主版本 0 时按次版本锁定。
        assert!(satisfies("0.2.9", "^0.2.3"));
        assert!(!satisfies("0.3.0", "^0.2.3"));
    }

    #[test]
    fn tilde_keeps_minor() {
        assert!(satisfies("1.2.9", "~1.2.3"));
        assert!(!satisfies("1.3.0", "~1.2.3"));
    }

    #[test]
    fn ordered_comparators() {
        assert!(satisfies("1.2.3", ">=1.0.0"));
        assert!(!satisfies("0.9.9", ">=1.0"));
        assert!(satisfies("1.0.0", ">=1.0.0 <2.0.0"));
        assert!(!satisfies("2.0.0", ">=1.0.0 <2.0.0"));
    }

    #[test]
    fn alternatives_and_suffixes() {
        assert!(satisfies("2.1.0", "^1.0 || ^2.0"));
        // 核心版本带 `_patch` 后缀，只比较前三段。
        assert!(satisfies("6.0.11_patch", "^6.0"));
        assert!(satisfies("6.0.11", "6.0.11_patch"));
    }

    #[test]
    fn operator_and_version_split_by_space() {
        assert!(satisfies("1.2.3", ">= 1.0"));
        assert!(!satisfies("0.9.9", ">= 1.0"));
        assert!(satisfies("1.5.0", ">= 1.0 < 2.0"));
        assert!(!satisfies("2.5.0", ">= 1.0 < 2.0"));
    }
}
