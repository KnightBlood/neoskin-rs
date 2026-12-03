//! 服务端翻译（PHP `trans()`）：读取 `resources/lang/<locale>/<domain>.yml`。
//!
//! 与 PHP 一样，`language_lines` 表里的覆盖项优先于 YAML。差别在于 PHP 的
//! `Spatie\TranslationLoader` 是在 `trans()` 里实时查库，而这里的 `translate()`
//! 是同步函数、调用点很多，没法逐次查库。折中方案：请求入口（见
//! [`crate::http::middleware::translations`]）一次性把整表读成 [`Overrides`]，
//! 挂到 tokio 任务局部变量上，翻译时同步读取。放在任务局部而不是全局，
//! 是为了同一进程里跑多个应用实例（测试）时互不串味。

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

fn cache() -> &'static Mutex<HashMap<(String, String), Value>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, String), Value>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `language_lines` 的覆盖项：`locale → group → key → 文本`。
///
/// 嵌套的 HashMap 是为了让查询不用给键分配字符串——`translate()` 每页会调
/// 几十次，`get(&str)` 直接命中。
#[derive(Debug, Clone, Default)]
pub struct Overrides(HashMap<String, HashMap<String, HashMap<String, String>>>);

impl Overrides {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, locale: &str, group: &str, key: &str, text: &str) {
        self.0
            .entry(locale.to_string())
            .or_default()
            .entry(group.to_string())
            .or_default()
            .insert(key.to_string(), text.to_string());
    }

    fn get(&self, locale: &str, group: &str, key: &str) -> Option<&String> {
        self.0.get(locale)?.get(group)?.get(key)
    }

    fn group_of(&self, locale: &str, group: &str) -> Option<&HashMap<String, String>> {
        self.0.get(locale)?.get(group)
    }
}

tokio::task_local! {
    /// 当前请求的覆盖项；不在请求里（控制台命令等）时为空。
    static SCOPED: Overrides;
}

/// 在 `future` 的作用域内提供覆盖项（中间件调用）。
pub async fn scope_overrides<F: Future>(overrides: Overrides, future: F) -> F::Output {
    SCOPED.scope(overrides, future).await
}

fn override_of(locale: &str, group: &str, key: &str) -> Option<String> {
    SCOPED
        .try_with(|overrides| overrides.get(locale, group, key).cloned())
        .ok()
        .flatten()
}

/// 语言别名（与 `config/locales.php` 对齐）。
pub fn normalize(locale: &str) -> &str {
    match locale {
        "zh_HANS_CN" => "zh_CN",
        "en_US" => "en",
        "ru" => "ru_RU",
        other => other,
    }
}

fn load(locale: &str, domain: &str) -> Option<Value> {
    let locale = normalize(locale).to_string();
    let key = (locale.clone(), domain.to_string());
    if let Ok(cache) = cache().lock()
        && let Some(value) = cache.get(&key)
    {
        return Some(value.clone());
    }
    let path = format!("resources/lang/{locale}/{domain}.yml");
    let content = std::fs::read_to_string(&path).ok()?;
    let parsed: serde_yaml::Value = serde_yaml::from_str(&content).ok()?;
    let value = serde_json::to_value(parsed).ok()?;
    if let Ok(mut cache) = cache().lock() {
        cache.insert(key, value.clone());
    }
    Some(value)
}

fn lookup<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for part in path {
        current = current.get(*part)?;
    }
    Some(current)
}

fn interpolate(text: &str, params: Option<&serde_json::Map<String, Value>>) -> String {
    let Some(params) = params else {
        return text.to_string();
    };
    let mut output = text.to_string();
    for (key, value) in params {
        let replacement = match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        output = output.replace(&format!(":{key}"), &replacement);
    }
    output
}

/// 解析 `domain.key.path`，返回原始 JSON 值（数组/对象也可）。
pub fn translate_value(
    locale: &str,
    key: &str,
    params: Option<&serde_json::Map<String, Value>>,
) -> Value {
    let (domain, rest) = key.split_once('.').unwrap_or((key, ""));
    let path: Vec<&str> = rest.split('.').filter(|part| !part.is_empty()).collect();
    let locales = [normalize(locale), "en", "zh_CN"];
    for candidate in locales {
        // 数据库覆盖优先（PHP 先 `Arr::set` 覆盖再取，等价于「命中即返回」）。
        if let Some(text) = override_of(candidate, domain, rest) {
            return Value::String(interpolate(&text, params));
        }
        if let Some(domain_value) = load(candidate, domain)
            && let Some(value) = lookup(&domain_value, &path)
        {
            return match value {
                Value::String(text) => Value::String(interpolate(text, params)),
                other => other.clone(),
            };
        }
    }
    Value::String(key.to_string())
}

/// 字符串形式（非字符串返回 JSON 文本）。
pub fn translate(
    locale: &str,
    key: &str,
    params: Option<&serde_json::Map<String, Value>>,
) -> String {
    match translate_value(locale, key, params) {
        Value::String(text) => text,
        other => other.to_string(),
    }
}

/// 带若干字符串参数的翻译（省掉调用点自己拼 `Map`）。
pub fn translate_params(locale: &str, key: &str, params: &[(&str, String)]) -> String {
    let mut map = serde_json::Map::new();
    for (name, value) in params {
        map.insert((*name).to_string(), Value::String(value.clone()));
    }

    translate(locale, key, Some(&map))
}


/// 生成 `/lang/<locale>.js` 的 JSON 主体（不转义 HTML）。
pub fn front_end_json(locale: &str) -> String {
    let locale = normalize(locale);
    let mut value = load(locale, "front-end").unwrap_or_else(|| Value::Object(Default::default()));
    apply_group_overrides(locale, "front-end", &mut value);

    serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string())
}

/// 把某一组的覆盖项按点号路径嵌回整棵树（PHP `Arr::set($lines, $key, $text)`）。
fn apply_group_overrides(locale: &str, group: &str, tree: &mut Value) {
    // 不在请求作用域内（控制台命令）时没有覆盖项，直接用 YAML 的内容。
    let _ = SCOPED.try_with(|overrides| {
        let Some(entries) = overrides.group_of(locale, group) else {
            return;
        };
        for (key, text) in entries {
            let path: Vec<&str> = key.split('.').filter(|part| !part.is_empty()).collect();
            set_nested(tree, &path, text);
        }
    });
}

fn set_nested(tree: &mut Value, path: &[&str], text: &str) {
    let Some((head, rest)) = path.split_first() else {
        *tree = Value::String(text.to_string());
        return;
    };

    if !tree.is_object() {
        *tree = Value::Object(serde_json::Map::new());
    }
    if let Value::Object(map) = tree {
        let entry = map.entry((*head).to_string()).or_insert(Value::Null);
        set_nested(entry, rest, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_known_key() {
        assert_eq!(translate("zh_CN", "auth.login.title", None), "登录");
    }

    #[test]
    fn interpolates_parameters() {
        let mut params = serde_json::Map::new();
        params.insert("sitename".to_string(), Value::String("Test".to_string()));
        assert!(translate("zh_CN", "auth.register.message", Some(&params)).contains("Test"));
    }

    #[test]
    fn aliases_resolve() {
        assert_eq!(normalize("zh_HANS_CN"), "zh_CN");
        assert_eq!(normalize("en_US"), "en");
    }

    #[test]
    fn unknown_key_returns_key() {
        assert_eq!(translate("zh_CN", "no.such.key", None), "no.such.key");
    }

    #[test]
    fn missing_parameter_stays_literal() {
        assert_eq!(
            translate("zh_CN", "auth.register.message", None),
            "欢迎使用 :sitename！"
        );
    }

    /// 覆盖项挂在任务局部变量上，所以这里必须跑在 `scope_overrides` 里。
    #[tokio::test]
    async fn database_overrides_win_over_yaml() {
        let mut overrides = Overrides::new();
        overrides.insert("zh_CN", "zzz", "k", "覆盖");
        overrides.insert("zh_CN", "front-end", "auth.login", "登录吧");

        let (translated, bundle) = scope_overrides(overrides, async {
            (
                translate("zh_CN", "zzz.k", None),
                front_end_json("zh_CN"),
            )
        })
        .await;

        assert_eq!(translated, "覆盖");

        let parsed: Value = serde_json::from_str(&bundle).expect("前端语言包应为合法 JSON");
        assert_eq!(parsed["auth"]["login"], "登录吧");
        // 同一组的其它键不受影响。
        assert!(parsed["auth"]["register"].is_string());

        // 作用域外没有覆盖项，回到 YAML。
        assert_eq!(translate("zh_CN", "zzz.k", None), "zzz.k");
    }
}
