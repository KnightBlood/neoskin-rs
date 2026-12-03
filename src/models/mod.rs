//! 数据行结构。
//!
//! 与 Go 端 `internal/model` 同构：**不做 ORM 映射**，只用 `db::FromRow` 把
//! 原生 SQL 的结果映射成结构体。原因是 NeoSkin 的表结构由 PHP 版本定义，
//! 四端必须保持逐列一致（尤其 `date_time` 与 `tiny_integer` 的语义），
//! 让 ORM 按约定推导表名/列名反而容易在方言之间产生偏差。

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
