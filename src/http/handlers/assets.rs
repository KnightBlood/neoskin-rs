//! 静态资源：`/app/*`、`/plugins/*` 直接映射到 `public/`。
//!
//! PHP 端由 nginx/Apache 直接吐文件，这里由应用代劳（与迁移前的实现
//! `StaticMiddleware` 行为一致）：只允许 `GET`/`HEAD`、拒绝隐藏文件与
//! 路径穿越、按扩展名给 Content-Type 与缓存策略。
//!
//! `/lang/*` 不在此处——语言包由 [`super::lang`] 从 `resources/lang` 动态生成。

use laravel::prelude::*;

use crate::support::paths;

/// 相对路径是否安全：不允许反斜杠、空段、`.`/`..`、隐藏文件。
fn safe(relative: &str) -> bool {
    !relative.is_empty()
        && !relative.contains('\\')
        && !relative.contains('\0')
        && !relative.split('/').any(|segment| {
            segment.is_empty() || segment == "." || segment == ".." || segment.starts_with('.')
        })
}

/// 扩展名 → Content-Type。
pub fn mime_for(path: &str) -> &'static str {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();

    match extension.as_str() {
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 带内容指纹的文件名（如 `app.a1b2c3d4.js`）长期缓存，其余一小时。
fn cache_for(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or_default();
    let parts: Vec<&str> = name.split('.').collect();

    if parts.len() >= 3 && parts[parts.len() - 2].len() >= 6 {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    }
}

/// 把 `public/<subdir>/<relative>` 读出来；越界或缺失一律 404。
pub async fn serve(subdir: &str, relative: &str) -> laravel::Result<Response> {
    if !safe(relative) {
        return Err(laravel::abort(404));
    }

    let base = paths::public_dir().join(subdir);
    let Ok(canonical_base) = base.canonicalize() else {
        return Err(laravel::abort(404));
    };

    let Ok(target) = base.join(relative).canonicalize() else {
        return Err(laravel::abort(404));
    };
    if !target.starts_with(&canonical_base) || !target.is_file() {
        return Err(laravel::abort(404));
    }

    let data = std::fs::read(&target).map_err(|_| laravel::abort(404))?;
    let length = data.len().to_string();

    Ok(data
        .with_header("content-type", mime_for(relative))
        .with_header("content-length", length)
        .with_header("cache-control", cache_for(relative)))
}

/// `GET /app/{*path}`：前端旧版构建产物。
pub async fn app_asset(Params(path): Params<String>) -> laravel::Result<Response> {
    serve("app", &path).await
}

/// `GET /plugins/{*path}`：插件附带的静态资源。
pub async fn plugin_asset(Params(path): Params<String>) -> laravel::Result<Response> {
    serve("plugins", &path).await
}

#[cfg(test)]
mod tests {
    use super::{cache_for, mime_for, safe};

    #[test]
    fn refuses_traversal_and_hidden_files() {
        assert!(safe("js/app.js"));
        assert!(!safe(""));
        assert!(!safe("../etc/passwd"));
        assert!(!safe("js/../../etc"));
        assert!(!safe("js//app.js"));
        assert!(!safe(".env"));
        assert!(!safe("js\\.env"));
    }

    #[test]
    fn maps_common_extensions() {
        assert_eq!(mime_for("a/b.js"), "application/javascript; charset=utf-8");
        assert_eq!(mime_for("css/x.CSS"), "text/css; charset=utf-8");
        assert_eq!(mime_for("img/logo.png"), "image/png");
        assert_eq!(mime_for("bin/x"), "application/octet-stream");
    }

    #[test]
    fn keeps_hashed_assets_longer() {
        assert_eq!(
            cache_for("js/app.a1b2c3d4.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_for("js/app.js"), "public, max-age=3600");
    }
}
