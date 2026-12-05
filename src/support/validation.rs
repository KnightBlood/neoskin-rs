//! 校验消息与 422 响应（与 Laravel `ValidationException` 的输出一致）。
//!
//! 文案来自 `resources/lang/<locale>/validation.yml`；`:attribute` 使用
//! `validation.attributes` 里的友好名称，其余占位符按 key/value 传入。
//!
//! 规则判定交给框架 `laravel::validation`：输入类型 `#[laravel::input]` +
//! 手写 `impl ValidatesRequest`，在 `rules(&self, request, ..)` 里用 [`Vr`]
//! 按 locale 构建规则，处理器用 `request.validate::<T>().await?` 完成校验；
//! 失败时框架渲染出与本模块 [`failed`] 相同形状的 422 JSON。

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::support::i18n;
use laravel::validation::{Rule, Rules};

/// `validation.<rule>`，并把 `:attribute` 换成友好名称。
pub fn message(locale: &str, rule: &str, field: &str, pairs: &[(&str, &str)]) -> String {
    let attribute = i18n::translate(locale, &format!("validation.attributes.{field}"), None);
    let attribute = if attribute == format!("validation.attributes.{field}") {
        field.to_string()
    } else {
        attribute
    };

    let mut params = Map::new();
    params.insert("attribute".to_string(), Value::String(attribute));
    for (key, value) in pairs {
        params.insert((*key).to_string(), Value::String((*value).to_string()));
    }

    i18n::translate(locale, &format!("validation.{rule}"), Some(&params))
}

pub fn required(locale: &str, field: &str) -> String {
    message(locale, "required", field, &[])
}

pub fn email(locale: &str, field: &str) -> String {
    message(locale, "email", field, &[])
}

pub fn unique(locale: &str, field: &str) -> String {
    message(locale, "unique", field, &[])
}

pub fn min_string(locale: &str, field: &str, min: usize) -> String {
    message(locale, "min.string", field, &[("min", &min.to_string())])
}

pub fn max_string(locale: &str, field: &str, max: usize) -> String {
    message(locale, "max.string", field, &[("max", &max.to_string())])
}

pub fn captcha(locale: &str, recaptcha: bool) -> String {
    if recaptcha {
        message(locale, "recaptcha", "captcha", &[])
    } else {
        message(locale, "captcha", "captcha", &[])
    }
}

/// 复刻 Laravel `required|min:N|max:M` 的字符串规则：空值只报 required。
pub fn password_message(
    locale: &str,
    field: &str,
    value: &str,
    min: usize,
    max: usize,
) -> Option<String> {
    let length = value.chars().count();

    if value.is_empty() {
        return Some(required(locale, field));
    }
    if length < min {
        return Some(min_string(locale, field, min));
    }
    if length > max {
        return Some(max_string(locale, field, max));
    }

    None
}

/// 生成 422：`{"message": "...", "errors": {"field": ["..."]}}`。
pub fn failed(errors: Map<String, Value>) -> Response {
    let mut fields: Vec<&String> = errors.keys().collect();
    fields.sort();

    let mut total = 0usize;
    let mut first = String::new();
    for field in &fields {
        if let Some(messages) = errors.get(*field).and_then(Value::as_array)
            && !messages.is_empty()
        {
            total += messages.len();
            if first.is_empty() {
                first = messages[0].as_str().unwrap_or_default().to_string();
            }
        }
    }

    if total > 1 {
        let plural = if total - 1 == 1 { "error" } else { "errors" };
        first = format!("{first} (and {} more {plural})", total - 1);
    }

    Json(json!({ "message": first, "errors": errors })).with_status(422)
}

/// 单字段失败的便捷构造。
pub fn one(field: &str, message: String) -> Response {
    let mut errors = Map::new();
    errors.insert(field.to_string(), json!([message]));

    failed(errors)
}

// ---------------------------------------------------------------------------
// 框架校验规则的按请求构建器
// ---------------------------------------------------------------------------

/// 按当前请求的 locale 构建框架校验规则。
///
/// 规则判定、隐式规则短路（required 失败后同字段其余规则不再执行）、错误
/// 收集与 422 JSON 渲染都由 `laravel::validation` 完成；文案仍由 [`message`]
/// 从语言包生成，因此 422 文本与手写校验逐字相同。
pub struct Vr {
    locale: String,
}

impl Vr {
    pub fn for_request(request: &Request) -> Self {
        Self {
            locale: crate::support::locale::resolve(request, request.session().ok()),
        }
    }

    fn text(&self, rule: &str, field: &str, pairs: &[(&str, &str)]) -> String {
        message(&self.locale, rule, field, pairs)
    }

    /// `required`
    pub fn required(&self, field: &str) -> Rule {
        Rule::required().message(self.text("required", field, &[]))
    }

    /// `email`
    pub fn email(&self, field: &str) -> Rule {
        Rule::email().message(self.text("email", field, &[]))
    }

    /// 字符串语义的 `min:N`（按字符数计，等价 PHP `mb_strlen`）。
    pub fn min_string(&self, field: &str, min: usize) -> Rule {
        Rule::min_length(min).message(self.text("min.string", field, &[("min", &min.to_string())]))
    }

    /// 字符串语义的 `max:N`。
    pub fn max_string(&self, field: &str, max: usize) -> Rule {
        Rule::max_length(max).message(self.text("max.string", field, &[("max", &max.to_string())]))
    }

    /// 字符串语义的 `size:N`：min+max 两条规则夹出精确长度，共用同一文案。
    pub fn size_string(&self, field: &str, size: usize) -> [Rule; 2] {
        let text = self.text("size.string", field, &[("size", &size.to_string())]);
        [
            Rule::min_length(size).message(text.clone()),
            Rule::max_length(size).message(text),
        ]
    }

    /// `required_if:<other>,<value>`（`:other`/`:value` 占位符由框架填充）
    pub fn required_if(&self, field: &str, other: &str, value: &str) -> Rule {
        Rule::required_if(other, value).message(self.text(
            "required_if",
            field,
            &[("other", other), ("value", value)],
        ))
    }

    /// `in:a,b,c`
    pub fn in_list(&self, field: &str, values: &[&str]) -> Rule {
        Rule::one_of(values.iter().copied()).message(self.text("in", field, &[]))
    }

    /// `confirmed`（同字段的 `<field>_confirmation`）
    pub fn confirmed(&self, field: &str) -> Rule {
        Rule::confirmed().message(self.text("confirmed", field, &[]))
    }

    /// `url`（http/https）
    pub fn url(&self, field: &str) -> Rule {
        Rule::url(["http", "https"]).message(self.text("url", field, &[]))
    }

    /// `unique:<table>,<column>`
    pub fn unique(&self, field: &str, table: &str, column: &str) -> Rule {
        Rule::unique_in::<String>(table, column)
            .message(self.text("unique", field, &[]))
            .into()
    }

    /// `Rule::unique(..)->ignore(..)`：排除 `ignore_column` 等于 `ignore` 的行
    /// （编辑自身资料时放行原值）。
    pub fn unique_ignoring(
        &self,
        field: &str,
        table: &str,
        column: &str,
        ignore_column: &str,
        ignore: i64,
    ) -> Rule {
        Rule::unique_in::<String>(table, column)
            .ignore(ignore)
            .ignore_column(ignore_column)
            .message(self.text("unique", field, &[]))
            .into()
    }

    /// `exists:<table>,<column>`
    pub fn exists(&self, field: &str, table: &str, column: &str) -> Rule {
        Rule::exists_in::<i64>(table, column)
            .message(self.text("exists", field, &[]))
            .into()
    }

    /// 把一段判定包成规则（入参为字段值，返回 `Ok(Some(message))` 即失败），
    /// 对应 PHP 里以规则对象形式挂进 rules 数组的校验（如 `Rules\PlayerName`）。
    pub fn func<F, E>(&self, check: F) -> Rule
    where
        F: Fn(
                String,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<Option<String>, E>> + Send>,
            > + Send
            + Sync
            + 'static,
        E: std::fmt::Display + Send + 'static,
    {
        func(check)
    }
}

/// 把一段判定包成框架规则（入参为字段值，返回 `Ok(Some(message))` 即失败）。
pub fn func<F, E>(check: F) -> Rule
where
    F: Fn(
            String,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<String>, E>> + Send>>
        + Send
        + Sync
        + 'static,
    E: std::fmt::Display + Send + 'static,
{
    Rule::custom(FuncRule {
        check: Box::new(move |value| {
            let future = check(value);
            Box::pin(async move {
                match future.await {
                    Ok(None) => Ok(None),
                    Ok(Some(message)) => Ok(Some(message)),
                    Err(error) => Err(error.to_string()),
                }
            })
                as std::pin::Pin<
                    Box<dyn std::future::Future<Output = Result<Option<String>, String>> + Send>,
                >
        }),
    })
}

/// [`Vr::func`] 的判定闭包：入参为字段值，返回 `Ok(Some(message))` 即失败。
pub type FuncCheck = Box<
    dyn Fn(
            String,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Option<String>, String>> + Send>,
        > + Send
        + Sync,
>;

/// [`Vr::func`] 的规则实现：闭包返回 `Ok(Some(message))` 即失败。
struct FuncRule {
    check: FuncCheck,
}

impl laravel::validation::ValidationRule for FuncRule {
    async fn validate(
        &self,
        field: &laravel::validation::Field<'_>,
    ) -> Result<(), laravel::validation::RuleError> {
        let value = field
            .value
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string();
        match (self.check)(value).await {
            Ok(None) => Ok(()),
            Ok(Some(message)) => Err(laravel::validation::RuleError::invalid(message)),
            Err(error) => Err(laravel::validation::RuleError::invalid(error)),
        }
    }
}

/// 供 `impl ValidatesRequest` 快速构建字段规则。
pub fn rules() -> Rules {
    Rules::new()
}

#[cfg(test)]
mod tests {
    use super::{message, password_message};

    #[test]
    fn renders_localized_required() {
        let text = message("zh_CN", "required", "email", &[]);
        assert!(text.contains("邮箱"), "{text}");
        assert!(!text.contains(":attribute"), "{text}");
    }

    #[test]
    fn password_rules_follow_laravel_order() {
        assert!(password_message("zh_CN", "password", "", 8, 32).is_some());
        let short = password_message("zh_CN", "password", "abc", 8, 32).unwrap();
        assert!(short.contains('8'), "{short}");
        assert!(password_message("zh_CN", "password", "abcdefgh", 8, 32).is_none());
    }
}
