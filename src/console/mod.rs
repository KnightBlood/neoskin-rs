//! 安装命令：补齐 `options` 表的默认值。
//!
//! 表结构由 `migrate` 负责；这里做 PHP `2021_..._import_options` 的等价工作：
//! 只写入缺失的键，已存在的值不覆盖，并把 `{version}` / `{year}` 替换成实际值。

use laravel::console::{Console, command};
use laravel::db;

use crate::support::options;

/// 版本号（与 PHP `NeoSkin::VERSION` / Go `home.VERSION` 对齐）。
pub const VERSION: &str = "6.0.11_patch";

/// 写入默认选项（幂等）。
#[command("neoskin:install")]
pub async fn install(console: &mut Console) -> laravel::Result<()> {
    let exists = db::query!("SELECT COUNT(*) FROM options")
        .scalar::<i64>()
        .await;

    if exists.is_err() {
        console.warn("options 表不存在：请先运行 `migrate`。");

        return Ok(());
    }

    let year = laravel::now().strftime("%Y").to_string();
    let mut written = 0usize;

    for (name, raw) in options::DEFAULTS {
        if options::get(name).await?.is_some() {
            continue;
        }

        let value = match *name {
            "version" => VERSION.to_string(),
            "announcement" => raw.replace("{version}", VERSION),
            "copyright_text" => raw.replace("{year}", &year),
            _ => (*raw).to_string(),
        };

        if value.is_empty() {
            continue;
        }

        options::set(name, &value).await?;
        written += 1;
    }

    console.info(format!("已写入 {written} 个默认选项。"));

    Ok(())
}
