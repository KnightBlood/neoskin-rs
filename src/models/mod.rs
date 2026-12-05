//! 数据行结构与表级查询。
//!
//! 全部走 laravel-rust 的查询构造器（`db::table` + `col(..)` 条件 + `values!` 写入），
//! 用 `db::FromRow` 把结果映射成结构体；**不再拼裸 SQL**，也不使用 `#[model]` 宏。
//!
//! 不用 `#[model]` 的原因：NeoSkin 的表结构由 PHP 版本定义，四端必须保持逐列一致
//! （尤其 `date_time` 的时间语义与 `tiny_integer` 的整数语义、`public` / `type` /
//! `group` / `key` 这些保留字列名）。宏按约定推导表名/列名与时间类型，反而要在每个
//! 字段上加注解，收益低于构造器；而构造器会自动按方言给标识符加引号，正好解决保留字。
//!
//! 构造器之外只有两类例外，都在注释里注明：
//! - `db::query!("SELECT 1")`：安装向导的连通性探测，没有表可查；
//! - `db::col("x") + n`：写入时的列自增表达式（等价于 SQL 的 `x = x + n`）。

pub mod closet;
pub mod communication;
pub mod language_line;
pub mod notification;
pub mod oauth;
pub mod option;
pub mod player;
pub mod report;
pub mod texture;
pub mod user;
