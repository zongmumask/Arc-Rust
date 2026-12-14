//! GPUI port of Arc-macOS `BatchWindowController`.
//!
//! The window owns the three-column batch shell: task categories, the file
//! list, and the per-task options pane. Job execution is a later migration;
//! all entry points already go through this singleton so task/file prefill
//! behaves like `BatchWindowController.present`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use crate::i18n::tr;
use gpui::prelude::*;
use gpui::*;

use crate::batch::BatchTask;
use crate::style::{
    small_shadow, toolbar_icon_button, TitleBarExt, DELETE_SVG, LIBRARY_FOLDER_SVG,
    PLACEHOLDER_SVG, TOOLBAR_HEIGHT, TOOLS_BATCH_SVG,
};

const BATCH_WINDOW_SIZE: Size<Pixels> = size(px(1120.), px(680.));
const BATCH_WINDOW_MIN_SIZE: Size<Pixels> = size(px(900.), px(560.));
const BATCH_SIDEBAR_WIDTH: Pixels = px(180.);
const BATCH_INSPECTOR_WIDTH: Pixels = px(280.);
const BATCH_SIDEBAR_MIN: Pixels = px(140.);
const BATCH_SIDEBAR_MAX: Pixels = px(320.);
const BATCH_INSPECTOR_MIN: Pixels = px(220.);
const BATCH_INSPECTOR_MAX: Pixels = px(420.);
const BATCH_CENTER_MIN: Pixels = px(400.);

/// Glass-backed panes stay transparent so the native material shows through;
/// elsewhere use the same translucent neutral wash as LibraryWindow.
fn panel_background(dark: bool) -> Hsla {
    crate::chrome::ChromePalette::new(dark).pane_bg
}

thread_local! {
    static BATCH_WINDOW: RefCell<Option<WindowHandle<BatchWindow>>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct BatchFile {
    path: PathBuf,
    size: u64,
}

impl BatchFile {
    fn new(path: PathBuf) -> Option<Self> {
        let metadata = std::fs::metadata(&path).ok()?;
        metadata.is_file().then_some(Self {
            path,
            size: metadata.len(),
        })
    }

    fn name(&self) -> String {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    fn size_text(&self) -> String {
        if self.size >= 1024 * 1024 {
            format!("{:.1} MB", self.size as f64 / (1024.0 * 1024.0))
        } else if self.size >= 1024 {
            format!("{:.1} KB", self.size as f64 / 1024.0)
        } else {
            format!("{} B", self.size)
        }
    }
}

pub struct BatchWindow {
    appearance: WindowAppearance,
    focus: FocusHandle,
    task: BatchTask,
    files: Vec<BatchFile>,
    status: Option<String>,
    sidebar_width: Pixels,
    inspector_width: Pixels,
    drag: Option<crate::chrome::PaneEdge>,
    /// Native glass behind the left task sidebar and right options panel.
    chrome: crate::chrome::WindowChrome,
}

impl BatchWindow {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        task: Option<BatchTask>,
        initial_files: Vec<PathBuf>,
    ) -> Self {
        let task = task.unwrap_or(BatchTask::Ocr);
        let files = collect_files(initial_files, task.extensions());
        crate::chrome::observe_frame(crate::window_state::WindowFrameKey::Batch, window, cx);
        Self {
            appearance: window.appearance(),
            focus: cx.focus_handle(),
            task,
            files,
            status: None,
            sidebar_width: BATCH_SIDEBAR_WIDTH,
            inspector_width: BATCH_INSPECTOR_WIDTH,
            drag: None,
            chrome: crate::chrome::WindowChrome {
                glass: crate::chrome::GlassPanes::right(),
                ..Default::default()
            },
        }
    }

    fn select_task(&mut self, task: BatchTask, cx: &mut Context<Self>) {
        if self.task == task {
            return;
        }
        self.task = task;
        self.status = None;
        cx.notify();
    }

    fn append_files(&mut self, files: Vec<BatchFile>, cx: &mut Context<Self>) {
        let before = self.files.len();
        for file in files {
            if !self.files.iter().any(|item| item.path == file.path) {
                self.files.push(file);
            }
        }
        if self.files.len() != before {
            self.status = None;
            cx.notify();
        }
    }

    fn add_files(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let extensions = self.task.extensions();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some(tr("batch.addFilesMessage").into_owned().into()),
            extensions: Some(
                extensions
                    .iter()
                    .map(|extension| SharedString::from(*extension))
                    .collect(),
            ),
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let files = collect_files(paths, extensions);
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |this, cx| this.append_files(files, cx));
            }
        })
        .detach();
    }

    fn remove_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.files.retain(|file| file.path != path);
        self.status = None;
        cx.notify();
    }

    fn clear_files(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        self.files.clear();
        self.status = None;
        cx.notify();
    }

    fn apply(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        // OCR / Merge / Watermark jobs live in their respective batch-job
        // migrations. Keep the button wired so the window shell is testable.
        self.status = Some(tr("Batch execution is not migrated yet").into_owned());
        cx.notify();
    }

    fn is_dark(&self) -> bool {
        matches!(
            self.appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        )
    }

    fn icon_tinted(icon: &'static [u8], color: impl Into<Hsla>, size: Pixels) -> Svg {
        svg().data(icon).size(size).text_color(color.into())
    }

    fn summary(&self) -> String {
        let total = self.files.iter().map(|file| file.size).sum::<u64>();
        let megabytes = total as f64 / (1024.0 * 1024.0);
        let megabyte_text = if megabytes < 0.05 {
            "0".to_string()
        } else if megabytes < 10.0 {
            format!("{megabytes:.1}")
        } else {
            format!("{megabytes:.0}")
        };
        tr("batch.summaryFiles")
            .into_owned()
            .replace("%d", &self.files.len().to_string())
            .replace("%@", &megabyte_text)
    }

    fn render_titlebar(
        &self,
        dark: bool,
        fg: Hsla,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let icon_color: Hsla = fg.into();
        div()
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            // Traffic lights sit over the full-height sidebar, so only the
            // usual inset is needed here.
            .pl(px(10.))
            .pr(px(10.))
            .title_bar()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(tr("batch.title").into_owned()),
            )
            .child(div().text_size(px(12.)).text_color(muted).child("·"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tr(self.task.title_key()).into_owned()),
            )
            .child(div().flex_1())
            .child(
                toolbar_icon_button("batch-add-files", LIBRARY_FOLDER_SVG, dark, icon_color)
                    .no_drag()
                    .on_click(cx.listener(Self::add_files)),
            )
            .child(
                toolbar_icon_button("batch-remove-files", DELETE_SVG, dark, icon_color)
                    .no_drag()
                    .on_click(cx.listener(Self::clear_files)),
            )
    }

    fn render_sidebar(
        &self,
        dark: bool,
        fg: Hsla,
        muted: Hsla,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_bg = hsla(0.58, 0.9, 0.6, 0.16);
        div()
            .w(self.sidebar_width)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(panel_background(dark))
            // The side pane spans the toolbar row; keep its content clear of
            // the traffic lights by reserving the same height as the titlebar.
            .child(div().h(TOOLBAR_HEIGHT).flex_none())
            .child(
                div()
                    .pt(px(14.))
                    .px(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(BatchTask::ALL.into_iter().map(|task| {
                        let active = self.task == task;
                        div()
                            .id(task.id())
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .text_color(if active { fg } else { muted })
                            .when(active, |row| row.bg(selected_bg))
                            .hover(|row| row.bg(selected_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_task(task, cx);
                            }))
                            .child(Self::icon_tinted(
                                task.icon(),
                                if active { accent } else { muted },
                                px(16.),
                            ))
                            .child(tr(task.title_key()).into_owned())
                    })),
            )
    }

    fn render_center(
        &self,
        dark: bool,
        fg: Hsla,
        muted: Hsla,
        border: Rgba,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let file_area = if self.files.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(Self::icon_tinted(TOOLS_BATCH_SVG, muted, px(96.)))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(muted)
                        .child(tr("batch.emptyDragHint").into_owned()),
                )
                .child(
                    div()
                        .id("batch-empty-add")
                        .h(px(28.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .bg(accent)
                        .text_color(rgb(0xFFFFFF))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .on_click(cx.listener(Self::add_files))
                        .child(tr("batch.addFiles").into_owned()),
                )
                .into_any_element()
        } else {
            div()
                .id("batch-file-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(self.files.iter().map(|file| {
                    let path = file.path.clone();
                    div()
                        .id(ElementId::Name(
                            format!("batch-file-{}", file.path.display()).into(),
                        ))
                        .h(px(60.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(border)
                        .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
                        .shadow(small_shadow())
                        .child(Self::icon_tinted(PLACEHOLDER_SVG, muted, px(36.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(fg)
                                        .child(file.name()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(muted)
                                        .child(file.size_text()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(70.))
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(tr("All Pages").into_owned()),
                        )
                        .child(
                            div()
                                .id(ElementId::Name(
                                    format!("batch-file-remove-{}", path.display()).into(),
                                ))
                                .w(px(24.))
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|button| button.bg(hsla(0., 0., 0., 0.06)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_file(&path, cx);
                                }))
                                .child(Self::icon_tinted(DELETE_SVG, muted, px(14.))),
                        )
                }))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_w(BATCH_CENTER_MIN)
            .h_full()
            .flex()
            .flex_col()
            .child(file_area)
            .child(
                div()
                    .h(px(34.))
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(if self.files.is_empty() {
                        tr("batch.emptyHint").into_owned()
                    } else {
                        self.summary()
                    }),
            )
    }

    fn render_inspector(
        &self,
        dark: bool,
        fg: Hsla,
        muted: Hsla,
        border: Rgba,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w(self.inspector_width)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(panel_background(dark))
            .child(div().h(TOOLBAR_HEIGHT).flex_none())
            .child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(border)
                    .child(Self::icon_tinted(self.task.icon(), accent, px(18.)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(tr(self.task.title_key()).into_owned()),
                    ),
            )
            .child(
                div()
                    .p(px(16.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(muted)
                    .child(tr(self.task.subtitle_key()).into_owned()),
            )
            .child(div().flex_1())
            .child(
                div().p(px(16.)).flex().flex_col().gap(px(8.)).child(
                    div()
                        .id("batch-apply")
                        .h(px(30.))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .bg(accent)
                        .opacity(if self.files.is_empty() { 0.45 } else { 1.0 })
                        .text_color(rgb(0xFFFFFF))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(Self::apply))
                        .child(tr("Apply").into_owned()),
                ),
            )
            .when_some(self.status.clone(), |panel, status| {
                panel.child(
                    div()
                        .px(px(16.))
                        .pb(px(12.))
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(status),
                )
            })
    }
}

impl Focusable for BatchWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl crate::chrome::ChromeHost for BatchWindow {
    fn chrome_split_width(&self, edge: crate::chrome::PaneEdge) -> Pixels {
        use crate::chrome::PaneEdge;
        match edge {
            PaneEdge::Left => self.sidebar_width,
            PaneEdge::Right => self.inspector_width,
        }
    }

    fn chrome_split_spec(&self, edge: crate::chrome::PaneEdge) -> crate::chrome::SplitSpec {
        use crate::chrome::{PaneEdge, SplitSpec};
        match edge {
            PaneEdge::Left => SplitSpec {
                edge,
                min: BATCH_SIDEBAR_MIN,
                max: BATCH_SIDEBAR_MAX,
                center_min: BATCH_CENTER_MIN,
            },
            PaneEdge::Right => SplitSpec {
                edge,
                min: BATCH_INSPECTOR_MIN,
                max: BATCH_INSPECTOR_MAX,
                center_min: BATCH_CENTER_MIN,
            },
        }
    }

    fn chrome_center_min(&self) -> Pixels {
        BATCH_CENTER_MIN
    }

    fn chrome_dragging(&self) -> Option<crate::chrome::PaneEdge> {
        self.drag
    }

    fn chrome_begin_drag(&mut self, edge: crate::chrome::PaneEdge, cx: &mut Context<Self>) {
        self.drag = Some(edge);
        cx.notify();
    }

    fn chrome_end_drag(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    fn chrome_set_width(
        &mut self,
        edge: crate::chrome::PaneEdge,
        width: Pixels,
        cx: &mut Context<Self>,
    ) {
        use crate::chrome::PaneEdge;
        match edge {
            PaneEdge::Left => self.sidebar_width = width,
            PaneEdge::Right => self.inspector_width = width,
        }
        cx.notify();
    }
}

impl Render for BatchWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.appearance = window.appearance();
        let dark = self.is_dark();
        // The native glass views sit beneath GPUI's surface; sync their frames
        // before the tree is built, as LibraryWindow and PdfWindow do.
        let glass_dark = crate::chrome::is_dark(window.appearance());
        self.chrome.glass.sync(
            f32::from(self.sidebar_width),
            f32::from(self.inspector_width),
            window,
            glass_dark,
        );
        let palette = crate::chrome::ChromePalette::new(dark);
        let fg = palette.fg;
        let muted = palette.muted;
        let border = palette.border;
        let accent = palette.accent;
        // The side panes span the full window height, so the titlebar lives
        // inside the centre column rather than above them.
        let pane_bg = palette.content_bg;
        let workspace_bg = palette.workspace_bg;

        let mut root = div()
            .id("batch-window")
            .track_focus(&self.focus)
            .key_context("batch")
            .size_full()
            .relative()
            .flex()
            .flex_row()
            .bg(workspace_bg)
            .text_color(fg)
            .child(self.render_sidebar(dark, fg, muted, accent, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(pane_bg)
                    .child(self.render_titlebar(dark, fg, muted, cx))
                    .child(self.render_center(dark, fg, muted, border, accent, cx)),
            )
            .child(self.render_inspector(dark, fg, muted, border, accent, cx))
            .child(crate::chrome::resize_strip::<Self>(
                "batch-split-left",
                crate::chrome::PaneEdge::Left,
                self.sidebar_width,
                self.drag == Some(crate::chrome::PaneEdge::Left),
                accent,
                cx,
            ))
            .child(crate::chrome::resize_strip::<Self>(
                "batch-split-right",
                crate::chrome::PaneEdge::Right,
                self.inspector_width,
                self.drag == Some(crate::chrome::PaneEdge::Right),
                accent,
                cx,
            ));

        if self.drag.is_some() {
            root = root.child(crate::chrome::resize_overlay::<Self>(cx));
        }
        root
    }
}

pub(crate) fn open_batch_window(
    cx: &mut App,
    task: Option<BatchTask>,
    initial_files: Vec<PathBuf>,
) {
    if let Some(handle) = BATCH_WINDOW.with(|slot| *slot.borrow()) {
        let files = initial_files.clone();
        let updated = handle.update(cx, |this, window, cx| {
            if let Some(task) = task {
                this.select_task(task, cx);
            }
            if !files.is_empty() {
                let allowed = this.task.extensions();
                this.append_files(collect_files(files, allowed), cx);
            }
            window.activate_window();
        });
        if updated.is_ok() {
            return;
        }
        BATCH_WINDOW.with(|slot| *slot.borrow_mut() = None);
    }

    let result = cx.open_window(window_options(cx), move |window, cx| {
        cx.new(|cx| BatchWindow::new(window, cx, task, initial_files))
    });
    if let Ok(handle) = result {
        BATCH_WINDOW.with(|slot| *slot.borrow_mut() = Some(handle));
    }
}

fn window_options(cx: &App) -> WindowOptions {
    crate::chrome::chrome_window_options(
        crate::chrome::ChromeOptions {
            frame: Some(crate::window_state::WindowFrameKey::Batch),
            title: tr("batch.title").into_owned().into(),
            default_size: BATCH_WINDOW_SIZE,
            frame_min: BATCH_WINDOW_MIN_SIZE,
            window_min_size: Some(BATCH_WINDOW_MIN_SIZE),
            linux_app_id: Some("arc-pdf-batch"),
        },
        cx,
    )
}

fn collect_files(paths: Vec<PathBuf>, extensions: &[&str]) -> Vec<BatchFile> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let Ok(children) = std::fs::read_dir(&path) else {
                continue;
            };
            for child in children.flatten() {
                push_batch_file(&mut files, child.path(), extensions);
            }
        } else {
            push_batch_file(&mut files, path, extensions);
        }
    }
    files
}

fn push_batch_file(files: &mut Vec<BatchFile>, path: PathBuf, extensions: &[&str]) {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase());
    let Some(extension) = extension else {
        return;
    };
    if !extensions.iter().any(|allowed| *allowed == extension) {
        return;
    }
    if let Some(file) = BatchFile::new(path) {
        files.push(file);
    }
}
