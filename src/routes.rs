//! 路由表。与 PHP 的 `routes/web.php` 一一对应，分批移植。

use laravel::prelude::*;

use crate::http::handlers::lang;

pub fn web(route: &mut Router) {
    // 语言包：/lang/zh_CN.js → blessing.i18n = {...}
    route.get("/lang/{file}", lang::show);
}
