//! 纹理服务端点（PHP `TextureController`）。
//!
//! 覆盖 CustomSkinAPI（`/{player}`）、原始文件（`/textures/{hash}`、
//! `/csl/textures/{hash}`、`/raw/{tid}`）、头像（`/avatar/*`）与预览（`/preview/*`）。
//! 渲染逻辑复用 `support::skin`（2D）与 `support::skin3d`（等距 3D）。

use laravel::prelude::*;
use serde_json::json;

use crate::models::player::Player;
use crate::models::texture::Texture;
use crate::models::user::User;
use crate::support::{options, query, skin, skin3d, storage};

/// 把 `civil::DateTime`（UTC 语义）换算成 Unix 秒。
fn datetime_seconds(value: laravel::time::civil::DateTime) -> i64 {
    let date = value.date();
    let time = value.time();

    storage::days_from_civil(
        i64::from(date.year()),
        i64::from(date.month()),
        i64::from(date.day()),
    ) * 86_400
        + i64::from(time.hour()) * 3_600
        + i64::from(time.minute()) * 60
        + i64::from(time.second())
}

fn png_response(bytes: Vec<u8>) -> Response {
    bytes.with_header("content-type", "image/png")
}

// ---------------------------------------------------------------------------
// CustomSkinAPI：/{player}
// ---------------------------------------------------------------------------

/// GET `/{player}`：把玩家名解析成皮肤元数据。
///
/// PHP 的路由是 `/{player}`（不带 `.json` 后缀），但客户端通常请求
/// `/Steve.json`，因此这里同时接受后缀写法。
pub async fn player_json(Params(player): Params<String>) -> laravel::Result<Response> {
    let name = player.strip_suffix(".json").unwrap_or(&player);
    if name.is_empty() {
        return Err(laravel::abort(404));
    }

    let Some(player) = Player::find_by_name(name).await? else {
        return Err(laravel::abort(404));
    };

    if let Some(user) = User::find_by_id(player.uid).await?
        && user.is_banned()
    {
        return Ok("该角色拥有者已被本站封禁".with_status(403));
    }

    let skin_texture = if player.tid_skin > 0 {
        Texture::find_by_id(player.tid_skin).await?
    } else {
        None
    };
    let cape_texture = if player.tid_cape > 0 {
        Texture::find_by_id(player.tid_cape).await?
    } else {
        None
    };

    let model = match skin_texture.as_ref() {
        Some(texture) if texture.is_slim() => "slim",
        _ => "default",
    };

    let body = json!({
        "username": player.name,
        "skins": { model: skin_texture.as_ref().map(|texture| texture.hash.clone()) },
        "cape": cape_texture.as_ref().map(|texture| texture.hash.clone()),
    });

    Ok(Json(body).with_header(
        "last-modified",
        storage::http_date(datetime_seconds(player.last_modified)),
    ))
}

// ---------------------------------------------------------------------------
// 原始文件
// ---------------------------------------------------------------------------

async fn texture_file(hash: &str) -> laravel::Result<Response> {
    if !storage::exists(hash).await {
        return Err(laravel::abort(404));
    }

    let data = storage::read(hash).await?;
    let mut response = png_response(data);

    if let Some(modified) = storage::modified(hash).await {
        response = response.with_header("last-modified", storage::last_modified(modified));
    }

    Ok(response)
}

/// GET `/textures/{hash}` 与 `/csl/textures/{hash}`。
pub async fn show(Params(hash): Params<String>) -> laravel::Result<Response> {
    texture_file(&hash).await
}

/// GET `/raw/{tid}`：仅供下载，受 `allow_downloading_texture` 开关控制。
pub async fn raw(Params(tid): Params<String>) -> laravel::Result<Response> {
    if !options::bool_or("allow_downloading_texture", true).await? {
        return Ok("Forbidden".with_status(403));
    }

    let Ok(tid) = tid.parse::<i64>() else {
        return Err(laravel::abort(404));
    };

    let Some(texture) = Texture::find_by_id(tid).await? else {
        return Err(laravel::abort(404));
    };

    texture_file(&texture.hash).await
}

// ---------------------------------------------------------------------------
// 头像
// ---------------------------------------------------------------------------

async fn avatar_for(request: &Request, texture: Option<&Texture>) -> laravel::Result<Response> {
    let three_d = query::has(request, "3d");
    let size = query::size(request, "size", 100);

    if let Some(texture) = texture
        && texture.texture_type != "steve"
        && texture.texture_type != "alex"
    {
        return Ok("".with_status(422));
    }

    let image = match texture {
        Some(texture) if storage::exists(&texture.hash).await => {
            storage::read(&texture.hash).await.ok()
        }
        _ => None,
    }
    .as_deref()
    .and_then(skin::decode)
    .map(|skin_image| {
        // PHP: render2dAvatar / render3dAvatar($file, 25) → Intervention resize($size)
        if three_d {
            let rendered = skin3d::render_3d_avatar(&skin_image, 25.0);
            skin3d::resize_bilinear(&rendered, size, size)
        } else {
            skin::resize_square(&skin::head(&skin_image), size)
        }
    })
    .or_else(|| skin::fallback(three_d).map(|fallback| skin::resize_square(&fallback, size)));

    match image {
        Some(image) => {
            Ok(png_response(skin::encode_png(&image).map_err(|error| {
                laravel::Error::msg(format!("PNG 编码失败: {error}"))
            })?))
        }
        None => Err(laravel::abort(404)),
    }
}

/// GET `/avatar/{texture}`：按纹理 ID。
pub async fn avatar_by_texture(
    Params(texture): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = match texture.parse::<i64>() {
        Ok(tid) => Texture::find_by_id(tid).await?,
        Err(_) => None,
    };

    avatar_for(&request, texture.as_ref()).await
}

/// GET `/avatar/hash/{hash}`：按纹理 hash。
pub async fn avatar_by_hash(
    Params(hash): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = Texture::find_by_hash(&hash).await?;

    avatar_for(&request, texture.as_ref()).await
}

/// GET `/avatar/player/{name}`：按角色名。
pub async fn avatar_by_player(
    Params(name): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(player) = Player::find_by_name(&name).await? else {
        return Err(laravel::abort(404));
    };

    let texture = if player.tid_skin > 0 {
        Texture::find_by_id(player.tid_skin).await?
    } else {
        None
    };

    avatar_for(&request, texture.as_ref()).await
}

/// GET `/avatar/user/{uid}`：按用户设置的头像纹理。
pub async fn avatar_by_user(
    Params(uid): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = match uid.parse::<i64>() {
        Ok(uid) => match User::find_by_id(uid).await? {
            Some(user) if user.avatar > 0 => Texture::find_by_id(user.avatar).await?,
            _ => None,
        },
        Err(_) => None,
    };

    avatar_for(&request, texture.as_ref()).await
}

// ---------------------------------------------------------------------------
// 预览
// ---------------------------------------------------------------------------

async fn preview_for(request: &Request, texture: Option<&Texture>) -> laravel::Result<Response> {
    let Some(texture) = texture else {
        return Err(laravel::abort(404));
    };
    if !storage::exists(&texture.hash).await {
        return Err(laravel::abort(404));
    }

    let data = storage::read(&texture.hash).await?;
    let Some(source) = skin::decode(&data) else {
        return Err(laravel::abort(404));
    };

    let image = if texture.texture_type == "cape" {
        let height = query::size(request, "height", 200);
        skin::cape_preview(&source, height)
    } else {
        skin::skin_preview(&source, 12, texture.is_slim())
    };

    Ok(png_response(skin::encode_png(&image).map_err(|error| {
        laravel::Error::msg(format!("PNG 编码失败: {error}"))
    })?))
}

/// GET `/preview/{texture}`：按纹理 ID。
pub async fn preview(
    Params(texture): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = match texture.parse::<i64>() {
        Ok(tid) => Texture::find_by_id(tid).await?,
        Err(_) => None,
    };

    preview_for(&request, texture.as_ref()).await
}

/// GET `/preview/hash/{hash}`：按纹理 hash。
pub async fn preview_by_hash(
    Params(hash): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = Texture::find_by_hash(&hash).await?;

    preview_for(&request, texture.as_ref()).await
}
