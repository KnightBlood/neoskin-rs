//! `database` 配置段。
//!
//! NeoSkin 四端共用同一套 `DB_*` 环境变量（与 PHP / Go / .NET / Spring 一致），
//! 而 laravel-rust 只认 `DATABASE_URL`。这里把两者接起来：
//!
//! 1. `DATABASE_URL` 优先，框架自己会读；
//! 2. 否则按 `DB_CONNECTION` 合成 URL，端口/用户/库名取 `DB_*` 默认值；
//! 3. `DB_CONNECTION=sqlsrv|mssql` 时仍然合成一个 URL，由启动检查给出「暂不支持」提示
//!    （对应 Go 端 `db/sqlsrv` 的占位驱动）。

use laravel::config::database::{ConnectionConfig, Database};
use laravel::config::{self, Env};

#[config::section]
fn database(env: &Env) -> Database {
    let (name, url) = match connection_from_db_vars(env) {
        Some(pair) => pair,
        // `DATABASE_URL` 已给出：按 scheme 推断连接名，避免默认名 `postgres`
        // 与实际驱动不一致（连接名会出现在错误信息与日志里）。
        None => {
            let url = env.get::<String>("DATABASE_URL").unwrap_or_default();
            (name_for_url(&url), url)
        }
    };

    let mut database = Database::from_env(env);
    database.default = name.clone();
    database.add_connection(&name, ConnectionConfig::new(url));
    // 再跑一次，让连接池相关变量（DB_MAX_CONNECTIONS 等）覆盖合成值。
    database.apply_env(env);

    database
}

/// 由 URL scheme 推断框架的连接名。
fn name_for_url(url: &str) -> String {
    let scheme = url
        .split(':')
        .next()
        .unwrap_or("sqlite")
        .to_ascii_lowercase();

    match scheme.as_str() {
        "postgres" | "postgresql" => "pgsql".to_string(),
        "mariadb" => "mariadb".to_string(),
        "mysql" => "mysql".to_string(),
        "sqlite" => "sqlite".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "sqlite".to_string(),
    }
}

/// 根据 `DB_CONNECTION` 与 `DB_*` 合成 `(连接名, URL)`；`DATABASE_URL` 已设置时返回 `None`。
pub fn connection_from_db_vars(env: &Env) -> Option<(String, String)> {
    if env
        .get::<String>("DATABASE_URL")
        .is_some_and(|url| !url.trim().is_empty())
    {
        return None;
    }

    let connection = env
        .get::<String>("DB_CONNECTION")
        .unwrap_or_else(|| "sqlite".to_string())
        .trim()
        .to_ascii_lowercase();

    let url = match connection.as_str() {
        "sqlite" => {
            let file = env
                .get::<String>("DB_DATABASE")
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "database/database.sqlite".to_string());
            // SQLite 要求父目录已存在；`mode=rwc` 让驱动在文件缺失时新建。
            // 顺带把 `/D:/x.sqlite` 这种「Git Bash 风格」的盘符路径还原成 `D:/x.sqlite`。
            let mut file = file.replace('\\', "/");
            if let Some(rest) = file.strip_prefix('/')
                && rest.as_bytes().get(1) == Some(&b':')
            {
                file = rest.to_string();
            }

            format!("sqlite://{file}?mode=rwc")
        }
        "mysql" => build(
            "mysql",
            env,
            "3306",
            "root",
            &env.get::<String>("DB_DATABASE")
                .unwrap_or_else(|| "neoskin".to_string()),
        ),
        "mariadb" => build(
            "mariadb",
            env,
            "3306",
            "root",
            &env.get::<String>("DB_DATABASE")
                .unwrap_or_else(|| "neoskin".to_string()),
        ),
        "pgsql" | "postgres" | "postgresql" => build(
            "postgres",
            env,
            "5432",
            "postgres",
            &env.get::<String>("DB_DATABASE")
                .unwrap_or_else(|| "neoskin".to_string()),
        ),
        // MSSQL：框架尚无方言，保留 scheme 以便将来接入。
        "sqlsrv" | "mssql" | "sqlserver" => build(
            "sqlsrv",
            env,
            "1433",
            "sa",
            &env.get::<String>("DB_DATABASE")
                .unwrap_or_else(|| "neoskin".to_string()),
        ),
        other => {
            if other.contains("://") {
                other.to_string()
            } else {
                format!("{other}://")
            }
        }
    };

    Some((connection, url))
}

fn build(scheme: &str, env: &Env, port: &str, user: &str, database: &str) -> String {
    let host = env
        .get::<String>("DB_HOST")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let port = env
        .get::<String>("DB_PORT")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| port.to_string());
    let username = env
        .get::<String>("DB_USERNAME")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| user.to_string());
    let password = env.get::<String>("DB_PASSWORD").unwrap_or_default();

    let credentials = if password.is_empty() {
        percent_encode(&username)
    } else {
        format!(
            "{}:{}",
            percent_encode(&username),
            percent_encode(&password)
        )
    };

    format!("{scheme}://{credentials}@{host}:{port}/{database}")
}

/// 最小百分号编码：只处理会破坏 URL 的字符，保留常见可读字符。
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::percent_encode;

    #[test]
    fn encodes_url_breaking_characters() {
        assert_eq!(percent_encode("p@ss:word/1"), "p%40ss%3Aword%2F1");
        assert_eq!(percent_encode("plain-Pass_1"), "plain-Pass_1");
    }
}
