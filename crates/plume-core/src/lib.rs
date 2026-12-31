pub mod error;
pub mod intern;
pub mod style;
pub mod undo;
pub mod wal;

pub use error::{PlumeError, PlumeResult};
pub use intern::{InternedStr, StringInterner};
pub use style::{
    BorderEdge, BorderLineStyle, Borders, CHINESE_FONT_SIZES, CellStyle, ColorRgb,
    HorizontalAlign, StyleId, StylePool, VerticalAlign, chinese_font_size_to_tenth_pt,
    format_font_size_label,
};
pub use undo::{BatchCommand, Command, UndoStack};
pub use wal::{WalJournal, WalRecord};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_pool_deduplicates_and_modifies() {
        let mut pool = StylePool::new();
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.get(StyleId::DEFAULT).font_family, "SimSun");
        assert_eq!(pool.get(StyleId::DEFAULT).font_size_tenth_pt, 110);

        let bold_id = pool.modify(StyleId::DEFAULT, |s| s.bold = true);
        let bold_id_again = pool.modify(StyleId::DEFAULT, |s| s.bold = true);
        assert_eq!(bold_id, bold_id_again);
        assert_eq!(pool.len(), 2);
        assert!(pool.get(bold_id).bold);
        assert!(!pool.get(StyleId::DEFAULT).bold);
    }

    #[test]
    fn color_rgb_hex_roundtrip() {
        let green = ColorRgb::from_hex("#1D6F42").unwrap();
        assert_eq!(green, ColorRgb::EXCEL_GREEN);
        assert_eq!(green.to_hex_rgb(), "#1D6F42");
        assert_eq!(green.to_argb_hex(), "FF1D6F42");
    }

    #[test]
    fn chinese_font_size_mapping() {
        assert_eq!(chinese_font_size_to_tenth_pt("五号"), Some(105));
        assert_eq!(chinese_font_size_to_tenth_pt("小四"), Some(120));
        assert_eq!(chinese_font_size_to_tenth_pt("四号"), Some(140));
        assert_eq!(format_font_size_label(105, true), "五号");
        assert_eq!(format_font_size_label(110, false), "11");
    }

    #[derive(Debug)]
    struct AddCmd(i32);

    impl Command<i32> for AddCmd {
        fn label(&self) -> &str {
            "add"
        }
        fn execute(&mut self, target: &mut i32) -> anyhow::Result<()> {
            *target += self.0;
            Ok(())
        }
        fn undo(&mut self, target: &mut i32) -> anyhow::Result<()> {
            *target -= self.0;
            Ok(())
        }
    }

    #[test]
    fn undo_stack_tracks_history_and_dirty_state() {
        let mut value = 10;
        let mut stack = UndoStack::new(100);
        assert!(!stack.is_dirty());

        stack.execute(Box::new(AddCmd(5)), &mut value).unwrap();
        assert_eq!(value, 15);
        assert!(stack.is_dirty());

        stack.undo(&mut value).unwrap();
        assert_eq!(value, 10);
        assert!(!stack.is_dirty());

        stack.redo(&mut value).unwrap();
        assert_eq!(value, 15);
        stack.mark_saved();
        assert!(!stack.is_dirty());

        let batch = BatchCommand::new(
            "batch",
            vec![Box::new(AddCmd(2)), Box::new(AddCmd(3))],
        );
        stack.execute(Box::new(batch), &mut value).unwrap();
        assert_eq!(value, 20);
        stack.undo(&mut value).unwrap();
        assert_eq!(value, 15);
        assert!(!stack.is_dirty());
    }

    #[test]
    fn wal_journal_append_read_and_checkpoint() {
        let tmp = std::env::temp_dir().join(format!(
            "plume_wal_test_{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);

        let mut wal = WalJournal::open(&tmp).unwrap();
        wal.append("doc-1", "set_cell", serde_json::json!({"cell": "A1", "val": "42"}))
            .unwrap();
        wal.append("doc-1", "set_cell", serde_json::json!({"cell": "A2", "val": "=A1*2"}))
            .unwrap();

        let records = wal.read_all().unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].seq, 1);
        assert_eq!(records[1].op, "set_cell");

        wal.checkpoint_clear().unwrap();
        assert!(wal.read_all().unwrap().is_empty());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn string_interner_deduplicates() {
        let interner = StringInterner::new();
        let a = interner.intern("华东大区");
        let b = interner.intern("华东大区");
        assert_eq!(a, b);
        assert_eq!(interner.resolve(a), "华东大区");
        assert_eq!(interner.len(), 1);
    }
}
