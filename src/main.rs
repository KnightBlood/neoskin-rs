//! NeoSkin 的 Laravel for Rust 入口。

fn main() -> std::process::ExitCode {
    neoskin_rs::configure().run()
}
