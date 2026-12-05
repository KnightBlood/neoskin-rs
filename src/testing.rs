//! 测试专用装配：内存 SQLite + 内存 session，避免污染本地开发库。

use image::{Rgba, RgbaImage};
use laravel::Application;
use laravel::foundation::ApplicationBuilder;

use crate::support::{paths, skin, storage};

/// 测试使用的数据库连接串。
///
/// 默认是内存 SQLite；CI 的 DB 矩阵用 `NEOSKIN_TEST_DATABASE_URL` 指向
/// MySQL / MariaDB / PostgreSQL，`refresh_database` 会为每个测试借一个独立的
/// slot 库（`<库名>_test_<n>`），因此并行测试之间不会互相干扰。
fn database_url() -> String {
    std::env::var("NEOSKIN_TEST_DATABASE_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "sqlite::memory:".to_string())
}

pub fn configure() -> ApplicationBuilder {
    // 纹理文件落在 `target/test-storage`，不写进仓库的 `storage/`，也不需要额外的写权限。
    storage::set_root_override(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-storage"),
    );
    // 静态资源与前端产物仍从仓库的 `public/` 读。
    paths::set_base_override(env!("CARGO_MANIFEST_DIR"));

    let url = database_url();

    crate::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_DEBUG", "true"),
            (
                "APP_KEY",
                "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            ),
            ("BCRYPT_ROUNDS", "4"),
            ("CACHE_STORE", "memory"),
            ("MAIL_MAILER", "log"),
            ("QUEUE_CONNECTION", "sync"),
            ("SESSION_DRIVER", "memory"),
            // 每个测试独立的内存库；`refresh_database` 会在其上跑迁移。
            ("DATABASE_URL", url.as_str()),
        ])
        .refresh_database()
}

pub fn create() -> Application {
    configure().create()
}

/// 64×64 的示例皮肤（RGBA PNG）：每 8×8 一块不同颜色，便于目视区分头/身/四肢。
pub fn sample_skin() -> Vec<u8> {
    let mut skin = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
    for y in 0..64u32 {
        for x in 0..64u32 {
            let pixel = match (x / 8, y / 8) {
                (0, 0) | (1, 0) => Rgba([198, 134, 96, 255]), // 头（脸）
                (0, 1) | (1, 1) => Rgba([90, 60, 40, 255]),   // 头（发/后脑）
                (2, 0) | (2, 1) | (3, 0) | (3, 1) => Rgba([60, 110, 200, 255]), // 身体
                (4, 0) => Rgba([200, 200, 200, 255]),         // 右腿
                (5, 0) | (5, 1) => Rgba([40, 40, 40, 255]),   // 右臂
                (4, 1) | (6, 0) => Rgba([230, 180, 40, 255]), // 左腿 / 左臂
                _ => Rgba([0, 0, 0, 0]),
            };
            skin.put_pixel(x, y, pixel);
        }
    }

    skin::encode_png(&skin).expect("encode skin")
}

/// 8×8 的合法 PNG：尺寸校验（64×32 的整数倍）会拒绝它。
pub fn tiny_png() -> Vec<u8> {
    let image = RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255]));
    skin::encode_png(&image).expect("encode tiny png")
}

/// 把示例皮肤写进纹理目录，返回文件大小。
///
/// 测试并行跑，多个线程会写同一个 hash；Windows 上并发写同一个文件会报
/// 「拒绝访问」，所以这里加锁并跳过已存在的文件。
pub async fn install_sample_skin(hash: &str) -> i64 {
    use std::sync::OnceLock;

    use tokio::sync::Mutex;

    // 框架的写入是异步的，锁也要用异步锁，否则 future 不是 Send。
    static WRITE: OnceLock<Mutex<()>> = OnceLock::new();

    let _guard = WRITE.get_or_init(|| Mutex::new(())).lock().await;

    if let Some(size) = storage::size(hash).await {
        return size as i64;
    }

    let png = sample_skin();
    storage::write(hash, &png).await.expect("write sample skin");

    png.len() as i64
}
