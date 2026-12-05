//! 衣柜：`/api/closet` 系列（PHP `ClosetController`）。
//!
//! `user_closet` 无自增主键，全部按 `(user_uid, texture_tid)` 组合定位。
//! 列表在 PHP 里是「先把整柜读进内存再按分类/关键字过滤 + 分页」，
//! 这里保持同一语义，避免分页结果与 PHP 不一致。

use laravel::prelude::*;
use laravel::validation::{
    Field, InputValue, Rule, RuleError, Rules, ValidatesRequest, ValidationRule,
};
use serde_json::{Value, json};

use crate::models::closet::ClosetItem;
use crate::models::texture::Texture;
use crate::support::{api, locale, oauth, query, validation};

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

    let category = query::param(&request, "category").unwrap_or_else(|| "skin".to_string());
    let search = query::param(&request, "q").unwrap_or_default();
    let page = query::positive(query::param(&request, "page"), 1);
    let per_page = query::positive(query::param(&request, "perPage"), 6);

    let items = ClosetItem::list_of(uid).await?;
    let tids: Vec<i64> = items.iter().map(|item| item.texture_tid).collect();
    let textures = Texture::find_many(&tids).await?;

    let mut by_tid: std::collections::HashMap<i64, Texture> = textures
        .into_iter()
        .map(|texture| (texture.tid, texture))
        .collect();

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
    rows.sort_by_key(|row| std::cmp::Reverse(row.0.tid));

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
    let actor = match oauth::authorize(&request, &["Closet.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let body: ClosetInput = request.validate().await?;
    let tid = body.tid.unwrap_or_default();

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
    laravel::db::table("user_closet")
        .insert(laravel::db::values! {
            user_uid: uid,
            texture_tid: tid,
            item_name: name,
        })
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
    laravel::db::table("user_closet")
        .filter(laravel::db::col("user_uid").eq(uid) & laravel::db::col("texture_tid").eq(tid))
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
    laravel::db::table("user_closet")
        .filter(laravel::db::col("user_uid").eq(uid) & laravel::db::col("texture_tid").eq(tid))
        .update(laravel::db::values! { item_name: name })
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

/// 衣柜收藏规则：tid 必须为正。
struct TidRule {
    locale: String,
}

impl ValidationRule for TidRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let tid = match field.value {
            Some(InputValue::Number(number)) => number.as_i64(),
            _ => None,
        };
        if tid.is_some_and(|tid| tid > 0) {
            Ok(())
        } else {
            Err(RuleError::invalid(validation::required(
                &self.locale,
                "tid",
            )))
        }
    }
}

impl ValidatesRequest for ClosetInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "tid",
            [Rule::custom(TidRule {
                locale: locale::resolve(request, request.session().ok()),
            })],
        ))
    }
}

#[laravel::input]
pub struct RenameInput {
    #[serde(default)]
    pub name: String,
}
