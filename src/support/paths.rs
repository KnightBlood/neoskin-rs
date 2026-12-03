//! 应用根路径与 `public/` 目录定位。
//!
//! 优先级：显式覆盖（测试装配）→ `APP_BASE_PATH` → 进程当前目录。
//! 框架的 `Env` 只存在于应用内部，`std::env::var` 读不到它，因此测试通过
//! [`set_base_override`] 注入。

use std::path::PathBuf;
use std::sync::OnceLock;

static BASE_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// 覆盖应用根目录（重复调用以第一次为准）。
pub fn set_base_override(path: impl Into<PathBuf>) {
    let _ = BASE_OVERRIDE.set(path.into());
}

pub fn base_path() -> PathBuf {
    if let Some(path) = BASE_OVERRIDE.get() {
        return path.clone();
    }

    if let Ok(value) = std::env::var("APP_BASE_PATH")
        && !value.trim().is_empty()
    {
        return PathBuf::from(value);
    }

    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// `public/`：静态资源与前端产物的来源。
pub fn public_dir() -> PathBuf {
    base_path().join("public")
}

/// `public/app-next/<mode>/`：某一端的前端产物。
pub fn app_next_dir(mode: &str) -> PathBuf {
    public_dir().join("app-next").join(mode)
}

#[cfg(test)]
mod tests {
    use super::{app_next_dir, base_path, public_dir};

    #[test]
    fn public_dir_hangs_off_base_path() {
        assert_eq!(public_dir(), base_path().join("public"));
        assert!(
            app_next_dir("site").ends_with("app-next/site")
                || app_next_dir("site").ends_with("app-next\\site")
        );
    }
}
