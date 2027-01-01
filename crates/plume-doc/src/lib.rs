//! Plume Office 文字处理领域模型，基于 `rdocx` 封装段落编辑、表格编辑、中文避头尾断行、按需懒分页、查找替换与无损 `.docx` 读写。

pub mod document;
pub mod layout;
pub mod model;
pub mod ooxml_aux;

pub use document::WordDocument;
pub use layout::{
    A4_HEIGHT_PX, A4_WIDTH_PX, CursorLocation, DocPage, LazyPageLayout, PageBlock, WrappedLine,
    compute_word_line_height_px, is_kinsoku_no_end, is_kinsoku_no_start, locate_paragraph_cursor,
    paginate_lazy, paginate_lazy_with_setup, paragraph_metrics_px, paragraph_metrics_px_with_grid,
    wrap_cjk_mixed_lines,
};
pub use model::{
    BodyBlockView, DocCursor, DocFloatingBox, DocFontSettings, DocHighlightColor, DocImageFormat,
    DocImageView, DocLineSpacingKind, DocNoteItem, DocParagraphSettings, DocRange,
    DocSpecialIndent, DocStats, DocUnderlineKind, FindMatch, PageMargins, PageSetup,
    ParagraphFormatSnapshot, ParagraphStyleKind, ParagraphView, TableCellView, TableView,
    TextAlignKind, TextRunView, WordState,
};
pub use ooxml_aux::DocHeaderFooterView;

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::ColorRgb;

    #[test]
    fn welcome_sample_includes_styles_indents_and_embedded_table() {
        let doc = WordDocument::new_welcome_sample();
        let blocks = doc.body_blocks_view();
        assert!(blocks.iter().any(|b| matches!(b, BodyBlockView::Table(_))));

        let paras = doc.paragraphs_view();
        assert_eq!(paras[0].style, ParagraphStyleKind::Heading1);
        assert_eq!(paras[0].alignment, TextAlignKind::Center);
        assert!((paras[2].first_line_indent_pt - 21.0).abs() < 0.5);
        assert!((paras[2].line_spacing_multiple - 1.5).abs() < 0.05);

        let stats = doc.stats();
        assert!(stats.word_count > 120);
        assert_eq!(stats.table_count, 1);
    }

    #[test]
    fn cjk_kinsoku_line_breaking_forbids_leading_and_trailing_punctuation() {
        // 构造恰好在标点附近换行的中英文混排文本
        let text = "中文排版测试文本，紧跟逗号。还有书名号《测试》以及括号（内容）和 English words。";
        let lines = wrap_cjk_mixed_lines(text, 140.0, 14.0, 28.0);
        assert!(lines.len() >= 3);

        for line in &lines {
            let mut chars = line.text.chars();
            if let Some(first) = chars.next() {
                assert!(
                    !is_kinsoku_no_start(first),
                    "行首出现避头标点 `{first}`: {:?}",
                    lines
                );
            }
            if let Some(last) = line.text.chars().last() {
                assert!(
                    !is_kinsoku_no_end(last),
                    "行尾出现避尾标点 `{last}`: {:?}",
                    lines
                );
            }
        }
    }

    #[test]
    fn lazy_pagination_splits_pages_and_respects_page_break_before() {
        let mut doc = WordDocument::new_blank("懒分页测试.docx");
        doc.commit_paragraph_text(0, "第一页开头段落").unwrap();
        for i in 1..=60 {
            doc.add_paragraph_after_active(&format!(
                "第 {i} 段测试正文：这是一段用于验证 A4 按需懒分页引擎与多页滚动布局的中文示例文本，包含中英文混合排版 Rust GPUI。"
            ));
        }

        // 首屏限制为 2 页时仅排版 2 页并标记仍有后续页
        doc.rendered_page_limit = 2;
        let lazy = doc.layout_pages();
        assert_eq!(lazy.pages.len(), 2);
        assert!(lazy.has_more_pages);
        assert!(lazy.estimated_total_pages > 2);

        // 展开全部页后无剩余未排页
        doc.expand_all_pages();
        let full = doc.layout_pages();
        assert!(!full.has_more_pages);
        assert!(full.pages.len() >= 3);

        // 验证段前显式分页符
        let mut pb_doc = WordDocument::new_blank("分页符.docx");
        pb_doc.commit_paragraph_text(0, "第一页内容").unwrap();
        pb_doc.add_paragraph_after_active("强制落到第二页");
        assert!(pb_doc.toggle_active_page_break());
        let pb_layout = pb_doc.layout_pages();
        assert_eq!(pb_layout.pages.len(), 2);
        assert_eq!(pb_doc.cursor_location(0).page, 2);
    }

    #[test]
    fn certificate_docx_extracts_floating_background_border_and_styled_textboxes() {
        let path = std::path::Path::new(
            r"c:\Users\Administrator\Documents\GitHub\Plume\test\docx\22_cn_poitl_certificate_1.1MB.docx",
        );
        if !path.is_file() {
            return;
        }
        let doc = WordDocument::open(path).expect("open certificate docx");
        let setup = doc.effective_page_setup();
        assert!(setup.width_px > setup.height_px, "证书应为横向 A4 页面");
        assert_eq!(doc.layout_pages().pages.len(), 1, "证书应严格保持 1 页不溢出");

        let fbs = doc.floating_boxes();
        assert_eq!(fbs.len(), 9, "应完整提取全部 9 个页面锚定浮动对象");
        // 最底层为全页蓝色花纹背景图
        assert!(fbs[0].image.is_some());
        assert!(fbs[0].width_px > 1100.0 && fbs[0].height_px > 780.0);
        // 第二层为金色内框（主题 accent3 = #E2C07E）
        assert_eq!(fbs[1].stroke, Some((2.0, ColorRgb::from_u32_rgb(0xE2C07E))));
        // 包含日期复杂域缓存文本与部门文本
        assert!(fbs.iter().any(|b| b.paragraphs.iter().any(|p| p.text.contains("{{y}}年{{m}}月{{d}}日"))));
        assert!(fbs.iter().any(|b| b.paragraphs.iter().any(|p| p.text.contains("{{department}}"))));
        assert!(fbs.iter().any(|b| b.paragraphs.iter().any(|p| p.text.contains("证书"))));
    }

    #[test]
    fn word_image_insert_resize_align_replace_delete_undo_and_docx_roundtrip() {
        // 构造合法最小 PNG 字节流（1x1 像素）和 BMP 字节流（10x4 像素）用于测试无损插入、缩放、替换与保存
        let png_1x1: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0xC8, 0x00, 0x00, 0x00, 0x64, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE,
            0x42, 0x60, 0x82,
        ]; // 200x100 PNG header
        let mut png_alt = png_1x1.clone();
        // 改写为 400x100 尺寸头部，用于验证替换图片后的纵横比自适应
        png_alt[18] = 0x01;
        png_alt[19] = 0x90;

        let mut doc = WordDocument::new_blank("图文混排测试.docx");
        doc.commit_paragraph_text(0, "第一段正文").unwrap();

        // 1. 在非空段落后插入图片：自动新建居中图片段并按 200x100 原始尺寸写入
        let (p_idx, img_idx) = doc.insert_image_at_active(png_1x1.clone(), "demo.png").unwrap();
        assert_eq!(p_idx, 1);
        assert_eq!(img_idx, 0);
        let pv = doc.state.paragraph_view(p_idx).unwrap();
        assert_eq!(pv.alignment, TextAlignKind::Center);
        assert_eq!(pv.images.len(), 1);
        assert!((pv.images[0].width_px - 200.0).abs() < 2.0);
        assert!((pv.images[0].height_px - 100.0).abs() < 2.0);

        // 2. 等比缩放至 50% 栏宽并验证撤销/重做
        doc.set_image_width_ratio(p_idx, img_idx, 0.5).unwrap();
        let expected_w = (doc.content_width_px() * 0.5).round();
        let resized = doc.state.paragraph_view(p_idx).unwrap().images.remove(0);
        assert!((resized.width_px - expected_w).abs() < 2.0);
        assert!((resized.height_px - expected_w * 0.5).abs() < 2.0);
        doc.undo().unwrap();
        assert!((doc.state.paragraph_view(p_idx).unwrap().images[0].width_px - 200.0).abs() < 2.0);
        doc.redo().unwrap();
        assert!((doc.state.paragraph_view(p_idx).unwrap().images[0].width_px - expected_w).abs() < 2.0);

        // 3. 切换图片水平对齐
        doc.set_image_alignment(p_idx, TextAlignKind::Right);
        assert_eq!(
            doc.state.paragraph_view(p_idx).unwrap().alignment,
            TextAlignKind::Right
        );

        // 4. 替换图片并验证纵横比按 400x100 自动调整
        doc.replace_image(p_idx, img_idx, png_alt.clone()).unwrap();
        let replaced = doc.state.paragraph_view(p_idx).unwrap().images.remove(0);
        assert_eq!(replaced.bytes.as_slice(), png_alt.as_slice());
        assert!((replaced.height_px - replaced.width_px * 0.25).abs() < 2.0);

        // 5. .docx 序列化与回读往返验证
        let saved = doc.state.save_bytes().unwrap();
        let reopened = WordState::open_bytes(&saved).unwrap();
        let re_p = reopened.paragraph_view(p_idx).unwrap();
        assert_eq!(re_p.alignment, TextAlignKind::Right);
        assert_eq!(re_p.images.len(), 1);
        assert_eq!(re_p.images[0].bytes.as_slice(), png_alt.as_slice());
        assert!((re_p.images[0].width_px - replaced.width_px).abs() < 2.0);

        // 6. 删除图片 + 撤销恢复
        assert!(doc.delete_image(p_idx, img_idx).unwrap());
        assert_eq!(doc.state.paragraph_count(), 1);
        doc.undo().unwrap();
        assert_eq!(doc.state.paragraph_count(), 2);
        assert_eq!(doc.state.paragraph_view(1).unwrap().images.len(), 1);
    }

    #[test]
    fn paragraph_formatting_and_table_editing_roundtrip_docx() {
        let mut doc = WordDocument::new_blank("格式与表格测试.docx");
        doc.commit_paragraph_text(0, "标题与正文测试").unwrap();
        doc.set_active_font_family("Microsoft YaHei");
        doc.set_active_font_size(140);
        doc.set_active_text_color(Some(ColorRgb::from_u32_rgb(0x2B579A)));
        doc.set_active_line_spacing(2.0);
        assert!(doc.toggle_active_first_line_indent());
        doc.adjust_active_left_indent(true);

        let t_idx = doc.insert_table_after_active(2, 3);
        doc.commit_table_cell_text(t_idx, 1, 0, "项目A").unwrap();
        doc.commit_table_cell_text(t_idx, 1, 1, "已完成").unwrap();
        assert_eq!(doc.add_row_to_table(t_idx).unwrap(), 3);
        doc.add_col_to_table(t_idx).unwrap();

        // 验证单元格撤销重做
        doc.undo().unwrap();
        assert_eq!(doc.state.table_cell_text(t_idx, 1, 1), "");
        doc.redo().unwrap();
        assert_eq!(doc.state.table_cell_text(t_idx, 1, 1), "已完成");

        let tmp = std::env::temp_dir().join(format!("plume_doc_p3_{}.docx", std::process::id()));
        doc.save_as(&tmp).unwrap();
        assert!(!doc.is_dirty());

        let loaded = WordDocument::open(&tmp).unwrap();
        let p0 = &loaded.paragraphs_view()[0];
        assert_eq!(p0.text, "标题与正文测试");
        assert_eq!(p0.font_family, "Microsoft YaHei");
        assert_eq!(p0.font_size_tenth_pt, 140);
        assert_eq!(p0.text_color, Some(ColorRgb::from_u32_rgb(0x2B579A)));
        assert!((p0.line_spacing_multiple - 2.0).abs() < 0.05);
        assert!((p0.first_line_indent_pt - 21.0).abs() < 0.5);
        assert!((p0.indent_left_pt - 18.0).abs() < 0.5);

        let blocks = loaded.body_blocks_view();
        let tbl = blocks
            .iter()
            .find_map(|b| match b {
                BodyBlockView::Table(t) => Some(t),
                _ => None,
            })
            .expect("保存后应完整保留嵌入式表格");
        assert_eq!(tbl.rows.len(), 3);
        assert_eq!(tbl.rows[0].len(), 4);
        assert_eq!(tbl.rows[1][0], "项目A");
        assert_eq!(tbl.rows[1][1], "已完成");

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn find_and_replace_supports_case_insensitivity_and_undo() {
        let mut doc = WordDocument::new_blank("查找替换.docx");
        doc.commit_paragraph_text(0, "Plume 引擎支持 plume 极速排版与 PLUME 文档。").unwrap();
        doc.add_paragraph_after_active("第二段也包含 Plume 关键字。");

        let ci_matches = doc.find_matches("plume", false);
        assert_eq!(ci_matches.len(), 4);
        let cs_matches = doc.find_matches("Plume", true);
        assert_eq!(cs_matches.len(), 2);

        let replaced = doc.replace_all_undoable("plume", "羽翼", false).unwrap();
        assert_eq!(replaced, 4);
        assert!(doc.paragraphs_view()[0].text.contains("羽翼 引擎"));
        assert!(doc.paragraphs_view()[1].text.contains("羽翼 关键字"));

        // 原子撤销一次即可恢复两段原文
        doc.undo().unwrap();
        assert!(doc.paragraphs_view()[0].text.contains("Plume 引擎"));
        assert!(doc.paragraphs_view()[1].text.contains("Plume 关键字"));
    }

    #[test]
    fn continuous_doc_range_split_merge_and_multiline_paste_undo() {
        // 先验证全新空白 Word 文档可直接逐字输入、脏状态准确联动与撤销
        let mut blank = WordDocument::new_blank("新建空白.docx");
        assert!(!blank.is_dirty());
        assert_eq!(blank.state.paragraph_count(), 1);
        let b1 = blank
            .replace_doc_range(DocRange::collapsed(DocCursor::new(0, 0)), "你")
            .unwrap();
        let b2 = blank.replace_doc_range(DocRange::collapsed(b1), "好").unwrap();
        assert_eq!(blank.state.paragraph_text(0), "你好");
        assert_eq!(b2, DocCursor::new(0, "你好".len()));
        assert!(blank.is_dirty());
        // 仅改格式同样写入撤销栈，支持 Ctrl+Z 撤销与 Ctrl+Y 重做
        let mut fmt_only = WordDocument::new_blank("格式脏标记.docx");
        assert!(!fmt_only.is_dirty());
        assert!(!fmt_only.can_undo());
        fmt_only.apply_to_para_span((0, 0), |st, p| st.toggle_paragraph_bold(p));
        assert!(fmt_only.is_dirty());
        assert!(fmt_only.can_undo());
        assert!(fmt_only.paragraphs_view()[0].bold);
        fmt_only.undo().unwrap();
        assert!(!fmt_only.paragraphs_view()[0].bold);
        assert!(!fmt_only.is_dirty());
        fmt_only.redo().unwrap();
        assert!(fmt_only.paragraphs_view()[0].bold);

        let mut doc = WordDocument::new_blank("连续编辑.docx");
        let c1 = doc
            .replace_doc_range(DocRange::collapsed(DocCursor::new(0, 0)), "第一段内容\n第二段内容\n第三段结尾")
            .unwrap();
        assert_eq!(doc.state.paragraph_count(), 3);
        assert_eq!(c1.para, 2);
        assert_eq!(doc.state.paragraph_text(0), "第一段内容");
        assert_eq!(doc.state.paragraph_text(1), "第二段内容");
        assert_eq!(doc.state.paragraph_text(2), "第三段结尾");

        // 跨段选区提取（从第 1 段“内容”跨到第 3 段“第三段”）
        let sel = DocRange::new(
            DocCursor::new(0, "第一段".len()),
            DocCursor::new(2, "第三段".len()),
        );
        assert_eq!(doc.extract_range_text(sel), "内容\r\n第二段内容\r\n第三段");

        // 跨段替换并合并为 1 段
        let c2 = doc.replace_doc_range(sel, "合体").unwrap();
        assert_eq!(doc.state.paragraph_count(), 1);
        assert_eq!(doc.state.paragraph_text(0), "第一段合体结尾");
        assert_eq!(c2, DocCursor::new(0, "第一段合体".len()));

        // 单次原子撤销精确恢复全部 3 段
        doc.undo().unwrap();
        assert_eq!(doc.state.paragraph_count(), 3);
        assert_eq!(doc.state.paragraph_text(1), "第二段内容");
    }

    #[test]
    fn wps_font_and_paragraph_dialog_settings_roundtrip_and_undo() {
        let mut doc = WordDocument::new_blank("字体段落对话框.docx");
        doc.commit_paragraph_text(0, "测试字体与段落设置 Hello 123").unwrap();

        let mut font = doc.paragraphs_view()[0].to_font_settings();
        font.east_asia_font = "KaiTi".to_string();
        font.ascii_font = "Times New Roman".to_string();
        font.bold = true;
        font.italic = true;
        font.font_size_tenth_pt = 135; // 13.5pt
        font.text_color = Some(ColorRgb::from_u32_rgb(0x1D4ED8));
        font.underline_kind = DocUnderlineKind::Wave;
        font.highlight_color = DocHighlightColor::Yellow;
        font.strikethrough = true;
        font.char_spacing_pt = 1.5;

        let mut para = doc.paragraphs_view()[0].to_paragraph_settings();
        para.alignment = TextAlignKind::Justify;
        para.indent_left_pt = 21.0;
        para.indent_right_pt = 10.5;
        para.special_indent = DocSpecialIndent::Hanging;
        para.special_indent_pt = 21.0;
        para.space_before_pt = 12.0;
        para.space_after_pt = 6.0;
        para.line_spacing_kind = DocLineSpacingKind::ExactPt;
        para.line_spacing_value = 24.0;
        para.widow_control = true;
        para.keep_with_next = true;
        para.keep_together = true;
        para.page_break_before = true;

        doc.apply_to_para_span_labeled("字体设置", (0, 0), |st, p| st.apply_font_settings(p, &font));
        doc.apply_to_para_span_labeled("段落设置", (0, 0), |st, p| {
            st.apply_paragraph_settings(p, &para)
        });

        let v = &doc.paragraphs_view()[0];
        assert_eq!(v.font_family, "KaiTi");
        assert_eq!(v.ascii_font_family, "Times New Roman");
        assert_eq!(v.font_size_tenth_pt, 135);
        assert_eq!(v.underline_kind, DocUnderlineKind::Wave);
        assert_eq!(v.highlight_color, DocHighlightColor::Yellow);
        assert!(v.strikethrough);
        assert!((v.char_spacing_pt - 1.5).abs() < 0.2);
        assert_eq!(v.alignment, TextAlignKind::Justify);
        assert!((v.indent_right_pt - 10.5).abs() < 0.5);
        assert!((v.hanging_indent_pt - 21.0).abs() < 0.5);
        assert!((v.space_before_pt - 12.0).abs() < 0.5);
        assert_eq!(v.line_spacing_exact_pt.map(|x| x.round() as i32), Some(24));
        assert!(v.widow_control && v.keep_with_next && v.keep_together && v.page_break_before);

        // 项目符号与编号切换 + 撤销
        assert!(doc.toggle_list_prefix_for_span((0, 0), false).unwrap());
        assert!(doc.state.paragraph_text(0).starts_with("• "));
        assert!(doc.toggle_list_prefix_for_span((0, 0), true).unwrap());
        assert!(doc.state.paragraph_text(0).starts_with("1. "));
        doc.undo().unwrap();
        assert!(doc.state.paragraph_text(0).starts_with("• "));
        doc.undo().unwrap();
        assert!(!doc.state.paragraph_text(0).starts_with("• "));

        // 保存并重新读取验证 OOXML 完整无损往返
        let tmp = std::env::temp_dir().join(format!("plume_wps_dlg_{}.docx", std::process::id()));
        doc.save_as(&tmp).unwrap();
        let loaded = WordDocument::open(&tmp).unwrap();
        let lv = &loaded.paragraphs_view()[0];
        assert_eq!(lv.font_size_tenth_pt, 135);
        assert_eq!(lv.highlight_color, DocHighlightColor::Yellow);
        assert!(lv.strikethrough);
        assert_eq!(lv.alignment, TextAlignKind::Justify);
        assert!(lv.keep_with_next && lv.keep_together && lv.page_break_before);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn partial_selection_character_formatting_preserves_surrounding_runs_and_roundtrips_docx() {
        let mut doc = WordDocument::new_blank("局部选中格式测试.docx");
        doc.commit_paragraph_text(0, "前半段普通文字选中重点后半段普通文字")
            .unwrap();
        doc.add_paragraph_after_active("第二段开头第二段结尾");

        // 1. 仅选中第一段中间的 "选中重点" 并设置加粗 + 红色 + 黄色荧光笔 + 18pt
        let s0 = "前半段普通文字".len();
        let e0 = s0 + "选中重点".len();
        let sel = DocRange::new(DocCursor::new(0, s0), DocCursor::new(0, e0));
        doc.apply_char_format_to_range("局部强调", sel, |f| {
            f.bold = true;
            f.text_color = Some(ColorRgb::from_u32_rgb(0xC00000));
            f.highlight_color = DocHighlightColor::Yellow;
            f.font_size_tenth_pt = 180;
        });

        let p0 = &doc.paragraphs_view()[0];
        assert_eq!(p0.runs.len(), 3, "应精确切分为 3 个 Run: {:?}", p0.runs);
        assert_eq!(p0.runs[0].text, "前半段普通文字");
        assert!(!p0.runs[0].font.bold);
        assert_eq!(p0.runs[0].font.text_color, None);
        assert_eq!(p0.runs[0].font.highlight_color, DocHighlightColor::None);
        assert_eq!(p0.runs[0].font.font_size_tenth_pt, 105);

        assert_eq!(p0.runs[1].text, "选中重点");
        assert!(p0.runs[1].font.bold);
        assert_eq!(
            p0.runs[1].font.text_color,
            Some(ColorRgb::from_u32_rgb(0xC00000))
        );
        assert_eq!(p0.runs[1].font.highlight_color, DocHighlightColor::Yellow);
        assert_eq!(p0.runs[1].font.font_size_tenth_pt, 180);

        assert_eq!(p0.runs[2].text, "后半段普通文字");
        assert!(!p0.runs[2].font.bold);
        assert_eq!(p0.runs[2].font.highlight_color, DocHighlightColor::None);

        // 查询选区起点字体应精准返回加粗红字，查询未选区起点应返回普通样式
        assert!(doc.font_at_range(sel).bold);
        assert!(!doc.font_at_range(DocRange::collapsed(DocCursor::new(0, 0))).bold);

        // 2. 在第一段前半段打字插入，不应破坏中间 "选中重点" 的局部样式
        doc.replace_doc_range(DocRange::collapsed(DocCursor::new(0, 0)), "【前缀】")
            .unwrap();
        let p0_typed = &doc.paragraphs_view()[0];
        assert_eq!(p0_typed.runs.len(), 3);
        assert_eq!(p0_typed.runs[0].text, "【前缀】前半段普通文字");
        assert!(!p0_typed.runs[0].font.bold);
        assert_eq!(p0_typed.runs[1].text, "选中重点");
        assert!(p0_typed.runs[1].font.bold);

        // 3. 跨段局部选区（第一段尾部 "普通文字" 到第二段头部 "第二段开头"）设置斜体
        let p0_len = doc.state.paragraph_text(0).len();
        let cross = DocRange::new(
            DocCursor::new(0, p0_len - "普通文字".len()),
            DocCursor::new(1, "第二段开头".len()),
        );
        doc.apply_char_format_to_range("跨段斜体", cross, |f| f.italic = true);
        let views = doc.paragraphs_view();
        assert!(!views[0].runs[0].font.italic);
        assert!(views[0].runs.last().unwrap().font.italic);
        assert_eq!(views[0].runs.last().unwrap().text, "普通文字");
        assert_eq!(views[1].runs.len(), 2);
        assert_eq!(views[1].runs[0].text, "第二段开头");
        assert!(views[1].runs[0].font.italic);
        assert_eq!(views[1].runs[1].text, "第二段结尾");
        assert!(!views[1].runs[1].font.italic);

        // 4. 保存 .docx 并重新加载，验证所有局部多 Run 格式无损往返
        let tmp =
            std::env::temp_dir().join(format!("plume_partial_runs_{}.docx", std::process::id()));
        doc.save_as(&tmp).unwrap();
        let loaded = WordDocument::open(&tmp).unwrap();
        let lv = loaded.paragraphs_view();
        assert_eq!(lv[0].runs.len(), 4);
        assert_eq!(lv[0].runs[1].text, "选中重点");
        assert!(lv[0].runs[1].font.bold);
        assert_eq!(lv[0].runs[1].font.highlight_color, DocHighlightColor::Yellow);
        assert_eq!(lv[0].runs[1].font.font_size_tenth_pt, 180);
        assert!(lv[0].runs[3].font.italic);
        assert!(lv[1].runs[0].font.italic);
        assert!(!lv[1].runs[1].font.italic);
        let _ = std::fs::remove_file(&tmp);

        // 5. 连续撤销：先还原跨段斜体 -> 再还原前缀插入 -> 再还原局部加粗红字
        doc.undo().unwrap();
        assert!(!doc.paragraphs_view()[1].runs[0].font.italic);
        doc.undo().unwrap();
        assert_eq!(doc.paragraphs_view()[0].runs[0].text, "前半段普通文字");
        doc.undo().unwrap();
        assert_eq!(doc.paragraphs_view()[0].runs.len(), 1);
        assert!(!doc.paragraphs_view()[0].runs[0].font.bold);
    }

    #[test]
    fn wps_docx_page_margins_doc_grid_char_indent_and_word_count_parity() {
        use rdocx::{Alignment, CT_DocGrid, CT_PPr, ST_DocGrid, StyleBuilder, Twips};

        // 1. 构造符合中文 Word / WPS 默认规范的 .docx（A4 + 常规页边距 2.54cm/3.18cm + docGrid 15.6pt + 正文两端对齐 + 四号 14pt + 2字符首行缩进）
        let mut raw = rdocx::Document::new();
        raw.set_page_size(rdocx::Length::twips(11906), rdocx::Length::twips(16838));
        raw.set_margins(
            rdocx::Length::twips(1440),
            rdocx::Length::twips(1800),
            rdocx::Length::twips(1440),
            rdocx::Length::twips(1800),
        );
        // 写入中文 A4 默认文档网格（w:docGrid w:type="lines" w:linePitch="312" => 15.6pt）
        let mut grid = CT_DocGrid::default();
        grid.grid_type = Some(ST_DocGrid::Lines);
        grid.line_pitch = Some(Twips(312));
        raw.section_properties_mut().doc_grid = Some(Box::new(grid));
        // 在 styles.xml 的 Normal 样式中配置默认两端对齐、2 字符首行缩进与宋体四号（模拟外部 Word/WPS 样式继承）
        let mut normal_ppr = CT_PPr {
            grid_units: Some(Default::default()),
            ..Default::default()
        };
        if let Some(gu) = normal_ppr.grid_units.as_mut() {
            gu.first_line_chars = Some(200); // 2 字符首行缩进 => 2 * 14pt = 28pt
        }
        raw.set_style(
            StyleBuilder::paragraph("Normal", "Normal")
                .paragraph_properties(normal_ppr)
                .alignment(Alignment::Justify)
                .font("SimSun")
                .size(14.0),
        )
        .unwrap();

        let sample_paras = [
            "青瓦白墙映照着晨雾中的石桥流水，两岸垂柳轻拂水面，泛起层层细密涟漪；远山如黛，近水含烟，游人缓步穿行其间，听檐角铜铃清脆作响，只觉岁月静好、万籁澄明，仿佛一卷缓缓铺展的水墨长图。",
            "案头一盏清茶尚有余温，翻开泛黄的线装笔记，字里行间皆是昔日游历山川湖海时的随笔与感怀。时光虽如白驹过隙，文字却能替人们留住转瞬即逝的微光，令每一段走过的路都在回忆里熠熠生辉。",
            "午后微风穿过庭院廊檐，吹动竹帘发出清脆声响，阳光在青石板上勾勒出斑驳陆离的光影。人们常在喧嚣忙碌中追寻远方，却往往忽略了身旁最平常的安宁，殊不知静气正生于一呼一吸的日常之间。",
            "黄昏时分，晚霞将天际染成温暖的琥珀色，归巢的飞鸟掠过城楼飞檐。街巷深处飘来阵阵饭菜香气，灯火逐一点亮，勾勒出人间烟火最动人的轮廓，也抚平了整日奔波积攒下的疲惫与浮躁。",
            "夜幕低垂，星河渐渐浮现在澄澈夜空之上，远方钟声悠扬绵长。独坐窗前静听风声，思绪得以从纷繁事务中抽离，在片刻沉静里重拾笃定与从容，心境亦随之开阔清明起来。",
            "四季更迭自有章法，春华秋实、夏雨冬雪皆有其独特的韵致。学会欣赏每一段旅程中的细微风景，不因顺境而骄纵，亦不因逆旅而沮丧，心境便能如山谷清泉一般明澈宽广。",
            "新岁将至，愿笔下常有清风朗月，案头常伴良书益友，在平淡如水的日常里沉淀出温和而坚定的力量，步履不停地走向更加丰盈的明天。",
        ];

        for text in sample_paras {
            raw.add_paragraph(text);
        }

        let tmp =
            std::env::temp_dir().join(format!("plume_wps_parity_{}.docx", std::process::id()));
        raw.save(&tmp).unwrap();

        // 2. 通过 Plume 重新加载并校验全部 WPS 排版等价指标
        let loaded = WordDocument::open(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        let setup = loaded.effective_page_setup();
        assert!((setup.width_px - 793.73).abs() < 1.0);
        assert!((setup.height_px - 1122.53).abs() < 1.0);
        assert!((setup.margins.top_px - 96.0).abs() < 0.5, "上边距应为 2.54cm = 96px");
        assert!((setup.margins.left_px - 120.0).abs() < 0.5, "左边距应为 3.18cm = 120px");
        assert!(
            (setup.doc_grid_line_pitch_pt.unwrap_or(0.0) - 15.6).abs() < 0.1,
            "应准确解析 w:docGrid linePitch=15.6pt"
        );

        let views = loaded.paragraphs_view();
        assert_eq!(views.len(), sample_paras.len());
        let p0 = &views[0];
        assert_eq!(p0.alignment, TextAlignKind::Justify, "应继承 Normal 样式的两端对齐");
        assert_eq!(p0.font_size_tenth_pt, 140, "应继承 Normal 样式的四号 14pt 字号");
        assert!(
            (p0.first_line_indent_pt - 28.0).abs() < 0.2,
            "w:firstLineChars=200 在 14pt 字号下应精确折算为 28pt，实际 {}",
            p0.first_line_indent_pt
        );

        // 14pt 四号在 15.6pt 文档网格下应贴齐至 2 × 15.6pt = 31.2pt = 41.6px
        let lh = compute_word_line_height_px(14.0, 1.0, None, false, true, setup.doc_grid_line_pitch_pt);
        assert!((lh - 41.6).abs() < 0.2, "14pt 网格贴齐行高应为 41.6px，实际 {lh}");

        // 7 段四号网格排版应与 WPS 一致自然溢出到第 2 页
        let layout = loaded.layout_pages();
        assert_eq!(
            layout.pages.len(),
            2,
            "7 段四号文档网格排版应自然分页为 2 页，实际 {} 页",
            layout.pages.len()
        );

        // WPS 字数统计应同时计入中文汉字与全角中文标点
        let stats = loaded.stats();
        let expected_chars: usize = sample_paras.iter().map(|s| s.chars().count()).sum();
        assert_eq!(stats.word_count, expected_chars);
    }

    #[test]
    fn doc_grid_one_and_half_line_height_and_cross_page_table_split_work() {
        // 12pt 小四在 15.6pt 网格下：单倍 = 15.6pt，1.5 倍 = 23.4pt = 31.2px（而非 31.2pt = 41.6px）
        let lh_15 = compute_word_line_height_px(12.0, 1.5, None, false, true, Some(15.6));
        assert!(
            (lh_15 - 31.2).abs() < 0.2,
            "12pt 1.5倍网格行高应为 31.2px，实际 {lh_15}"
        );

        // 零页边距应原样保留，不再被强制夹紧到 18px
        let zero_m = PageMargins::from_px(0.0, 0.0, 96.0, 96.0);
        assert_eq!(zero_m.top_px, 0.0);

        // 60 行长表格在 A4 纸上应按行自动跨页拆分，不再单块溢出截断
        let mut doc = WordDocument::new_blank("长表分页.docx");
        let tbl_idx = doc.insert_table_after_active(30, 3);
        for _ in 0..30 {
            let _ = doc.add_row_to_table(tbl_idx);
        }
        for r in 0..60 {
            let _ = doc.commit_table_cell_text(tbl_idx, r, 0, format!("第 {} 行内容", r + 1));
        }
        doc.expand_all_pages();
        let layout = doc.layout_pages();
        assert!(
            layout.pages.len() >= 2,
            "60 行长表应自动跨页拆分，实际 {} 页",
            layout.pages.len()
        );
    }

    #[test]
    fn batch1_word_compat_sdt_tablegrid_headers_stems_notes_and_math() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("test");

        // G-03: TableGrid 样式边框继承
        let p_tbl = root.join("docx/02_small_tables.docx");
        if p_tbl.exists() {
            let doc = WordDocument::open(&p_tbl).expect("打开 02_small_tables.docx");
            let tbl = doc
                .body_blocks_view()
                .into_iter()
                .find_map(|b| match b {
                    BodyBlockView::Table(t) => Some(t),
                    _ => None,
                })
                .expect("应包含嵌入式表格");
            assert!(tbl.has_explicit_borders, "TableGrid 样式应继承出可见边框");
        }

        // G-02: <w:sdt> 目录内容控件与分节换页
        let p_toc = root.join("docx/06_small_multi_page_toc.docx");
        if p_toc.exists() {
            let doc = WordDocument::open(&p_toc).expect("打开 06_small_multi_page_toc.docx");
            let blocks = doc.body_blocks_view();
            let sdt_texts: String = blocks
                .iter()
                .filter_map(|b| match b {
                    BodyBlockView::ContentControl { paragraphs } => Some(
                        paragraphs
                            .iter()
                            .map(|p| p.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                sdt_texts.contains("Contents") && sdt_texts.contains("Chapter 1"),
                "应完整提取 SDT 自动目录内容，实际: {sdt_texts:?}"
            );
            let layout = doc.layout_pages();
            assert_eq!(layout.pages.len(), 2, "目录与正文之间分节应分为 2 页");
        }

        // G-04: 页眉内嵌图片提取
        let p_hdr = root.join("docx/15_medium_issue51265_530KB.docx");
        if p_hdr.exists() {
            let doc = WordDocument::open(&p_hdr).expect("打开 15_medium_issue51265_530KB.docx");
            let hv = doc.header_view().expect("应存在页眉富视图");
            assert!(
                hv.images.len() >= 3,
                "页眉应提取出全部 3 张风景图，实际 {}",
                hv.images.len()
            );
        }

        // G-13: 天干编号（甲..癸, 11..20）
        let p_cjk = root.join("docx/17_small_cjk_list.docx");
        if p_cjk.exists() {
            let doc = WordDocument::open(&p_cjk).expect("打开 17_small_cjk_list.docx");
            let paras = doc.paragraphs_view();
            let m0 = paras[0].list_marker.as_deref().unwrap_or("");
            let m9 = paras[9].list_marker.as_deref().unwrap_or("");
            let m10 = paras[10].list_marker.as_deref().unwrap_or("");
            assert!(m0.starts_with('甲'), "第 1 项应为甲，实际 {m0:?}");
            assert!(m9.starts_with('癸'), "第 10 项应为癸，实际 {m9:?}");
            assert!(m10.starts_with("11"), "第 11 项应回退 11，实际 {m10:?}");
        }

        // G-13: 尾注/脚注上标标记与 spAutoFit 文本框收缩
        let p_en = root.join("docx/01_tiny_endnotes.docx");
        if p_en.exists() {
            let doc = WordDocument::open(&p_en).expect("打开 01_tiny_endnotes.docx");
            let paras = doc.paragraphs_view();
            assert_eq!(paras[0].note_ref_markers, vec!["i", "ii"]);
            assert!(doc.doc_notes().iter().any(|n| n.is_endnote && n.marker == "i"));
        }
        let p_tb = root.join("docx/05_small_text_box.docx");
        if p_tb.exists() {
            let doc = WordDocument::open(&p_tb).expect("打开 05_small_text_box.docx");
            let boxes = doc.floating_boxes();
            assert!(!boxes.is_empty());
            assert!(
                boxes[0].height_px < 70.0,
                "spAutoFit 文本框高度应自动收缩至 <70px，实际 {}",
                boxes[0].height_px
            );
        }

        // G-14: 表首双栏文档首页页码为 1 且总页数压缩
        let p_col = root.join("docx/10_medium_table_section_cols.docx");
        if p_col.exists() {
            let doc = WordDocument::open(&p_col).expect("打开 10_medium_table_section_cols.docx");
            assert_eq!(doc.cursor_location(0).page, 1, "表首文档初始状态栏应报告第 1 页");
        }

        // G-15: OMML <m:oMath> 数学公式文本提取
        let p_math = root.join("edge_stability/06_corrupt_table.docx");
        if p_math.exists() {
            let doc = WordDocument::open(&p_math).expect("打开 06_corrupt_table.docx");
            let all_txt: String = doc
                .paragraphs_view()
                .into_iter()
                .map(|p| p.text)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                all_txt.contains('√') || all_txt.contains("5"),
                "应提取 OMML 数学公式文本，实际片段: {:?}",
                &all_txt[..all_txt.len().min(300)]
            );
        }
    }

    #[test]
    fn batch2_word_wmf_emf_vml_and_ooxml_charts_render_cleanly() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("test/docx");

        // G-05: WMF/EMF 矢量图元光栅化（5 张图全齐）
        let p_pics = root.join("11_medium_various_pictures.docx");
        if p_pics.exists() {
            let doc = WordDocument::open(&p_pics).expect("打开 11_medium_various_pictures.docx");
            let total_imgs: usize = doc.paragraphs_view().iter().map(|p| p.images.len()).sum();
            assert_eq!(total_imgs, 5, "WMF/EMF 光栅化后应完整显示全部 5 张图，实际 {total_imgs}");
        }

        // G-05: VML <w:pict><v:imagedata> 旧版嵌入 JPEG
        let p_vml = root.join("25_cn_poitl_merge_2.6MB.docx");
        if p_vml.exists() {
            let doc = WordDocument::open(&p_vml).expect("打开 25_cn_poitl_merge_2.6MB.docx");
            let total_imgs: usize = doc.paragraphs_view().iter().map(|p| p.images.len()).sum();
            assert!(total_imgs >= 2, "VML pict 应提取至少 2 张 JPEG，实际 {total_imgs}");
        }

        // G-06: OOXML 图表 SVG 渲染（21_cn_poitl_chart_400KB & 12_medium_chartex）
        let p_chart = root.join("21_cn_poitl_chart_400KB.docx");
        if p_chart.exists() {
            let doc = WordDocument::open(&p_chart).expect("打开 21_cn_poitl_chart_400KB.docx");
            let svgs: usize = doc
                .paragraphs_view()
                .iter()
                .flat_map(|p| p.images.iter())
                .filter(|im| im.format == DocImageFormat::Svg && im.bytes.starts_with(b"<svg"))
                .count();
            assert!(svgs >= 8, "应将 OOXML 图表渲染为矢量 SVG，实际 {svgs}");
        }

        // G-06: chartEx <mc:Fallback> PNG 兜底（领先 WPS 12.0 空白页）
        let p_ditu = root.join("24_cn_poitl_ditu_4.5MB.docx");
        if p_ditu.exists() {
            let doc = WordDocument::open(&p_ditu).expect("打开 24_cn_poitl_ditu_4.5MB.docx");
            let imgs: usize = doc.paragraphs_view().iter().map(|p| p.images.len()).sum();
            assert!(imgs >= 1, "chartEx 应回退提取内嵌地图 PNG，实际 {imgs}");
        }
    }
}
