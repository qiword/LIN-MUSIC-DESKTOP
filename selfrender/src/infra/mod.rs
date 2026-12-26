//! 基础设施层：共享线程池、通用编解码与文本工具。
//!
//! - [`task`]：后台阻塞任务线程池；
//! - [`codec`]：base64 / hex / md5 / random bytes 共用实现；
//! - [`text`]：JSON 字符串字面量编码。

pub mod codec;
pub mod task;
pub mod text;
