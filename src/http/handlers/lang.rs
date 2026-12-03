//! `GET /lang/{locale}.js`：输出 `blessing.i18n = {...}`。
//!
//! 与 PHP 的 `Translations\JavaScript` 同构：取 `resources/lang/<locale>/front-end.yml`
//! 的 front-end 组，键名与嵌套保持不变，且不转义 HTML。

use laravel::prelude::*;

use crate::support::i18n;

pub async fn show(Params(file): Params<String>) -> laravel::Result<Response> {
    let Some(locale) = file.strip_suffix(".js") else {
        return Err(laravel::abort(404));
    };

    let body = format!("blessing.i18n = {}", i18n::front_end_json(locale));

    // 与旧实现一致：显式声明 JS 的 Content-Type。
    Ok(body.with_header("content-type", "application/javascript; charset=utf-8"))
}
