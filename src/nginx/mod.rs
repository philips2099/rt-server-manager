//! Nginx 领域模块：版本登记、目录检测、配置文件与运行时实例管理。
//!
//! RT 采用单实例运行模式：同一时间只管理一个由 RT 启动的 Nginx 进程。

pub mod config;
pub mod detector;
pub mod manager;
pub mod model;
pub mod runtime;
