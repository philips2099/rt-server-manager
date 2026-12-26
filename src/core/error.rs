//! 统一错误类型：所有对外错误都携带上下文，避免只显示「失败」这类无法定位的信息。

use std::fmt;

#[derive(Debug)]
pub enum AppError {
    /// 文件系统操作失败。
    Io {
        context: String,
        source: std::io::Error,
    },
    /// JSON 序列化或反序列化失败。
    Json {
        context: String,
        source: serde_json::Error,
    },
    /// 配置内容不合法或程序状态不满足前提。
    Config { message: String },
    /// Win32 API 调用失败，错误码来自 GetLastError。
    Windows {
        context: String,
        source: std::io::Error,
    },
}

impl AppError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    pub fn json(context: impl Into<String>, source: serde_json::Error) -> Self {
        Self::Json {
            context: context.into(),
            source,
        }
    }

    pub fn config(message: impl Into<String>) -> Self {
        Self::Config {
            message: message.into(),
        }
    }

    /// 使用 GetLastError 的返回值构造 Win32 错误。
    pub fn win32(context: impl Into<String>) -> Self {
        Self::Windows {
            context: context.into(),
            source: std::io::Error::last_os_error(),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { context, source } => write!(f, "{context}：{source}"),
            Self::Json { context, source } => write!(f, "{context}：{source}"),
            Self::Config { message } => write!(f, "配置错误：{message}"),
            Self::Windows { context, source } => write!(f, "{context}：{source}"),
        }
    }
}

impl std::error::Error for AppError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } | Self::Windows { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            Self::Config { .. } => None,
        }
    }
}

pub type AppResult<T> = Result<T, AppError>;
