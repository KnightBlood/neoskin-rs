//! 衣柜：`/api/closet` 系列（PHP `ClosetController`）。
//!
//! `user_closet` 无自增主键，全部按 `(user_uid, texture_tid)` 组合定位。
//! 列表在 PHP 里是「先把整柜读进内存再按分类/关键字过滤 + 分页」，
//! 这里保持同一语义，避免分页结果与 PHP 不一致。

use laravel::prelude::*;
use serde_json::{Value, json};

use crate::models::closet::ClosetItem;
use crate::models::texture::Texture;
use crate::support::{api, locale, oauth, validation};

/// 读取裸查询串参数（框架没有直接暴露 `$_GET`）。
fn query_param(request: &Request, key: &str) -> Option<String> {
    let query = request.uri().query()?;

    for pair in query.split('&') {
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (pair, None),
        };
        if name == key {
            return Some(value.map(percent_decode).unwrap_or_default());
        }
    }

    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

fn positive(value: Option<String>, fallback: i64) -> i64 {
    value
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

/// 衣柜条目 → JSON（PHP `Texture` 序列化 + `pivot`）。
fn item_json(texture: &Texture, uid: i64, item_name: Option<&str>) -> Value {
    let mut body = texture.to_json();
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "pivot".to_string(),
            json!({
                "user_uid": uid,
                "texture_tid": texture.tid,
                "item_name": item_name,
            }),
        );
    }

    body
}

/// `GET /api/closet`：分页列表（`?category=skin|cape&q=&page=&perPage=`）。
///
/// PHP `scope:Closet.Read,Closet.ReadWrite`：session 登录全通过，
/// Bearer token 至少命中一个。
pub async fn list(request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Closet.Read", "Closet.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    let uid = actor.uid();

    let category = query_param(&request, "category").unwrap_or_else(|| "skin".to_string());
    let search = query_param(&request, "q").unwrap_or_default();
    let page = positive(query_param(&request, "page"), 1);
    let per_page = positive(query_param(&request, "perPage"), 6);

    let items = ClosetItem::list_of(uid).await?;
    let tids: Vec<i64> = items.iter().map(|item| item.texture_tid).collect();
    let textures = Texture::find_many(&tids).await?;

    let mut by_tid: std::collections::HashMap<i64, Texture> =
        textures.into_iter().map(|texture| (texture.tid, texture)).collect();

    let mut rows: Vec<(Texture, Option<String>)> = Vec::with_capacity(items.len());
    for item in items {
        if let Some(texture) = by_tid.remove(&item.texture_tid) {
            let in_category = if category == "cape" {
                texture.is_cape()
            } else {
                !texture.is_cape()
            };
            let matches = search.is_empty()
                || item
                    .item_name
                    .as_deref()
                    .is_some_and(|name| name.contains(&search));
            if in_category && matches {
                rows.push((texture, item.item_name));
            }
        }
    }
    rows.sort_by(|left, right| right.0.tid.cmp(&left.0.tid));

    let total = rows.len() as i64;
    let last_page = ((total + per_page - 1) / per_page).max(1);
    let page = page.clamp(1, last_page);
    let offset = ((page - 1) * per_page) as usize;
    let window: Vec<Value> = rows
        .iter()
        .skip(offset)
        .take(per_page as usize)
        .map(|(texture, name)| item_json(texture, uid, name.as_deref()))
        .collect();

    Ok(Json(api::paginate(&request, window, total, page, per_page)).into_response())
}

/// `GET /api/closet/ids`：衣柜内全部材质 tid。
pub async fn ids(request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Closet.Read", "Closet.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    Ok(Json(json!(ClosetItem::ids_of(actor.uid()).await?)).into_response())
}

/// `POST /api/closet`：把材质加入衣柜（`{"tid":1,"name":"..."}`）。
pub async fn add(request: Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    let actor = match oauth::authorize(&request, &["Closet.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let body: ClosetInput = request.parse()?;
    let tid = body.tid.unwrap_or_default();
    if tid <= 0 {
        return Ok(validation::one(
            "tid",
            validation::required(&locale_code, "tid"),
        ));
    }

    let Some(texture) = Texture::find_by_id(tid).await? else {
        return Ok(api::failure("材质不存在", 1));
    };
    // PHP：只能收藏自己的或公开的材质。
    let owned = texture.uploader == actor.uid();
    if !owned && texture.public == 0 {
        return Ok(api::failure("你没有权限收藏此材质", 1));
    }
    if ClosetItem::contains(actor.uid(), tid).await? {
        return Ok(api::failure("该材质已在衣柜中", 1));
    }

    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| texture.name.clone());

    let uid = actor.uid();
    laravel::db::query!(
        "INSERT INTO user_closet (user_uid, texture_tid, item_name) \
         VALUES ({uid}, {tid}, {name})"
    )
    .insert()
    .await?;

    Ok(api::success("", None))
}

/// `DELETE /api/closet/{tid}`：从衣柜移除。
pub async fn remove(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Closet.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let Ok(tid) = tid.parse::<i64>() else {
        return Ok(api::failure("材质不存在", 1));
    };

    let uid = actor.uid();
    laravel::db::query!(
        "DELETE FROM user_closet WHERE user_uid = {uid} AND texture_tid = {tid}"
    )
    .delete()
    .await?;

    Ok(api::success("", None))
}

/// `PUT /api/closet/{tid}`：重命名衣柜条目。
pub async fn rename(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["Closet.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let Ok(tid) = tid.parse::<i64>() else {
        return Ok(api::failure("材质不存在", 1));
    };

    let body: RenameInput = request.parse()?;
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Ok(api::failure("名称不能为空", 1));
    }

    let uid = actor.uid();
    laravel::db::query!(
        "UPDATE user_closet SET item_name = {name} \
         WHERE user_uid = {uid} AND texture_tid = {tid}"
    )
    .update()
    .await?;

    Ok(api::success("", None))
}

#[laravel::input]
pub struct ClosetInput {
    #[serde(default)]
    pub tid: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
}

#[laravel::input]
pub struct RenameInput {
    #[serde(default)]
    pub name: String,
}
