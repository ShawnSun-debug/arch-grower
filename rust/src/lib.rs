//! arch-grower 的 Rust 后端。
//!
//! 与 Python 版的关系是「同一套状态语义的两个实现」：状态文件、命令面、
//! MCP 工具 schema 都必须逐项对齐，对齐由 `rust/tests/` 下的对拍用例守着。

pub mod dashboard;
pub mod archify_ir;
#[allow(unused_imports)]
pub mod focus;
pub mod invariants;
pub mod model;
pub mod ops;
pub mod records;
pub mod serve;
pub mod shadow;
pub mod state;
pub mod views;

pub mod mcp;

pub mod records_ops;
pub mod refs;

pub mod lifecycle;

pub mod subsystem;
pub mod doctor;
pub mod fork;
