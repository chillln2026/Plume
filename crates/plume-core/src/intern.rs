use lasso::{Spur, ThreadedRodeo};

/// Globally interned string identifier for low-memory deduplication of repeated cell text.
pub type InternedStr = Spur;

/// Thread-safe string interner backed by `lasso::ThreadedRodeo`.
#[derive(Debug, Default)]
pub struct StringInterner {
    rodeo: ThreadedRodeo,
}

impl StringInterner {
    pub fn new() -> Self {
        Self {
            rodeo: ThreadedRodeo::default(),
        }
    }

    #[inline]
    pub fn intern(&self, text: &str) -> InternedStr {
        self.rodeo.get_or_intern(text)
    }

    #[inline]
    pub fn resolve(&self, key: InternedStr) -> &str {
        self.rodeo.resolve(&key)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.rodeo.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rodeo.is_empty()
    }
}
