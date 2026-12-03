//! 皮肤库：`/skinlib/*` 与 `/texture/*`（PHP `SkinlibController`）。
//!
//! 响应形状沿用 Go 侧的约定：页面路由返回 SPA 壳，数据路由返回 JSON。
//! 分页直接用 Laravel `LengthAwarePaginator` 结构（`support::api::paginate`）。
//!
//! 与 PHP 对齐的关键点：
//!
//! - 列表按 `filter` 分四类：`skin`（steve+alex）、`steve`、`alex`、`cape`；
//!   匿名只看公开，登录用户还能看到自己的私有项，管理员看全部。
//! - 管理操作（改名/改类型/改隐私/删除）要求「本人或管理员」且邮箱已验证。
//! - 上传会重新编码 PNG（去掉附加块、统一压缩），hash 按重新编码后的字节算。
//! - 扣分公式：`size(KB) × 单价 + 衣柜费 - 上传奖励`，隐私切换按差值反算。

use laravel::db;
use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde_json::{Map, Value, json};

use crate::models::texture::Texture;
use crate::models::user::User;
use crate::support::{api, hash, i18n, locale, options, storage, validation};

/// 读取裸查询串参数（框架未暴露 `$_GET`）。
fn query_param(request: &Request, key: &str) -> Option<String> {
    let query = request.uri().query()?;
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == key {
            return Some(percent_decode(value));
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
                match std::str::from_utf8(&bytes[index + 1..index + 3])
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                {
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

/// 列表行：`textures` join `users` 取昵称。
#[derive(db::FromRow)]
struct LibraryRow {
    tid: i64,
    name: String,
    #[db(rename = "type")]
    texture_type: String,
    uploader: i64,
    public: i64,
    likes: i64,
    nickname: String,
}

/// 列表的过滤条件（三种角色、四类材质、可选关键字与上传者）。
struct Filter {
    kind: String,
    keyword: String,
    pattern: String,
    uploader: i64,
    /// 0 = 匿名；否则为登录用户 uid。
    viewer: i64,
    admin: bool,
}

impl Filter {
    async fn from_request(request: &Request) -> laravel::Result<Self> {
        let viewer_user = crate::support::auth::current_user(request).await?;
        let kind = query_param(request, "filter").unwrap_or_else(|| "skin".to_string());
        let kind = match kind.as_str() {
            "steve" | "alex" | "cape" => kind,
            _ => "skin".to_string(),
        };
        let keyword = query_param(request, "keyword").unwrap_or_default();

        Ok(Self {
            pattern: format!("%{keyword}%"),
            keyword,
            kind,
            uploader: positive(query_param(request, "uploader"), 0),
            viewer: viewer_user.as_ref().map_or(0, |user| user.uid),
            admin: viewer_user.is_some_and(|user| user.is_admin()),
        })
    }
}

/// `GET /skinlib/list`：皮肤库分页列表。
pub async fn list(request: Request) -> laravel::Result<Response> {
    let filter = Filter::from_request(&request).await?;
    let page = positive(query_param(&request, "page"), 1);
    let per_page = 20;

    let total = db::query!(
        "SELECT COUNT(*) FROM textures t \
         WHERE ({filter.kind} = 'skin' AND t.type IN ('steve', 'alex') \
                OR {filter.kind} <> 'skin' AND t.type = {filter.kind}) \
           AND ({filter.keyword} = '' OR t.name LIKE {filter.pattern}) \
           AND ({filter.uploader} = 0 OR t.uploader = {filter.uploader}) \
           AND ({filter.admin} = 1 OR t.public = 1 \
                OR ({filter.viewer} > 0 AND t.uploader = {filter.viewer}))"
    )
    .scalar::<i64>()
    .await?
    .unwrap_or(0);

    let last_page = ((total + per_page - 1) / per_page).max(1);
    let page = page.clamp(1, last_page);
    let offset = (page - 1) * per_page;

    // 排序列不能参数化：按 `sort` 分支成两条字面量 SQL。
    let rows: Vec<LibraryRow> = match query_param(&request, "sort").as_deref() {
        Some("likes") => {
            db::query!(
                "SELECT t.tid, t.name, t.type, t.uploader, t.public, t.likes, u.nickname \
                 FROM textures t JOIN users u ON u.uid = t.uploader \
                 WHERE ({filter.kind} = 'skin' AND t.type IN ('steve', 'alex') \
                        OR {filter.kind} <> 'skin' AND t.type = {filter.kind}) \
                   AND ({filter.keyword} = '' OR t.name LIKE {filter.pattern}) \
                   AND ({filter.uploader} = 0 OR t.uploader = {filter.uploader}) \
                   AND ({filter.admin} = 1 OR t.public = 1 \
                        OR ({filter.viewer} > 0 AND t.uploader = {filter.viewer})) \
                 ORDER BY t.likes DESC, t.tid DESC LIMIT {per_page} OFFSET {offset}"
            )
            .select_as()
            .await?
        }
        _ => {
            db::query!(
                "SELECT t.tid, t.name, t.type, t.uploader, t.public, t.likes, u.nickname \
                 FROM textures t JOIN users u ON u.uid = t.uploader \
                 WHERE ({filter.kind} = 'skin' AND t.type IN ('steve', 'alex') \
                        OR {filter.kind} <> 'skin' AND t.type = {filter.kind}) \
                   AND ({filter.keyword} = '' OR t.name LIKE {filter.pattern}) \
                   AND ({filter.uploader} = 0 OR t.uploader = {filter.uploader}) \
                   AND ({filter.admin} = 1 OR t.public = 1 \
                        OR ({filter.viewer} > 0 AND t.uploader = {filter.viewer})) \
                 ORDER BY t.upload_at DESC, t.tid DESC LIMIT {per_page} OFFSET {offset}"
            )
            .select_as()
            .await?
        }
    };

    let data: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "tid": row.tid,
                "name": row.name,
                "type": row.texture_type,
                "uploader": row.uploader,
                "public": row.public != 0,
                "likes": row.likes,
                "nickname": row.nickname,
            })
        })
        .collect();

    Ok(Json(api::paginate(&request, data, total, page, per_page)).into_response())
}

/// 取纹理并校验可见性（PHP 的 `show`/`info` 中间件）。
///
/// 私有纹理：按 `status_code_for_private` 返回 404 或 403。
async fn visible_texture(request: &Request, tid: i64) -> laravel::Result<Result<Texture, Response>> {
    let Some(texture) = Texture::find_by_id(tid).await? else {
        return Ok(Err(not_found(request).await?));
    };

    if texture.public == 0 {
        let viewer = crate::support::auth::current_user(request).await?;
        let allowed = viewer
            .as_ref()
            .is_some_and(|user| user.uid == texture.uploader || user.is_admin());

        if !allowed {
            let code = options::int_or("status_code_for_private", 404).await?;
            let locale_code = locale::resolve(request, request.session().ok());
            let key = if code == 404 {
                "skinlib.show.deleted"
            } else {
                "skinlib.show.private"
            };
            return Ok(Err(
                Json(json!({ "message": i18n::translate(&locale_code, key, None) }))
                    .into_response()
                    .with_status(if code == 404 { 404 } else { 403 }),
            ));
        }
    }

    Ok(Ok(texture))
}

async fn not_found(request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    Ok(
        Json(json!({ "message": i18n::translate(&locale_code, "skinlib.show.deleted", None) }))
            .into_response()
            .with_status(404),
    )
}

/// `GET /skinlib/info/{texture}`、`GET /texture/{texture}`：材质详情。
pub async fn info(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let Ok(tid) = tid.parse::<i64>() else {
        return not_found(&request).await;
    };

    match visible_texture(&request, tid).await? {
        Ok(texture) => Ok(Json(texture.to_json()).into_response()),
        Err(response) => Ok(response),
    }
}

/// 管理类操作的前置：登录 + 邮箱已验证 + 本人或管理员。
async fn manageable(
    request: &Request,
    tid: i64,
) -> laravel::Result<Result<(User, Texture), Response>> {
    let Some(user) = crate::support::auth::current_user(request).await? else {
        return Ok(Err(api::unauthenticated()));
    };

    let locale_code = locale::resolve(request, request.session().ok());
    if let Some(denied) = api::require_verified(&user, &locale_code).await? {
        return Ok(Err(denied));
    }

    let Some(texture) = Texture::find_by_id(tid).await? else {
        return Ok(Err(not_found(request).await?));
    };

    if texture.uploader != user.uid && !user.is_admin() {
        return Ok(Err(
            Json(json!({
                "code": 1,
                "message": i18n::translate(&locale_code, "skinlib.no-permission", None),
            }))
            .into_response()
            .with_status(403),
        ));
    }

    Ok(Ok((user, texture)))
}

/// `DELETE /texture/{texture}`：删除材质；同 hash 无其他引用时一并删文件。
pub async fn delete(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let Ok(tid) = tid.parse::<i64>() else {
        return not_found(&request).await;
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let (_, texture) = match manageable(&request, tid).await? {
        Ok(pair) => pair,
        Err(response) => return Ok(response),
    };

    let remaining = db::query!("SELECT COUNT(*) FROM textures WHERE hash = {texture.hash}")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    if remaining <= 1 {
        let _ = storage::delete(&texture.hash);
    }

    laravel::db::query!("DELETE FROM textures WHERE tid = {tid}")
        .delete()
        .await?;

    Ok(api::success(
        i18n::translate(&locale_code, "skinlib.delete.success", None),
        None,
    ))
}

/// `PUT /texture/{texture}/privacy`：公开 ↔ 私有，并按差值调整积分。
pub async fn privacy(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let Ok(tid) = tid.parse::<i64>() else {
        return not_found(&request).await;
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let (_, texture) = match manageable(&request, tid).await? {
        Ok(pair) => pair,
        Err(response) => return Ok(response),
    };

    let Some(uploader) = User::find_by_id(texture.uploader).await? else {
        return Ok(api::failure("上传者不存在", 1));
    };

    let public_price = options::int_or("score_per_storage", 0).await?;
    let private_price = options::int_or("private_score_per_storage", 10).await?;

    // 私有 → 公开退分；公开 → 私有补分。`diff` 始终相对「当前状态」。
    let mut diff = texture.size * (private_price - public_price);
    if texture.public != 0 {
        diff = -diff;
        if options::bool_or("take_back_scores_after_deletion", true).await? {
            diff -= options::int_or("score_award_per_texture", 0).await?;
        }
    }
    if uploader.score + diff < 0 {
        return Ok(api::failure(
            i18n::translate(&locale_code, "skinlib.upload.lack-score", None),
            1,
        ));
    }

    // 由私转公开前，若同 hash 已有公开版本，则拒绝（避免重复扣分/重复展示）。
    if texture.public == 0
        && let Some(existing) = Texture::find_by_hash(&texture.hash).await?
        && existing.public != 0
    {
        return Ok(Json(json!({
            "code": 2,
            "message": i18n::translate(&locale_code, "skinlib.upload.repeated", None),
            "data": { "tid": existing.tid },
        }))
        .into_response());
    }

    let uid = uploader.uid;
    let score = uploader.score + diff;
    laravel::db::query!("UPDATE users SET score = {score} WHERE uid = {uid}")
        .update()
        .await?;
    let new_public = if texture.public != 0 { 0 } else { 1 };
    laravel::db::query!("UPDATE textures SET public = {new_public} WHERE tid = {tid}")
        .update()
        .await?;

    let label = if new_public != 0 {
        i18n::translate(&locale_code, "general.public", None)
    } else {
        i18n::translate(&locale_code, "general.private", None)
    };
    let mut params = Map::new();
    params.insert("privacy".into(), json!(label));

    Ok(api::success(
        i18n::translate(&locale_code, "skinlib.privacy.success", Some(&params)),
        None,
    ))
}

/// `PUT /texture/{texture}/name`：改名。
pub async fn rename(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let Ok(tid) = tid.parse::<i64>() else {
        return not_found(&request).await;
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let (_, _) = match manageable(&request, tid).await? {
        Ok(pair) => pair,
        Err(response) => return Ok(response),
    };

    let body: RenameInput = request.parse()?;
    let name = body.name.trim().to_string();
    if let Some(message) = texture_name(&locale_code, &name).await? {
        return Ok(validation::one("name", message));
    }

    laravel::db::query!("UPDATE textures SET name = {name} WHERE tid = {tid}")
        .update()
        .await?;

    let mut params = Map::new();
    params.insert("name".into(), json!(name));
    Ok(api::success(
        i18n::translate(&locale_code, "skinlib.rename.success", Some(&params)),
        None,
    ))
}

/// `PUT /texture/{texture}/type`：改模型（steve / alex / cape）。
pub async fn set_type(Params(tid): Params<String>, request: Request) -> laravel::Result<Response> {
    let Ok(tid) = tid.parse::<i64>() else {
        return not_found(&request).await;
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let (_, _) = match manageable(&request, tid).await? {
        Ok(pair) => pair,
        Err(response) => return Ok(response),
    };

    let body: TypeInput = request.parse()?;
    let texture_type = body.texture_type.trim().to_string();
    if !matches!(texture_type.as_str(), "steve" | "alex" | "cape") {
        return Ok(validation::one(
            "type",
            validation::message(&locale_code, "in", "type", &[]),
        ));
    }

    laravel::db::query!("UPDATE textures SET type = {texture_type} WHERE tid = {tid}")
        .update()
        .await?;

    let mut params = Map::new();
    params.insert("model".into(), json!(texture_type));
    Ok(api::success(
        i18n::translate(&locale_code, "skinlib.model.success", Some(&params)),
        None,
    ))
}

/// `POST /texture`、`POST /skinlib`：上传（multipart：`file` / `name` / `type` / `public`）。
pub async fn upload(form: ValidRequest<UploadInput>) -> laravel::Result<Response> {
    let (body, request) = form.into_parts();
    let Some(user) = crate::support::auth::current_user(&request).await? else {
        return Ok(api::unauthenticated());
    };
    let locale_code = locale::resolve(&request, request.session().ok());
    if let Some(denied) = api::require_verified(&user, &locale_code).await? {
        return Ok(denied);
    }

    let name = body.name.unwrap_or_default().trim().to_string();
    let texture_type = body.texture_type.unwrap_or_default();
    let mut errors = Map::new();

    if let Some(message) = texture_name(&locale_code, &name).await? {
        errors.insert("name".into(), json!([message]));
    }
    if !matches!(texture_type.as_str(), "steve" | "alex" | "cape") {
        errors.insert(
            "type".into(),
            json!([validation::message(&locale_code, "in", "type", &[])]),
        );
    }
    let Some(file) = body.file else {
        errors.insert(
            "file".into(),
            json!([validation::required(&locale_code, "file")]),
        );
        return Ok(validation::failed(errors));
    };
    if !errors.is_empty() {
        return Ok(validation::failed(errors));
    }

    let bytes = file.bytes().await?;
    let max_size = options::int_or("max_upload_file_size", 1024).await? * 1024;
    if max_size > 0 && bytes.len() as i64 > max_size {
        return Ok(api::failure(
            validation::message(
                &locale_code,
                "max.file",
                "file",
                &[("max", &(max_size / 1024).to_string())],
            ),
            1,
        ));
    }

    // 只接受真正的 PNG；解码失败按「文件类型不对」处理（与 PHP `mimes:png` 一致）。
    let image = match image::load_from_memory_with_format(&bytes, image::ImageFormat::Png) {
        Ok(image) => image,
        Err(_) => {
            return Ok(validation::one(
                "file",
                validation::message(&locale_code, "mimes", "file", &[("values", "png")]),
            ));
        }
    };

    let (width, height) = (image.width() as i64, image.height() as i64);
    let max_width = options::int_or("max_texture_width", 8192).await?;
    if width > max_width {
        let mut params = Map::new();
        params.insert("width".into(), json!(width));
        params.insert("maxWidth".into(), json!(max_width));
        return Ok(api::failure(
            i18n::translate(&locale_code, "skinlib.upload.too-wide", Some(&params)),
            1,
        ));
    }

    let type_label = if texture_type == "cape" {
        i18n::translate(&locale_code, "general.cape", None)
    } else {
        i18n::translate(&locale_code, "general.skin", None)
    };
    let invalid_size = |width: i64, height: i64| {
        let mut params = Map::new();
        params.insert("type".into(), json!(type_label.clone()));
        params.insert("width".into(), json!(width));
        params.insert("height".into(), json!(height));
        api::failure(
            i18n::translate(&locale_code, "skinlib.upload.invalid-size", Some(&params)),
            1,
        )
    };

    if width % 64 != 0 || height % 32 != 0 {
        return Ok(invalid_size(width, height));
    }
    let ratio_is_2 = width == height * 2;
    let ratio_is_1 = width == height;
    if texture_type == "cape" {
        if !ratio_is_2 {
            return Ok(invalid_size(width, height));
        }
    } else if (!ratio_is_2 && !ratio_is_1) || (texture_type == "alex" && ratio_is_2) {
        return Ok(invalid_size(width, height));
    }

    // 重新编码：剥离附加块，hash 基于清洗后的字节（与 PHP/Go 一致）。
    let sanitized = crate::support::skin::encode_png(&image.to_rgba8())
        .map_err(|error| laravel::Error::msg(error))?;
    let digest = hash::sha256_hex(&sanitized);

    if let Some(existing) = duplicate_of(&digest, user.uid).await? {
        return Ok(Json(json!({
            "code": 2,
            "message": i18n::translate(&locale_code, "skinlib.upload.repeated", None),
            "data": { "tid": existing },
        }))
        .into_response());
    }

    let is_public = parse_public(body.public.as_ref());
    let public_flag = i64::from(is_public);
    let file_size = (sanitized.len() as i64 + 1023) / 1024;
    let unit = if is_public {
        options::int_or("score_per_storage", 0).await?
    } else {
        options::int_or("private_score_per_storage", 10).await?
    };
    let cost = file_size * unit
        + options::int_or("score_per_closet_item", 0).await?
        - options::int_or("score_award_per_texture", 0).await?;

    if user.score < cost {
        return Ok(api::failure(
            i18n::translate(&locale_code, "skinlib.upload.lack-score", None),
            1,
        ));
    }

    let uploader = user.uid;
    let upload_at = crate::support::storage::now_datetime();
    let tid = laravel::db::query!(
        "INSERT INTO textures (name, type, hash, size, uploader, public, upload_at, likes) \
         VALUES ({name}, {texture_type}, {digest}, {file_size}, {uploader}, {public_flag}, \
                 {upload_at}, 1)"
    )
    .insert()
    .await?;

    // `insert_returning_id` 需要 SQL 自带 `RETURNING`（MySQL 不支持），
    // 这里用「同 hash + 同上传者」回查，跨三种库一致。
    let tid = db::query!(
        "SELECT tid FROM textures WHERE hash = {digest} AND uploader = {uploader} \
         ORDER BY tid DESC LIMIT 1"
    )
    .scalar::<i64>()
    .await?
    .ok_or_else(|| laravel::Error::msg("textures 插入后查不到自增 ID"))?;

    if !storage::exists(&digest) {
        storage::write(&digest, &sanitized)?;
    }

    let score = user.score - cost;
    laravel::db::query!("UPDATE users SET score = {score} WHERE uid = {uploader}")
        .update()
        .await?;
    laravel::db::query!(
        "INSERT INTO user_closet (user_uid, texture_tid, item_name) VALUES ({uploader}, {tid}, {name})"
    )
    .insert()
    .await?;

    let mut params = Map::new();
    params.insert("name".into(), json!(name));
    Ok(api::success(
        i18n::translate(&locale_code, "skinlib.upload.success", Some(&params)),
        Some(json!({ "tid": tid })),
    ))
}

#[derive(db::FromRow)]
struct TidRow {
    tid: i64,
}

/// 材质名校验：必填；配置了 `texture_name_regexp` 时必须匹配（PHP 同名选项）。
async fn texture_name(locale_code: &str, name: &str) -> laravel::Result<Option<String>> {
    if name.is_empty() {
        return Ok(Some(validation::required(locale_code, "name")));
    }

    let pattern = options::value("texture_name_regexp").await?;
    if !pattern.trim().is_empty()
        && !crate::support::player_name::php_pattern_matches(&pattern, name)
    {
        let mut params = Map::new();
        params.insert("regexp".into(), json!(pattern));
        return Ok(Some(i18n::translate(
            locale_code,
            "skinlib.upload.name-rule-regexp",
            Some(&params),
        )));
    }

    Ok(None)
}

/// 同 hash 且（公开 或 自己的）已有记录 → 视为重复上传。
async fn duplicate_of(digest: &str, uid: i64) -> laravel::Result<Option<i64>> {
    let row = db::query!(
        "SELECT tid FROM textures WHERE hash = {digest} AND (public = 1 OR uploader = {uid}) \
         ORDER BY tid LIMIT 1"
    )
    .select_one_as::<TidRow>()
    .await?;

    Ok(row.map(|row| row.tid))
}

fn parse_public(value: Option<&Value>) -> bool {
    let truthy = match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_i64().is_some_and(|value| value != 0),
        Some(Value::String(text)) => matches!(text.as_str(), "1" | "true" | "on"),
        _ => false,
    };

    truthy
}

#[laravel::input]
#[validate(anyone)]
pub struct UploadInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub file: Option<UploadedFile>,
    #[serde(default, rename = "type")]
    pub texture_type: Option<String>,
    #[serde(default)]
    pub public: Option<Value>,
}

#[laravel::input]
pub struct RenameInput {
    #[serde(default)]
    pub name: String,
}

#[laravel::input]
pub struct TypeInput {
    #[serde(default, rename = "type")]
    pub texture_type: String,
}
