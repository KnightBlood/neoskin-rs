//! NeoSkin — Laravel for Rust 版本。
//!
//! 迁移策略与 Go 侧一致：**保留业务与数据层，替换框架外壳**。
//! 旧实现完整保存在 `src-legacy-suprnova/`，逐模块对照移植。

pub mod http;
pub mod routes;
pub mod support;

use laravel::foundation::ApplicationBuilder;
use laravel::Application;

/// 装配应用：路由、健康检查、后续的数据库/会话/校验。
pub fn configure() -> ApplicationBuilder {
    Application::configure().with_routing(|routing, _| {
        routing
            .web(routes::web)
            .health("/__neoskin/health");
    })
}

/// 创建应用实例（测试用）。
pub fn create() -> Application {
    configure().create()
}
