//! 请求入口读取 `language_lines` 的翻译覆盖项。
//!
//! PHP 的 `Spatie\TranslationLoader` 在 `trans()` 里实时查库；Go 端是每个控制器
//! 取一次 `Overrides(locale)`。Rust 端的 `translate()` 是同步函数（调用点很多），
//! 没法逐次查库，所以退一步：请求进来时把整表读出来，挂到当前任务上，之后的
//! `trans()` 直接读任务局部变量。表很小（后台手工维护的覆盖项），代价与 Go 端
//! 每请求取一次覆盖表相当。

use laravel::http::{Middleware, Next, Request, Response};

use crate::models::language_line::LanguageLine;
use crate::support::i18n;

pub struct Translations;

impl Middleware for Translations {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        // 数据库还没迁移完（首次启动、健康检查）时按「无覆盖项」处理，不影响请求。
        let mut overrides = i18n::Overrides::new();
        if let Ok(lines) = LanguageLine::override_lines().await {
            for line in lines {
                overrides.insert(&line.locale, &line.group, &line.key, &line.text);
            }
        }

        Ok(i18n::scope_overrides(overrides, next.run(request)).await)
    }
}
