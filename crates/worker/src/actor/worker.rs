use super::edit::{EditCommand, EditSnapshot};
use super::guard::RenderGuard;
use super::message::{LayerSnapshot, PagesSnapshot, Request};
use super::session::{
    annotation_commands, annotation_removal_commands, commands_for, delete_page_commands,
    fillsign_commands, image_commands, insert_blank_page_commands, insert_pages_commands,
    markup_commands, move_page_commands, object_matrix_commands, reorder_commands,
    rotate_page_commands, MoveInkCommand, UpdateAnnotationCommand, WatermarkSession,
};
use super::types::{ActorError, DocumentInfo, EditOutcome, EditReply, SaveReport, UndoStatus};
use crate::pdfium_gate::PdfiumGate;
use arc_pdf_comment::{
    annotation_edit_at, annotation_snapshots, annotation_state_at, create_annotation,
    create_text_markup, move_ink_annotation, remove_annotation, update_annotation,
};
use arc_pdf_edit::{
    create_image, create_text, extract_page_elements, object_matrix, paragraph_at, remove_object,
    reorder_object, transform_object,
};
use arc_pdf_fill_sign::create_fill_sign;
use arc_pdf_model::{PageId, TextSelection};
use arc_pdf_organize::{
    append_pages_from_path, delete_page, export_pages, insert_blank_page, insert_pages_from_bytes,
    move_page, rotate_page,
};
use arc_pdfium::{Document, DocumentEditor, EditImpact, PendingSession, Scope};
use futures::StreamExt;
use std::path::PathBuf;

fn with_pdfium_slot<T>(
    guard: &RenderGuard,
    job: impl FnOnce() -> Result<T, ActorError>,
) -> Result<T, ActorError> {
    let key = guard.key();
    log::debug!(
        "[Render][Gate] submit key: {:?} priority: {:?}",
        key,
        guard.priority()
    );
    if !guard.valid() {
        log::debug!("[Render][Gate] cancelled before enqueue key: {:?}", key);
        PdfiumGate::cancel(&key);
        return Err(ActorError::Engine("render cancelled before enqueue".into()));
    }
    let ticket = PdfiumGate::submit(key, guard.priority()).map_err(|decision| {
        log::debug!(
            "[Render][Gate] rejected key: {:?} decision: {:?}",
            key,
            decision
        );
        ActorError::Engine(format!("render queue: {decision:?}"))
    })?;
    log::debug!("[Render][Gate] queued key: {:?}", key);
    let _permit = ticket.enter().ok_or_else(|| {
        log::debug!("[Render][Gate] cancelled while waiting key: {:?}", key);
        ActorError::Engine("render cancelled".into())
    })?;
    log::debug!("[Render][Gate] entered key: {:?}", key);
    job()
}

fn changed<T>(value: T, impact: EditImpact, editor: &DocumentEditor) -> EditReply<T> {
    EditReply {
        value,
        outcome: EditOutcome::Changed {
            impact,
            generation: editor.generation(),
        },
    }
}

fn unchanged<T>(value: T, editor: &DocumentEditor) -> EditReply<T> {
    EditReply {
        value,
        outcome: EditOutcome::Unchanged {
            generation: editor.generation(),
        },
    }
}

fn impact_for_command(command: &EditCommand) -> EditImpact {
    match command {
        EditCommand::EditText(edit) => EditImpact::page(Scope::Content, edit.page()),
        EditCommand::AddWatermark(edit) => EditImpact::page(Scope::Content, edit.page),
        EditCommand::RemoveWatermark(page, _) => EditImpact::page(Scope::Content, *page),
        EditCommand::AddWatermarkGroup(edits) | EditCommand::RemoveWatermarkGroup(edits) => {
            EditImpact::pages(Scope::Content, edits.iter().map(|edit| edit.page))
        }
    }
}

fn document_info(doc: &Document) -> DocumentInfo {
    let page_count = doc.page_count();
    let page_sizes = (0..page_count)
        .filter_map(|index| {
            doc.page_size(PageId(index as u32))
                .ok()
                .map(|(width, height)| arc_pdf_model::Size::new(width, height))
        })
        .collect();
    let page_rotations = (0..page_count)
        .map(|index| {
            doc.page(PageId(index as u32))
                .and_then(|page| page.rotation())
                .map(|rotation| rotation.rem_euclid(4) as u8)
                .unwrap_or(0)
        })
        .collect();
    DocumentInfo {
        page_count,
        page_sizes,
        page_rotations,
        generation: arc_pdf_model::ContentGeneration::default(),
    }
}

fn pages_snapshot_of(editor: &DocumentEditor) -> PagesSnapshot {
    PagesSnapshot {
        page_count: editor.document().page_count(),
        generation: editor.generation(),
        content_generation: editor.content_generation(),
        can_undo: editor.can_undo(),
        can_redo: editor.can_redo(),
    }
}

fn handle(
    request: Request,
    editor: &mut Option<DocumentEditor>,
    runtime: &arc_pdfium::PdfiumRuntime,
    detached: &mut std::collections::HashMap<(PageId, usize), usize>,
) {
    let mut doc = editor.as_mut().map(|editor| editor.document());
    match request {
        Request::Open { path, reply } => {
            let result = runtime
                .open_document(&path)
                .map(|opened| {
                    let info = document_info(&opened);
                    *editor = Some(DocumentEditor::new(opened));
                    info
                })
                .map_err(|error| ActorError::Engine(error.to_string()));
            let _ = reply.send(result);
        }
        Request::Metadata(reply) => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|editor| {
                    let mut info = document_info(editor.document());
                    info.generation = editor.content_generation();
                    info
                });
            let _ = reply.send(result);
        }
        Request::Outline(reply) => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|document| document.outline())
                .map_err(|error| ActorError::Engine(error.to_string()));
            let _ = reply.send(result);
        }
        Request::UserBookmarks(reply) => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|document| arc_pdf_outline::read_user_bookmarks(document))
                .map_err(|error| ActorError::Engine(error.to_string()));
            let _ = reply.send(result);
        }
        Request::ToggleUserBookmark {
            page,
            title,
            top_y,
            reply,
        } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if page >= editor.document().page_count() {
                        return Err(ActorError::Engine(format!(
                            "bookmark page out of range: {page}"
                        )));
                    }
                    let marked = arc_pdf_outline::toggle_user_bookmark(
                        editor.document(),
                        page,
                        &title,
                        top_y,
                    );
                    editor.mark_structure_dirty();
                    Ok(marked)
                });
            let _ = reply.send(result);
        }
        Request::Layers(reply) => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|document| {
                    let manager = document.layers();
                    manager
                        .layers
                        .iter()
                        .enumerate()
                        .map(|(index, layer)| LayerSnapshot {
                            name: layer.name.clone(),
                            visible: layer.visible,
                            active: manager.active == Some(index),
                        })
                        .collect()
                })
                .map_err(|error| ActorError::Engine(error.to_string()));
            let _ = reply.send(result);
        }
        Request::SetLayerVisible {
            index,
            visible,
            reply,
        } => {
            let result = doc
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let mut manager = document.layers();
                    manager
                        .set_visible(document, index, visible)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::Annotations(reply) => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|document| annotation_snapshots(document))
                .map_err(|error| ActorError::Engine(error.to_string()));
            let _ = reply.send(result);
        }
        Request::Links { pages, reply } => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|document| arc_pdfium::link_snapshots_for_pages(document, &pages));
            let _ = reply.send(result);
        }
        Request::CropBoxOffset { page, reply } => {
            let result: Result<(f32, f32), ActorError> = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    Ok(handle.crop_box_offset())
                });
            let _ = reply.send(result);
        }
        Request::ExtractText { page, reply } => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    arc_pdf_edit::extract_text_model(&handle)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::Search { query, reply } => {
            let result = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let mut hits = Vec::new();
                    for index in 0..document.page_count() {
                        let page = arc_pdf_model::PageId(index as u32);
                        hits.extend(
                            arc_pdf_search::search_page(document, page, &query)
                                .map_err(|e| ActorError::Engine(e.to_string()))?,
                        );
                    }
                    Ok(hits)
                });
            let _ = reply.send(result);
        }
        Request::PreviewText {
            page,
            before,
            after,
            reply,
        } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if before != after {
                        {
                            let document = editor.document();
                            let handle = document
                                .page(page)
                                .map_err(|error| ActorError::Engine(error.to_string()))?;
                            arc_pdf_edit::apply_text_model_and_generate_content(&handle, &after)
                                .map_err(|error| ActorError::Engine(error.to_string()))?;
                        }
                        let (undo, redo) = arc_pdf_edit::TextEditSnapshot {
                            page,
                            before,
                            after,
                        }
                        .commands();
                        editor.register_undo(
                            undo,
                            redo,
                            EditImpact::page(Scope::Content, page),
                        );
                        editor.mark_content_dirty(page.0);
                    }
                    Ok(snapshot_of(editor))
                });
            let _ = reply.send(result);
        }
        Request::HitTestText { page, point, reply } => {
            let result: std::result::Result<Option<usize>, ActorError> = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let text = handle
                        .text_page()
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let height = handle
                        .size()
                        .map_err(|error| ActorError::Engine(error.to_string()))?
                        .height;
                    Ok(text.char_index_at(point.x as f64, (height - point.y) as f64, 6.0, 6.0))
                });
            let _ = reply.send(result);
        }
        Request::ParagraphAt { page, point, reply } => {
            let result: std::result::Result<Option<arc_pdf_edit::ParagraphSnapshot>, ActorError> =
                doc.as_ref()
                    .ok_or_else(|| ActorError::Engine("no document open".into()))
                    .and_then(|document| {
                        let handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        paragraph_at(&handle, point)
                            .map_err(|error| ActorError::Engine(error.to_string()))
                    });
            let _ = reply.send(result);
        }
        Request::ExtractElements { page, reply } => {
            let result: std::result::Result<Vec<arc_pdf_edit::PageElement>, ActorError> = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let links: Vec<_> = annotation_snapshots(document)
                        .into_iter()
                        .filter(|annotation| annotation.page == page)
                        .collect();
                    let handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    extract_page_elements(&handle, &links)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::SelectText {
            page,
            start,
            end,
            generation,
            word,
            reply,
        } => {
            let result: std::result::Result<Option<TextSelection>, ActorError> = doc
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|document| {
                    let handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let text = handle
                        .text_page()
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let range = if word {
                        let (a, b) = text.word_range(start);
                        TextSelection::from_indices(page, a, b, generation)
                    } else {
                        TextSelection::from_indices(page, start, end, generation)
                    };
                    text.selection_snapshot(range.start, range.count, generation)
                        .map(Some)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::CreateMarkup { edit, reply } => {
            let result: std::result::Result<EditReply<Option<usize>>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if edit.is_empty() {
                        return Ok(unchanged(None, editor));
                    }
                    let index = {
                        let document = editor.document();
                        let page = document
                            .page(edit.page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        create_text_markup(&page, edit.style, &edit.quads)
                            .map_err(|error| ActorError::Engine(error.to_string()))?
                    };
                    let (undo, redo) = markup_commands(&edit, index);
                    let impact = EditImpact::page(Scope::Comments, edit.page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_annotation_dirty(edit.page.0);
                    Ok(changed(Some(index), impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::CreateAnnotation { edit, reply } => {
            let result: std::result::Result<EditReply<Option<usize>>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let index = {
                        let document = editor.document();
                        let page = document
                            .page(edit.page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        create_annotation(&page, &edit)
                            .map_err(|error| ActorError::Engine(error.to_string()))?
                    };
                    let (undo, redo) = annotation_commands(&edit, index);
                    let impact = EditImpact::page(Scope::Comments, edit.page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_annotation_dirty(edit.page.0);
                    Ok(changed(Some(index), impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::CreateFillSign { edit, reply } => {
            let result: std::result::Result<EditReply<Option<usize>>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let index = {
                        let document = editor.document();
                        let page = document
                            .page(edit.page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        create_fill_sign(&page, &edit)
                            .map_err(|error| ActorError::Engine(error.to_string()))?
                    };
                    let (undo, redo) = fillsign_commands(&edit, index);
                    let impact = EditImpact::page(Scope::Comments, edit.page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_annotation_dirty(edit.page.0);
                    Ok(changed(Some(index), impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::RotatePage { index, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let rotation = rotate_page(editor.document(), index)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let (undo, redo) = rotate_page_commands(index, rotation.0, rotation.1);
                    let impact = EditImpact::full();
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_structure_dirty();
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::DeletePage { index, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let data = delete_page(editor.document(), index)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let (undo, redo) = delete_page_commands(index, data);
                    let impact = EditImpact::full();
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_structure_dirty();
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::MovePage { from, to, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let (old_order, new_order) = move_page(editor.document(), from, to)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let (undo, redo) = move_page_commands(old_order, new_order);
                    let impact = EditImpact::full();
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_structure_dirty();
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::InsertBlankPage {
            index,
            width,
            height,
            reply,
        } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    insert_blank_page(editor.document(), index, width, height)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let (undo, redo) = insert_blank_page_commands(index, width, height);
                    let impact = EditImpact::full();
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_structure_dirty();
                    let snapshot = pages_snapshot_of(editor);
                    Ok(changed(snapshot, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::AppendPages { path, index, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let inserted = append_pages_from_path(editor.document(), &path, index)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let indices: Vec<usize> = (index..index + inserted).collect();
                    let data = export_pages(editor.document(), &indices)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let (undo, redo) = insert_pages_commands(index, data, inserted);
                    let impact = EditImpact::full();
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_structure_dirty();
                    let snapshot = pages_snapshot_of(editor);
                    Ok(changed((inserted, snapshot), impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::ExportPages { indices, reply } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    export_pages(editor.document(), &indices)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::InsertPagesFromBytes {
            data,
            index,
            expected_count,
            reply,
        } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    insert_pages_from_bytes(editor.document(), &data, index, expected_count)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let (undo, redo) = insert_pages_commands(index, data, expected_count);
                    let impact = EditImpact::full();
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_structure_dirty();
                    let snapshot = pages_snapshot_of(editor);
                    Ok(changed(snapshot, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::FormWidgets { page, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    Ok(document
                        .form_handler()
                        .map(|form| form.widgets_on_page(&page_handle))
                        .unwrap_or_default())
                });
            let _ = reply.send(result);
        }
        Request::FormFieldAt { page, point, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let height = page_handle
                        .size()
                        .map_err(|error| ActorError::Engine(error.to_string()))?
                        .height;
                    let user_point = (point.x as f64, (height - point.y) as f64);
                    Ok(document
                        .form_handler()
                        .and_then(|form| form.field_info_at(user_point, &page_handle)))
                });
            let _ = reply.send(result);
        }
        Request::SetFormFieldValue {
            page,
            point,
            value,
            reply,
        } => {
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let ok = {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        let height = page_handle
                            .size()
                            .map_err(|error| ActorError::Engine(error.to_string()))?
                            .height;
                        let user_point = (point.x as f64, (height - point.y) as f64);
                        document.form_handler().is_some_and(|form| {
                            form.set_text_field_value(user_point, &value, &page_handle)
                        })
                    };
                    if ok {
                        let impact = EditImpact::page(Scope::Form, page);
                        editor.mark_form_dirty(page.0);
                        Ok(changed(true, impact, editor))
                    } else {
                        Ok(unchanged(false, editor))
                    }
                });
            let _ = reply.send(result);
        }
        Request::ResetFormFocus => {
            if let Some(editor) = editor.as_mut() {
                if let Some(form) = editor.document().form_handler() {
                    form.reset_focus();
                }
            }
        }
        Request::RemoveAnnotation { page, index, reply } => {
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let snapshot = {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        annotation_edit_at(&page_handle, index)
                    };
                    let Some(edit) = snapshot else {
                        return Ok(unchanged(false, editor));
                    };
                    {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        remove_annotation(&page_handle, index)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                    }
                    let (undo, redo) = annotation_removal_commands(page, index, &edit);
                    let impact = EditImpact::page(Scope::Comments, page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_annotation_dirty(page.0);
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::UpdateAnnotation {
            page,
            index,
            state,
            reply,
        } => {
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let before = {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        annotation_state_at(&page_handle, index)
                    };
                    let Some(before) = before else {
                        return Ok(unchanged(false, editor));
                    };
                    if before == state {
                        return Ok(unchanged(true, editor));
                    }
                    {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        update_annotation(&page_handle, index, &state)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                    }
                    let impact = EditImpact::page(Scope::Comments, page);
                    editor.register_undo(
                        Box::new(UpdateAnnotationCommand::new(page, index, before)),
                        Box::new(UpdateAnnotationCommand::new(page, index, state.clone())),
                        impact.clone(),
                    );
                    editor.mark_annotation_dirty(page.0);
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::MoveInkAnnotation {
            page,
            index,
            dx,
            dy,
            reply,
        } => {
            log::info!(
                "[InkDrag] actor MoveInkAnnotation recv page={:?} index={} dx={:.2} dy={:.2}",
                page,
                index,
                dx,
                dy
            );
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        move_ink_annotation(&page_handle, index, dx, dy)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                    }
                    let impact = EditImpact::page(Scope::Comments, page);
                    editor.register_undo(
                        Box::new(MoveInkCommand::new(page, index, -dx, -dy)),
                        Box::new(MoveInkCommand::new(page, index, dx, dy)),
                        impact.clone(),
                    );
                    // Annotation edits stay on the cheap path: no generation bump.
                    editor.mark_annotation_dirty(page.0);
                    log::info!("[InkDrag] actor MoveInkAnnotation committed + undo registered");
                    Ok(changed(true, impact, editor))
                });
            log::info!(
                "[InkDrag] actor MoveInkAnnotation result={:?}",
                result.as_ref().map(|b| b.value)
            );
            let _ = reply.send(result);
        }
        Request::CreateImage { edit, reply } => {
            let result: std::result::Result<EditReply<Option<usize>>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let index = {
                        let document = editor.document();
                        let page = document
                            .page(edit.page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        create_image(&page, &edit)
                            .map_err(|error| ActorError::Engine(error.to_string()))?
                    };
                    let (undo, redo) = image_commands(&edit, index);
                    let impact = EditImpact::page(Scope::Content, edit.page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_content_dirty(edit.page.0);
                    Ok(changed(Some(index), impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::CreateText {
            page,
            point,
            font_size,
            reply,
        } => {
            let result: std::result::Result<EditReply<(usize, arc_pdf_model::TextModel)>, ActorError> =
                editor
                    .as_mut()
                    .ok_or_else(|| ActorError::Engine("no document open".into()))
                    .and_then(|editor| {
                        let (index, mut model, baseline) = {
                            let document = editor.document();
                            let handle = document
                                .page(page)
                                .map_err(|error| ActorError::Engine(error.to_string()))?;
                            let height = handle
                                .size()
                                .map_err(|error| ActorError::Engine(error.to_string()))?
                                .height;
                            let index = create_text(&handle, point, font_size)
                                .map_err(|error| ActorError::Engine(error.to_string()))?;
                            let model = arc_pdf_edit::extract_text_model(&handle)
                                .map_err(|error| ActorError::Engine(error.to_string()))?;
                            (index, model, height - point.y)
                        };
                        let char_start = model.characters.len();
                        model.objects.push(arc_pdf_model::TextObjectInfo {
                            object_index: model.objects.len(),
                            char_start,
                            char_end: char_start,
                            font_name: "Helvetica".into(),
                            font_size,
                            matrix_e: point.x,
                            matrix_f: baseline,
                            char_spacing: 0.0,
                            word_spacing: 0.0,
                        });
                        let impact = EditImpact::page(Scope::Content, page);
                        editor.mark_content_dirty(page.0);
                        Ok(changed((index, model), impact, editor))
                    });
            let _ = reply.send(result);
        }
        Request::SetObjectMatrix {
            page,
            index,
            matrix,
            reply,
        } => {
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let before = {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        object_matrix(&page_handle, index)
                    };
                    let Some(before) = before else {
                        return Ok(unchanged(false, editor));
                    };
                    {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        transform_object(&page_handle, index, matrix)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                    }
                    let (undo, redo) = object_matrix_commands(page, index, before, matrix);
                    let impact = EditImpact::page(Scope::Content, page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_content_dirty(page.0);
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::RemoveObject { edit, index, reply } => {
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    {
                        let document = editor.document();
                        let page = document
                            .page(edit.page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        remove_object(&page, index)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                    }
                    let (undo, redo) = image_commands(&edit, index);
                    let impact = EditImpact::page(Scope::Content, edit.page);
                    editor.register_undo(redo, undo, impact.clone());
                    editor.mark_content_dirty(edit.page.0);
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::ReorderObject {
            page,
            from,
            to,
            reply,
        } => {
            let result: std::result::Result<EditReply<bool>, ActorError> = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if from == to {
                        return Ok(unchanged(true, editor));
                    }
                    {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        reorder_object(&page_handle, from, to)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                    }
                    let (undo, redo) = reorder_commands(page, from, to);
                    let impact = EditImpact::page(Scope::Content, page);
                    editor.register_undo(undo, redo, impact.clone());
                    editor.mark_content_dirty(page.0);
                    Ok(changed(true, impact, editor))
                });
            let _ = reply.send(result);
        }
        Request::RenderPage {
            page,
            scale,
            guard,
            reply,
        } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if !guard.can_render_in_region(editor.content_generation()) {
                        return Err(ActorError::Engine("stale".into()));
                    }
                    with_pdfium_slot(&guard, || render_page(editor, page, scale, &guard))
                });
            let _ = reply.send(result);
        }
        Request::RenderRegion {
            page,
            rect,
            scale,
            guard,
            reply,
        } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if !guard.can_render_in_region(editor.content_generation()) {
                        return Ok(None);
                    }
                    with_pdfium_slot(&guard, || {
                        editor
                            .document()
                            .render_region(page, rect, scale, &|| {
                                guard.can_render_in_region(editor.content_generation())
                            })
                            .map_err(|error| ActorError::Engine(error.to_string()))
                    })
                });
            let _ = reply.send(result);
        }
        Request::RenderAnnotation {
            page,
            index,
            scale,
            guard,
            reply,
        } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    if !guard.can_render_in_region(editor.content_generation()) {
                        return Ok(None);
                    }
                    with_pdfium_slot(&guard, || {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        let annotations = page_handle.annotations();
                        let Some(annotation) = annotations.get(index) else {
                            return Ok(None);
                        };
                        if !guard.can_render_in_region(editor.content_generation()) {
                            return Ok(None);
                        }
                        annotation
                            .render_appearance(
                                &page_handle,
                                document.form_handler().as_ref(),
                                scale,
                            )
                            .map(Some)
                            .map_err(|error| ActorError::Engine(error.to_string()))
                    })
                });
            let _ = reply.send(result);
        }
        Request::ExtractImage { page, index, reply } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    page_handle
                        .extract_image_bitmap(index)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::DetachImage { page, index, reply } => {
            let key = (page, index);
            let result = if detached.contains_key(&key) {
                Ok(Some(detached[&key]))
            } else {
                // Remove the object from the page and bump the content
                // generation so the reader drops cached tiles that still show
                // the image at its old position. Mirrors Swift's
                // `markContentStreamModified()` + `invalidateContent`.
                let detached_token = editor
                    .as_ref()
                    .ok_or_else(|| ActorError::Engine("no document open".into()))
                    .and_then(|editor| {
                        let document = editor.document();
                        let page_handle = document
                            .page(page)
                            .map_err(|error| ActorError::Engine(error.to_string()))?;
                        Ok(page_handle.detach_object(index))
                    });
                match detached_token {
                    Ok(Some((token, _))) => {
                        detached.insert(key, token);
                        if let Some(editor) = editor.as_mut() {
                            editor.mark_content_dirty(page.0);
                        }
                        Ok(Some(token))
                    }
                    Ok(None) => Ok(None),
                    Err(err) => Err(err),
                }
            };
            let _ = reply.send(result);
        }
        Request::ReattachImage {
            page,
            token,
            index,
            reply,
        } => {
            detached.remove(&(page, index));
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    page_handle
                        .reattach_object(token, index)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            // Reinserting changes the page content stream; advance the
            // generation so tiles repaint with the restored object.
            if result.is_ok() {
                if let Some(editor) = editor.as_mut() {
                    editor.mark_content_dirty(page.0);
                }
            }
            let _ = reply.send(result);
        }
        Request::AnnotationGeometry { page, index, reply } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    let annotations = page_handle.annotations();
                    let Some(annotation) = annotations.get(index) else {
                        return Ok(None);
                    };
                    annotation
                        .vector_geometry(&page_handle)
                        .map(Some)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::AnnotationSnapshotAt { page, index, reply } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|editor| {
                    annotation_snapshots(editor.document())
                        .into_iter()
                        .find(|item| item.page == page && item.index == index)
                })
                .map_err(|error| ActorError::Engine(error.to_string()));
            let _ = reply.send(result);
        }
        Request::AnnotationStateAt { page, index, reply } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    Ok(annotation_state_at(&page_handle, index))
                });
            let _ = reply.send(result);
        }
        Request::AnnotationEditAt { page, index, reply } => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let document = editor.document();
                    let page_handle = document
                        .page(page)
                        .map_err(|error| ActorError::Engine(error.to_string()))?;
                    Ok(annotation_edit_at(&page_handle, index))
                });
            let _ = reply.send(result);
        }
        Request::BeginSession { command, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|editor| editor.add_session(!command.is_empty()));
            let _ = reply.send(result);
        }
        Request::CommitSession { id, command, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let session = WatermarkSession::new(command.clone());
                    let impact = impact_for_command(&command);
                    let (undo, redo) = commands_for(&command);
                    editor
                        .commit_session(id, &session, undo, redo, impact)
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::EndSession { id, reply } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|editor| editor.end_session(id));
            let _ = reply.send(result);
        }
        Request::Save {
            path,
            sessions,
            reply,
        } => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let pending = sessions
                        .into_iter()
                        .map(|(id, command)| {
                            let session = WatermarkSession::new(command.clone());
                            let impact = impact_for_command(&command);
                            let (undo, redo) = commands_for(&command);
                            Ok(PendingSession {
                                id,
                                session: Box::new(session),
                                undo,
                                redo,
                                impact,
                            })
                        })
                        .collect::<Result<Vec<_>, ActorError>>()?;
                    editor
                        .commit_sessions_then_save(&path, pending)
                        .map(|outcome| SaveReport {
                            snapshot: snapshot_of(editor),
                            outcome,
                        })
                        .map_err(|error| ActorError::Engine(error.to_string()))
                });
            let _ = reply.send(result);
        }
        Request::Undo(reply) => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let label = editor.undo_label();
                    let impact = editor
                        .undo()
                        .map_err(|e| ActorError::Engine(e.to_string()))?;
                    Ok(UndoStatus {
                        applied: impact.is_some(),
                        can_undo: editor.can_undo(),
                        can_redo: editor.can_redo(),
                        generation: editor.generation(),
                        label,
                        impact,
                    })
                });
            let _ = reply.send(result);
        }
        Request::Redo(reply) => {
            let result = editor
                .as_mut()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .and_then(|editor| {
                    let label = editor.redo_label();
                    let impact = editor
                        .redo()
                        .map_err(|e| ActorError::Engine(e.to_string()))?;
                    Ok(UndoStatus {
                        applied: impact.is_some(),
                        can_undo: editor.can_undo(),
                        can_redo: editor.can_redo(),
                        generation: editor.generation(),
                        label,
                        impact,
                    })
                });
            let _ = reply.send(result);
        }
        Request::EditSnapshot(reply) => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(snapshot_of);
            let _ = reply.send(result);
        }
        Request::IsDirty(reply) => {
            let result = editor
                .as_ref()
                .ok_or_else(|| ActorError::Engine("no document open".into()))
                .map(|editor| editor.dirty().any());
            let _ = reply.send(result);
        }
    }
}

fn snapshot_of(editor: &DocumentEditor) -> EditSnapshot {
    let document = editor.document();
    let mut guids = Vec::new();
    let mut watermarks = Vec::new();
    let mut watermark_pages = Vec::new();
    let mut watermark_sources = Vec::new();
    for index in 0..document.page_count() {
        if let Ok(page) = document.page(PageId(index as u32)) {
            for (slot, info) in arc_pdf_edit::watermarks(&page).into_iter().enumerate() {
                let source = if info.is_image {
                    arc_pdf_edit::watermark_image_png(&page, slot as i32)
                        .ok()
                        .flatten()
                } else {
                    None
                };
                guids.push(info.guid.clone());
                watermarks.push(info);
                watermark_pages.push(PageId(index as u32));
                watermark_sources.push(source);
            }
        }
    }
    EditSnapshot {
        generation: editor.generation(),
        content_generation: editor.content_generation(),
        annotation_count: annotation_snapshots(document).len(),
        watermark_guids: guids,
        watermarks,
        watermark_pages,
        watermark_sources,
        can_undo: editor.can_undo(),
        can_redo: editor.can_redo(),
    }
}

fn render_page(
    editor: &DocumentEditor,
    page: PageId,
    scale: f32,
    guard: &RenderGuard,
) -> Result<arc_pdfium::Raster, ActorError> {
    if !guard.can_render_in_region(editor.content_generation()) {
        return Err(ActorError::Engine("stale".into()));
    }
    let raster = editor
        .document()
        .render_page(page, scale, &|| {
            guard.can_render_in_region(editor.content_generation())
        })
        .map_err(|error| ActorError::Engine(error.to_string()))?;
    if !guard.can_render_in_region(editor.content_generation()) {
        return Err(ActorError::Engine("stale".into()));
    }
    Ok(raster)
}

pub(super) async fn run(
    mut receiver: futures::channel::mpsc::UnboundedReceiver<Request>,
    _first_path: PathBuf,
) {
    let runtime = arc_pdfium::PdfiumRuntime::init();
    let mut editor: Option<DocumentEditor> = None;
    let mut detached: std::collections::HashMap<(PageId, usize), usize> = std::collections::HashMap::new();
    while let Some(request) = receiver.next().await {
        handle(request, &mut editor, &runtime, &mut detached);
    }
    drop(editor);
    // The runtime is a process-global init token with no destructor; dropping
    // it here would only shorten its borrow, so let it fall out of scope.
    let _ = &runtime;
}
