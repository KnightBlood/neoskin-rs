//! `/_ignition/*`（Spatie Ignition 的三个管理端点）。
//!
//! 与 Go 端一致：仅在 `APP_DEBUG` 且 `APP_ENV` 为 `local` / `development` 时开放；
//! NeoSkin 没有可执行的解决方案注册表，`execute-solution` 恒 404。

use laravel::prelude::*;
use laravel::validation::{Rule, Rules, ValidatesRequest};
use serde_json::json;

use crate::support::{app, validation};

/// Ignition 端点的文案固定为英文（与 PHP Spatie Ignition 一致）。
const EN: &str = "en";

/// `validation.<rule>`（固定英文 locale）。
fn text(rule: &str, field: &str, pairs: &[(&str, &str)]) -> String {
    validation::message(EN, rule, field, pairs)
}

fn enabled() -> bool {
    if !app::debug() {
        return false;
    }

    matches!(app::env_name(), "local" | "development")
}

fn forbidden() -> Response {
    "Forbidden".to_string().with_status(403)
}

fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

fn boolean_literal(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "0" | "true" | "false" | "on" | "off" | "yes" | "no" | "y" | "n"
    )
}

/// [`validation::func`] 闭包的返回类型别名。
type Checked =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<String>, String>> + Send>>;

/// 去空白后必填的判定闭包。
fn required_after_trim(field: &'static str) -> impl Fn(String) -> Checked + Send + Sync + 'static {
    move |value| {
        Box::pin(async move {
            if value.trim().is_empty() {
                Ok::<Option<String>, String>(Some(text("required", field, &[])))
            } else {
                Ok(None)
            }
        })
    }
}

/// `GET /_ignition/health-check`
pub async fn health_check() -> laravel::Result<Response> {
    if !enabled() {
        return Ok(forbidden());
    }

    Ok(Json(json!({ "can_execute_commands": false })).into_response())
}

/// `POST /_ignition/execute-solution` 的输入。
#[laravel::input]
pub struct SolutionInput {
    #[serde(default)]
    pub solution: Option<String>,
}

impl ValidatesRequest for SolutionInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, _request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "solution",
            [
                Rule::required().message(text("required", "solution", &[])),
                validation::func(required_after_trim("solution")),
            ],
        ))
    }
}

/// `POST /_ignition/execute-solution`
pub async fn execute_solution(request: Request) -> laravel::Result<Response> {
    if !enabled() {
        return Ok(forbidden());
    }

    let _body: SolutionInput = request.validate().await?;

    Ok(Json(json!({ "message": "Solution could not be found" }))
        .into_response()
        .with_status(404))
}

/// `POST /_ignition/update-config` 的输入。
#[laravel::input]
pub struct ConfigInput {
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub editor: Option<String>,
    #[serde(default)]
    pub hide_solutions: Option<String>,
}

impl ValidatesRequest for ConfigInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, _request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules()
            .field(
                "theme",
                [
                    Rule::required().message(text("required", "theme", &[])),
                    validation::func(move |value| {
                        Box::pin(async move {
                            let theme = value.trim();
                            if theme.is_empty() {
                                Ok::<Option<String>, String>(Some(text("required", "theme", &[])))
                            } else if !matches!(theme, "light" | "dark" | "auto") {
                                Ok(Some(text(
                                    "in",
                                    "theme",
                                    &[("values", "light, dark, auto")],
                                )))
                            } else {
                                Ok(None)
                            }
                        })
                    }),
                ],
            )
            .field(
                "editor",
                [
                    Rule::required().message(text("required", "editor", &[])),
                    validation::func(required_after_trim("editor")),
                ],
            )
            .field(
                "hide_solutions",
                [
                    Rule::required().message(text("required", "hide_solutions", &[])),
                    validation::func(move |value| {
                        Box::pin(async move {
                            let hide = value.trim();
                            if hide.is_empty() {
                                Ok::<Option<String>, String>(Some(text(
                                    "required",
                                    "hide_solutions",
                                    &[],
                                )))
                            } else if !boolean_literal(hide) {
                                Ok(Some(text("boolean", "hide_solutions", &[])))
                            } else {
                                Ok(None)
                            }
                        })
                    }),
                ],
            ))
    }
}

/// `POST /_ignition/update-config`：写 `~/.ignition.json`。
pub async fn update_config(request: Request) -> laravel::Result<Response> {
    if !enabled() {
        return Ok(forbidden());
    }

    let body: ConfigInput = request.validate().await?;
    let theme = body.theme.as_deref().unwrap_or_default().trim().to_string();
    let editor = body
        .editor
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();
    let hide = body
        .hide_solutions
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();

    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
    else {
        return Ok(Json(json!(false)).into_response());
    };

    let payload = json!({
        "theme": theme,
        "editor": editor,
        "hide_solutions": truthy(&hide),
    });

    match std::fs::write(home.join(".ignition.json"), payload.to_string()) {
        Ok(_) => Ok(Json(json!(true)).into_response()),
        Err(_) => Ok(Json(json!(false)).into_response()),
    }
}
