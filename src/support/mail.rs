//! 邮件发送（PHP `Mail::to()->send()` 的最小等价物）。
//!
//! 配置沿用 Laravel 的环境变量：`MAIL_HOST` / `MAIL_PORT` / `MAIL_USERNAME` /
//! `MAIL_PASSWORD` / `MAIL_ENCRYPTION` / `MAIL_FROM_ADDRESS` / `MAIL_FROM_NAME`。
//! 未配置 `MAIL_HOST` 时返回错误（与 Go 的降级行为一致），调用方据此返回
//! `auth.forgot.failed` 之类的提示。

use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

fn env_or(key: &str, fallback: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// 是否配置了 SMTP（PHP 用 `config('mail.default')` 判断）。
pub fn configured() -> bool {
    !std::env::var("MAIL_HOST")
        .map(|value| value.trim().is_empty())
        .unwrap_or(true)
}

/// 发送一封 HTML 邮件。
pub async fn send(to: &str, subject: &str, html: &str) -> Result<(), String> {
    if !configured() {
        return Err("mail transport is not configured".to_string());
    }

    let host = env_or("MAIL_HOST", "");
    let port: u16 = env_or("MAIL_PORT", "587").parse().unwrap_or(587);
    let username = std::env::var("MAIL_USERNAME").unwrap_or_default();
    let password = std::env::var("MAIL_PASSWORD").unwrap_or_default();
    let from_address = env_or("MAIL_FROM_ADDRESS", "hello@example.com");
    let from_name = env_or("MAIL_FROM_NAME", "NeoSkin");
    let encryption = env_or("MAIL_ENCRYPTION", "").to_ascii_lowercase();

    let from: Mailbox = format!("{from_name} <{from_address}>")
        .parse()
        .map_err(|error: lettre::address::AddressError| error.to_string())?;
    let recipient: Mailbox = to
        .parse()
        .map_err(|error: lettre::address::AddressError| error.to_string())?;

    let message = Message::builder()
        .from(from)
        .to(recipient)
        .subject(subject)
        .header(ContentType::TEXT_HTML)
        .body(html.to_string())
        .map_err(|error| error.to_string())?;

    // 465 走隐式 TLS，其余走 STARTTLS（交由 lettre 的 TLS 层自动升级）。
    let implicit_tls = encryption == "ssl" || encryption == "tls" || port == 465;
    let mut builder = if implicit_tls {
        AsyncSmtpTransport::<Tokio1Executor>::relay(&host).map_err(|error| error.to_string())?
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host)
            .map_err(|error| error.to_string())?
    };
    builder = builder.port(port);
    if !username.is_empty() {
        builder = builder.credentials(Credentials::new(username, password));
    }

    let mailer = builder.build();
    mailer
        .send(message)
        .await
        .map_err(|error| error.to_string())?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::configured;

    #[test]
    fn reports_unconfigured_transport() {
        // 测试环境没有 MAIL_HOST，`configured()` 必须是 false。
        if std::env::var("MAIL_HOST").is_err() {
            assert!(!configured());
        }
    }
}
