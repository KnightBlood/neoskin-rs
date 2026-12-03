//! 路由表。与 PHP 的 `routes/web.php` 一一对应，分批移植。
//!
//! 当前批次：语言包、SPA 壳与静态资源、认证、纹理服务。

use laravel::prelude::*;

use crate::http::handlers::{
    admin, admin_communications, admin_i18n, admin_players, admin_plugins, admin_update,
    admin_users, assets, auth, closet, home, ignition, lang, notification, oauth, player, report,
    setup, skinlib, spa, texture, user,
};

pub fn web(route: &mut Router) {
    // 首页与 API 根
    route.get("/", home::index);
    route.any("/api", home::api_root);
    route.get("/.well-known/change-password", home::change_password);

    // 语言包：/lang/zh_CN.js → blessing.i18n = {...}
    route.get("/lang/{file}", lang::show);

    // SPA 壳与静态产物
    route.get("/app-next/{mode}", spa::shell);
    route.get("/app-next/{mode}/{*path}", spa::shell_path);
    route.get("/app/{*path}", assets::app_asset);
    route.get("/plugins/{*path}", assets::plugin_asset);

    // 认证
    route.get("/auth/login", spa::page);
    route.get("/auth/register", spa::page);
    route.post("/auth/login", auth::login);
    route.post("/auth/register", auth::register);
    route.post("/auth/logout", auth::logout);
    route.get("/auth/captcha", auth::captcha_image);

    // 找回密码 / 重置密码 / 绑定邮箱 / 邮箱验证
    route.get("/auth/forgot", auth::forgot_page);
    route.post("/auth/forgot", auth::handle_forgot);
    route.get("/auth/reset/{uid}", auth::reset_page);
    route.post("/auth/reset/{uid}", auth::handle_reset);
    route.get("/auth/bind", auth::bind_page);
    route.post("/auth/bind", auth::bind);
    route.get("/auth/verify/{user}", auth::verify_page);
    route.post("/auth/verify/{user}", auth::handle_verify);
    route.post("/user/email-verification", auth::send_verification_email);
    route.get("/api/user", auth::me);

    // SPA 契约
    route.get("/api/bootstrap", spa::bootstrap);

    // 角色与衣柜（登录后可读；写接口待 scope 校验）
    route.get("/api/players", player::list);
    route.get("/api/players/{player}", player::show);
    route.post("/api/players", player::api_create);
    route.delete("/api/players/{player}", player::api_destroy);
    route.put("/api/players/{player}/name", player::api_rename);
    route.put("/api/players/{player}/textures", player::api_set_textures);
    route.delete("/api/players/{player}/textures", player::api_clear_textures);

    // 用户中心的角色管理（只认 session）
    route.get("/user/player/list", player::list);
    route.post("/user/player", player::web_create);
    route.delete("/user/player/{player}", player::web_destroy);
    route.put("/user/player/{player}/name", player::web_rename);
    route.put("/user/player/{player}/textures", player::web_set_textures);
    route.delete("/user/player/{player}/textures", player::web_clear_textures);
    route.get("/api/closet", closet::list);
    route.get("/api/closet/ids", closet::ids);
    route.post("/api/closet", closet::add);
    route.put("/api/closet/{tid}", closet::rename);
    route.delete("/api/closet/{tid}", closet::remove);

    // 用户中心：页面走 SPA 壳，数据走 JSON
    route.get("/user", spa::page);
    route.get("/user/profile", spa::page);
    route.get("/user/player", spa::page);
    route.get("/user/closet", spa::page);
    route.get("/user/oauth/manage", spa::page);
    route.get("/user/reports", spa::page);
    route.get("/user/inbox", spa::page);
    route.get("/user/inbox/{id}", spa::page);
    route.get("/user/profile/data", user::profile);
    route.post("/user/profile", user::handle_profile);
    route.post("/user/profile/avatar", user::set_avatar);
    route.get("/user/score-info", user::score_info);
    route.post("/user/sign", user::sign);
    route.put("/user/dark-mode", user::dark_mode);

    // 皮肤库：列表与材质管理
    route.get("/skinlib", spa::page);
    route.get("/skinlib/show/{texture}", spa::page);
    route.get("/skinlib/upload", spa::page);
    route.get("/skinlib/list", skinlib::list);
    route.get("/skinlib/info/{texture}", skinlib::info);
    route.get("/texture/{texture}", skinlib::info);
    route.post("/texture", skinlib::upload);
    route.post("/skinlib", skinlib::upload);
    route.put("/texture/{texture}/name", skinlib::rename);
    route.put("/texture/{texture}/privacy", skinlib::privacy);
    route.put("/texture/{texture}/type", skinlib::set_type);
    route.delete("/texture/{texture}", skinlib::delete);

    // 举报
    route.post("/skinlib/report", report::submit);
    route.get("/api/user/reports", report::track);
    route.get("/admin/reports", admin::page_shell);
    route.get("/admin/reports/list", report::manage_web);
    route.put("/admin/reports/{report}", report::review_web);
    route.get("/api/admin/reports", report::manage_api);
    route.put("/api/admin/reports/{report}", report::review_api);

    // 站内信与收件箱
    route.get("/api/user/inbox", notification::inbox);
    route.get("/api/user/inbox/{id}", notification::message);
    route.get("/api/user/notifications", notification::all);
    route.post("/api/user/notifications/{id}", notification::read);
    route.post("/admin/notifications/send", notification::send);
    route.post("/api/admin/notifications", notification::send_api);

    // 管理端：仪表盘、图表、状态与选项组
    route.get("/admin", admin::page_shell);
    route.get("/admin/chart", admin::chart);
    route.get("/admin/status", admin::status);
    route.get("/api/admin/dashboard", admin::dashboard);
    // PHP 是 `Route::any`：GET 出页面，写方法按组保存。
    route.get("/admin/options", admin::options_web);
    route.post("/admin/options", admin::options_save);
    route.put("/admin/options", admin::options_save);
    route.get("/admin/customize", admin::customize_web);
    route.post("/admin/customize", admin::customize_save);
    route.put("/admin/customize", admin::customize_save);
    route.get("/admin/score", admin::score_web);
    route.post("/admin/score", admin::score_save);
    route.put("/admin/score", admin::score_save);
    route.get("/admin/resource", admin::resource_web);
    route.post("/admin/resource", admin::resource_save);
    route.put("/admin/resource", admin::resource_save);
    route.get("/api/admin/options/{group}", admin::options_api_show);
    route.put("/api/admin/options/{group}", admin::options_api_save);

    // 管理端：用户管理（两条入口，写动作一一对应）
    route.get("/admin/users", admin::page_shell);
    route.get("/admin/users/list", admin_users::list_web);
    route.get("/api/admin/users", admin_users::list_api);
    route.put("/admin/users/{user}/email", admin_users::email_web);
    route.put("/admin/users/{user}/nickname", admin_users::nickname_web);
    route.put("/admin/users/{user}/password", admin_users::password_web);
    route.put("/admin/users/{user}/score", admin_users::score_web);
    route.put(
        "/admin/users/{user}/permission",
        admin_users::permission_web,
    );
    route.put(
        "/admin/users/{user}/verification",
        admin_users::verification_web,
    );
    route.delete("/admin/users/{user}", admin_users::delete_web);
    route.put("/api/admin/users/{user}/email", admin_users::email_api);
    route.put(
        "/api/admin/users/{user}/nickname",
        admin_users::nickname_api,
    );
    route.put(
        "/api/admin/users/{user}/password",
        admin_users::password_api,
    );
    route.put("/api/admin/users/{user}/score", admin_users::score_api);
    route.put(
        "/api/admin/users/{user}/permission",
        admin_users::permission_api,
    );
    route.put(
        "/api/admin/users/{user}/verification",
        admin_users::verification_api,
    );
    route.delete("/api/admin/users/{user}", admin_users::delete_api);

    // 管理端：角色管理
    route.get("/admin/players", admin::page_shell);
    route.get("/admin/players/list", admin_players::list_web);
    route.get("/api/admin/players", admin_players::list_api);
    route.put("/admin/players/{player}/name", admin_players::name_web);
    route.put("/admin/players/{player}/owner", admin_players::owner_web);
    route.put(
        "/admin/players/{player}/textures",
        admin_players::texture_web,
    );
    route.delete("/admin/players/{player}", admin_players::delete_web);
    route.put("/api/admin/players/{player}/name", admin_players::name_api);
    route.put(
        "/api/admin/players/{player}/owner",
        admin_players::owner_api,
    );
    route.put(
        "/api/admin/players/{player}/textures",
        admin_players::texture_api,
    );
    route.delete("/api/admin/players/{player}", admin_players::delete_api);

    // 管理端：公告与站内信
    route.get("/admin/communications", admin_communications::page);
    route.get("/api/admin/communications", admin_communications::list_api);
    route.get(
        "/api/admin/communications/{communication}",
        admin_communications::editor_api,
    );
    route.post("/admin/communications", admin_communications::store);
    route.put(
        "/admin/communications/{communication}",
        admin_communications::update,
    );
    route.post(
        "/admin/communications/{communication}/withdraw",
        admin_communications::withdraw,
    );
    route.post(
        "/admin/communications/preview",
        admin_communications::preview,
    );
    route.post("/admin/communications/import", admin_communications::import);

    // 管理端：衣柜管理
    route.get("/admin/closet/{user}", admin_players::closet_web);
    route.post("/admin/closet/{user}", admin_players::closet_add_web);
    route.delete("/admin/closet/{user}", admin_players::closet_remove_web);
    route.get("/api/admin/closet/{user}", admin_players::closet_api);
    route.post("/api/admin/closet/{user}", admin_players::closet_add_api);
    route.delete("/api/admin/closet/{user}", admin_players::closet_remove_api);

    // 管理端：插件与插件市场
    route.get("/admin/plugins/data", admin_plugins::data);
    route.get("/admin/plugins/manage", admin_plugins::manage_page);
    route.post("/admin/plugins/manage", admin_plugins::manage);
    route.get("/admin/plugins/readme/{name}", admin_plugins::readme);
    route.any("/admin/plugins/config/{name}", admin_plugins::config);
    route.post("/admin/plugins/upload", admin_plugins::upload);
    route.post("/admin/plugins/wget", admin_plugins::wget);
    route.get("/admin/plugins/market", admin_plugins::market_page);
    route.get("/admin/plugins/market/list", admin_plugins::market_list);
    route.post(
        "/admin/plugins/market/download",
        admin_plugins::market_download,
    );

    // 管理端：在线更新（限超管）
    route.get("/admin/update", admin_update::page);
    route.get("/api/admin/update/info", admin_update::info);
    route.post("/admin/update/download", admin_update::download);
    route.post("/admin/update/upload", admin_update::upload);
    route.post("/admin/update/install", admin_update::install);

    // 管理端：翻译（language_lines 覆盖项）
    route.get("/admin/i18n", admin_i18n::page);
    route.get("/admin/i18n/list", admin_i18n::list);
    route.post("/admin/i18n", admin_i18n::create);
    route.put("/admin/i18n/{line}", admin_i18n::update);
    route.delete("/admin/i18n/{line}", admin_i18n::delete);

    // 安装向导（已写入 install.lock 后一律渲染「已安装」页）
    route.get("/setup", setup::welcome);
    route.any("/setup/database", setup::database);
    route.get("/setup/info", setup::info);
    route.post("/setup/finish", setup::finish);

    // Ignition 开发工具（仅 APP_DEBUG 且环境为 local/development）
    route.get("/_ignition/health-check", ignition::health_check);
    route.post("/_ignition/execute-solution", ignition::execute_solution);
    route.post("/_ignition/update-config", ignition::update_config);

    // OAuth2（Passport 13 的 JSON API）
    route.get("/oauth/scopes", oauth::scopes);
    route.get("/oauth/clients", oauth::clients);
    route.post("/oauth/clients", oauth::store_client);
    route.put("/oauth/clients/{client}", oauth::update_client);
    route.delete("/oauth/clients/{client}", oauth::delete_client);
    route.get("/oauth/authorize", oauth::authorize);
    route.post("/oauth/authorize", oauth::approve);
    route.delete("/oauth/authorize", oauth::deny);
    route.post("/oauth/token", oauth::token);
    route.post("/oauth/token/refresh", oauth::refresh_transient);
    route.get("/oauth/tokens", oauth::tokens);
    route.delete("/oauth/tokens/{token}", oauth::delete_token);
    route.get("/oauth/personal-access-tokens", oauth::personal_tokens);
    route.post("/oauth/personal-access-tokens", oauth::store_personal_token);
    route.delete(
        "/oauth/personal-access-tokens/{token}",
        oauth::delete_personal_token,
    );

    // 纹理原始文件
    route.get("/textures/{hash}", texture::show);
    route.get("/csl/textures/{hash}", texture::show);
    route.get("/raw/{tid}", texture::raw);

    // 头像
    route.get("/avatar/{texture}", texture::avatar_by_texture);
    route.get("/avatar/hash/{hash}", texture::avatar_by_hash);
    route.get("/avatar/player/{name}", texture::avatar_by_player);
    route.get("/avatar/user/{uid}", texture::avatar_by_user);

    // 预览
    route.get("/preview/{texture}", texture::preview);
    route.get("/preview/hash/{hash}", texture::preview_by_hash);

    // CustomSkinAPI：/{player}（放在最后声明，语义上等价于 PHP 的兜底路由）
    route.get("/{player}", texture::player_json);
}
