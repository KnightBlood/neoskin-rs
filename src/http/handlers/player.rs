//! 玩家角色：`/api/players` 的 JSON 端点（PHP `PlayerController`）。
//!
//! 本期只做读接口；写接口（新建/删除/改名/设置材质）要求 scope 校验，
//! 随 OAuth2 一起补，避免先放出一个没有鉴权边界的写入口。

use laravel::prelude::*;
use serde_json::json;

use crate::models::player::Player;
use crate::support::{api, locale, oauth, storage};

fn player_json(player: &Player) -> serde_json::Value {
    json!({
        "pid": player.pid,
        "uid": player.uid,
        "name": player.name,
        "tid_skin": player.tid_skin,
        "tid_cape": player.tid_cape,
        "last_modified": storage::datetime_string(player.last_modified),
    })
}

/// `GET /api/players`：当前用户的全部角色。
///
/// PHP `scope:Player.Read,Player.ReadWrite`。该路由不挂 `verified`
/// 中间件，未验证邮箱也能读。
pub async fn list(request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Player.Read", "Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let players = Player::list_of(actor.uid()).await?;
    let data: Vec<serde_json::Value> = players.iter().map(player_json).collect();

    Ok(Json(json!(data)).into_response())
}

/// `GET /api/players/{name}`：单个角色（前端详情页用）。
pub async fn show(Params(name): Params<String>, request: Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    let actor = match oauth::authorize(&request, &["Player.Read", "Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let Some(player) = Player::find_by_name(&name).await? else {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "general.player.not_found", None),
            1,
        ));
    };
    // 只能看自己的角色：PHP 的 `authorize('view', $player)`。
    if player.uid != actor.uid() {
        return Ok(api::failure("你无权操作此角色", 1));
    }

    Ok(Json(json!(player_json(&player))).into_response())
}
