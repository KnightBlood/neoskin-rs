//! `/_ignition/*`（Spatie Ignition 的三个管理端点）。
//!
//! 与 Go 端一致：仅在 `APP_DEBUG` 且 `APP_ENV` 为 `local` / `development` 时开放；
//! NeoSkin 没有可执行的解决方案注册表，`execute-solution` 恒 404。

use laravel::prelude::*;
use serde_json::{Value, json};

use crate::support::{app, validation};

fn enabled() -> bool {
    if !app::debug() {
        return false;
    }

    matches!(app::env_name(), "local" | "development")
}

fn forbidden() -> Response {
    "Forbidden".to_string().with_status(403)
}

fn text_of(body: &Value, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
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

/// `GET /_ignition/health-check`
pub async fn health_check() -> laravel::Result<Response> {
    if !enabled() {
        return Ok(forbidden());
    }

    Ok(Json(json!({ "can_execute_commands": false })).into_response())
}

/// `POST /_ignition/execute-solution`
pub async fn execute_solution(request: Request) -> laravel::Result<Response> {
    if !enabled() {
        return Ok(forbidden());
    }

    let body: Value = request.parse()?;
    if text_of(&body, "solution").trim().is_empty() {
        return Ok(validation::one(
            "solution",
            validation::required("en", "solution"),
        ));
    }

    Ok(Json(json!({ "message": "Solution could not be found" }))
        .into_response()
        .with_status(404))
}

/// `POST /_ignition/update-config`：写 `~/.ignition.json`。
pub async fn update_config(request: Request) -> laravel::Result<Response> {
    if !enabled() {
        return Ok(forbidden());
    }

    let body: Value = request.parse()?;
    let theme = text_of(&body, "theme").trim().to_string();
    let editor = text_of(&body, "editor").trim().to_string();
    let hide = text_of(&body, "hide_solutions").trim().to_string();

    let mut errors = serde_json::Map::new();
    if theme.is_empty() {
        errors.insert("theme".into(), json!([validation::required("en", "theme")]));
    } else if !matches!(theme.as_str(), "light" | "dark" | "auto") {
        errors.insert(
            "theme".into(),
            json!([validation::message(
                "en",
                "in",
                "theme",
                &[("values", "light, dark, auto")]
            )]),
        );
    }
    if editor.is_empty() {
        errors.insert(
            "editor".into(),
            json!([validation::required("en", "editor")]),
        );
    }
    if hide.is_empty() {
        errors.insert(
            "hide_solutions".into(),
            json!([validation::required("en", "hide_solutions")]),
        );
    } else if !boolean_literal(&hide) {
        errors.insert(
            "hide_solutions".into(),
            json!([validation::message("en", "boolean", "hide_solutions", &[])]),
        );
    }
    if !errors.is_empty() {
        return Ok(validation::failed(errors));
    }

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
    let written = std::fs::write(
        home.join(".ignition.json"),
        serde_json::to_vec(&payload).unwrap_or_default(),
    )
    .is_ok();

    Ok(Json(json!(written)).into_response())
}
