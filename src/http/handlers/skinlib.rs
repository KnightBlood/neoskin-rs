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
use laravel::validation::{Rules, ValidRequest, ValidatesRequest};
use serde_json::{Map, Value, json};

use crate::models::texture::Texture;
use crate::models::user::User;
use crate::support::{api, hash, i18n, locale, options, query, storage, validation};

/// 按当前请求构建 `Vr` 规则工厂。
fn vr(request: &Request) -> validation::Vr {
    validation::Vr::for_request(request)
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
        let kind = query::param(request, "filter").unwrap_or_else(|| "skin".to_string());
        let kind = match kind.as_str() {
            "steve" | "alex" | "cape" => kind,
            _ => "skin".to_string(),
        };
        let keyword = query::param(request, "keyword").unwrap_or_default();

        Ok(Self {
            pattern: format!("%{keyword}%"),
            keyword,
            kind,
            uploader: query::positive(query::param(request, "uploader"), 0),
            viewer: viewer_user.as_ref().map_or(0, |user| user.uid),
            admin: viewer_user.is_some_and(|user| user.is_admin()),
        })
    }
}

/// 列表与计数共用的过滤条件。
///
/// 条件走查询构造器而不是 SQL 字面量：`textures.public` 是 PostgreSQL 的保留字，
/// 裸写在字面量里会被当成 schema 名，只有构造器会给标识符加对应当方言的引号。
fn conditions(filter: &Filter) -> db::Condition {
    let mut conditions: Vec<db::Condition> = Vec::new();

    if filter.kind == "skin" {
        conditions.push(db::col("t.type").is_in(vec!["steve", "alex"]));
    } else {
        conditions.push(db::col("t.type").eq(filter.kind.clone()));
    }

    if !filter.keyword.is_empty() {
        conditions.push(db::col("t.name").like(filter.pattern.clone()));
    }

    if filter.uploader != 0 {
        conditions.push(db::col("t.uploader").eq(filter.uploader));
    }

    // 管理员看全部；其他人只看公开项，登录用户额外能看到自己的。
    if !filter.admin {
        let mut visible = vec![db::col("t.public").eq(1)];
        if filter.viewer > 0 {
            visible.push(db::col("t.uploader").eq(filter.viewer));
        }
        conditions.push(db::any(visible));
    }

    db::all(conditions)
}

/// `GET /skinlib/list`：皮肤库分页列表。
pub async fn list(request: Request) -> laravel::Result<Response> {
    let filter = Filter::from_request(&request).await?;
    let page = query::positive(query::param(&request, "page"), 1);
    let per_page = 20;

    let total = db::table("textures as t")
        .filter(conditions(&filter))
        .count()
        .await? as i64;

    let last_page = ((total + per_page - 1) / per_page).max(1);
    let page = page.clamp(1, last_page);
    let offset = (page - 1) * per_page;

    let mut rows_query = db::table("textures as t")
        .select([
            db::col("t.tid"),
            db::col("t.name"),
            db::col("t.type"),
            db::col("t.uploader"),
            db::col("t.public"),
            db::col("t.likes"),
            db::col("u.nickname"),
        ])
        .join("users as u", db::col("u.uid").eq(db::col("t.uploader")))
        .filter(conditions(&filter));

    // 排序列同样不能参数化：按 `sort` 选不同的列。
    rows_query = match query::param(&request, "sort").as_deref() {
        Some("likes") => rows_query
            .order_by(db::col("t.likes").desc())
            .order_by(db::col("t.tid").desc()),
        _ => rows_query
            .order_by(db::col("t.upload_at").desc())
            .order_by(db::col("t.tid").desc()),
    };

    let rows: Vec<LibraryRow> = rows_query
        .limit(per_page as u64)
        .offset(offset as u64)
        .get()
        .await?;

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
async fn visible_texture(
    request: &Request,
    tid: i64,
) -> laravel::Result<Result<Texture, Response>> {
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
            return Ok(Err(Json(
                json!({ "message": i18n::translate(&locale_code, key, None) }),
            )
            .into_response()
            .with_status(if code == 404 { 404 } else { 403 })));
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
        return Ok(Err(Json(json!({
            "code": 1,
            "message": i18n::translate(&locale_code, "skinlib.no-permission", None),
        }))
        .into_response()
        .with_status(403)));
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

    let remaining = db::table("textures")
        .filter(db::col("hash").eq(texture.hash.as_str()))
        .count()
        .await? as i64;
    if remaining <= 1 {
        let _ = storage::delete(&texture.hash).await;
    }

    db::table("textures")
        .filter(db::col("tid").eq(tid))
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
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { score: score })
        .await?;
    let new_public = if texture.public != 0 { 0 } else { 1 };
    // `public` 是 PostgreSQL 保留字，走构造器让标识符带上方言引号。
    db::table("textures")
        .filter(db::col("tid").eq(tid))
        .update(db::values! { "public": new_public })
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

    let body: RenameInput = request.validate().await?;
    let name = body.name.as_deref().unwrap_or_default().trim().to_string();

    db::table("textures")
        .filter(db::col("tid").eq(tid))
        .update(db::values! { name: name.as_str() })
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

    let body: TypeInput = request.validate().await?;
    let texture_type = body
        .texture_type
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();

    db::table("textures")
        .filter(db::col("tid").eq(tid))
        .update(db::values! { "type": texture_type.as_str() })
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
    let Some(file) = body.file else {
        return Ok(validation::one(
            "file",
            validation::required(&locale_code, "file"),
        ));
    };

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
    let cost = file_size * unit + options::int_or("score_per_closet_item", 0).await?
        - options::int_or("score_award_per_texture", 0).await?;

    if user.score < cost {
        return Ok(api::failure(
            i18n::translate(&locale_code, "skinlib.upload.lack-score", None),
            1,
        ));
    }

    let uploader = user.uid;
    let upload_at = crate::support::storage::now_datetime();
    // `type` 是 Rust 关键字、`public` 是 PostgreSQL 保留字，都用字面量键交给构造器加引号。
    let tid = db::table("textures")
        .insert_get_id(
            db::values! {
                "name": name.clone(),
                "type": texture_type.clone(),
                "hash": digest.clone(),
                "size": file_size,
                "uploader": uploader,
                "public": public_flag,
                "upload_at": upload_at,
                "likes": 1i64,
            },
            "tid",
        )
        .await
        .map_err(|error| laravel::Error::msg(format!("textures 插入失败：{error}")))?;

    if !storage::exists(&digest).await {
        storage::write(&digest, &sanitized).await?;
    }

    let score = user.score - cost;
    db::table("users")
        .filter(db::col("uid").eq(uploader))
        .update(db::values! { score: score })
        .await?;
    db::table("user_closet")
        .insert(db::values! {
            user_uid: uploader,
            texture_tid: tid,
            item_name: name.as_str(),
        })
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

/// [`Vr::func`] 闭包的公共形态。
type FuncCheck =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<String>, String>> + Send>>;

/// 材质名校验闭包（去空白后交给 [`texture_name`]）。
fn name_check(locale_code: String) -> impl Fn(String) -> FuncCheck + Send + Sync + 'static {
    move |value| {
        let locale_code = locale_code.clone();
        Box::pin(async move {
            let name = value.trim().to_string();
            match texture_name(&locale_code, &name).await {
                Ok(None) => Ok::<Option<String>, String>(None),
                Ok(Some(message)) => Ok(Some(message)),
                Err(error) => Err(error.to_string()),
            }
        })
    }
}

/// 模型类型校验闭包（`steve` / `alex` / `cape`）。
fn type_check(
    locale_code: String,
    trim: bool,
) -> impl Fn(String) -> FuncCheck + Send + Sync + 'static {
    move |value| {
        let locale_code = locale_code.clone();
        Box::pin(async move {
            let value = if trim {
                value.trim().to_string()
            } else {
                value
            };
            if matches!(value.as_str(), "steve" | "alex" | "cape") {
                Ok::<Option<String>, String>(None)
            } else {
                Ok(Some(validation::message(&locale_code, "in", "type", &[])))
            }
        })
    }
}

/// 同 hash 且（公开 或 自己的）已有记录 → 视为重复上传。
async fn duplicate_of(digest: &str, uid: i64) -> laravel::Result<Option<i64>> {
    let row: Option<TidRow> = db::table("textures")
        .select(["tid"])
        .filter(db::col("hash").eq(digest))
        .filter(db::any([
            db::col("public").eq(1),
            db::col("uploader").eq(uid),
        ]))
        .order_by(db::col("tid"))
        .first()
        .await?;

    Ok(row.map(|row| row.tid))
}

fn parse_public(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_i64().is_some_and(|value| value != 0),
        Some(Value::String(text)) => matches!(text.as_str(), "1" | "true" | "on"),
        _ => false,
    }
}

/// 上传输入（multipart：`file` / `name` / `type` / `public`）。
#[laravel::input]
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

impl ValidatesRequest for UploadInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules()
            .field("name", [vr(request).func(name_check(locale_code.clone()))])
            .field(
                "type",
                [vr(request).func(type_check(locale_code.clone(), false))],
            )
            .field("file", [vr(request).required("file")]))
    }
}

/// 改名输入（PHP `'name' => 'required'` + 可选 `texture_name_regexp`）。
#[laravel::input]
pub struct RenameInput {
    #[serde(default)]
    pub name: Option<String>,
}

impl ValidatesRequest for RenameInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules().field("name", [vr(request).func(name_check(locale_code))]))
    }
}

/// 改模型输入（`steve` / `alex` / `cape`）。
#[laravel::input]
pub struct TypeInput {
    #[serde(default, rename = "type")]
    pub texture_type: Option<String>,
}

impl ValidatesRequest for TypeInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules().field("type", [vr(request).func(type_check(locale_code, true))]))
    }
}
