//! 让 Cargo 跟踪迁移目录的变化，重新编译时将最新 SQL 纳入 SQLx 的嵌入式迁移集。

/// 声明迁移目录是构建输入，添加迁移文件也会触发重新构建。
fn main() {
    println!("cargo:rerun-if-changed=../../migrations");
}
