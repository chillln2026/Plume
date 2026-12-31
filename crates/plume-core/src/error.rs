//! Plume Office 公共错误定义模块。

use thiserror::Error;

/// Plume Office 核心错误类型。
#[derive(Debug, Error)]
pub enum PlumeError {
    /// 文件或流读写错误。
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),

    /// JSON 序列化或反序列化错误。
    #[error("序列化错误: {0}")]
    Serde(#[from] serde_json::Error),

    /// 非法单元格坐标。
    #[error("无效单元格坐标: row={row}, col={col}")]
    InvalidCoord { row: u32, col: u32 },

    /// 公式解析或求值错误。
    #[error("公式错误: {0}")]
    Formula(String),

    /// OOXML 编解码错误。
    #[error("OOXML 格式错误: {0}")]
    Ooxml(String),

    /// 文档结构或排版错误。
    #[error("文档错误: {0}")]
    Document(String),
}

/// Plume Office 统一结果别名。
pub type PlumeResult<T> = Result<T, PlumeError>;
