pub mod error;
pub mod intern;
pub mod metafile;
pub mod ooxml_chart;
pub mod style;
pub mod undo;
pub mod wal;

pub use error::{PlumeError, PlumeResult};
pub use intern::{InternedStr, StringInterner};
pub use metafile::{is_metafile_bytes, rasterize_metafile_to_png};
pub use ooxml_chart::{
    ChartGrouping, ChartKind, ChartSeries, ChartSpec, parse_ods_chart_xml, parse_ooxml_chart_xml,
    render_chart_to_svg,
};
pub use style::{
    BorderEdge, BorderLineStyle, Borders, CHINESE_FONT_SIZES, CellStyle, ColorRgb,
    HorizontalAlign, StyleId, StylePool, VerticalAlign, chinese_font_size_to_tenth_pt,
    format_font_size_label,
};
pub use undo::{BatchCommand, Command, UndoStack};
pub use wal::{WalJournal, WalRecord};

/// 常用办公词汇简繁单字互转表（零外部依赖，同时服务电子表格与文字处理「审阅 -> 简繁转换」）。
pub fn convert_zh_script(input: &str, to_traditional: bool) -> String {
    const PAIRS: &[(char, char)] = &[
        ('报', '報'), ('销', '銷'), ('总', '總'), ('计', '計'), ('汇', '匯'),
        ('表', '錶'), ('格', '格'), ('数', '數'), ('据', '據'), ('区', '區'),
        ('域', '域'), ('产', '產'), ('业', '業'), ('务', '務'), ('财', '財'),
        ('经', '經'), ('济', '濟'), ('费', '費'), ('实', '實'), ('现', '現'),
        ('发', '發'), ('展', '展'), ('华', '華'), ('东', '東'), ('国', '國'),
        ('际', '際'), ('开', '開'), ('关', '關'), ('门', '門'), ('间', '間'),
        ('时', '時'), ('电', '電'), ('脑', '腦'), ('软', '軟'), ('体', '體'),
        ('系', '係'), ('统', '統'), ('网', '網'), ('络', '絡'), ('页', '頁'),
        ('边', '邊'), ('纸', '紙'), ('张', '張'), ('设', '設'), ('置', '置'),
        ('图', '圖'), ('标', '標'), ('题', '題'), ('注', '註'), ('释', '釋'),
        ('审', '審'), ('阅', '閱'), ('视', '視'), ('显', '顯'), ('护', '護'),
        ('锁', '鎖'), ('编', '編'), ('辑', '輯'), ('删', '刪'), ('复', '複'),
        ('项', '項'), ('筛', '篩'), ('选', '選'), ('冻', '凍'), ('结', '結'),
        ('合', '合'), ('并', '併'), ('单', '單'), ('价', '價'), ('额', '額'),
        ('达', '達'), ('优', '優'), ('备', '備'), ('份', '份'), ('档', '檔'),
        ('录', '錄'), ('进', '進'), ('退', '退'), ('运', '運'), ('营', '營'),
        ('预', '預'), ('算', '算'), ('执', '執'), ('研', '研'), ('云', '雲'),
        ('基', '基'), ('础', '礎'), ('施', '施'), ('教', '教'), ('专', '專'),
        ('个', '個'), ('企', '企'), ('万', '萬'), ('亿', '億'), ('转', '轉'),
        ('简', '簡'), ('繁', '繁'), ('换', '換'), ('查', '查'), ('找', '找'),
        ('替', '替'), ('错', '錯'), ('误', '誤'), ('检', '檢'), ('验', '驗'),
        ('证', '證'), ('书', '書'), ('号', '號'), ('码', '碼'), ('线', '線'),
        ('栏', '欄'), ('窗', '窗'), ('节', '節'), ('点', '點'), ('处', '處'),
        ('理', '理'), ('资', '資'), ('源', '源'), ('说', '說'), ('话', '話'),
        ('请', '請'), ('议', '議'), ('论', '論'), ('评', '評'), ('记', '記'),
        ('订', '訂'), ('货', '貨'), ('质', '質'), ('量', '量'), ('规', '規'),
        ('范', '範'), ('则', '則'), ('条', '條'), ('样', '樣'), ('类', '類'),
        ('别', '別'), ('级', '級'), ('层', '層'), ('环', '環'), ('境', '境'),
        ('应', '應'), ('对', '對'), ('当', '當'), ('无', '無'), ('损', '損'),
        ('兼', '兼'), ('容', '容'),
    ];
    input
        .chars()
        .map(|ch| {
            if to_traditional {
                PAIRS.iter().find(|(s, _)| *s == ch).map(|(_, t)| *t).unwrap_or(ch)
            } else {
                PAIRS.iter().find(|(_, t)| *t == ch).map(|(s, _)| *s).unwrap_or(ch)
            }
        })
        .collect()
}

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
