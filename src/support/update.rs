//! 在线更新（PHP `UpdateController` + `UpdatePackage` 的可移植子集）。
//!
//! 与 PHP 的差别只在「运行包校验」：PHP 要求包里带 `artisan`、Twig 视图等
//! PHP 专属文件，Rust 端的发布物不是这个布局，所以这里只做通用校验
//! （文件数/体积上限、禁止目录穿越与符号链接、禁止重复路径），
//! 版本号从包内 `config/app.php` 里能读到就比对，读不到就不比对。
//!
//! 流程与 PHP 一致：`download`（或 `upload`）→ `prepare` 暂存到
//! `storage/app/system-updates/<id>` → 用户在页面上确认 → `install` 覆盖到站点根。

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::support::{hash, paths, storage};

/// 更新源 JSON 的 spec（PHP `UpdateController::SPEC`）。
pub const SPEC: i64 = 2;
/// 默认更新源（PHP `config/app.php` 的 `update_source`）。
pub const DEFAULT_SOURCE: &str = "https://skin.blessing.dreamcraft.eu.org/update.json";
/// 单个运行包的体积上限（PHP `UpdatePackage`）。
pub const MAX_BYTES: u64 = 1 << 30;
/// 单个运行包的文件数上限。
pub const MAX_FILES: usize = 30_000;

/// 更新源返回的信息。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Remote {
    #[serde(default)]
    pub spec: Option<i64>,
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub php: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// `full`（整包）/ `patch`（补丁）。
    #[serde(default)]
    pub package: Option<String>,
}

impl Remote {
    #[must_use]
    pub fn latest(&self) -> &str {
        self.latest.as_deref().unwrap_or_default()
    }

    #[must_use]
    pub fn is_full(&self) -> bool {
        self.package.as_deref() == Some("full")
    }
}

/// 拉取更新源；失败时返回一条可直接显示的原因。
pub async fn remote_info(locale_code: &str) -> Result<Remote, String> {
    let configured = crate::support::options::string_or("update_source", "")
        .await
        .unwrap_or_default();
    let source = if configured.trim().is_empty() {
        DEFAULT_SOURCE.to_string()
    } else {
        configured
    };

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|error| error.to_string())?;

    let response = match client.get(&source).send().await {
        Ok(response) => response,
        Err(_) => return Err(source_error(locale_code)),
    };
    if !response.status().is_success() {
        return Err(format!("HTTP status code: {}", response.status().as_u16()));
    }

    let info: Remote = response
        .json()
        .await
        .map_err(|_| source_error(locale_code))?;
    if info.spec != Some(SPEC) {
        return Err(crate::support::i18n::translate(
            locale_code,
            "admin.update.errors.spec",
            None,
        ));
    }

    Ok(info)
}

fn source_error(locale_code: &str) -> String {
    crate::support::i18n::translate_params(
        locale_code,
        "admin.update.errors.connection",
        &[("error", "更新源连接失败".to_string())],
    )
}

/// 已经暂存、等待安装的运行包。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub files: Vec<String>,
    pub count: usize,
}

impl Pending {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn from_json(raw: &str) -> Option<Self> {
        serde_json::from_str(raw)
            .ok()
            .filter(|value: &Self| !value.id.is_empty())
    }

    /// 页面上展示的 `package` 字段。
    #[must_use]
    pub fn public_json(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "version": self.version,
            "sha256": self.sha256,
            "count": self.count,
        })
    }
}

/// 运行包的校验、暂存与安装。
pub struct Manager {
    root: PathBuf,
    storage: PathBuf,
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: paths::base_path(),
            storage: storage::storage_root(),
        }
    }

    #[must_use]
    pub fn with_paths(root: PathBuf, storage: PathBuf) -> Self {
        Self { root, storage }
    }

    fn stage_dir(&self, id: &str) -> PathBuf {
        self.storage.join("app").join("system-updates").join(id)
    }

    /// 校验并暂存运行包。
    pub fn prepare(&self, archive: &Path) -> laravel::Result<Pending> {
        let entries = read_entries(archive)?;
        let id = hash::random_hex(16);
        let stage = self.stage_dir(&id);

        write_entries(&entries, &stage)?;

        Ok(Pending {
            id,
            version: entries.version.clone(),
            sha256: hash::sha256_hex(&std::fs::read(archive)?),
            files: entries.names.clone(),
            count: entries.names.len(),
        })
    }

    /// 把暂存的运行包覆盖到站点根目录。
    pub fn install(&self, pending: &Pending) -> laravel::Result<()> {
        let stage = self.stage_dir(&pending.id);
        if !stage.is_dir() {
            return Err(laravel::Error::msg("找不到已暂存的运行包，请重新上传。"));
        }

        copy_tree(&stage, &self.root)?;
        let _ = std::fs::remove_dir_all(&stage);

        Ok(())
    }

    /// 补丁包：直接解压覆盖站点根目录。
    pub fn extract(&self, archive: &Path) -> laravel::Result<()> {
        let entries = read_entries(archive)?;

        write_entries(&entries, &self.root)
    }
}

/// 解包后的条目清单。
struct Entries {
    /// 来源压缩包（`write_entries` 会重新打开它）。
    source: PathBuf,
    /// `(包内相对路径, ZIP 内索引)`。
    items: Vec<(PathBuf, usize)>,
    names: Vec<String>,
    version: String,
}

fn read_entries(archive: &Path) -> laravel::Result<Entries> {
    let file = std::fs::File::open(archive)?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|_| laravel::Error::msg("请选择有效的 ZIP 运行包。"))?;

    if zip.len() > MAX_FILES {
        return Err(laravel::Error::msg(format!(
            "更新包文件数超过 {MAX_FILES}。"
        )));
    }

    let mut raw: Vec<(String, usize, bool)> = Vec::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|error| laravel::Error::msg(format!("无法读取压缩包：{error}")))?;
        let name = entry.name().to_string();
        if !safe_entry(&name) {
            return Err(laravel::Error::msg(format!("更新包包含非法路径：{name}")));
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170_000 == 0o120_000)
        {
            return Err(laravel::Error::msg("更新包应使用普通文件和目录。"));
        }
        total += entry.size();
        if total > MAX_BYTES {
            return Err(laravel::Error::msg("解压大小超过 1 GiB。"));
        }
        raw.push((name, index, entry.is_dir()));
    }

    let prefix = common_prefix(&raw);
    let mut items = Vec::new();
    let mut names = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (name, index, is_dir) in &raw {
        let relative = name.strip_prefix(&prefix).unwrap_or(name);
        let relative = relative.trim_start_matches('/');
        if relative.is_empty() {
            continue;
        }
        // 重复路径（大小写不敏感，与 Go 端一致）。
        if !seen.insert(relative.to_lowercase()) {
            return Err(laravel::Error::msg("ZIP 包含重复文件路径。"));
        }
        items.push((PathBuf::from(relative), *index));
        if !is_dir {
            names.push(relative.to_string());
        }
    }

    let version = read_version(&mut zip, &raw, &prefix)?;

    Ok(Entries {
        source: archive.to_path_buf(),
        items,
        names,
        version,
    })
}

/// 包内是否所有条目都在同一个顶层目录下；是则剥掉它。
fn common_prefix(entries: &[(String, usize, bool)]) -> String {
    let mut prefix: Option<String> = None;
    for (name, _, _) in entries {
        let trimmed = name.trim_start_matches('/');
        let mut parts = trimmed.split('/');
        let first = parts.next().unwrap_or("");
        // 顶层直接有文件（没有第二段），说明没有统一的包裹目录。
        if first.is_empty() || parts.next().is_none() && !trimmed.ends_with('/') {
            return String::new();
        }
        match &prefix {
            Some(existing) if existing != first => return String::new(),
            Some(_) => {}
            None => prefix = Some(first.to_string()),
        }
    }

    prefix.map(|value| format!("{value}/")).unwrap_or_default()
}

/// 从包内 `config/app.php` 里读版本号（读不到就留空，不比对）。
fn read_version(
    zip: &mut zip::ZipArchive<std::fs::File>,
    entries: &[(String, usize, bool)],
    prefix: &str,
) -> laravel::Result<String> {
    let target = format!("{prefix}config/app.php");
    let Some((_, index, _)) = entries.iter().find(|(name, _, _)| *name == target) else {
        return Ok(String::new());
    };

    let mut entry = zip
        .by_index(*index)
        .map_err(|error| laravel::Error::msg(format!("无法读取压缩包：{error}")))?;
    let mut text = String::new();
    use std::io::Read;
    if entry.read_to_string(&mut text).is_err() {
        return Ok(String::new());
    }

    let pattern = regex::Regex::new(r#"['"]version['"]\s*=>\s*['"]([^'"]+)['"]"#)
        .map_err(|error| laravel::Error::msg(error.to_string()))?;

    Ok(pattern
        .captures(&text)
        .and_then(|captures| captures.get(1).map(|value| value.as_str().to_string()))
        .unwrap_or_default())
}

/// 条目路径是否安全（不含 `..`、不是绝对路径、不含反斜杠）。
fn safe_entry(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') {
        return false;
    }
    if name.len() > 1 && name.as_bytes()[1] == b':' {
        return false;
    }

    !name.split('/').any(|part| part == "..")
}

fn write_entries(entries: &Entries, target: &Path) -> laravel::Result<()> {
    let file = std::fs::File::open(&entries.source)?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|_| laravel::Error::msg("请选择有效的 ZIP 运行包。"))?;

    for (relative, index) in &entries.items {
        let mut entry = zip
            .by_index(*index)
            .map_err(|error| laravel::Error::msg(format!("无法读取压缩包：{error}")))?;
        let destination = target.join(relative);

        if entry.is_dir() {
            std::fs::create_dir_all(&destination)?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut out = std::fs::File::create(&destination)?;
        std::io::copy(&mut entry, &mut out)?;
    }

    Ok(())
}

/// 递归复制目录树（覆盖同名文件）。
fn copy_tree(from: &Path, to: &Path) -> laravel::Result<()> {
    for entry in std::fs::read_dir(from)?.flatten() {
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            std::fs::create_dir_all(&destination)?;
            copy_tree(&source, &destination)?;
        } else {
            std::fs::copy(&source, &destination)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{Manager, Pending, read_entries};

    fn write_zip(path: &std::path::Path, entries: &[(&str, &str)]) {
        let file = std::fs::File::create(path).expect("建压缩包");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, content) in entries {
            writer.start_file(*name, options).expect("写条目");
            writer.write_all(content.as_bytes()).expect("写内容");
        }
        writer.finish().expect("收尾");
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("neoskin-update-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");

        dir
    }

    #[test]
    fn prepare_then_install_overwrites_root() {
        let root = temp_dir("root");
        let work = temp_dir("work");
        let archive = work.join("package.zip");
        // 顶层有一个包裹目录，应被剥掉；版本号从 config/app.php 里读。
        write_zip(
            &archive,
            &[
                (
                    "dist/config/app.php",
                    "<?php return ['version' => '6.1.0_patch'];\n",
                ),
                ("dist/public/index.html", "<html></html>"),
            ],
        );

        let manager = Manager::with_paths(root.clone(), work.join("storage"));
        let pending: Pending = manager.prepare(&archive).expect("校验并暂存");

        assert_eq!(pending.version, "6.1.0_patch");
        assert_eq!(pending.count, 2);
        assert_eq!(pending.id.len(), 32);
        assert!(manager.stage_dir(&pending.id).is_dir());

        manager.install(&pending).expect("安装");
        assert!(root.join("config/app.php").is_file());
        assert!(root.join("public/index.html").is_file());
        // 安装后暂存目录被清理。
        assert!(!manager.stage_dir(&pending.id).exists());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn rejects_traversal_and_duplicates() {
        let work = temp_dir("reject");
        let archive = work.join("bad.zip");
        write_zip(&archive, &[("../escape.txt", "boom")]);
        assert!(read_entries(&archive).is_err());

        let duplicate = work.join("dup.zip");
        write_zip(&duplicate, &[("a.txt", "1"), ("A.txt", "2")]);
        assert!(read_entries(&duplicate).is_err());

        let _ = std::fs::remove_dir_all(&work);
    }
}
