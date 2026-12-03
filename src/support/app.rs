//! 装配期注入的应用元信息（`/admin/status` 的数据来源）。
//!
//! 框架只把 `.env` 读进自己的 `Env`，不写进程环境变量，所以 `APP_ENV`、
//! `APP_DEBUG` 与数据库连接信息只能在 `configure()` 里取一次存起来。
//! 与 `support::remember` 注入 `APP_KEY` 的做法一致。

use std::sync::OnceLock;

use laravel::config::Config;
use laravel::config::database::Source;

/// 数据库连接概要（PHP `config('database.connections.<default>')`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Database {
    /// 展示用的类型名，如 `MySQL/MariaDB`。
    pub kind: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub database: String,
    /// 表前缀；框架不支持，恒为空（PHP 里来自 `config('database.prefix')`）。
    pub prefix: String,
}

#[derive(Debug, Clone)]
pub struct Meta {
    pub env: String,
    pub debug: bool,
    pub database: Database,
}

static META: OnceLock<Meta> = OnceLock::new();

/// 装配阶段调用；重复调用以第一次为准。
pub fn set_from_config(config: &Config) {
    let _ = META.set(Meta {
        env: config.app.env.as_str().to_string(),
        debug: config.app.debug,
        database: database_of(config),
    });
}

impl Default for Meta {
    fn default() -> Self {
        Self {
            env: "production".to_string(),
            debug: false,
            database: Database::default(),
        }
    }
}

pub fn meta() -> &'static Meta {
    META.get_or_init(Meta::default)
}

pub fn env_name() -> &'static str {
    &meta().env
}

pub fn debug() -> bool {
    meta().debug
}

pub fn database() -> &'static Database {
    &meta().database
}

/// PHP `Arr::get(['mysql' => 'MySQL/MariaDB', ...], $default, '')`；
/// 未收录的驱动直接回显驱动名（比 PHP 返回空串更有用）。
fn kind_label(name: &str) -> String {
    match name {
        "mysql" | "mariadb" => "MySQL/MariaDB",
        "sqlite" | "sqlite3" => "SQLite",
        "pgsql" | "postgres" | "postgresql" => "PostgreSQL",
        other => other,
    }
    .to_string()
}

fn database_of(config: &Config) -> Database {
    let name = config.database.default.clone();
    let mut detail = Database {
        kind: kind_label(&name),
        ..Database::default()
    };

    let Some(connection) = config.database.connections.get(&name) else {
        return detail;
    };
    let Source::Url(url) = &connection.source else {
        return detail;
    };

    match url_of(url) {
        Some(parts) => {
            detail.host = parts.host;
            detail.port = parts.port;
            detail.username = parts.username;
            detail.database = parts.database;
            if !parts.scheme.is_empty() {
                detail.kind = kind_label(&parts.scheme);
            }
        }
        None => detail.database = url.clone(),
    }

    detail
}

struct UrlParts {
    scheme: String,
    host: String,
    port: String,
    username: String,
    database: String,
}

/// 从 `scheme://user:pass@host:port/database` 取出展示用的几段；
/// SQLite 这类没有 authority 的写法只取库名。
fn url_of(url: &str) -> Option<UrlParts> {
    let (scheme, rest) = match url.split_once(':') {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => return None,
    };

    if matches!(scheme.as_str(), "sqlite" | "sqlite3") {
        let path = rest.trim_start_matches('/');
        let database = path.split(['?', '#']).next().unwrap_or("").to_string();

        return Some(UrlParts {
            scheme,
            host: String::new(),
            port: String::new(),
            username: String::new(),
            database,
        });
    }

    let authority_and_path = rest.trim_start_matches("//");
    let (authority, path) = match authority_and_path.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => (authority_and_path, ""),
    };
    let (credentials, host_port) = match authority.rsplit_once('@') {
        Some((credentials, host_port)) => (Some(credentials), host_port),
        None => (None, authority),
    };
    let username = credentials
        .map(|value| value.split_once(':').map_or(value, |(user, _)| user))
        .unwrap_or_default()
        .to_string();
    let (host, port) = split_host_port(host_port);

    Some(UrlParts {
        scheme,
        host,
        port,
        username,
        database: path.split(['?', '#']).next().unwrap_or("").to_string(),
    })
}

fn split_host_port(value: &str) -> (String, String) {
    // IPv6 字面量：`[::1]:3306`。
    if let Some(rest) = value.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((host, tail)) => (host.to_string(), tail.trim_start_matches(':').to_string()),
            None => (value.to_string(), String::new()),
        };
    }

    match value.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.to_string()),
        None => (value.to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::{kind_label, split_host_port, url_of};

    #[test]
    fn labels_known_drivers() {
        assert_eq!(kind_label("mysql"), "MySQL/MariaDB");
        assert_eq!(kind_label("sqlite"), "SQLite");
        assert_eq!(kind_label("pgsql"), "PostgreSQL");
        assert_eq!(kind_label("mssql"), "mssql");
    }

    #[test]
    fn splits_host_and_port() {
        assert_eq!(
            split_host_port("db.local:3306"),
            ("db.local".to_string(), "3306".to_string())
        );
        assert_eq!(
            split_host_port("db.local"),
            ("db.local".to_string(), String::new())
        );
        assert_eq!(
            split_host_port("[::1]:5432"),
            ("::1".to_string(), "5432".to_string())
        );
    }

    #[test]
    fn parses_connection_urls() {
        let parts = url_of("mysql://root:secret@127.0.0.1:3306/neoskin").expect("url");
        assert_eq!(parts.scheme, "mysql");
        assert_eq!(parts.host, "127.0.0.1");
        assert_eq!(parts.port, "3306");
        assert_eq!(parts.username, "root");
        assert_eq!(parts.database, "neoskin");

        let sqlite = url_of("sqlite:storage/app.sqlite").expect("sqlite");
        assert_eq!(sqlite.database, "storage/app.sqlite");
        assert!(sqlite.host.is_empty());
    }
}
