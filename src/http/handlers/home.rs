//! 首页与 API 根（PHP `HomeController`）。
//!
//! 首页交给前端（`spa::page`）；`/api` 返回 Blessing Skin 兼容的识别信息，
//! 皮肤站客户端与插件市场脚本会用它判断站点类型与版权文案。

use laravel::prelude::*;
use serde_json::json;

use crate::support::options;

/// PHP `HomeController@index`：首页视图。
pub async fn index(request: Request) -> laravel::Result<Response> {
    crate::http::handlers::spa::page(request).await
}

/// PHP `HomeController@apiRoot`：`GET /api`（任意方法）。
pub async fn api_root() -> laravel::Result<Response> {
    let version = options::value("version").await?;
    let site_name = options::value("site_name").await?;
    let prefer = options::int_or("copyright_prefer", 0).await?;

    Ok(Json(json!({
        "blessing_skin": version,
        "spec": 0,
        "copyright": copyright(prefer),
        "site_name": site_name,
    }))
    .into_response())
}

/// `option_localized('copyright_prefer', 0)` 对应的七条文案。
fn copyright(prefer: i64) -> &'static str {
    const TEXTS: [&str; 7] = [
        "Powered with ❤ by Blessing Skin Server.",
        "Powered by Blessing Skin Server.",
        "Proudly powered by Blessing Skin Server.",
        "由 Blessing Skin Server 强力驱动。",
        "采用 Blessing Skin Server 搭建。",
        "使用 Blessing Skin Server 稳定运行。",
        "自豪地采用 Blessing Skin Server。",
    ];

    TEXTS
        .get(prefer.rem_euclid(TEXTS.len() as i64) as usize)
        .copied()
        .unwrap_or(TEXTS[0])
}

/// `GET /.well-known/change-password`：一次性密码管理跳转。
pub async fn change_password() -> laravel::Result<Response> {
    Ok(
        laravel::http::Redirect::to("/user/profile")
            .into_response()
            .with_status(302),
    )
}
