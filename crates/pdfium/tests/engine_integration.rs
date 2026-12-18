use arc_pdf_comment::{create_text_markup, remove_text_markup};
use arc_pdf_edit::{
    add_text_watermark, add_watermark, apply_watermark, apply_watermark_group, extract_text_model,
    apply_text_model_and_generate_content, remove_watermark, remove_watermark_by_guid,
    remove_watermark_group, remove_watermarks, watermark_image_png, watermarks, TextEditSnapshot,
};
use arc_pdf_model::{GlyphInfo, PageId, WatermarkContentType, WatermarkDefinition, WatermarkSourceKind};
use arc_pdfium::*;
use image::ImageEncoder;
use std::path::PathBuf;


    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf")
    }

    #[test]
    fn document_page_and_text_wrappers_work() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        assert!(doc.page_count() > 0);
        let page = doc.page(PageId(0)).expect("load page");
        let text = page.text_page().expect("load text page");
        assert!(text.char_count() > 0, "smoke.pdf should contain text");
        let first = text
            .text(0, text.char_count().min(32))
            .expect("extract text");
        assert!(!first.trim().is_empty(), "first chars should not be blank");
    }

    #[test]
    fn navigation_wrappers_work() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        // The smoke fixture has no outline; reading an empty tree must be safe.
        let bookmarks = doc.bookmarks();
        assert!(bookmarks.is_empty() || !bookmarks[0].title.is_empty());
        let page = doc.page(PageId(0)).expect("load page");
        let text = page.text_page().expect("load text page");
        let links = text.page_link().expect("load web links");
        let _ = links.count_web_links();
    }

    #[test]
    fn annotation_and_object_readers_work() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let page = doc.page(PageId(0)).expect("load page");
        let annotations = page.annotations();
        for annot in &annotations {
            let _ = annot.string_value("Contents");
            let _ = annot.color(0);
            let _ = annot.quad_count();
        }
        let objects = page.objects();
        for object in &objects {
            let _ = object.object_type();
            let _ = object.bounds();
            let _ = object.matrix();
            let _ = object.fill_color();
        }
    }

    #[test]
    fn form_and_layer_wrappers_work() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let layers = doc.layers();
        assert!(layers.layers.is_empty() || !layers.layers[0].name.is_empty());
        let _ = layers.active;
    }

    #[test]
    fn render_region_respects_guard_and_clip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let (width_pt, height_pt) = doc.page_size(PageId(0)).expect("page size");
        let region = arc_pdf_model::Rect::new(0.0, 0.0, width_pt / 2.0, height_pt / 2.0);
        let full = doc.render_page(PageId(0), 1.0, &|| true).expect("full page");
        let tile = doc
            .render_region(PageId(0), region, 1.0, &|| true)
            .expect("region render")
            .expect("not skipped");
        assert!(tile.width < full.width);
        assert!(tile.height < full.height);
        assert_eq!(tile.pixels.len(), tile.width * tile.height * 4);
        let skipped = doc
            .render_region(PageId(0), region, 1.0, &|| false)
            .expect("guarded render");
        assert!(skipped.is_none());
    }

    #[test]
    fn render_page_contains_pdf_content_not_only_background() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let raster = doc.render_page(PageId(0), 1.0, &|| true).expect("render page");
        let mut colors = std::collections::HashSet::new();
        for pixel in raster.pixels.chunks_exact(4) {
            colors.insert((pixel[0], pixel[1], pixel[2]));
            if colors.len() > 8 {
                break;
            }
        }
        assert!(
            colors.len() > 8,
            "rendered page is a solid background: PDF content was not drawn"
        );
        let background = arc_pdfium::region_background_color(0, 0.0, 0.0, 1.0);
        let expected = [
            ((background >> 16) & 0xFF) as u8,
            ((background >> 8) & 0xFF) as u8,
            (background & 0xFF) as u8,
            255,
        ];
        let background_pixels = raster
            .pixels
            .chunks_exact(4)
            .filter(|pixel| {
                let white = pixel[0] == 255 && pixel[1] == 255 && pixel[2] == 255;
                let diagnostic = pixel[0] == expected[0]
                    && pixel[1] == expected[1]
                    && pixel[2] == expected[2]
                    && pixel[3] == expected[3];
                white || diagnostic
            })
            .count();
        assert!(
            background_pixels * 2 > raster.width * raster.height,
            "page background must be opaque white or the diagnostic colour"
        );
    }

    #[test]
    fn render_region_contains_pdf_content_not_only_background() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let (width_pt, height_pt) = doc.page_size(PageId(0)).expect("page size");
        let region = arc_pdf_model::Rect::new(0.0, 0.0, width_pt / 2.0, height_pt / 2.0);
        let raster = doc
            .render_region(PageId(0), region, 1.0, &|| true)
            .expect("region render")
            .expect("guard accepted");
        let mut colors = std::collections::HashSet::new();
        for pixel in raster.pixels.chunks_exact(4) {
            colors.insert((pixel[0], pixel[1], pixel[2]));
            if colors.len() > 8 {
                break;
            }
        }
        assert!(
            colors.len() > 8,
            "rendered tile is a solid background: PDF content was not drawn"
        );
        let background = arc_pdfium::region_background_color(0, 0.0, 0.0, 1.0);
        let expected = [
            ((background >> 16) & 0xFF) as u8,
            ((background >> 8) & 0xFF) as u8,
            (background & 0xFF) as u8,
            255,
        ];
        let background_pixels = raster
            .pixels
            .chunks_exact(4)
            .filter(|pixel| {
                let white = pixel[0] == 255 && pixel[1] == 255 && pixel[2] == 255;
                let diagnostic = pixel[0] == expected[0]
                    && pixel[1] == expected[1]
                    && pixel[2] == expected[2]
                    && pixel[3] == expected[3];
                white || diagnostic
            })
            .count();
        assert!(
            background_pixels * 2 > raster.width * raster.height,
            "tile background must be opaque white or the diagnostic colour"
        );
    }

    #[test]
    fn render_page_still_works_after_refactor() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let raster = doc.render_page(PageId(0), 1.0, &|| true).expect("render page");
        assert!(raster.width > 0 && raster.height > 0);
        assert_eq!(raster.pixels.len(), raster.width * raster.height * 4);
    }

    #[test]
    fn watermark_extension_add_read_remove_round_trip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let page = doc.page(PageId(0)).expect("load page");
        assert!(watermarks(&page).is_empty(), "fixture starts without watermarks");

        let definition = arc_pdf_model::WatermarkDefinition {
            id: "p1-round-trip".to_string(),
            text: Some("P1".to_string()),
            opacity: 0.5,
            rotation: 45.0,
            ..Default::default()
        };
        let obj = add_text_watermark(&page, &definition).expect("add watermark");
        assert!(obj > 0, "watermark should create a form object");

        let read = watermarks(&page);
        assert_eq!(read.len(), 1, "one watermark should be readable");
        assert_eq!(read[0].guid, definition.id);
        assert_eq!(read[0].text, "P1");
        assert!((read[0].opacity - 0.5).abs() < 0.01);

        remove_watermarks(&page).expect("remove watermark");
        assert!(watermarks(&page).is_empty(), "watermark should be removed");
    }

    #[test]
    fn watermark_remove_by_guid_preserves_other_envelopes() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).expect("open fixture");
        let page = doc.page(PageId(0)).expect("load page");
        let first = WatermarkDefinition {
            id: "keep-me".to_string(),
            text: Some("KEEP".to_string()),
            ..Default::default()
        };
        let second = WatermarkDefinition {
            id: "remove-me".to_string(),
            text: Some("REMOVE".to_string()),
            ..Default::default()
        };
        add_text_watermark(&page, &first).expect("add first watermark");
        add_text_watermark(&page, &second).expect("add second watermark");
        assert_eq!(watermarks(&page).len(), 2);

        remove_watermark_by_guid(&page, "remove-me").expect("remove by guid");
        let remaining = watermarks(&page);
        assert_eq!(remaining.len(), 1, "only the matching envelope should be removed");
        assert_eq!(remaining[0].guid, "keep-me");
    }

    #[test]
    fn watermark_group_undo_redo_round_trip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).expect("open fixture");
        let pages: Vec<_> = (0..doc.page_count().min(2)).map(|index| PageId(index as u32)).collect();
        let snapshots: Vec<_> = pages.iter().map(|page| WatermarkSnapshot {
            page: *page,
            definition: WatermarkDefinition {
                id: "group-watermark".to_string(),
                text: Some("GROUP".to_string()),
                ..Default::default()
            },
        }).collect();
        let _ = with_current_document(&doc, || apply_watermark_group(&snapshots))
            .expect("apply group");
        for page in &pages {
            let loaded = doc.page(*page).expect("load page");
            assert!(watermarks(&loaded).iter().any(|info| info.guid == "group-watermark"));
        }
        let _ = with_current_document(&doc, || remove_watermark_group(&snapshots))
            .expect("undo group");
        for page in &pages {
            let loaded = doc.page(*page).expect("load page");
            let remaining = watermarks(&loaded);
            assert!(remaining.is_empty(), "group undo should clear every page: page={page:?} remaining={remaining:?}");
        }
        let _ = with_current_document(&doc, || apply_watermark_group(&snapshots))
            .expect("redo group");
        for page in &pages {
            let loaded = doc.page(*page).expect("load page");
            assert!(watermarks(&loaded).iter().any(|info| info.guid == "group-watermark"));
        }
    }

    #[test]
    fn image_watermark_write_read_and_remove_round_trip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).expect("open fixture");
        let page = doc.page(PageId(0)).expect("load page");
        let mut source = image::RgbaImage::new(16, 12);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = image::Rgba([(x * 16) as u8, (y * 20) as u8, 200, 128]);
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(source.as_raw(), 16, 12, image::ExtendedColorType::Rgba8)
            .expect("encode test image");
        let definition = WatermarkDefinition {
            id: "image-watermark".to_string(),
            content_type: WatermarkContentType::File,
            source_data: Some(png),
            source_kind: Some(WatermarkSourceKind::Image),
            opacity: 0.6,
            ..Default::default()
        };
        add_watermark(&page, &definition).expect("add image watermark");
        let read = watermarks(&page);
        assert_eq!(read.len(), 1);
        assert!(read[0].is_image, "image envelope should be tagged as image");
        assert!(watermark_image_png(&page, 0).expect("read image").is_some());
        remove_watermark_by_guid(&page, "image-watermark").expect("remove image watermark");
        assert!(watermarks(&page).is_empty());
    }

    #[test]
    fn search_extension_finds_fixture_text() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let page = doc.page(PageId(0)).expect("load page");
        let text = page.text_page().expect("load text page");
        let first = text.text(0, text.char_count().min(16)).expect("text");
        let needle = first.chars().next().expect("non-empty fixture text").to_string();
        let hits = text.find(&needle);
        assert!(!hits.is_empty(), "search should find at least the first character");
        assert!(hits[0].1 >= 1);
        assert!(hits[0].2.size.width > 0.0 || hits[0].2.size.height > 0.0);
    }
    #[test]
    fn p2_open_render_text_commit_save_reopen_and_undo_round_trip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime.open_document(&fixture()).unwrap_or_else(|e| panic!("open fixture: {e}"));
        let raster = doc.render_page(PageId(0), 1.0, &|| true).unwrap_or_else(|e| panic!("render first page: {e}"));
        assert!(raster.width > 0 && raster.height > 0);
        {
            let page = doc.page(PageId(0)).expect("load page");
            let text = page.text_page().expect("load text page");
            assert!(text.char_count() > 0, "extract text");
        }

        let definition = arc_pdf_model::WatermarkDefinition {
            id: "p2-commit-save".to_string(),
            text: Some("P2 COMMITTED".to_string()),
            opacity: 0.7,
            rotation: 30.0,
            ..Default::default()
        };
        let snapshot = WatermarkSnapshot {
            page: PageId(0),
            definition: definition.clone(),
        };
        let mut editor = DocumentEditor::new(doc);
        let session_id = editor.add_session(true);
        let mut session = DeferredSession::new(
            false,
            Some(CommitPayload::new(snapshot.clone())),
            move |data| {
                let payload = data.expect("captured snapshot");
                let committed = payload
                    .as_any()
                    .downcast_ref::<WatermarkSnapshot>()
                    .expect("typed snapshot");
                apply_watermark(committed).map(|_| ())
            },
            || Box::new(NoopCommand),
            || Box::new(NoopCommand),
        );

        // Install the editor document for the commit segment (the real actor
        // does this on its dedicated worker).
        let document = editor.document() as *const Document;
        // SAFETY: the closure runs synchronously inside `with_current_document`
        // while `editor` is not otherwise borrowed.
        let did_commit = with_current_document(unsafe { &*document }, || {
            editor
                .commit_session(session_id, &session, Box::new(NoopCommand), Box::new(NoopCommand))
        })
        .unwrap_or_else(|e| panic!("commit session: {e}"));
        assert!(did_commit, "first commit must run");
        assert!(!editor
            .commit_session(session_id, &session, Box::new(NoopCommand), Box::new(NoopCommand))
            .expect("second commit"));
        session.cleanup();
        assert!(session.is_empty());

        let page = editor.document().page(PageId(0)).expect("page");
        let before_save = watermarks(&page);
        assert_eq!(before_save.len(), 1);
        assert_eq!(before_save[0].guid, definition.id);
        drop(page);

        let temp = tempfile::tempdir().expect("temp dir");
        let saved = temp.path().join("saved.pdf");
        let outcome = editor
            .commit_sessions_then_save(&saved, Vec::new())
            .unwrap_or_else(|e| panic!("atomic save: {e}"));
        assert!(!editor.dirty().any());
        assert_eq!(outcome.generation, editor.generation());

        let reopened = runtime.open_document(&saved).unwrap_or_else(|e| panic!("reopen saved file: {e}"));
        let page = reopened.page(PageId(0)).expect("page in saved file");
        let read = watermarks(&page);
        assert_eq!(read.len(), 1, "watermark survived save + reopen");
        assert_eq!(read[0].guid, definition.id);
        assert_eq!(read[0].text, "P2 COMMITTED");
        drop(page);
        drop(reopened);

        // Undo/redo use real reversible commands, replayed with the document
        // installed on the executor thread.
        let undo = RemoveWatermarkCommand {
            definition: definition.clone(),
            page: PageId(0),
        };
        let redo = AddWatermarkCommand {
            definition: definition.clone(),
            page: PageId(0),
        };
        editor.register_undo(Box::new(undo), Box::new(redo));
        assert!(editor.can_undo());
        editor.undo().unwrap_or_else(|e| panic!("undo removes watermark: {e}"));
        {
            let page = editor.document().page(PageId(0)).expect("page");
            assert!(watermarks(&page).is_empty(), "undo cleared memory state");
        }
        editor.redo().expect("redo restores watermark");
        {
            let page = editor.document().page(PageId(0)).expect("page");
            let restored = watermarks(&page);
            assert_eq!(restored.len(), 1);
            assert_eq!(restored[0].guid, definition.id);
        }
    }

    #[test]
    fn p3_text_edit_extract_mutate_writeback_and_reopen_round_trip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime
            .open_document(&fixture())
            .unwrap_or_else(|e| panic!("open fixture: {e}"));

        // Phase 1: extract from real PDF objects. The model must be safe to
        // carry across the actor boundary and internally order-isomorphic.
        let before = {
            let page = doc.page(PageId(0)).expect("load page");
            extract_text_model(&page).expect("extract text model")
        };
        assert!(before.is_order_isomorphic());
        assert!(!before.characters.is_empty(), "fixture has text objects");
        assert!(!before.semantic_string().trim().is_empty());

        // Phase 2: simulate a text edit by replacing the first glyph's raw
        // charcode. Semantic text is updated too, so re-extraction sees it.
        let mut after = before.clone();
        let replacement = if before.characters[0].char_code == b'X' as u32 {
            b'Y' as u32
        } else {
            b'X' as u32
        };
        after.characters[0].char_code = replacement;
        after.characters[0].semantic_text =
            char::from_u32(replacement).unwrap().to_string();
        assert!(after.is_order_isomorphic());

        // Phase 3: write back and regenerate content on the same page handle.
        // PDFium reparses page objects on FPDF_LoadPage, so a separate
        // flush would discard the in-memory edit.
        {
            let page = doc.page(PageId(0)).expect("load page");
            apply_text_model_and_generate_content(&page, &after)
                .expect("apply text model and generate content");
            let reread = extract_text_model(&page).expect("re-extract");
            assert!(
                reread.is_order_isomorphic(),
                "write-back must preserve order isomorphism"
            );
            assert_eq!(reread.characters[0].char_code, replacement);
            assert_eq!(
                reread.semantic_string().chars().next(),
                char::from_u32(replacement)
            );
        }

        // Phase 4: save, reopen, and verify persistence on disk.
        let mut editor = DocumentEditor::new(doc);
        editor.mark_content_dirty(0);
        let temp = tempfile::tempdir().expect("temp dir");
        let saved = temp.path().join("text-edit.pdf");
        editor
            .commit_sessions_then_save(&saved, Vec::new())
            .unwrap_or_else(|e| panic!("save after text edit: {e}"));
        let reopened = runtime
            .open_document(&saved)
            .unwrap_or_else(|e| panic!("reopen text-edit.pdf: {e}"));
        {
            let page = reopened.page(PageId(0)).expect("page in saved PDF");
            let persisted = extract_text_model(&page).expect("extract saved model");
            assert_eq!(persisted.characters[0].char_code, replacement);
        }
        drop(reopened);

        // Phase 5: undo restores the original model through the typed
        // command, then redo reapplies the edit.
        let snapshot = TextEditSnapshot {
            page: PageId(0),
            before,
            after,
        };
        let (undo, redo) = snapshot.commands();
        editor.register_undo(undo, redo);
        editor.undo().expect("undo text edit");
        {
            let page = editor.document().page(PageId(0)).expect("page");
            let restored = extract_text_model(&page).expect("extract after undo");
            assert_ne!(restored.characters[0].char_code, replacement);
        }
        editor.redo().expect("redo text edit");
        {
            let page = editor.document().page(PageId(0)).expect("page");
            let restored = extract_text_model(&page).expect("extract after redo");
            assert_eq!(restored.characters[0].char_code, replacement);
        }
    }

    #[test]
    fn inserted_glyph_without_charcode_round_trips() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime
            .open_document(&fixture())
            .unwrap_or_else(|e| panic!("open fixture: {e}"));

        let before = {
            let page = doc.page(PageId(0)).expect("load page");
            extract_text_model(&page).expect("extract text model")
        };
        let template = before.characters.first().expect("fixture has glyphs").clone();
        let inserted = GlyphInfo::simple(0, 'X', template.origin, template.rect);

        let mut after = before.clone();
        assert!(after.insert_glyphs(1, vec![inserted]));

        {
            let page = doc.page(PageId(0)).expect("load page");
            apply_text_model_and_generate_content(&page, &after)
                .expect("apply inserted glyph");
            let reread = extract_text_model(&page).expect("re-extract inserted glyph");
            assert!(
                reread.semantic_string().contains('X'),
                "typed character must survive write-back"
            );
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn inserted_cjk_glyph_uses_subset_font_and_round_trips() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime
            .open_document(&fixture())
            .unwrap_or_else(|e| panic!("open fixture: {e}"));

        let before = {
            let page = doc.page(PageId(0)).expect("load page");
            extract_text_model(&page).expect("extract text model")
        };
        let template = before.characters.first().expect("fixture has glyphs").clone();
        let inserted = GlyphInfo::simple(0, '中', template.origin, template.rect);

        let mut after = before.clone();
        assert!(after.insert_glyphs(1, vec![inserted]));

        {
            let page = doc.page(PageId(0)).expect("load page");
            apply_text_model_and_generate_content(&page, &after)
                .expect("apply inserted CJK glyph with subset fallback");
            let reread = extract_text_model(&page).expect("re-extract inserted CJK glyph");
            let cjk = reread
                .characters
                .iter()
                .find(|character| character.semantic_text == "中")
                .expect("inserted glyph survived write-back");
            assert_ne!(cjk.char_code, 0, "CJK glyph must resolve to a real CID/GID");
        }

        let mut editor = DocumentEditor::new(doc);
        editor.mark_content_dirty(0);
        let temp = tempfile::tempdir().expect("temp dir");
        let saved = temp.path().join("cjk-text-edit.pdf");
        editor
            .commit_sessions_then_save(&saved, Vec::new())
            .unwrap_or_else(|e| panic!("save after CJK text edit: {e}"));
        let reopened = runtime
            .open_document(&saved)
            .unwrap_or_else(|e| panic!("reopen cjk-text-edit.pdf: {e}"));
        {
            let page = reopened.page(PageId(0)).expect("page in saved PDF");
            let persisted = extract_text_model(&page).expect("extract saved model");
            assert!(
                persisted.semantic_string().contains('中'),
                "CJK glyph must survive save/reopen"
            );
        }
    }

    #[test]
    fn text_selection_hit_test_and_markup_round_trip() {
        let runtime = PdfiumRuntime::init();
        let doc = runtime
            .open_document(&fixture())
            .unwrap_or_else(|e| panic!("open fixture: {e}"));
        let page = doc.page(PageId(0)).expect("load page");
        let text = page.text_page().expect("load text page");
        assert!(text.char_count() > 0, "fixture has selectable text");

        let first = text.char_box(0).expect("first char box");
        let x = (first.origin.x + first.size.width * 0.5) as f64;
        let y = (first.origin.y + first.size.height * 0.5) as f64;
        let index = text.char_index_at(x, y, 4.0, 4.0);
        assert!(index.is_some(), "character hit test should find the first char");

        let count = text.char_count().min(5);
        let selection = text.selection_snapshot(0, count, 9).expect("selection snapshot");
        assert_eq!(selection.generation, 9);
        assert_eq!(selection.count, count);
        assert!(!selection.rects.is_empty(), "selection has line boxes");
        assert!(!selection.text.is_empty(), "selection carries text snapshot");

        let before = page.annotations().len();
        let created = create_text_markup(&page, arc_pdf_model::MarkupStyle::default(), &selection.rects)
            .expect("create markup");
        assert!(created < page.annotations().len(), "annotation was appended");
        assert_eq!(page.annotations().len(), before + 1);
        remove_text_markup(&page, created).expect("remove markup");
        assert_eq!(page.annotations().len(), before, "undo replay removed the annotation");
    }

    #[derive(Debug)]
    struct NoopCommand;
    impl Command for NoopCommand {
        fn label(&self) -> &'static str { "noop" }
        fn execute(&self) -> Result<Box<dyn Command>> { Ok(Box::new(NoopCommand)) }
    }

    #[derive(Debug)]
    struct AddWatermarkCommand {
        definition: arc_pdf_model::WatermarkDefinition,
        page: PageId,
    }
    impl Command for AddWatermarkCommand {
        fn label(&self) -> &'static str { "Add watermark" }
        fn execute(&self) -> Result<Box<dyn Command>> {
            apply_watermark(&WatermarkSnapshot {
                page: self.page,
                definition: self.definition.clone(),
            })?;
            Ok(Box::new(RemoveWatermarkCommand {
                definition: self.definition.clone(),
                page: self.page,
            }))
        }
    }

    #[derive(Debug)]
    struct RemoveWatermarkCommand {
        definition: arc_pdf_model::WatermarkDefinition,
        page: PageId,
    }
    impl Command for RemoveWatermarkCommand {
        fn label(&self) -> &'static str { "Remove watermark" }
        fn execute(&self) -> Result<Box<dyn Command>> {
            remove_watermark(&WatermarkSnapshot {
                page: self.page,
                definition: self.definition.clone(),
            })?;
            Ok(Box::new(AddWatermarkCommand {
                definition: self.definition.clone(),
                page: self.page,
            }))
        }
    }


