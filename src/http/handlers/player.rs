//! 玩家角色：`/api/players` 与 `/user/player`（PHP `PlayerController`）。
//!
//! 读接口只需 `Player.Read`（或 session）；写接口在 `/api/*` 下要求
//! `Player.ReadWrite` scope，在 `/user/*` 下只认 session（与 PHP 路由一致）。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::player::Player;
use crate::support::oauth::Actor;
use crate::support::{api, locale, oauth, storage};

/// 单条角色的 JSON（`/api/players`、`/admin/players/list` 共用）。
pub fn player_json(player: &Player) -> serde_json::Value {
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

// ---------------------------------------------------------------------------
// 写接口：`/api/players/*`（scope）与 `/user/player/*`（session）
// ---------------------------------------------------------------------------

use crate::support::{i18n, options, player_name, validation};

/// 目标角色：必须存在且属于当前用户（PHP 的 route model binding + policy）。
async fn owned_player(
    uid: i64,
    name: &str,
    locale_code: &str,
) -> laravel::Result<Result<Player, Response>> {
    let Some(player) = Player::find_by_name(name).await? else {
        return Ok(Err(api::failure(
            i18n::translate(locale_code, "general.player.not_found", None),
            1,
        )));
    };
    if player.uid != uid {
        return Ok(Err(api::failure("你无权操作此角色", 1)));
    }

    Ok(Ok(player))
}

/// 角色名校验：规则 + 长度 + 全表唯一（排除自身）。
async fn validate_player_name(
    locale_code: &str,
    name: &str,
    except_pid: Option<i64>,
) -> laravel::Result<Option<Response>> {
    if let Some(message) = player_name::validate_name(name).await? {
        return Ok(Some(validation::one("name", message)));
    }

    let taken = match except_pid {
        Some(pid) => {
            db::query!("SELECT COUNT(*) FROM players WHERE name = {name} AND pid <> {pid}")
                .scalar::<i64>()
                .await?
                .unwrap_or(0)
        }
        None => db::query!("SELECT COUNT(*) FROM players WHERE name = {name}")
            .scalar::<i64>()
            .await?
            .unwrap_or(0),
    };
    if taken > 0 {
        return Ok(Some(api::failure(
            i18n::translate(locale_code, "user.player.add.repeated", None),
            1,
        )));
    }

    Ok(None)
}

/// 新建角色（`POST /api/players`、`POST /user/player`）。
pub async fn create(request: Request, actor: Actor) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());

    let body: NewPlayerInput = request.parse()?;
    let name = body.name.trim().to_string();

    if let Some(response) = validate_player_name(&locale_code, &name, None).await? {
        return Ok(response);
    }

    let Some(user) = actor.user().await? else {
        return Ok(api::unauthenticated());
    };

    let price = options::int_or("score_per_player", 0).await?;
    if user.score < price {
        return Ok(api::failure(
            i18n::translate(&locale_code, "user.player.add.lack-score", None),
            7,
        ));
    }

    let now = storage::now_datetime();
    db::query!(
        "INSERT INTO players (uid, name, tid_skin, tid_cape, last_modified) \
         VALUES ({user.uid}, {name}, 0, 0, {now})"
    )
    .insert()
    .await?;

    let score = user.score - price;
    let uid = user.uid;
    db::query!("UPDATE users SET score = {score} WHERE uid = {uid}")
        .update()
        .await?;

    let player = Player::find_by_name(&name).await?.expect("player exists");
    let mut params = Map::new();
    params.insert("name".into(), json!(name));

    Ok(api::success(
        i18n::translate(&locale_code, "user.player.add.success", Some(&params)),
        Some(player_json(&player)),
    ))
}

/// 删除角色；`return_score` 打开时退还添加费用。
pub async fn destroy(
    Params(name): Params<String>,
    request: Request,
    actor: Actor,
) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    let player = match owned_player(actor.uid(), &name, &locale_code).await? {
        Ok(player) => player,
        Err(response) => return Ok(response),
    };

    db::query!("DELETE FROM players WHERE pid = {player.pid}")
        .delete()
        .await?;

    if options::bool_or("return_score", false).await? {
        let price = options::int_or("score_per_player", 0).await?;
        let uid = actor.uid();
        db::query!("UPDATE users SET score = score + {price} WHERE uid = {uid}")
            .update()
            .await?;
    }

    let mut params = Map::new();
    params.insert("name".into(), json!(player.name));
    Ok(api::success(
        i18n::translate(&locale_code, "user.player.delete.success", Some(&params)),
        None,
    ))
}

/// 改名。
pub async fn rename(
    Params(name): Params<String>,
    request: Request,
    actor: Actor,
) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    let player = match owned_player(actor.uid(), &name, &locale_code).await? {
        Ok(player) => player,
        Err(response) => return Ok(response),
    };

    let body: RenamePlayerInput = request.parse()?;
    let new_name = body.name.trim().to_string();

    if let Some(response) = validate_player_name(&locale_code, &new_name, Some(player.pid)).await? {
        return Ok(response);
    }

    let pid = player.pid;
    let now = storage::now_datetime();
    db::query!("UPDATE players SET name = {new_name}, last_modified = {now} WHERE pid = {pid}")
        .update()
        .await?;

    let mut params = Map::new();
    params.insert("old".into(), json!(player.name));
    params.insert("new".into(), json!(new_name));

    let updated = Player::find_by_id(pid).await?.expect("player exists");
    Ok(api::success(
        i18n::translate(&locale_code, "user.player.rename.success", Some(&params)),
        Some(player_json(&updated)),
    ))
}

/// 设置皮肤 / 披风（`{"skin":12,"cape":0}`）：材质必须在衣柜里。
pub async fn set_textures(
    Params(name): Params<String>,
    request: Request,
    actor: Actor,
) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    let player = match owned_player(actor.uid(), &name, &locale_code).await? {
        Ok(player) => player,
        Err(response) => return Ok(response),
    };

    let body: SetTexturesInput = request.parse()?;
    let uid = actor.uid();

    for (field, tid) in [("skin", body.skin), ("cape", body.cape)] {
        let tid = tid.unwrap_or(0);
        if tid <= 0 {
            continue;
        }

        if crate::models::texture::Texture::find_by_id(tid)
            .await?
            .is_none()
        {
            return Ok(api::failure(
                i18n::translate(&locale_code, "skinlib.non-existent", None),
                1,
            ));
        }
        if !crate::models::closet::ClosetItem::contains(uid, tid).await? {
            return Ok(api::failure(
                i18n::translate(&locale_code, "user.closet.remove.non-existent", None),
                1,
            ));
        }

        match field {
            "skin" => {
                db::query!("UPDATE players SET tid_skin = {tid} WHERE pid = {player.pid}")
                    .update()
                    .await?
            }
            _ => {
                db::query!("UPDATE players SET tid_cape = {tid} WHERE pid = {player.pid}")
                    .update()
                    .await?
            }
        };
    }

    let mut params = Map::new();
    params.insert("name".into(), json!(player.name));
    let updated = Player::find_by_id(player.pid)
        .await?
        .expect("player exists");

    Ok(api::success(
        i18n::translate(&locale_code, "user.player.set.success", Some(&params)),
        Some(player_json(&updated)),
    ))
}

/// 清空皮肤 / 披风（`{"type":["skin","cape"]}`）。
pub async fn clear_textures(
    Params(name): Params<String>,
    request: Request,
    actor: Actor,
) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    let player = match owned_player(actor.uid(), &name, &locale_code).await? {
        Ok(player) => player,
        Err(response) => return Ok(response),
    };

    let body: ClearTexturesInput = request.parse()?;
    let types = body.types();

    if types.iter().any(|kind| kind == "skin") {
        db::query!("UPDATE players SET tid_skin = 0 WHERE pid = {player.pid}")
            .update()
            .await?;
    }
    if types.iter().any(|kind| kind == "cape") {
        db::query!("UPDATE players SET tid_cape = 0 WHERE pid = {player.pid}")
            .update()
            .await?;
    }

    let mut params = Map::new();
    params.insert("name".into(), json!(player.name));
    let updated = Player::find_by_id(player.pid)
        .await?
        .expect("player exists");

    Ok(api::success(
        i18n::translate(&locale_code, "user.player.clear.success", Some(&params)),
        Some(player_json(&updated)),
    ))
}

/// `/api/*` 的写接口入口：先过 scope，再转交具体实现。
pub async fn api_create(request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    create(request, actor).await
}

pub async fn api_destroy(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    destroy(Params(name), request, actor).await
}

pub async fn api_rename(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    rename(Params(name), request, actor).await
}

pub async fn api_set_textures(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    set_textures(Params(name), request, actor).await
}

pub async fn api_clear_textures(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Player.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    clear_textures(Params(name), request, actor).await
}

/// `/user/player/*` 的入口：只认 session（与 PHP 的 web 路由一致）。
async fn session_actor(request: &Request) -> laravel::Result<Result<Actor, Response>> {
    Ok(match crate::support::auth::current_user(request).await? {
        Some(user) => Ok(Actor::Session(user)),
        None => Err(api::unauthenticated()),
    })
}

pub async fn web_create(request: Request) -> laravel::Result<Response> {
    let actor = match session_actor(&request).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    create(request, actor).await
}

pub async fn web_destroy(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match session_actor(&request).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    destroy(Params(name), request, actor).await
}

pub async fn web_rename(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match session_actor(&request).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    rename(Params(name), request, actor).await
}

pub async fn web_set_textures(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match session_actor(&request).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    set_textures(Params(name), request, actor).await
}

pub async fn web_clear_textures(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let actor = match session_actor(&request).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    clear_textures(Params(name), request, actor).await
}

#[laravel::input]
pub struct NewPlayerInput {
    #[serde(default)]
    pub name: String,
}

#[laravel::input]
pub struct RenamePlayerInput {
    #[serde(default)]
    pub name: String,
}

#[laravel::input]
pub struct SetTexturesInput {
    #[serde(default)]
    pub skin: Option<i64>,
    #[serde(default)]
    pub cape: Option<i64>,
}

#[laravel::input]
pub struct ClearTexturesInput {
    #[serde(default, rename = "type")]
    pub texture_types: Option<Vec<String>>,
    /// PHP 还允许直接传 `skin` / `cape` 布尔字段。
    #[serde(default)]
    pub skin: Option<Value>,
    #[serde(default)]
    pub cape: Option<Value>,
}

impl ClearTexturesInput {
    fn types(&self) -> Vec<String> {
        let mut types = self.texture_types.clone().unwrap_or_default();
        if self.skin.is_some() && !types.iter().any(|kind| kind == "skin") {
            types.push("skin".to_string());
        }
        if self.cape.is_some() && !types.iter().any(|kind| kind == "cape") {
            types.push("cape".to_string());
        }
        types
    }
}
