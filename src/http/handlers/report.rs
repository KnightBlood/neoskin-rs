//! 举报：`/skinlib/report`、`/api/user/reports`、`/admin/reports/*`、`/api/admin/reports`。
//!
//! 语义取自 PHP `ReportController`：
//!
//! - 提交时按 `reporter_score_modification` 扣分（配置为负数才扣），同一用户重复举报
//!   同一材质直接拒绝（`code: 1`）；
//! - `reject` 只把分还给举报者：原状态必须是 pending 且该配置为正数；
//! - `delete` 删材质（同 hash 无其他引用时连文件一起删）；材质已被上传者删除时
//!   只返还积分、不给奖励；
//! - `ban` 要求操作者权限严格高于上传者；
//! - 结案时按 `reporter_reward_score` 奖励举报者。
//!
//! 管理端列表返回 `LengthAwarePaginator`，每行内嵌 `texture` / `texture_uploader` /
//! `informer`（对应 PHP 的 `with([...])`），与前端 `AdminReport` 契约一致。

use laravel::db;
use laravel::prelude::*;
use laravel::validation::{
    Field, InputValue, Rule, RuleError, Rules, ValidatesRequest, ValidationRule,
};
use serde_json::json;

use crate::models::report::{self, Report};
use crate::models::texture::Texture;
use crate::models::user::{PERMISSION_BANNED, User};
use crate::support::{api, i18n, locale, options, query, storage, validation};

/// 管理端每页条数（PHP `paginate(9)`）。
const ADMIN_PER_PAGE: i64 = 9;
/// 用户中心每页条数（PHP `paginate(10)`）。
const USER_PER_PAGE: i64 = 10;

/// 调整用户积分（`delta` 可为负）。
async fn add_score(uid: i64, delta: i64) -> laravel::Result<()> {
    if delta == 0 {
        return Ok(());
    }

    let current = db::table("users")
        .filter(db::col("uid").eq(uid))
        .value::<i64>("score")
        .await?
        .unwrap_or(0);
    let score = current + delta;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { score: score })
        .await?;

    Ok(())
}

/// `POST /skinlib/report`：提交举报（需登录且邮箱已验证）。
pub async fn submit(request: Request) -> laravel::Result<Response> {
    let Some(user) = crate::support::auth::current_user(&request).await? else {
        return Ok(api::unauthenticated());
    };
    let locale_code = locale::resolve(&request, request.session().ok());
    if let Some(denied) = api::require_verified(&user, &locale_code).await? {
        return Ok(denied);
    }

    let body: ReportInput = request.validate().await?;
    let tid = body.tid.unwrap_or_default();
    let reason = body
        .reason
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();

    let Some(texture) = Texture::find_by_id(tid).await? else {
        return Ok(validation::one(
            "tid",
            validation::message(&locale_code, "exists", "tid", &[]),
        ));
    };

    if Report::exists(user.uid, tid).await? {
        return Ok(api::failure(
            i18n::translate(&locale_code, "skinlib.report.duplicate", None),
            1,
        ));
    }

    let modification = options::int_or("reporter_score_modification", 0).await?;
    if modification < 0 && user.score < -modification {
        return Ok(api::failure(
            i18n::translate(&locale_code, "skinlib.upload.lack-score", None),
            1,
        ));
    }

    Report::create(
        tid,
        texture.uploader,
        user.uid,
        &reason,
        storage::now_datetime(),
    )
    .await?;
    add_score(user.uid, modification).await?;

    Ok(api::success(
        i18n::translate(&locale_code, "skinlib.report.success", None),
        None,
    ))
}

/// `GET /api/user/reports`：当前用户提交的举报（分页，新的在前）。
pub async fn track(request: Request) -> laravel::Result<Response> {
    let user = match api::require_user(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let page = query::page(&request, 1);
    let per_page = query::positive(query::param(&request, "per_page"), USER_PER_PAGE).min(100);
    let total = Report::count_of_reporter(user.uid).await?;
    let rows = Report::page_of_reporter(user.uid, per_page, (page - 1) * per_page).await?;

    let mut data = Vec::with_capacity(rows.len());
    for row in rows {
        // 材质可能已被删除，此时名字留空（与 Go 端一致）。
        let texture_name = Texture::find_by_id(row.tid).await?.map(|t| t.name);
        data.push(json!({
            "id": row.id,
            "tid": row.tid,
            "texture_name": texture_name,
            "reason": row.reason,
            "status": row.status,
            "report_at": storage::datetime_string(row.report_at),
        }));
    }

    Ok(Json(api::paginate(&request, data, total, page, per_page)).into_response())
}

/// 管理端分页主体，`review` 之外的两个入口共用。
async fn manage(request: &Request) -> laravel::Result<Response> {
    let page = query::page(request, 1);
    let (text, pattern) = query::keyword(request);
    let total = Report::count_managed(&text, &pattern).await?;
    let rows =
        Report::page_managed(&text, &pattern, ADMIN_PER_PAGE, (page - 1) * ADMIN_PER_PAGE).await?;
    let data = rows.iter().map(|row| row.to_json()).collect();

    Ok(Json(api::paginate(request, data, total, page, ADMIN_PER_PAGE)).into_response())
}

/// `/admin/reports/list`：后台页面按 session 取数。
pub async fn manage_web(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => manage(&request).await,
        Err(response) => Ok(response),
    }
}

/// `/api/admin/reports`：`scope:ReportsManagement.Read,ReportsManagement.ReadWrite`。
pub async fn manage_api(request: Request) -> laravel::Result<Response> {
    let scopes = ["ReportsManagement.Read", "ReportsManagement.ReadWrite"];
    match api_admin(&request, &scopes).await? {
        Ok(_) => manage(&request).await,
        Err(response) => Ok(response),
    }
}

/// 管理端前置：登录 + `permission == admin`（实现见 `support::api`）。
use crate::support::api::{api_admin, require_admin};

/// PHP `ReportController::returnScore()`：结案前把提交时扣的分还回去。
async fn return_score(current: &Report) -> laravel::Result<()> {
    let modification = options::int_or("reporter_score_modification", 0).await?;
    if current.status != report::PENDING || modification >= 0 {
        return Ok(());
    }

    add_score(current.reporter, -modification).await
}

/// PHP `ReportController::giveAward()`：结案时奖励举报者。
async fn give_award(current: &Report) -> laravel::Result<()> {
    if current.status != report::PENDING {
        return Ok(());
    }

    let reward = options::int_or("reporter_reward_score", 0).await?;
    add_score(current.reporter, reward).await
}

/// 审核主体：`action` 为 `delete` / `ban` / `reject`。
async fn review(admin: &User, id: i64, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let Some(current) = Report::find(id).await? else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };

    let body: ReviewInput = request.validate().await?;
    let action = body.action.unwrap_or_default();

    let success = i18n::translate(&locale_code, "general.op-success", None);

    if action == "reject" {
        let modification = options::int_or("reporter_score_modification", 0).await?;
        if modification > 0 && current.status == report::PENDING {
            add_score(current.reporter, -modification).await?;
        }
        Report::set_status(current.id, report::REJECTED).await?;

        return Ok(api::success(
            success,
            Some(json!({ "status": report::REJECTED })),
        ));
    }

    if action == "delete" {
        match Texture::find_by_id(current.tid).await? {
            Some(texture) => {
                let remaining = db::table("textures")
                    .filter(db::col("hash").eq(texture.hash.as_str()))
                    .count()
                    .await? as i64;
                if remaining <= 1 {
                    let _ = storage::delete(&texture.hash).await;
                }
                db::table("textures")
                    .filter(db::col("tid").eq(texture.tid))
                    .delete()
                    .await?;
            }
            None => {
                // 材质已被上传者删除：只返还积分，不给举报奖励。
                return_score(&current).await?;
                Report::set_status(current.id, report::RESOLVED).await?;

                return Ok(api::success(
                    i18n::translate(&locale_code, "general.texture-deleted", None),
                    Some(json!({ "status": report::RESOLVED })),
                ));
            }
        }
    }

    if action == "ban" {
        let Some(uploader) = User::find_by_id(current.uploader).await? else {
            return Ok(api::failure(
                i18n::translate(&locale_code, "admin.users.operations.non-existent", None),
                1,
            ));
        };
        if admin.permission <= uploader.permission {
            return Ok(api::failure(
                i18n::translate(&locale_code, "admin.users.operations.no-permission", None),
                1,
            ));
        }

        let permission = PERMISSION_BANNED;
        let uid = uploader.uid;
        db::table("users")
            .filter(db::col("uid").eq(uid))
            .update(db::values! { permission: permission })
            .await?;
    }

    return_score(&current).await?;
    give_award(&current).await?;
    Report::set_status(current.id, report::RESOLVED).await?;

    Ok(api::success(
        success,
        Some(json!({ "status": report::RESOLVED })),
    ))
}

fn parse_id(Params(id): Params<String>) -> Option<i64> {
    id.parse::<i64>().ok().filter(|id| *id > 0)
}

/// `PUT /admin/reports/{report}`：后台页面按 session 审核。
pub async fn review_web(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let admin = match require_admin(&request).await? {
        Ok(admin) => admin,
        Err(response) => return Ok(response),
    };
    let Some(id) = parse_id(Params(id)) else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };

    review(&admin, id, &request).await
}

/// 举报输入（PHP `'tid' => 'required|integer|exists:textures,tid'`、`'reason' => 'required'`）。
#[laravel::input]
pub struct ReportInput {
    #[serde(default)]
    pub tid: Option<i64>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// 举报规则：tid 必须为正整数。
struct ReportTidRule {
    locale: String,
}

impl ValidationRule for ReportTidRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let tid = field.value.and_then(|value| {
            value
                .as_number()
                .and_then(|number| number.as_i64())
                .or_else(|| {
                    value
                        .as_str()
                        .and_then(|text| text.trim().parse::<i64>().ok())
                })
        });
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

/// 举报理由规则：去空白后必填。
struct ReportReasonRule {
    locale: String,
}

impl ValidationRule for ReportReasonRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(reason) = field.value.and_then(InputValue::as_str).map(str::trim) else {
            return Ok(()); // 缺失交给 required
        };
        if reason.is_empty() {
            Err(RuleError::invalid(validation::required(
                &self.locale,
                "reason",
            )))
        } else {
            Ok(())
        }
    }
}

impl ValidatesRequest for ReportInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules()
            .field(
                "tid",
                [
                    validation::Vr::for_request(request).required("tid"),
                    Rule::custom(ReportTidRule {
                        locale: locale_code.clone(),
                    }),
                ],
            )
            .field(
                "reason",
                [
                    validation::Vr::for_request(request).required("reason"),
                    Rule::custom(ReportReasonRule {
                        locale: locale_code.clone(),
                    }),
                ],
            ))
    }
}

/// 审核动作输入（`delete` / `ban` / `reject`）。
#[laravel::input]
pub struct ReviewInput {
    #[serde(default)]
    pub action: Option<String>,
}

impl ValidatesRequest for ReviewInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = validation::Vr::for_request(request);

        Ok(validation::rules().field(
            "action",
            [
                vr.required("action"),
                vr.in_list("action", &["delete", "ban", "reject"]),
            ],
        ))
    }
}

/// `PUT /api/admin/reports/{report}`：`scope:ReportsManagement.ReadWrite`。
pub async fn review_api(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let admin = match api_admin(&request, &["ReportsManagement.ReadWrite"]).await? {
        Ok(admin) => admin,
        Err(response) => return Ok(response),
    };
    let Some(id) = parse_id(Params(id)) else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };

    review(&admin, id, &request).await
}
