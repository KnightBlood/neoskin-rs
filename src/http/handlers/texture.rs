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
use crate::support::{options, skin, skin3d, storage};

/// 读取原始查询串中的参数（PHP 用 `isset($_GET[..])` / `$_GET[..]` 的语义）。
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

/// 只在出现该参数时返回 true（`?3d` 与 `?3d=1` 都算）。
fn has_flag(request: &Request, flag: &str) -> bool {
    query_param(request, flag).is_some()
}

fn query_size(request: &Request, key: &str, fallback: u32) -> u32 {
    query_param(request, key)
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
        .clamp(1, 2048)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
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

/// 把 `civil::DateTime`（UTC 语义）换算成 Unix 秒。
fn datetime_seconds(value: laravel::time::civil::DateTime) -> i64 {
    let date = value.date();
    let time = value.time();

    storage::days_from_civil(i64::from(date.year()), i64::from(date.month()), i64::from(date.day()))
        * 86_400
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

fn texture_file(hash: &str) -> laravel::Result<Response> {
    if !storage::exists(hash) {
        return Err(laravel::abort(404));
    }

    let data = storage::read(hash)?;
    let mut response = png_response(data);

    if let Some(modified) = storage::modified(hash) {
        response = response.with_header("last-modified", storage::last_modified(modified));
    }

    Ok(response)
}

/// GET `/textures/{hash}` 与 `/csl/textures/{hash}`。
pub async fn show(Params(hash): Params<String>) -> laravel::Result<Response> {
    texture_file(&hash)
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

    texture_file(&texture.hash)
}

// ---------------------------------------------------------------------------
// 头像
// ---------------------------------------------------------------------------

fn avatar_for(request: &Request, texture: Option<&Texture>) -> laravel::Result<Response> {
    let three_d = has_flag(request, "3d");
    let size = query_size(request, "size", 100);

    if let Some(texture) = texture
        && texture.texture_type != "steve"
        && texture.texture_type != "alex"
    {
        return Ok("".with_status(422));
    }

    let image = texture
        .filter(|texture| storage::exists(&texture.hash))
        .and_then(|texture| storage::read(&texture.hash).ok())
        .and_then(|data| skin::decode(&data))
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
        Some(image) => Ok(png_response(
            skin::encode_png(&image).map_err(|error| laravel::Error::msg(format!("PNG 编码失败: {error}")))?,
        )),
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

    avatar_for(&request, texture.as_ref())
}

/// GET `/avatar/hash/{hash}`：按纹理 hash。
pub async fn avatar_by_hash(
    Params(hash): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = Texture::find_by_hash(&hash).await?;

    avatar_for(&request, texture.as_ref())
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

    avatar_for(&request, texture.as_ref())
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

    avatar_for(&request, texture.as_ref())
}

// ---------------------------------------------------------------------------
// 预览
// ---------------------------------------------------------------------------

fn preview_for(request: &Request, texture: Option<&Texture>) -> laravel::Result<Response> {
    let Some(texture) = texture else {
        return Err(laravel::abort(404));
    };
    if !storage::exists(&texture.hash) {
        return Err(laravel::abort(404));
    }

    let data = storage::read(&texture.hash)?;
    let Some(source) = skin::decode(&data) else {
        return Err(laravel::abort(404));
    };

    let image = if texture.texture_type == "cape" {
        let height = query_size(request, "height", 200);
        skin::cape_preview(&source, height)
    } else {
        skin::skin_preview(&source, 12, texture.is_slim())
    };

    Ok(png_response(
        skin::encode_png(&image).map_err(|error| laravel::Error::msg(format!("PNG 编码失败: {error}")))?,
    ))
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

    preview_for(&request, texture.as_ref())
}

/// GET `/preview/hash/{hash}`：按纹理 hash。
pub async fn preview_by_hash(
    Params(hash): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let texture = Texture::find_by_hash(&hash).await?;

    preview_for(&request, texture.as_ref())
}

#[cfg(test)]
mod tests {
    use super::percent_decode;

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("Steve"), "Steve");
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
