//! 插件目录管理（PHP `PluginManager` 的可移植子集）。
//!
//! PHP 插件本体是 PHP 代码，Rust 端无法执行，所以这里只做「目录 + 清单」层面的
//! 管理，与 Go 端 `internal/plugin` 保持同一套语义：
//!
//! - 扫描 `plugins/*/package.json` 得到清单，启用状态存在 `plugins_enabled` 选项里
//!   （PHP 的格式是 `[{"name":..,"version":..}]`）
//! - 启用前检查 `require` / `enchants.conflicts`（版本约束用 [`crate::support::semver`]）
//! - 读取 README、解压上传或下载来的 zip 包

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::support::{i18n, semver};

/// 默认插件市场源（PHP `config/plugins.php` 的 `registry`）。
pub const DEFAULT_REGISTRY: &str = "https://plugin.blessing.dreamcraft.eu.org/registry_{lang}.json";
/// 市场源支持的语言（PHP `plugins.locales`）。
pub const REGISTRY_LOCALES: [&str; 2] = ["en", "zh_CN"];
/// 启用状态所在的选项名。
const ENABLED_OPTION: &str = "plugins_enabled";

/// `package.json` 里与后台相关的字段。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub readme: Option<String>,
    /// `enchants` 里放图标、冲突等扩展信息。
    #[serde(default)]
    pub enchants: Option<Value>,
    /// 依赖：`{ "blessing-skin-server": "^6.0", "other-plugin": "^1.0" }`。
    #[serde(default)]
    pub require: Option<Value>,
}

impl Manifest {
    fn object(value: Option<&Value>) -> Map<String, Value> {
        match value {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        }
    }

    /// 依赖项（名称 → 版本约束）。
    pub fn requires(&self) -> Map<String, Value> {
        Self::object(self.require.as_ref())
    }

    /// `enchants.conflicts`（名称 → 版本约束）。
    pub fn conflicts(&self) -> Map<String, Value> {
        Self::object(
            self.enchants
                .as_ref()
                .and_then(|value| value.get("conflicts")),
        )
    }

    /// `enchants.icon`，缺省是自带的插头图标。
    pub fn icon(&self) -> Value {
        let mut icon = Map::new();
        icon.insert("fa".into(), json!("plug"));
        icon.insert("faType".into(), json!("fas"));
        icon.insert("bg".into(), json!("navy"));

        if let Some(Value::Object(custom)) =
            self.enchants.as_ref().and_then(|value| value.get("icon"))
        {
            for (key, value) in custom {
                icon.insert(key.clone(), value.clone());
            }
        }

        Value::Object(icon)
    }
}

/// 扫描到的插件。
#[derive(Debug, Clone)]
pub struct Plugin {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub enabled: bool,
}

impl Plugin {
    /// 清单里的名字（空则退回目录名，PHP 直接用 `name`，缺了就当坏包）。
    pub fn name(&self) -> &str {
        &self.manifest.name
    }
}

/// 目录管理器。
pub struct Manager {
    dirs: Vec<PathBuf>,
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    /// 目录来自 `PLUGINS_DIR`（逗号分隔，与 PHP `plugins.directory` 一致），
    /// 未设置时用 `base_path()/plugins`（PHP `base_path('plugins')`）。
    pub fn new() -> Self {
        let dirs = match std::env::var("PLUGINS_DIR") {
            Ok(value) if !value.trim().is_empty() => value
                .split(',')
                .map(|part| PathBuf::from(part.trim()))
                .collect(),
            _ => vec![crate::support::paths::base_path().join("plugins")],
        };

        Self { dirs }
    }

    /// 指定目录（测试用，避免依赖环境变量）。
    #[must_use]
    pub fn at(dirs: Vec<PathBuf>) -> Self {
        Self { dirs }
    }

    /// 第一个插件目录（安装/解压的目标）。
    #[must_use]
    pub fn install_dir(&self) -> PathBuf {
        self.dirs
            .first()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("plugins"))
    }

    /// 只扫目录、不查启用状态（按名字排序）。
    #[must_use]
    pub fn scan(&self) -> Vec<Plugin> {
        let mut plugins = Vec::new();

        for dir in &self.dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Ok(raw) = std::fs::read_to_string(path.join("package.json")) else {
                    continue;
                };
                let Ok(mut manifest) = serde_json::from_str::<Manifest>(&raw) else {
                    continue;
                };
                if manifest.name.trim().is_empty() {
                    manifest.name = entry.file_name().to_string_lossy().to_string();
                }
                plugins.push(Plugin {
                    dir: path,
                    manifest,
                    enabled: false,
                });
            }
        }

        plugins.sort_by(|left, right| left.manifest.name.cmp(&right.manifest.name));

        plugins
    }

    /// 扫描全部插件并叠加启用状态。
    pub async fn all(&self) -> laravel::Result<Vec<Plugin>> {
        let enabled = enabled_map().await?;
        let mut plugins = self.scan();
        for plugin in &mut plugins {
            plugin.enabled = enabled.contains_key(&plugin.manifest.name);
        }

        Ok(plugins)
    }

    pub async fn find(&self, name: &str) -> laravel::Result<Option<Plugin>> {
        Ok(self
            .all()
            .await?
            .into_iter()
            .find(|plugin| plugin.manifest.name == name))
    }

    /// 启用 / 禁用，写回 `plugins_enabled`（保留未安装插件的条目，与 PHP 一致）。
    pub async fn set_enabled(&self, name: &str, enabled: bool) -> laravel::Result<()> {
        let version = self
            .find(name)
            .await?
            .map(|plugin| plugin.manifest.version)
            .unwrap_or_default();
        let mut entries = enabled_map().await?;

        if enabled {
            entries.insert(name.to_string(), Value::String(version));
        } else {
            entries.remove(name);
        }

        let mut names: Vec<&String> = entries.keys().collect();
        names.sort();
        let payload: Vec<Value> = names
            .iter()
            .map(|name| json!({ "name": name, "version": entries[*name] }))
            .collect();

        crate::support::options::set(ENABLED_OPTION, &Value::Array(payload).to_string()).await
    }

    /// 删除插件目录（先禁用）。
    pub async fn delete(&self, name: &str) -> laravel::Result<()> {
        let Some(plugin) = self.find(name).await? else {
            return Ok(());
        };

        self.set_enabled(name, false).await?;

        Ok(std::fs::remove_dir_all(&plugin.dir)?)
    }

    /// README 内容：清单里写了就用它，否则找常见的文件名。
    #[must_use]
    pub fn readme(&self, plugin: &Plugin) -> Option<String> {
        if let Some(readme) = plugin
            .manifest
            .readme
            .as_deref()
            .filter(|path| !path.trim().is_empty())
        {
            return std::fs::read_to_string(plugin.dir.join(readme)).ok();
        }

        for candidate in ["README.md", "readme.md", "README"] {
            if let Ok(text) = std::fs::read_to_string(plugin.dir.join(candidate)) {
                return Some(text);
            }
        }

        None
    }

    /// 未满足的依赖：`name → {version?, constraint}`（PHP `getUnsatisfied()`）。
    pub async fn unsatisfied(&self, plugin: &Plugin) -> laravel::Result<Map<String, Value>> {
        let enabled = enabled_map().await?;

        Ok(unsatisfied_of(&enabled, &plugin.manifest))
    }

    /// 与之冲突且已启用的插件：`name → {version, constraint}`（PHP `getConflicts()`）。
    pub async fn conflicts_of(&self, plugin: &Plugin) -> laravel::Result<Map<String, Value>> {
        let enabled = enabled_map().await?;

        Ok(conflicts_of(&enabled, &plugin.manifest))
    }

    /// 启用前的依赖检查：返回人话形式的问题列表，空表示可以启用。
    pub async fn unresolved(
        &self,
        locale_code: &str,
        plugin: &Plugin,
    ) -> laravel::Result<Vec<String>> {
        let (installed, enabled) = self.state().await?;
        let unsatisfied = unsatisfied_of(&enabled, &plugin.manifest);
        let conflicts = conflicts_of(&enabled, &plugin.manifest);

        Ok(format_unresolved(
            locale_code,
            &installed,
            &unsatisfied,
            &conflicts,
        ))
    }

    async fn state(&self) -> laravel::Result<(Vec<Plugin>, Map<String, Value>)> {
        Ok((self.all().await?, enabled_map().await?))
    }

    /// 解压 zip 到第一个插件目录；拒绝目录穿越。
    pub fn extract_zip(&self, archive: &Path) -> laravel::Result<()> {
        let file = std::fs::File::open(archive)?;
        let mut zip = zip::ZipArchive::new(file)
            .map_err(|error| laravel::Error::msg(format!("无法读取压缩包：{error}")))?;
        let root = self.install_dir();

        for index in 0..zip.len() {
            let mut entry = zip
                .by_index(index)
                .map_err(|error| laravel::Error::msg(format!("无法读取压缩包：{error}")))?;
            let Some(relative) = entry.enclosed_name() else {
                return Err(laravel::Error::msg(format!(
                    "压缩包内存在非法路径：{}",
                    entry.name()
                )));
            };
            let target = root.join(relative);

            if entry.is_dir() {
                std::fs::create_dir_all(&target)?;
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }

            let mut out = std::fs::File::create(&target)?;
            std::io::copy(&mut entry, &mut out)?;
        }

        Ok(())
    }

    /// 下载 zip 到临时文件后解压（`wget` 与市场安装共用）。
    pub async fn download_and_install(&self, url: &str) -> laravel::Result<()> {
        let response = reqwest::get(url)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        if !response.status().is_success() {
            return Err(laravel::Error::msg(format!(
                "下载失败：HTTP {}",
                response.status().as_u16()
            )));
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;

        let path = std::env::temp_dir().join(format!(
            "neoskin-plugin-{}.zip",
            crate::support::hash::random_hex(8)
        ));
        std::fs::write(&path, &bytes)?;
        let result = self.extract_zip(&path);
        let _ = std::fs::remove_file(&path);

        result
    }
}

/// 市场源里的一条插件记录。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MarketPackage {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub require: Option<Value>,
    /// 市场清单里的扩展信息（图标、冲突等），与 [`Manifest::enchants`] 同义。
    #[serde(default)]
    pub enchants: Option<Value>,
    #[serde(default)]
    pub dist: Option<Value>,
}

impl MarketPackage {
    /// 下载地址（`dist.url`）。
    #[must_use]
    pub fn download_url(&self) -> Option<&str> {
        self.dist.as_ref()?.get("url")?.as_str()
    }
}

/// 拉取市场源（支持逗号分隔的多个 URL 与 `{lang}` 占位）。
pub async fn fetch_registry(registry: &str, lang: &str) -> laravel::Result<Vec<MarketPackage>> {
    let mut packages = Vec::new();

    for raw in registry.split(',') {
        let url = raw.trim().replace("{lang}", lang);
        if url.is_empty() {
            continue;
        }

        let response = reqwest::get(&url)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        if !response.status().is_success() {
            return Err(laravel::Error::msg(format!(
                "{} 返回 HTTP {}",
                url,
                response.status().as_u16()
            )));
        }

        let payload: Value = response
            .json()
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        let list = payload
            .get("packages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        for item in list {
            if let Ok(package) = serde_json::from_value::<MarketPackage>(item) {
                packages.push(package);
            }
        }
    }

    Ok(packages)
}

/// 市场源变化不频繁，缓存 30 分钟，避免每次开页/下载都打远端（与 Go 端一致）。
const MARKET_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// 带缓存地拉取市场源（按 `registry` + `lang` 缓存 [`MARKET_CACHE_TTL`]）。
pub async fn fetch_registry_cached(
    registry: &str,
    lang: &str,
) -> laravel::Result<Vec<MarketPackage>> {
    let key = format!("plugins:registry:{registry}:{lang}");
    let owner = registry.to_string();
    let language = lang.to_string();

    laravel::cache::remember(&key, MARKET_CACHE_TTL, move || async move {
        fetch_registry(&owner, &language).await
    })
    .await
}

/// 某个插件的标题（未安装时退回名字）。
fn title_of(plugins: &[Plugin], name: &str) -> String {
    plugins
        .iter()
        .find(|plugin| plugin.manifest.name == name)
        .map(|plugin| plugin.manifest.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| name.to_string())
}

/// `require` 里未满足的项。`php` 约束对 Rust 端不适用，直接跳过。
fn unsatisfied_of(enabled: &Map<String, Value>, manifest: &Manifest) -> Map<String, Value> {
    let mut result = Map::new();

    for (name, constraint) in manifest.requires() {
        let constraint_text = constraint.as_str().unwrap_or("*").to_string();
        match name.as_str() {
            "blessing-skin-server" => {
                if !semver::satisfies(crate::console::VERSION, &constraint_text) {
                    result.insert(
                        name,
                        json!({
                            "version": crate::console::VERSION,
                            "constraint": constraint_text,
                        }),
                    );
                }
            }
            // 本实现不是 PHP 运行时，PHP 版本约束没有意义。
            "php" => {}
            _ => match enabled.get(&name).and_then(Value::as_str) {
                Some(version) => {
                    if !semver::satisfies(version, &constraint_text) {
                        result.insert(
                            name,
                            json!({ "version": version, "constraint": constraint_text }),
                        );
                    }
                }
                None => {
                    result.insert(
                        name,
                        json!({ "version": null, "constraint": constraint_text }),
                    );
                }
            },
        }
    }

    result
}

/// `enchants.conflicts` 里与已启用插件冲突的项。
fn conflicts_of(enabled: &Map<String, Value>, manifest: &Manifest) -> Map<String, Value> {
    let mut result = Map::new();

    for (name, constraint) in manifest.conflicts() {
        let constraint_text = constraint.as_str().unwrap_or("*");
        if let Some(version) = enabled.get(&name).and_then(Value::as_str)
            && semver::satisfies(version, constraint_text)
        {
            result.insert(
                name,
                json!({ "version": version, "constraint": constraint_text }),
            );
        }
    }

    result
}

/// PHP `formatUnresolved()`：把结构化的问题翻译成人话。
pub fn format_unresolved(
    locale_code: &str,
    installed: &[Plugin],
    unsatisfied: &Map<String, Value>,
    conflicts: &Map<String, Value>,
) -> Vec<String> {
    let mut reasons = Vec::new();

    for (name, detail) in unsatisfied {
        let title = match name.as_str() {
            "blessing-skin-server" => "Blessing Skin Server".to_string(),
            "php" => "PHP".to_string(),
            _ => title_of(installed, name),
        };
        let constraint = detail
            .get("constraint")
            .and_then(Value::as_str)
            .unwrap_or("*");

        reasons.push(
            if detail.get("version").is_some_and(|value| !value.is_null()) {
                i18n::translate_params(
                    locale_code,
                    "admin.plugins.operations.unsatisfied.version",
                    &[("title", title), ("constraint", constraint.to_string())],
                )
            } else {
                i18n::translate_params(
                    locale_code,
                    "admin.plugins.operations.unsatisfied.disabled",
                    &[("name", title)],
                )
            },
        );
    }

    for name in conflicts.keys() {
        reasons.push(i18n::translate_params(
            locale_code,
            "admin.plugins.operations.unsatisfied.conflict",
            &[("title", title_of(installed, name))],
        ));
    }

    reasons
}

/// `plugins_enabled` 读成 `name → version`。
async fn enabled_map() -> laravel::Result<Map<String, Value>> {
    let raw = crate::support::options::string_or(ENABLED_OPTION, "[]").await?;
    let mut map = Map::new();

    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&raw) else {
        return Ok(map);
    };
    for entry in entries {
        // 只有对象形式有效（PHP 会 reject 字符串条目）。
        let (Some(name), version) = (
            entry.get("name").and_then(Value::as_str),
            entry.get("version").cloned().unwrap_or(Value::Null),
        ) else {
            continue;
        };
        map.insert(name.to_string(), version);
    }

    Ok(map)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::{Value, json};

    use super::{Manager, Manifest, conflicts_of, unsatisfied_of};

    fn manifest(raw: &str) -> Manifest {
        serde_json::from_str(raw).expect("清单应可解析")
    }

    #[test]
    fn icon_defaults_and_overrides() {
        let plain = manifest(r#"{"name":"a","title":"A"}"#);
        assert_eq!(plain.icon()["fa"], json!("plug"));
        assert_eq!(plain.icon()["bg"], json!("navy"));

        let custom = manifest(r#"{"name":"a","enchants":{"icon":{"fa":"star","bg":"red"}}}"#);
        assert_eq!(custom.icon()["fa"], json!("star"));
        assert_eq!(custom.icon()["bg"], json!("red"));
        // 没覆盖的键保留默认值。
        assert_eq!(custom.icon()["faType"], json!("fas"));
    }

    #[test]
    fn unsatisfied_reports_missing_and_old_plugins() {
        let target = manifest(
            r#"{"name":"a","require":{"blessing-skin-server":"^6.0","php":">=8.0",
                "missing":"^1.0","old":"^2.0","ok":"^1.2"}}"#,
        );

        let mut enabled = serde_json::Map::new();
        enabled.insert("old".to_string(), Value::String("1.9.0".to_string()));
        enabled.insert("ok".to_string(), Value::String("1.2.5".to_string()));

        let problems = unsatisfied_of(&enabled, &target);

        // 核心版本满足、php 约束被忽略、`missing` 未启用、`old` 版本过低。
        assert!(!problems.contains_key("blessing-skin-server"));
        assert!(!problems.contains_key("php"));
        assert!(problems["missing"]["version"].is_null());
        assert_eq!(problems["old"]["version"], json!("1.9.0"));
        assert!(!problems.contains_key("ok"));
    }

    #[test]
    fn conflicts_only_count_enabled_plugins() {
        let target = manifest(r#"{"name":"a","enchants":{"conflicts":{"b":"^1.0"}}}"#);

        let mut enabled = serde_json::Map::new();
        assert!(conflicts_of(&enabled, &target).is_empty());

        enabled.insert("b".to_string(), Value::String("1.4.0".to_string()));
        assert!(conflicts_of(&enabled, &target).contains_key("b"));
    }

    #[test]
    fn scans_directories_and_reads_readme() {
        let root = std::env::temp_dir().join(format!("neoskin-plugins-{}", std::process::id()));
        let dir = root.join("hello");
        std::fs::create_dir_all(&dir).expect("建目录");
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"hello","title":"你好","version":"1.0.0","readme":"README.md"}"#,
        )
        .expect("写清单");
        std::fs::write(dir.join("README.md"), "# 你好").expect("写说明");

        let manager = Manager::at(vec![root.clone()]);
        let plugins = manager.scan();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.name, "hello");
        assert_eq!(manager.readme(&plugins[0]).as_deref(), Some("# 你好"));

        // 解压：正常条目落盘，目录穿越被拒。
        let archive = root.join("plugin.zip");
        write_zip(&archive, &[("hello/package.json", "{\"name\":\"hello\"}")]);
        manager.extract_zip(&archive).expect("解压");
        assert!(root.join("hello/package.json").exists());

        write_zip(&archive, &[("../escape.txt", "boom")]);
        assert!(manager.extract_zip(&archive).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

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
}
