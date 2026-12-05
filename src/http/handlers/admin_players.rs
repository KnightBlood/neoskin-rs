//! 管理端角色与衣柜管理。
//!
//! - `/admin/players/*`、`/api/admin/players/*`（PHP `PlayersManagementController`）
//! - `/admin/closet/{user}`、`/api/admin/closet/{user}`（PHP `ClosetManagementController`）
//!
//! 角色写操作先过 `guard()`：角色所有者的权限**不低于**操作者、且不是同一个人时 403。
//! 衣柜没有这道检查（PHP 侧也没有），只要拿到 `/admin` 或 `ClosetManagement` scope 即可。

use laravel::db;
use laravel::prelude::*;
use laravel::validation::ValidatesRequest;
use serde_json::{Map, Value, json};

use crate::http::handlers::player::player_json;
use crate::models::closet::ClosetItem;
use crate::models::player::Player;
use crate::models::texture::Texture;
use crate::models::user::User;
use crate::support::api::{api_admin, require_admin};
use crate::support::{api, i18n, locale, query, storage, validation};

/// 管理端每页条数（PHP `paginate(10)`）。
const PER_PAGE: i64 = 10;
/// 角色列表的读 scope。
const SCOPES_PLAYERS_READ: [&str; 2] = ["PlayersManagement.Read", "PlayersManagement.ReadWrite"];
/// 角色写的 scope。
const SCOPES_PLAYERS_WRITE: [&str; 1] = ["PlayersManagement.ReadWrite"];
/// 衣柜读 scope。
const SCOPES_CLOSET_READ: [&str; 2] = ["ClosetManagement.Read", "ClosetManagement.ReadWrite"];
/// 衣柜写 scope。
const SCOPES_CLOSET_WRITE: [&str; 1] = ["ClosetManagement.ReadWrite"];

fn not_found() -> Response {
    Json(json!({ "message": "Not Found" }))
        .into_response()
        .with_status(404)
}

/// PHP `json(trans('admin.players.no-permission'), 1)->setStatusCode(403)`。
fn no_permission(locale_code: &str) -> Response {
    api::failure(
        i18n::translate(locale_code, "admin.players.no-permission", None),
        1,
    )
    .with_status(403)
}

fn parse_id(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().filter(|id| *id > 0)
}

fn int_of(body: &Value, key: &str) -> Option<i64> {
    match body.get(key) {
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok(),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn success(locale_code: &str, key: &str, params: &Map<String, Value>) -> Response {
    api::success(i18n::translate(locale_code, key, Some(params)), None)
}

/// `GET /admin/players/list` 与 `/api/admin/players` 共用的分页主体。
async fn list_payload(request: &Request) -> laravel::Result<Response> {
    let page = query::page(request, 1);
    let (keyword, pattern) = query::keyword(request);
    let total = Player::count_search(&keyword, &pattern).await?;
    let rows = Player::page_search(&keyword, &pattern, PER_PAGE, (page - 1) * PER_PAGE).await?;
    let data: Vec<Value> = rows.iter().map(player_json).collect();

    Ok(Json(api::paginate(request, data, total, page, PER_PAGE)).into_response())
}

/// `GET /admin/players/list`：后台页面按 session 取数。
pub async fn list_web(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => list_payload(&request).await,
        Err(response) => Ok(response),
    }
}

/// `GET /api/admin/players`：`scope:PlayersManagement.Read/ReadWrite`。
pub async fn list_api(request: Request) -> laravel::Result<Response> {
    match api_admin(&request, &SCOPES_PLAYERS_READ).await? {
        Ok(_) => list_payload(&request).await,
        Err(response) => Ok(response),
    }
}

/// 取操作者与目标角色，并做 PHP 构造函数里那道权限比较。
async fn target(
    request: &Request,
    id: Option<i64>,
    scopes: Option<&[&str]>,
) -> laravel::Result<Result<(User, Player), Response>> {
    let admin = match scopes {
        Some(scopes) => api_admin(request, scopes).await?,
        None => require_admin(request).await?,
    };
    let admin = match admin {
        Ok(admin) => admin,
        Err(response) => return Ok(Err(response)),
    };
    let locale_code = locale::resolve(request, request.session().ok());

    let Some(id) = id else {
        return Ok(Err(not_found()));
    };
    let Some(player) = Player::find_by_id(id).await? else {
        return Ok(Err(not_found()));
    };
    let Some(owner) = User::find_by_id(player.uid).await? else {
        // 所有者已被删除（PHP 里 `$player->user` 为空会直接报错，这里按无权限处理）。
        return Ok(Err(not_found()));
    };
    if owner.uid != admin.uid && owner.permission >= admin.permission {
        return Ok(Err(no_permission(&locale_code)));
    }

    Ok(Ok((admin, player)))
}

async fn rename(player: &Player, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    // PHP：'player_name' => required|Rules\PlayerName|min:..|max:..，改名成自己
    // 原来的名字允许，因此 unique 排除自身（此处为业务检查，返回 422）。
    let body: AdminRenamePlayerInput = request.validate().await?;
    let name = body
        .player_name
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();

    if name != player.name && Player::find_by_name(&name).await?.is_some() {
        return Ok(validation::one(
            "player_name",
            validation::unique(&locale_code, "player_name"),
        ));
    }

    let pid = player.pid;
    let now = storage::now_datetime();
    db::table("players")
        .filter(db::col("pid").eq(pid))
        .update(db::values! { name: name.as_str(), last_modified: now })
        .await?;

    let mut params = Map::new();
    params.insert("player".into(), json!(name));

    Ok(success(&locale_code, "admin.players.name.success", &params))
}

async fn transfer(player: &Player, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: AdminTransferPlayerInput = request.validate().await?;
    let uid = body.uid.unwrap_or_default();

    let Some(owner) = User::find_by_id(uid).await? else {
        return Ok(api::failure(
            i18n::translate(&locale_code, "admin.users.operations.non-existent", None),
            1,
        ));
    };

    let pid = player.pid;
    let now = storage::now_datetime();
    db::table("players")
        .filter(db::col("pid").eq(pid))
        .update(db::values! { uid: uid, last_modified: now })
        .await?;

    let mut params = Map::new();
    params.insert("player".into(), json!(player.name));
    params.insert("user".into(), json!(owner.nickname));

    Ok(success(
        &locale_code,
        "admin.players.owner.success",
        &params,
    ))
}

async fn set_texture(player: &Player, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: AdminSetTextureInput = request.validate().await?;
    let tid = body.tid.unwrap_or_default();
    let kind = body.texture_type.unwrap_or_default();

    // `tid = 0` 表示清空，不做存在性检查。
    if tid != 0 && Texture::find_by_id(tid).await?.is_none() {
        let mut params = Map::new();
        params.insert("tid".into(), json!(tid));

        return Ok(api::failure(
            i18n::translate(
                &locale_code,
                "admin.players.textures.non-existent",
                Some(&params),
            ),
            1,
        ));
    }

    let pid = player.pid;
    let now = storage::now_datetime();
    let players = db::table("players").filter(db::col("pid").eq(pid));
    if kind == "skin" {
        players
            .update(db::values! { tid_skin: tid, last_modified: now })
            .await?;
    } else {
        players
            .update(db::values! { tid_cape: tid, last_modified: now })
            .await?;
    }

    let mut params = Map::new();
    params.insert("player".into(), json!(player.name));

    Ok(success(
        &locale_code,
        "admin.players.textures.success",
        &params,
    ))
}

async fn destroy(player: &Player, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let pid = player.pid;
    db::table("players")
        .filter(db::col("pid").eq(pid))
        .delete()
        .await?;

    Ok(api::success(
        i18n::translate(&locale_code, "admin.players.delete.success", None),
        None,
    ))
}

/// `GET /admin/players/list` 之外的四个写动作（session 入口）。
macro_rules! player_web {
    ($($name:ident => $action:ident, $doc:literal;)*) => {
        $(
            #[doc = $doc]
            pub async fn $name(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
                match target(&request, parse_id(&id), None).await? {
                    Ok((_admin, player)) => $action(&player, &request).await,
                    Err(response) => Ok(response),
                }
            }
        )*
    };
}

/// 同一批动作的 Bearer 入口。
macro_rules! player_api {
    ($($name:ident => $action:ident, $doc:literal;)*) => {
        $(
            #[doc = $doc]
            pub async fn $name(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
                match target(&request, parse_id(&id), Some(&SCOPES_PLAYERS_WRITE)).await? {
                    Ok((_admin, player)) => $action(&player, &request).await,
                    Err(response) => Ok(response),
                }
            }
        )*
    };
}

player_web! {
    name_web => rename, "`PUT /admin/players/{player}/name`。";
    owner_web => transfer, "`PUT /admin/players/{player}/owner`。";
    texture_web => set_texture, "`PUT /admin/players/{player}/textures`。";
    delete_web => destroy, "`DELETE /admin/players/{player}`。";
}

player_api! {
    name_api => rename, "`PUT /api/admin/players/{player}/name`。";
    owner_api => transfer, "`PUT /api/admin/players/{player}/owner`。";
    texture_api => set_texture, "`PUT /api/admin/players/{player}/textures`。";
    delete_api => destroy, "`DELETE /api/admin/players/{player}`。";
}

// ---------------------------------------------------------------------------
// 衣柜管理
// ---------------------------------------------------------------------------

/// 衣柜条目（PHP `$user->closet`：材质字段 + `pivot.item_name`）。
async fn closet_json(uid: i64) -> laravel::Result<Vec<Value>> {
    let items = ClosetItem::list_of(uid).await?;
    let mut data = Vec::with_capacity(items.len());

    for item in items {
        let texture = Texture::find_by_id(item.texture_tid).await?;
        data.push(match texture {
            Some(texture) => {
                let mut body = texture.to_json();
                if let Some(object) = body.as_object_mut() {
                    object.insert(
                        "pivot".to_string(),
                        json!({
                            "user_uid": uid,
                            "texture_tid": texture.tid,
                            "item_name": item.item_name,
                        }),
                    );
                }
                body
            }
            // 材质已被删除：保留条目本身，字段留空。
            None => json!({
                "tid": item.texture_tid,
                "item_name": item.item_name,
                "pivot": {
                    "user_uid": uid,
                    "texture_tid": item.texture_tid,
                    "item_name": item.item_name,
                },
            }),
        });
    }

    Ok(data)
}

/// 取目标用户（衣柜接口的 `{user}` 参数）。
async fn closet_user(
    request: &Request,
    id: Option<i64>,
    scopes: Option<&[&str]>,
) -> laravel::Result<Result<(User, User), Response>> {
    let admin = match scopes {
        Some(scopes) => api_admin(request, scopes).await?,
        None => require_admin(request).await?,
    };
    let admin = match admin {
        Ok(admin) => admin,
        Err(response) => return Ok(Err(response)),
    };

    let Some(id) = id else {
        return Ok(Err(not_found()));
    };
    match User::find_by_id(id).await? {
        Some(user) => Ok(Ok((admin, user))),
        None => Ok(Err(not_found())),
    }
}

async fn closet_list(target: &User) -> laravel::Result<Response> {
    Ok(Json(json!(closet_json(target.uid).await?)).into_response())
}

async fn closet_add(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let tid = int_of(&body, "tid").unwrap_or_default();

    let Some(texture) = Texture::find_by_id(tid).await? else {
        return Ok(api::failure(
            i18n::translate(&locale_code, "user.closet.add.not-found", None),
            1,
        ));
    };
    if ClosetItem::contains(target.uid, tid).await? {
        return Ok(api::failure(
            i18n::translate(&locale_code, "user.closet.add.repeated", None),
            1,
        ));
    }

    let uid = target.uid;
    let item_name = texture.name.clone();
    db::table("user_closet")
        .insert(db::values! {
            user_uid: uid,
            texture_tid: tid,
            item_name: item_name.as_str(),
        })
        .await?;

    let mut params = Map::new();
    params.insert("name".into(), json!(texture.name));

    Ok(api::success(
        i18n::translate(&locale_code, "user.closet.add.success", Some(&params)),
        Some(json!({ "tid": tid })),
    ))
}

async fn closet_remove(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let tid = int_of(&body, "tid").unwrap_or_default();

    if !ClosetItem::contains(target.uid, tid).await? {
        return Ok(api::failure(
            i18n::translate(&locale_code, "user.closet.remove.non-existent", None),
            1,
        ));
    }

    let uid = target.uid;
    db::table("user_closet")
        .filter(db::col("user_uid").eq(uid) & db::col("texture_tid").eq(tid))
        .delete()
        .await?;

    Ok(api::success(
        i18n::translate(&locale_code, "user.closet.remove.success", None),
        Some(json!({ "tid": tid })),
    ))
}

/// `GET /admin/closet/{user}`。
pub async fn closet_web(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match closet_user(&request, parse_id(&id), None).await? {
        Ok((_admin, target)) => closet_list(&target).await,
        Err(response) => Ok(response),
    }
}

/// `POST /admin/closet/{user}`。
pub async fn closet_add_web(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match closet_user(&request, parse_id(&id), None).await? {
        Ok((_admin, target)) => closet_add(&target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `DELETE /admin/closet/{user}`。
pub async fn closet_remove_web(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match closet_user(&request, parse_id(&id), None).await? {
        Ok((_admin, target)) => closet_remove(&target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `GET /api/admin/closet/{user}`。
pub async fn closet_api(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match closet_user(&request, parse_id(&id), Some(&SCOPES_CLOSET_READ)).await? {
        Ok((_admin, target)) => closet_list(&target).await,
        Err(response) => Ok(response),
    }
}

/// `POST /api/admin/closet/{user}`。
pub async fn closet_add_api(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match closet_user(&request, parse_id(&id), Some(&SCOPES_CLOSET_WRITE)).await? {
        Ok((_admin, target)) => closet_add(&target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `DELETE /api/admin/closet/{user}`。
pub async fn closet_remove_api(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match closet_user(&request, parse_id(&id), Some(&SCOPES_CLOSET_WRITE)).await? {
        Ok((_admin, target)) => closet_remove(&target, &request).await,
        Err(response) => Ok(response),
    }
}

// ---------------------------------------------------------------------------
// 输入结构体与框架校验规则
// ---------------------------------------------------------------------------

/// 管理端改名请求体（`POST /admin/players/{player}/rename`）。
#[laravel::input]
pub struct AdminRenamePlayerInput {
    #[serde(default)]
    pub player_name: Option<String>,
}

impl ValidatesRequest for AdminRenamePlayerInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(
        &self,
        request: &Request,
        _rules: laravel::validation::Rules,
    ) -> laravel::Result<laravel::validation::Rules> {
        crate::http::handlers::player::player_name_rules(request, "player_name").await
    }
}

/// 管理端转移角色请求体（`POST /admin/players/{player}/transfer`）。
#[laravel::input]
pub struct AdminTransferPlayerInput {
    #[serde(default)]
    pub uid: Option<i64>,
}

impl ValidatesRequest for AdminTransferPlayerInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(
        &self,
        request: &Request,
        _rules: laravel::validation::Rules,
    ) -> laravel::Result<laravel::validation::Rules> {
        let vr = validation::Vr::for_request(request);
        Ok(validation::rules().field("uid", [vr.required("uid")]))
    }
}

/// 管理端设置材质请求体（`POST /admin/players/{player}/setTexture`）。
#[laravel::input]
pub struct AdminSetTextureInput {
    #[serde(default)]
    pub tid: Option<i64>,
    #[serde(default, rename = "type")]
    pub texture_type: Option<String>,
}

impl ValidatesRequest for AdminSetTextureInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(
        &self,
        request: &Request,
        _rules: laravel::validation::Rules,
    ) -> laravel::Result<laravel::validation::Rules> {
        let vr = validation::Vr::for_request(request);
        Ok(validation::rules()
            .field("tid", [vr.required("tid")])
            .field("type", [vr.in_list("type", &["skin", "cape"])]))
    }
}
