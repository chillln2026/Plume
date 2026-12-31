//! 线程安全字符串驻留池，用于高重复度表格文本的低内存去重。

use lasso::{Spur, ThreadedRodeo};

/// 全局驻留字符串句柄。
pub type InternedStr = Spur;

/// 基于 `lasso::ThreadedRodeo` 的线程安全字符串驻留池。
#[derive(Debug, Default)]
pub struct StringInterner {
    rodeo: ThreadedRodeo,
}

impl StringInterner {
    /// 创建空字符串驻留池。
    pub fn new() -> Self {
        Self {
            rodeo: ThreadedRodeo::default(),
        }
    }

    /// 驻留字符串并返回紧凑句柄。
    #[inline]
    pub fn intern(&self, text: &str) -> InternedStr {
        self.rodeo.get_or_intern(text)
    }

    /// 根据句柄解析原始字符串切片。
    #[inline]
    pub fn resolve(&self, key: InternedStr) -> &str {
        self.rodeo.resolve(&key)
    }

    /// 返回当前已驻留的唯一字符串数量。
    #[inline]
    pub fn len(&self) -> usize {
        self.rodeo.len()
    }

    /// 判断驻留池是否为空。
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rodeo.is_empty()
    }
}
