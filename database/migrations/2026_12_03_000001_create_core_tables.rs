//! 核心表结构（与 PHP `2021_..._create_core_tables` 逐列对应）。
//!
//! 四端共用同一物理库，因此这里的列名、长度、可空性、默认值必须与
//! `NeoSkinGo/internal/db/schema.go`、`.NET` 与 `Spring` 的建表脚本一致。
//!
//! 用 `has_table` 兜底：在 PHP/Go 已经建好表的库上运行不会报错。

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    create_users(tx).await?;
    create_players(tx).await?;
    create_textures(tx).await?;
    create_options(tx).await?;
    create_user_closet(tx).await?;
    create_reports(tx).await?;
    create_notifications(tx).await?;
    create_jobs(tx).await?;
    create_language_lines(tx).await?;
    create_scopes(tx).await?;
    create_oauth_auth_codes(tx).await?;
    create_oauth_access_tokens(tx).await?;
    create_oauth_refresh_tokens(tx).await?;
    create_oauth_clients(tx).await?;
    create_oauth_personal_access_clients(tx).await?;
    create_communications(tx).await?;

    Ok(())
}

async fn create_users(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("users").await? {
        return Ok(());
    }

    tx.schema()
        .create("users", |table| {
            table.increments("uid");
            table.string("email").length(100);
            table.string("nickname").length(50).default("");
            table.string("locale").length(255).nullable();
            table.integer("score");
            table.integer("avatar").default(0);
            table.string("password").length(255);
            table.string("ip").length(45);
            table.boolean("is_dark_mode").default(false);
            table.integer("permission").default(0);
            table.date_time("last_sign_at");
            table.date_time("register_at");
            table.boolean("verified").default(false);
            table.string("verification_token").length(255).default("");
            table.string("remember_token").length(100).nullable();
        })
        .await
}

async fn create_players(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("players").await? {
        return Ok(());
    }

    tx.schema()
        .create("players", |table| {
            table.increments("pid");
            table.integer("uid");
            table.string("name").length(50);
            table.integer("tid_cape").default(0);
            table.date_time("last_modified");
            table.integer("tid_skin").default(-1);
        })
        .await
}

async fn create_textures(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("textures").await? {
        return Ok(());
    }

    tx.schema()
        .create("textures", |table| {
            table.increments("tid");
            table.string("name").length(50);
            table.string("type").length(10);
            table.string("hash").length(64);
            table.integer("size");
            table.integer("uploader");
            table.tiny_integer("public");
            table.date_time("upload_at");
            table.integer("likes").default(0);
        })
        .await
}

async fn create_options(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("options").await? {
        return Ok(());
    }

    tx.schema()
        .create("options", |table| {
            table.increments("id");
            table.string("option_name").length(50);
            table.text("option_value");
        })
        .await
}

async fn create_user_closet(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("user_closet").await? {
        return Ok(());
    }

    tx.schema()
        .create("user_closet", |table| {
            table.integer("user_uid");
            table.integer("texture_tid");
            table.text("item_name").nullable();
        })
        .await
}

async fn create_reports(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("reports").await? {
        return Ok(());
    }

    tx.schema()
        .create("reports", |table| {
            table.increments("id");
            table.integer("tid");
            table.integer("uploader");
            table.integer("reporter");
            table.text("reason");
            table.integer("status");
            table.date_time("report_at");
        })
        .await
}

async fn create_notifications(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("notifications").await? {
        return Ok(());
    }

    tx.schema()
        .create("notifications", |table| {
            table.string("id").length(36).primary();
            table.string("type").length(255);
            table.string("notifiable_type").length(255);
            table.big_integer("notifiable_id");
            table.text("data");
            table.timestamp("read_at").nullable();
            table.timestamp("created_at").nullable();
            table.timestamp("updated_at").nullable();
            table.index(["notifiable_type", "notifiable_id"]);
        })
        .await
}

async fn create_jobs(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("jobs").await? {
        return Ok(());
    }

    tx.schema()
        .create("jobs", |table| {
            table.big_increments("id");
            table.string("queue").length(255);
            table.text("payload");
            table.tiny_integer("attempts").unsigned();
            table.integer("reserved_at").unsigned().nullable();
            table.integer("available_at").unsigned();
            table.integer("created_at").unsigned();
            table.index(["queue"]);
        })
        .await
}

async fn create_language_lines(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("language_lines").await? {
        return Ok(());
    }

    tx.schema()
        .create("language_lines", |table| {
            table.increments("id");
            table.string("group").length(255);
            table.string("key").length(255);
            table.text("text");
            table.timestamp("created_at").nullable();
            table.timestamp("updated_at").nullable();
            table.index(["group"]);
        })
        .await
}

async fn create_scopes(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("scopes").await? {
        return Ok(());
    }

    tx.schema()
        .create("scopes", |table| {
            table.increments("id");
            table.string("name").length(255);
            table.string("description").length(255);
            table.unique(["name"]);
        })
        .await
}

async fn create_oauth_auth_codes(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("oauth_auth_codes").await? {
        return Ok(());
    }

    tx.schema()
        .create("oauth_auth_codes", |table| {
            table.string("id").length(100).primary();
            table.big_integer("user_id").unsigned();
            table.big_integer("client_id").unsigned();
            table.text("scopes").nullable();
            table.boolean("revoked");
            table.date_time("expires_at").nullable();
            table.index(["user_id"]);
        })
        .await
}

async fn create_oauth_access_tokens(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("oauth_access_tokens").await? {
        return Ok(());
    }

    tx.schema()
        .create("oauth_access_tokens", |table| {
            table.string("id").length(100).primary();
            table.big_integer("user_id").unsigned().nullable();
            table.big_integer("client_id").unsigned();
            table.string("name").length(255).nullable();
            table.text("scopes").nullable();
            table.boolean("revoked");
            table.timestamp("created_at").nullable();
            table.timestamp("updated_at").nullable();
            table.date_time("expires_at").nullable();
            table.index(["user_id"]);
        })
        .await
}

async fn create_oauth_refresh_tokens(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("oauth_refresh_tokens").await? {
        return Ok(());
    }

    tx.schema()
        .create("oauth_refresh_tokens", |table| {
            table.string("id").length(100).primary();
            table.string("access_token_id").length(100);
            table.boolean("revoked");
            table.date_time("expires_at").nullable();
            table.index(["access_token_id"]);
        })
        .await
}

async fn create_oauth_clients(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("oauth_clients").await? {
        return Ok(());
    }

    tx.schema()
        .create("oauth_clients", |table| {
            table.big_increments("id");
            table.big_integer("user_id").unsigned().nullable();
            table.string("name").length(255);
            table.string("secret").length(100).nullable();
            table.string("provider").length(255).nullable();
            table.text("redirect");
            table.boolean("personal_access_client");
            table.boolean("password_client");
            table.boolean("revoked");
            table.timestamp("created_at").nullable();
            table.timestamp("updated_at").nullable();
            table.index(["user_id"]);
        })
        .await
}

async fn create_oauth_personal_access_clients(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("oauth_personal_access_clients").await? {
        return Ok(());
    }

    tx.schema()
        .create("oauth_personal_access_clients", |table| {
            table.big_increments("id");
            table.big_integer("client_id").unsigned();
            table.timestamp("created_at").nullable();
            table.timestamp("updated_at").nullable();
        })
        .await
}

async fn create_communications(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("communications").await? {
        return Ok(());
    }

    tx.schema()
        .create("communications", |table| {
            table.big_increments("id");
            table.integer("author_id").unsigned().nullable();
            table.string("legacy_key").length(100).nullable();
            table.string("delivery_token").length(32).nullable();
            table.string("title").length(100);
            table.string("kind").length(16).default("announcement");
            table.string("status").length(16).default("draft");
            table.string("locale").length(20).default("");
            table.string("editor").length(16).default("blocks");
            table.text("source").nullable();
            table.text("blocks").nullable();
            table.text("audience").nullable();
            table.timestamp("published_at").nullable();
            table.timestamp("created_at").nullable();
            table.timestamp("updated_at").nullable();
            table.unique(["legacy_key"]);
            table.index(["status"]);
        })
        .await
}
