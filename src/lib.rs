//! NeoSkin — Laravel for Rust 版本。
//!
//! 迁移策略与 Go 侧一致：**保留业务与数据层，替换框架外壳**。
//! 框架为官方 `laravel-rust`（axum + SQLx）；旧框架（suprnova/SeaORM）
//! 的代码已全部移除，历史实现见 git 历史与 PHP 原版。

pub mod config;
pub mod console;
pub mod http;
pub mod models;
pub mod routes;
pub mod support;

/// 测试装配（`tests/` 使用）。
pub mod testing;

use laravel::Application;
use laravel::foundation::ApplicationBuilder;

// 0.2.0 起 `migrations!` 必须在模块级声明，展开成返回迁移集合的函数。
laravel::db::migrations!(fn migrations = "database/migrations");

/// 装配应用：配置段、迁移、路由与健康检查。
pub fn configure() -> ApplicationBuilder {
    Application::configure()
        // 本 crate 的 lib 名是 `neoskin_rs`（不是默认的 `app`），
        // 需要显式让命令发现器扫描它，否则 `#[command]` 不会被注册。
        .with_commands(|commands, _| {
            commands.discover("neoskin_rs");
        })
        .with_migrations(migrations())
        // 签名（记住我 cookie、签名 URL）需要原始 APP_KEY；框架只把它读进
        // 自己的 Env，这里在装配阶段取一次交给 `support::remember`。
        // 同时把 `APP_ENV` / `APP_DEBUG` / 数据库连接留给 `/admin/status`。
        .with_config(|config, env| {
            if let Some(key) = config.app.key.clone() {
                crate::support::remember::set_app_key(key);
            }
            crate::support::app::set_from_config(config);

            // 邮件：SMTP transport 由 support::mail 提供（lettre），MAIL_* 从
            // 框架 Env 捕获；MAIL_MAILER 未设置时默认 smtp。
            crate::support::mail::capture_env(env);
            config
                .mail
                .add_mailer("smtp", laravel::config::mail::MailerConfig::custom("smtp"));
            config.mail.default = env
                .get::<String>("MAIL_MAILER")
                .unwrap_or_else(|| "smtp".into());

            // 纹理盘：对应 PHP 的 `Storage::disk('textures')`。根目录取自
            // `TEXTURES_DIR` / `NEOSKIN_STORAGE_ROOT`，测试装配会先覆盖成
            // `target/test-storage`，所以这里读到的总是最终位置。
            config.filesystems.add_disk(
                "textures",
                laravel::config::filesystems::LocalDisk::new(
                    crate::support::storage::textures_dir(),
                ),
            );
        })
        // SMTP transport 工厂：名为 "smtp" 的 mailer 首次发信时构建。
        .with_services(|registrar| {
            registrar.mail().extend("smtp", |_, _| async {
                Ok(crate::support::mail::SmtpTransport)
            });
        })
        .with_routing(|routing, _| {
            routing.web(routes::web).health("/__neoskin/health");
        })
        // 管理端可以改写 `language_lines`，而 PHP 的 `trans()` 每次都会读覆盖项。
        // Rust 侧的翻译是同步函数，因此把「读库」放在请求入口，重建进程内缓存。
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(crate::http::middleware::translations::Translations);
            });
        })
}

/// 创建应用实例（测试用）。
pub fn create() -> Application {
    configure().create()
}
