//! SMTP 邮件 transport（对接框架 `laravel::mail`）。
//!
//! 发送走框架的 `mail::to(...).send(Message)` 门面；这里只提供驱动名
//! `"smtp"` 的 [`Transport`] 实现：把框架渲染好的 `Email` 按 MAIL_* 配置
//! 用 lettre 投递。未配置 `MAIL_HOST` 时返回明确错误（与旧实现一致），
//! 调用方据此返回 `auth.forgot.failed` 之类的提示。
//!
//! MAIL_* 配置在装配阶段从框架 `Env` 捕获（覆盖 .env 与进程环境），测试
//! 没有装配阶段时回退读进程环境变量。与旧实现一致：正文按 text/html 发送。

use std::sync::OnceLock;

use laravel::mail::{Email, SentMessage, Transport};
use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

/// SMTP 投递配置。
#[derive(Debug, Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub encryption: String,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// 装配阶段捕获 MAIL_* 配置（框架 `Env` 已合并 .env 与进程环境）。
pub fn capture_env(env: &laravel::config::Env) {
    let _ = SETTINGS.set(Settings {
        host: env
            .get::<String>("MAIL_HOST")
            .unwrap_or_default()
            .trim()
            .to_string(),
        port: env.get::<u16>("MAIL_PORT").unwrap_or(587),
        username: env
            .get::<String>("MAIL_USERNAME")
            .unwrap_or_default()
            .trim()
            .to_string(),
        password: env
            .get::<String>("MAIL_PASSWORD")
            .unwrap_or_default()
            .trim()
            .to_string(),
        encryption: env
            .get::<String>("MAIL_ENCRYPTION")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase(),
    });
}

fn settings() -> Settings {
    SETTINGS.get().cloned().unwrap_or(Settings {
        host: std::env::var("MAIL_HOST")
            .unwrap_or_default()
            .trim()
            .to_string(),
        port: std::env::var("MAIL_PORT")
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(587),
        username: std::env::var("MAIL_USERNAME").unwrap_or_default(),
        password: std::env::var("MAIL_PASSWORD").unwrap_or_default(),
        encryption: std::env::var("MAIL_ENCRYPTION")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase(),
    })
}

/// 是否配置了 SMTP（PHP `config('mail.default')` 的判断）。
pub fn configured() -> bool {
    !settings().host.is_empty()
}

/// 驱动名 `"smtp"` 的框架邮件 transport。
pub struct SmtpTransport;

fn custom(message: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(message.to_string())
}

impl Transport for SmtpTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let settings = settings();
        if settings.host.is_empty() {
            return Err(custom("mail transport is not configured"));
        }

        let from: Mailbox = Mailbox::new(
            email.from().name().map(str::to_string),
            email.from().email().parse().map_err(custom)?,
        );
        let mut builder = Message::builder().from(from);
        for address in email.to().iter().chain(email.cc()).chain(email.bcc()) {
            let mailbox: Mailbox = address.email().parse().map_err(custom)?;
            builder = builder.to(mailbox);
        }
        let message = builder
            .subject(email.subject())
            .header(ContentType::TEXT_HTML)
            .body(email.html().unwrap_or_default().to_string())
            .map_err(custom)?;

        // 465 走隐式 TLS，其余走 STARTTLS（交由 lettre 的 TLS 层自动升级）。
        let implicit_tls =
            settings.encryption == "ssl" || settings.encryption == "tls" || settings.port == 465;
        let mut builder = if implicit_tls {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.host).map_err(custom)?
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&settings.host).map_err(custom)?
        };
        builder = builder.port(settings.port);
        if !settings.username.is_empty() {
            builder = builder.credentials(Credentials::new(
                settings.username.clone(),
                settings.password.clone(),
            ));
        }

        let mailer = builder.build();
        mailer.send(message).await.map_err(custom)?;

        Ok(SentMessage::default())
    }
}

#[cfg(test)]
mod tests {
    use super::{configured, settings};

    #[test]
    fn reports_unconfigured_transport() {
        // 测试环境没有 MAIL_HOST，`configured()` 必须是 false。
        if std::env::var("MAIL_HOST").is_err() {
            assert!(!configured());
            assert!(settings().host.is_empty());
        }
    }
}
