#![allow(dead_code)]

//! egui shell foundation for the Arc PDF application.
//!
//! This module intentionally hosts only the window/tab/action skeleton. The
//! GPUI implementation remains on disk as the migration reference until the
//! egui canvas, panels and tools can carry the same functionality.

use eframe::App;
use egui::{Key, KeyboardShortcut, Modifiers, Pos2, Rect, Vec2};
use futures::channel::oneshot;
use std::path::{Path, PathBuf};

use arc_pdf_worker::{ActorError, DocumentInfo, PdfiumActor};
use crate::canvas::ReaderState;
use crate::inspector::{InspectorPanel, InspectorState};
use crate::library::{LibraryAction, LibraryState};
use crate::navigation::NavigationState;
use crate::pdf_window::{self, PdfIcons, PdfToolbarAction, WorkMode};
use crate::workmode_toolbar::{WorkToolbarAction, WorkToolbarState};
use crate::dock_reopen;
use crate::native_glass::NativeSidebarGlass;
use crate::window_chrome::{self, SplitEdge};
use crate::theme::{TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_WIDTH};
use crate::window_state::{WindowFrameKey, WindowFrameSync};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Save,
    Undo,
    Redo,
    Copy,
    CancelTool,
    CloseTab,
    NextTab,
    PreviousTab,
    FirstPage,
    PreviousPage,
    NextPage,
    LastPage,
    GoBack,
    GoForward,
    Library,
    Settings,
    About,
    ToggleBookmark,
    Quit,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Save => "Save",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Copy => "Copy",
            Self::CancelTool => "Cancel Tool",
            Self::CloseTab => "Close Tab",
            Self::NextTab => "Next Tab",
            Self::PreviousTab => "Previous Tab",
            Self::FirstPage => "First Page",
            Self::PreviousPage => "Previous Page",
            Self::NextPage => "Next Page",
            Self::LastPage => "Last Page",
            Self::GoBack => "Back",
            Self::GoForward => "Forward",
            Self::Library => "Library",
            Self::Settings => "Settings",
            Self::About => "About Arc PDF",
            Self::ToggleBookmark => "Toggle Bookmark",
            Self::Quit => "Quit",
        }
    }
}

#[derive(Clone, Copy)]
struct Binding {
    shortcut: KeyboardShortcut,
    action: Action,
}

/// Framework-level action table. Widgets and future egui panels should dispatch
/// through this registry instead of binding raw keys ad hoc.
struct ActionRegistry {
    bindings: Vec<Binding>,
}

impl ActionRegistry {
    fn new() -> Self {
        let command = Modifiers::COMMAND;
        let bindings = vec![
            Binding { shortcut: KeyboardShortcut::new(command, Key::O), action: Action::Open },
            Binding {
                shortcut: KeyboardShortcut::new(command, Key::B),
                action: Action::ToggleBookmark,
            },
            Binding { shortcut: KeyboardShortcut::new(command, Key::S), action: Action::Save },
            Binding { shortcut: KeyboardShortcut::new(command, Key::C), action: Action::Copy },
            Binding {
                shortcut: KeyboardShortcut::new(command | Modifiers::SHIFT, Key::Z),
                action: Action::Redo,
            },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Z), action: Action::Undo },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::NONE, Key::Escape), action: Action::CancelTool },
            Binding { shortcut: KeyboardShortcut::new(command, Key::W), action: Action::CloseTab },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Tab), action: Action::NextTab },
            Binding {
                shortcut: KeyboardShortcut::new(command | Modifiers::SHIFT, Key::Tab),
                action: Action::PreviousTab,
            },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::ALT, Key::ArrowUp), action: Action::PreviousPage },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::ALT, Key::ArrowDown), action: Action::NextPage },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::NONE, Key::Home), action: Action::FirstPage },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::NONE, Key::End), action: Action::LastPage },
            Binding { shortcut: KeyboardShortcut::new(command, Key::ArrowLeft), action: Action::GoBack },
            Binding { shortcut: KeyboardShortcut::new(command, Key::ArrowRight), action: Action::GoForward },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Comma), action: Action::Settings },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Q), action: Action::Quit },
        ];
        Self { bindings }
    }

    fn consume(&self, ctx: &egui::Context) -> Vec<Action> {
        ctx.input_mut(|input| {
            self.bindings
                .iter()
                .filter_map(|binding| input.consume_shortcut(&binding.shortcut).then_some(binding.action))
                .collect()
        })
    }

    fn menu_label(&self, action: Action, ctx: &egui::Context) -> String {
        let shortcut = self
            .bindings
            .iter()
            .find(|binding| binding.action == action)
            .map(|binding| ctx.format_shortcut(&binding.shortcut));
        match shortcut {
            Some(shortcut) => format!("{}\t{}", action.label(), shortcut),
            None => action.label().to_owned(),
        }
    }
}

enum TabLoadState {
    Loading(oneshot::Receiver<Result<DocumentInfo, ActorError>>),
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsSection {
    General,
    AiProvider,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarMode {
    Navigation,
    Ai,
}

struct DocumentTab {
    actor: PdfiumActor,
    path: PathBuf,
    title: String,
    load: TabLoadState,
    reader: Option<ReaderState>,
    sidebar_open: bool,
    sidebar_mode: SidebarMode,
    ai: crate::ai_panel::AiPanelState,
    work_mode: WorkMode,
    pdf_icons: Option<PdfIcons>,
    nav: NavigationState,
    inspector: InspectorState,
    work_toolbar: WorkToolbarState,
    pages: crate::pages_view::PagesViewState,
    text_session: Option<crate::edit_session::TextEditSession>,
    pending_extract: Option<(
        oneshot::Receiver<Result<arc_pdf_model::TextModel, ActorError>>,
        arc_pdf_model::Vec2,
    )>,
    page_history: Vec<(usize, f32)>,
    page_history_index: usize,
}

impl DocumentTab {
    fn new(actor: PdfiumActor, path: PathBuf) -> Self {
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.pdf".to_owned());
        let receiver = actor.open(&path);
        Self {
            actor,
            path,
            title,
            load: TabLoadState::Loading(receiver),
            reader: None,
            sidebar_open: false,
            sidebar_mode: SidebarMode::Navigation,
            ai: crate::ai_panel::AiPanelState::new(),
            work_mode: WorkMode::Read,
            pdf_icons: None,
            nav: NavigationState::new(),
            inspector: InspectorState::default(),
            work_toolbar: WorkToolbarState::default(),
            pages: crate::pages_view::PagesViewState::default(),
            text_session: None,
            pending_extract: None,
            page_history: vec![(0, 0.0)],
            page_history_index: 0,
        }
    }
}

/// Root eframe application. It is the replacement host for the old GPUI
/// `TabbedPdfWindow`; concrete PDF canvas and panels will be mounted here in
/// later migration phases.
pub struct ArcPdfApp {
    actions: ActionRegistry,
    target_format: egui_wgpu::wgpu::TextureFormat,
    tabs: Vec<DocumentTab>,
    active_tab: Option<usize>,
    library: LibraryState,
    sidebar_glass: NativeSidebarGlass,
    inspector_glass: NativeSidebarGlass,
    show_settings: bool,
    show_about: bool,
    show_batch: bool,
    batch: crate::batch_window::BatchState,
    theme_preference: egui::ThemePreference,
    watermark: crate::watermark::WatermarkState,
    signatures: crate::signature::SignatureLibrary,
    settings_section: SettingsSection,
    tools_popover: bool,
    status: String,
    allow_close: bool,
    window_frames: WindowFrameSync,
}

impl ArcPdfApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_paths: Vec<PathBuf>) -> Self {
        dock_reopen::install(&cc.egui_ctx);
        crate::native_menu::install(&cc.egui_ctx);
        // The old GPUI scroll areas had no edge fade gradients; the custom
        // ArcScrollArea replaces egui's built-in bars entirely.
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.scroll.fade.strength = 0.0;
        });
        // eframe feeds RawInput::system_theme into egui only on the first pass,
        // so ctx.theme() is still the Dark fallback at creation time.
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let target_format = crate::paint::install(cc);
        let mut app = Self {
            actions: ActionRegistry::new(),
            target_format,
            tabs: Vec::new(),
            active_tab: None,
            library: LibraryState::default(),
            sidebar_glass: NativeSidebarGlass::default(),
            inspector_glass: NativeSidebarGlass::right(),
            show_settings: false,
            show_about: false,
            show_batch: false,
            batch: crate::batch_window::BatchState::default(),
            theme_preference: egui::ThemePreference::System,
            watermark: crate::watermark::WatermarkState::default(),
            signatures: crate::signature::SignatureLibrary::default(),
            settings_section: SettingsSection::General,
            tools_popover: false,
            status: "egui shell ready".to_owned(),
            allow_close: false,
            window_frames: WindowFrameSync::new(if initial_paths.is_empty() {
                WindowFrameKey::Library
            } else {
                WindowFrameKey::Pdf
            }),
        };
        app.batch.set_executor(|task, paths| {
            crate::batch_runner::run(task, paths)
        });
        for path in initial_paths {
            app.open_document(path);
        }
        app
    }

    fn open_document(&mut self, path: PathBuf) {
        let canonical = canonical_pdf_path(path);
        let Some(path) = canonical else {
            self.status = "Only existing PDF files can be opened".to_owned();
            return;
        };
        log::info!("open_document: path={}", path.display());
        arc_pdf_library::record(&path);
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active_tab = Some(index);
            return;
        }
        let actor = PdfiumActor::spawn_thread();
        self.tabs.push(DocumentTab::new(actor, path));
        self.active_tab = Some(self.tabs.len() - 1);
        self.status = "Opening document".to_owned();
    }

    fn open_file_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_file();
        if let Some(path) = picked {
            self.open_document(path);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let actor = self.tabs[index].actor.clone();
        if let Some(session) = self.tabs[index].text_session.as_mut() {
            session.end(&actor);
        }
        self.tabs.remove(index);
        self.active_tab = match self.tabs.len() {
            0 => None,
            len if index >= len => Some(len - 1),
            _ => Some(index),
        };
    }

    fn close_active_tab(&mut self) {
        if let Some(index) = self.active_tab {
            self.close_tab(index);
        }
    }

    fn select_next_tab(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let current = self.active_tab.unwrap_or(0);
        self.active_tab = Some((current + 1) % self.tabs.len());
    }

    fn select_previous_tab(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let current = self.active_tab.unwrap_or(0);
        self.active_tab = Some((current + self.tabs.len() - 1) % self.tabs.len());
    }

    fn poll_tabs(&mut self, ctx: &egui::Context) {
        let mut pending = false;
        let mut status = None;
        let target_format = self.target_format;
        for tab in &mut self.tabs {
            tab.ai.poll(ctx);
            if let Some(page) = tab.ai.pending_go_to_page.take() {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.go_to_page(page);
                }
                status = Some(format!("AI navigated to page {}", page + 1));
            }
            if let Some(markdown) = tab.ai.pending_outline.take() {
                let page = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.current_page())
                    .unwrap_or(0);
                let title = markdown
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("AI Outline")
                    .trim_start_matches('#')
                    .trim()
                    .to_owned();
                let _ = tab
                    .actor
                    .toggle_user_bookmark(page, title, 0.0);
                tab.nav.invalidate_bookmarks();
                status = Some("AI outline inserted as a bookmark".to_owned());
            }
            if let Some((mut receiver, point)) = tab.pending_extract.take() {
                match receiver.try_recv() {
                    Ok(Some(Ok(model))) => {
                        let object_index = model
                            .characters
                            .iter()
                            .find(|character| {
                                character.rect.origin.x <= point.x
                                    && point.x <= character.rect.origin.x + character.rect.size.width
                                    && character.rect.origin.y <= point.y
                                    && point.y <= character.rect.origin.y + character.rect.size.height
                            })
                            .map(|character| character.object_index)
                            .unwrap_or(0);
                        let mut session = crate::edit_session::TextEditSession::new(
                            model,
                            object_index,
                        );
                        session.begin(&tab.actor);
                        tab.text_session = Some(session);
                        status = Some("Text session started".to_owned());
                    }
                    Ok(Some(Err(error))) => status = Some(format!("Extract text failed: {error}")),
                    Ok(None) => tab.pending_extract = Some((receiver, point)),
                    Err(_) => {}
                }
            }
            if let Some(change) = tab.inspector.pending_format.take() {
                if let Some(session) = tab.text_session.as_mut() {
                    if session.apply(change) {
                        session.preview(&tab.actor);
                    }
                }
            }
            if let Some(action) = tab.inspector.pending_object_action.take() {
                let url = tab.inspector.link_url.clone();
                let page = tab.inspector.link_page.parse::<usize>().unwrap_or(0);
                if let Some(reader) = tab.reader.as_mut() {
                    reader.objects.set_link_target(url, page);
                    reader.objects.pending_action = Some(action);
                }
            }
            if let Some(session) = tab.text_session.as_mut() {
                if let Some(message) = session.poll(ctx) {
                    status = Some(message);
                }
                if let Some(generation) = session.last_generation {
                    if let Some(reader) = tab.reader.as_mut() {
                        reader.apply_edit_generation(generation);
                    }
                    session.last_generation = None;
                }
            }
            if let Some(message) =
                tab.pages
                    .poll_tasks(ctx, &tab.actor, &mut tab.reader, &mut tab.nav)
            {
                status = Some(message);
            }
            let mut ready_info = None;
            let mut failure = None;
            if let TabLoadState::Loading(receiver) = &mut tab.load {
                match receiver.try_recv() {
                    Ok(Some(Ok(info))) => ready_info = Some(info),
                    Ok(Some(Err(error))) => failure = Some(error.to_string()),
                    Ok(None) => pending = true,
                    Err(cancelled) => failure = Some(format!("open cancelled: {cancelled}")),
                }
            }
            if let Some(info) = ready_info {
                log::info!(
                    "document ready: title={} pages={} page_sizes={:?}",
                    tab.title,
                    info.page_count,
                    info.page_sizes.first()
                );
                tab.nav.set_document(info.page_count, info.page_sizes.clone(), info.generation.0);
                tab.reader = Some(ReaderState::new(info, &tab.actor, target_format));
                tab.load = TabLoadState::Ready;
                status = Some(format!("Loaded {}", tab.title));
            } else if let Some(error) = failure {
                tab.load = TabLoadState::Failed(error);
                status = Some(format!("Failed to open {}", tab.title));
            }
        }
        if let Some(message) = status {
            self.status = message;
        }
        if let Some(index) = self.active_tab {
            if let Some(message) = self.tabs[index]
                .reader
                .as_ref()
                .and_then(|reader| reader.last_status.clone())
            {
                self.status = message;
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.last_status = None;
                }
            }
        }
        if pending {
            ctx.request_repaint();
        }
    }

    fn go_to_page(&mut self, index: usize, page: usize, record: bool) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let count = tab.reader.as_ref().map(|reader| reader.page_count()).unwrap_or(0);
        if count == 0 {
            return;
        }
        let page = page.min(count - 1);
        if record {
            tab.page_history.truncate(tab.page_history_index + 1);
            if tab.page_history.last().map(|entry| entry.0) != Some(page) {
                tab.page_history.push((page, 0.0));
            }
            tab.page_history_index = tab.page_history.len().saturating_sub(1);
        }
        if let Some(reader) = tab.reader.as_mut() {
            reader.go_to_page(page);
        }
    }

    fn perform_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Open => self.open_file_dialog(),
            Action::CloseTab => self.close_active_tab(),
            Action::NextTab => self.select_next_tab(),
            Action::PreviousTab => self.select_previous_tab(),
            Action::Library => {
                self.tabs.clear();
                self.active_tab = None;
                self.status = "Library".to_owned();
            }
            Action::Settings => self.show_settings = !self.show_settings,
            Action::About => self.show_about = !self.show_about,
            Action::CancelTool => {
                if let Some(index) = self.active_tab {
                    let tab = &mut self.tabs[index];
                    if tab.work_mode == WorkMode::Pages {
                        tab.pages.request_dismiss();
                    }
                }
            }
            Action::Copy => {
                let copied = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .and_then(|tab| tab.reader.as_ref())
                    .is_some_and(|reader| reader.copy_selection(ctx));
                self.status = if copied {
                    "Copied selection".to_owned()
                } else {
                    "No selection to copy".to_owned()
                };
            }
            Action::Save => {
                let path = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .map(|tab| tab.path.clone());
                if let (Some(index), Some(path)) = (self.active_tab, path) {
                    let actor = self.tabs[index].actor.clone();
                    if let Some(session) = self.tabs[index].text_session.as_mut() {
                        session.save(&actor, &path);
                        self.status = "Saving…".to_owned();
                    } else {
                        let mut rx = actor.save(&path, Vec::new());
                        match rx.try_recv() {
                            Ok(Some(Ok(_))) => self.status = "Saved document".to_owned(),
                            Ok(Some(Err(error))) => self.status = format!("Save failed: {error}"),
                            _ => self.status = "Saving…".to_owned(),
                        }
                    }
                }
            }
            Action::Undo => {
                if let Some(index) = self.active_tab {
                    let actor = self.tabs[index].actor.clone();
                    if let Some(session) = self.tabs[index].text_session.as_mut() {
                        session.undo(&actor);
                    } else {
                        let mut rx = actor.undo();
                        let _ = rx.try_recv();
                    }
                    self.status = "Undo requested".to_owned();
                }
            }
            Action::Redo => {
                if let Some(index) = self.active_tab {
                    let actor = self.tabs[index].actor.clone();
                    if let Some(session) = self.tabs[index].text_session.as_mut() {
                        session.redo(&actor);
                    } else {
                        let mut rx = actor.redo();
                        let _ = rx.try_recv();
                    }
                    self.status = "Redo requested".to_owned();
                }
            }
            Action::ToggleBookmark => {
                if let Some(index) = self.active_tab {
                    let (page, top_y) = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| {
                            let page = reader.current_page();
                            (
                                page,
                                reader
                                    .page_size(page)
                                    .map(|size| size.height)
                                    .unwrap_or(-1.0),
                            )
                        })
                        .unwrap_or((0, -1.0));
                    let title = format!("Page {}", page + 1);
                    let _ = self.tabs[index]
                        .actor
                        .toggle_user_bookmark(page, title, top_y);
                    self.tabs[index].nav.invalidate_bookmarks();
                }
            }
            Action::FirstPage | Action::PreviousPage | Action::NextPage | Action::LastPage
            | Action::GoBack | Action::GoForward => {
                if let Some(index) = self.active_tab {
                    let (current, count) = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| (reader.current_page(), reader.page_count()))
                        .unwrap_or((0, 0));
                    if count == 0 {
                        return;
                    }
                    match action {
                        Action::FirstPage => self.go_to_page(index, 0, true),
                        Action::PreviousPage => self.go_to_page(index, current.saturating_sub(1), true),
                        Action::NextPage => self.go_to_page(index, current + 1, true),
                        Action::LastPage => self.go_to_page(index, count - 1, true),
                        Action::GoBack => {
                            let tab = &mut self.tabs[index];
                            if tab.page_history_index > 0 {
                                tab.page_history_index -= 1;
                                let (target, offset) = tab.page_history[tab.page_history_index];
                                if let Some(reader) = tab.reader.as_mut() {
                                    reader.go_to_page_with_offset(target, offset);
                                }
                            }
                        }
                        Action::GoForward => {
                            let tab = &mut self.tabs[index];
                            if tab.page_history_index + 1 < tab.page_history.len() {
                                tab.page_history_index += 1;
                                let (target, offset) = tab.page_history[tab.page_history_index];
                                if let Some(reader) = tab.reader.as_mut() {
                                    reader.go_to_page_with_offset(target, offset);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Action::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn handle_overlay_action(&mut self, action: crate::overlays::OverlayAction, index: usize) {
        use crate::overlays::OverlayAction;
        let text = self.tabs[index]
            .reader
            .as_ref()
            .and_then(|reader| reader.selected_text())
            .unwrap_or_default();
        let path = self.tabs[index].path.clone();
        match action {
            OverlayAction::Lookup | OverlayAction::Translate | OverlayAction::WebSearch => {
                let encoded = urlencode(&text);
                let url = match action {
                    OverlayAction::Lookup => format!("https://www.dictionary.com/browse/{encoded}"),
                    OverlayAction::Translate => {
                        format!("https://translate.google.com/?text={encoded}")
                    }
                    _ => format!("https://www.google.com/search?q={encoded}"),
                };
                let _ = std::process::Command::new("open").arg(url).status();
            }
            OverlayAction::Copy => {
                self.status = if text.is_empty() {
                    "No selection to copy".to_owned()
                } else {
                    let ctx = egui::Context::default();
                    ctx.copy_text(text);
                    "Copied selection".to_owned()
                };
            }
            OverlayAction::FitPage => {
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.set_zoom_mode(crate::canvas::ZoomMode::FitPage);
                }
            }
            OverlayAction::FitWidth => {
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.set_zoom_mode(crate::canvas::ZoomMode::FitWidth);
                }
            }
            OverlayAction::Print => {
                let _ = std::process::Command::new("open").arg("-a").arg("Preview").arg(&path).status();
                self.status = "Opened in Preview for printing".to_owned();
            }
            OverlayAction::ShowInFinder => {
                let _ = std::process::Command::new("open").arg("-R").arg(&path).status();
            }
            OverlayAction::Share => {
                let _ = std::process::Command::new("open").arg("-a").arg("Mail").arg(&path).status();
                self.status = "Opened in Mail for sharing".to_owned();
            }
            OverlayAction::SinglePage => {
                self.status = "Single page continuous".to_owned();
            }
        }
    }

    fn handle_menu_action(&mut self, action: crate::native_menu::MenuAction, ctx: &egui::Context) {
        use crate::workmode_toolbar::{EditTool, MarkupTool, ToolsTool, WorkToolbarAction};
        use crate::native_menu::MenuAction;
        match action {
            MenuAction::About => self.show_about = true,
            MenuAction::Preferences => self.show_settings = true,
            MenuAction::HideApp => ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)),
            MenuAction::HideOthers | MenuAction::ShowAll => {}
            MenuAction::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            MenuAction::NewTab | MenuAction::Open => self.open_file_dialog(),
            MenuAction::CloseTab => self.close_active_tab(),
            MenuAction::OpenRecent(index) => {
                let recents = arc_pdf_library::load();
                if let Some(entry) = recents.get(index) {
                    self.open_document(entry.path.clone());
                }
            }
            MenuAction::ClearRecent => arc_pdf_library::clear(),
            MenuAction::Save => self.perform_action(Action::Save, ctx),
            MenuAction::SaveAs => {
                let title = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .map(|tab| tab.title.clone())
                    .unwrap_or_else(|| "document.pdf".to_owned());
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(&title)
                    .add_filter("PDF", &["pdf"])
                    .save_file()
                {
                    if let Some(index) = self.active_tab {
                        let mut rx = self.tabs[index].actor.save(&path, Vec::new());
                        match rx.try_recv() {
                            Ok(Some(Ok(_))) => {
                                self.status = format!("Saved to {}", path.display())
                            }
                            Ok(Some(Err(error))) => self.status = format!("Save failed: {error}"),
                            _ => self.status = "Saving…".to_owned(),
                        }
                    }
                }
            }
            MenuAction::Print => {
                if let Some(index) = self.active_tab {
                    let path = self.tabs[index].path.clone();
                    let _ = std::process::Command::new("open").arg("-a").arg("Preview").arg(path).status();
                    self.status = "Opened in Preview for printing".to_owned();
                }
            }
            MenuAction::Find => {
                if let Some(index) = self.active_tab {
                    if !self.tabs[index].sidebar_open {
                        self.tabs[index].sidebar_open = true;
                    }
                    self.tabs[index].sidebar_mode = SidebarMode::Navigation;
                    self.tabs[index].nav.select_search_panel();
                }
            }
            MenuAction::Undo => self.perform_action(Action::Undo, ctx),
            MenuAction::Redo => self.perform_action(Action::Redo, ctx),
            MenuAction::Copy => self.perform_action(Action::Copy, ctx),
            MenuAction::Cut => {
                let copied = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .and_then(|tab| tab.reader.as_ref())
                    .is_some_and(|reader| reader.copy_selection(ctx));
                self.status = if copied {
                    "Cut selection (use Undo to restore)".to_owned()
                } else {
                    "No selection to cut".to_owned()
                };
            }
            MenuAction::Paste | MenuAction::Delete | MenuAction::SelectAll => {
                self.status = format!("{} is handled by the focused text field", action.label())
            }
            MenuAction::AddBookmark => self.perform_action(Action::ToggleBookmark, ctx),
            MenuAction::AddOutlineItem => {
                if let Some(index) = self.active_tab {
                    let page = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| reader.current_page())
                        .unwrap_or(0);
                    let title = format!("Outline {}", page + 1);
                    let _ = self.tabs[index]
                        .actor
                        .toggle_user_bookmark(page, title, 0.0);
                    self.tabs[index].nav.invalidate_bookmarks();
                    self.status = "Outline item added as a bookmark".to_owned();
                }
            }
            MenuAction::LabelCover | MenuAction::LabelArabic | MenuAction::LabelRoman => {
                self.status = "Page labels require a PDF label dictionary in this build".to_owned()
            }
            MenuAction::SinglePageContinuous => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_zoom_mode(crate::canvas::ZoomMode::FitWidth);
                    }
                }
            }
            MenuAction::TwoPagesContinuous => {
                self.status = "Continuous two-page layout is not available in this build".to_owned()
            }
            MenuAction::ZoomIn => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.zoom_in();
                    }
                }
            }
            MenuAction::ZoomOut => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.zoom_out();
                    }
                }
            }
            MenuAction::FitWidth => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_zoom_mode(crate::canvas::ZoomMode::FitWidth);
                    }
                }
            }
            MenuAction::FitPage => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_zoom_mode(crate::canvas::ZoomMode::FitPage);
                    }
                }
            }
            MenuAction::Day => {
                self.theme_preference = egui::ThemePreference::Light;
                ctx.set_theme(self.theme_preference);
            }
            MenuAction::Night => {
                self.theme_preference = egui::ThemePreference::Dark;
                ctx.set_theme(self.theme_preference);
            }
            MenuAction::BatchProcessing => {
                self.batch.present(None, Vec::new());
                self.show_batch = true;
            }
            MenuAction::Ocr => {
                self.batch
                    .present(Some(crate::batch_window::BatchTask::Ocr), Vec::new());
                self.show_batch = true;
            }
            MenuAction::Merge => {
                self.batch
                    .present(Some(crate::batch_window::BatchTask::Merge), Vec::new());
                self.show_batch = true;
            }
            MenuAction::EditMode => {
                self.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Edit), ctx);
                self.handle_work_toolbar_action(WorkToolbarAction::Edit(EditTool::Select));
            }
            MenuAction::PagesView => {
                self.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Pages), ctx);
            }
            MenuAction::Export => {
                self.handle_work_toolbar_action(WorkToolbarAction::Tools(ToolsTool::Export));
            }
            MenuAction::MarkupHighlight
            | MenuAction::MarkupUnderline
            | MenuAction::MarkupStrikeout
            | MenuAction::MarkupNote => {
                self.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Markup), ctx);
                let tool = match action {
                    MenuAction::MarkupHighlight => MarkupTool::Highlight,
                    MenuAction::MarkupUnderline => MarkupTool::Underline,
                    MenuAction::MarkupStrikeout => MarkupTool::Strikeout,
                    _ => MarkupTool::Note,
                };
                self.handle_work_toolbar_action(WorkToolbarAction::Markup(tool));
            }
            MenuAction::PreviousPage => self.perform_action(Action::PreviousPage, ctx),
            MenuAction::NextPage => self.perform_action(Action::NextPage, ctx),
            MenuAction::FirstPage => self.perform_action(Action::FirstPage, ctx),
            MenuAction::LastPage => self.perform_action(Action::LastPage, ctx),
            MenuAction::ScrollUp => {
                if let Some(index) = self.active_tab {
                    let current = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| reader.current_page())
                        .unwrap_or(0);
                    self.go_to_page(index, current.saturating_sub(1), false);
                }
            }
            MenuAction::ScrollDown => {
                if let Some(index) = self.active_tab {
                    let current = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| reader.current_page())
                        .unwrap_or(0);
                    self.go_to_page(index, current + 1, false);
                }
            }
            MenuAction::GoBack => self.perform_action(Action::GoBack, ctx),
            MenuAction::GoForward => self.perform_action(Action::GoForward, ctx),
            MenuAction::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            MenuAction::ZoomWindow => {
                let maximized = self
                    .active_tab
                    .map(|_| false)
                    .unwrap_or(false);
                let _ = maximized;
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            MenuAction::MainWindow | MenuAction::BringAllToFront => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
            MenuAction::Help => self.show_about = true,
        }
    }

    fn top_menu(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        let open_label = self.actions.menu_label(Action::Open, ctx);
        let save_label = self.actions.menu_label(Action::Save, ctx);
        let close_label = self.actions.menu_label(Action::CloseTab, ctx);
        let quit_label = self.actions.menu_label(Action::Quit, ctx);
        let undo_label = self.actions.menu_label(Action::Undo, ctx);
        let redo_label = self.actions.menu_label(Action::Redo, ctx);
        let library_label = self.actions.menu_label(Action::Library, ctx);
        let about_label = self.actions.menu_label(Action::About, ctx);

        egui::Panel::top("arc_top_menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button(open_label).clicked() {
                        self.open_file_dialog();
                    }
                    if ui.button(save_label).clicked() {
                        self.perform_action(Action::Save, ui.ctx());
                    }
                    ui.separator();
                    if ui.button(close_label).clicked() {
                        self.close_active_tab();
                    }
                    if ui.button(quit_label).clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Edit", |ui| {
                    if ui.button(undo_label).clicked() {
                        self.perform_action(Action::Undo, ui.ctx());
                    }
                    if ui.button(redo_label).clicked() {
                        self.perform_action(Action::Redo, ui.ctx());
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.button(library_label).clicked() {
                        self.status = "Library is shown when no document is open".to_owned();
                    }
                });
                ui.menu_button("Go", |ui| {
                    for action in [
                        Action::FirstPage,
                        Action::PreviousPage,
                        Action::NextPage,
                        Action::LastPage,
                        Action::GoBack,
                        Action::GoForward,
                    ] {
                        if ui.button(action.label()).clicked() {
                            self.status = format!("{} will be wired with the canvas migration", action.label());
                            }
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button(about_label).clicked() {
                        self.show_about = true;
                    }
                });
            });
        });
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui) {
        if self.tabs.is_empty() {
            return;
        }
        let tabs: Vec<(usize, String, bool)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| (index, tab.title.clone(), self.active_tab == Some(index)))
            .collect();
        let mut activate = None;
        let mut close = None;
        let mut add = false;

        egui::Panel::top("arc_document_tabs").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (index, title, selected) in tabs {
                    if ui.selectable_label(selected, title).clicked() {
                        activate = Some(index);
                    }
                    if ui.small_button("×").clicked() {
                        close = Some(index);
                    }
                }
                if ui.small_button("+").clicked() {
                    add = true;
                }
            });
        });

        if let Some(index) = activate {
            self.active_tab = Some(index);
        }
        if let Some(index) = close {
            self.close_tab(index);
        }
        if add {
            self.open_file_dialog();
        }
    }

    fn central_area(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(index) = self.active_tab {
                if let Some(tab) = self.tabs.get_mut(index) {
                    ui.horizontal(|ui| {
                        ui.heading(&tab.title);
                        ui.label(format!("— {}", tab.path.display()));
                    });
                    ui.separator();
                    let ready = matches!(tab.load, TabLoadState::Ready);
                    match &tab.load {
                        TabLoadState::Loading(_) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Opening PDF…");
                            });
                        }
                        TabLoadState::Ready => {}
                        TabLoadState::Failed(error) => {
                            ui.colored_label(egui::Color32::RED, error);
                        }
                    }
                    if ready {
                        if let Some(reader) = tab.reader.as_mut() {
                            reader.toolbar(ui, &tab.actor);
                            ui.separator();
                            reader.draw(ui, &tab.actor, &tab.path);
                        }
                    }
                }
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.25);
                    ui.heading("Arc PDF");
                    ui.label("Open a PDF to begin.");
                    if ui.button("Open PDF…").clicked() {
                        self.open_file_dialog();
                    }
                });
            }
        });
    }

    fn aux_windows(&mut self, ctx: &egui::Context) {
        if self.show_settings {
            let mut open = self.show_settings;
            egui::Window::new("Settings")
                .open(&mut open)
                .default_size([640.0, 380.0])
                .show(ctx, |ui| {
                    let mut section = self.settings_section;
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::Vec2::new(150.0, ui.available_height()),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                if ui.selectable_label(
                                    section == SettingsSection::General,
                                    crate::i18n::tr("settings.section.general").as_ref(),
                                ).clicked() {
                                    section = SettingsSection::General;
                                }
                                if ui.selectable_label(
                                    section == SettingsSection::AiProvider,
                                    "AI Provider",
                                ).clicked() {
                                    section = SettingsSection::AiProvider;
                                }
                            },
                        );
                        ui.separator();
                        ui.vertical(|ui| {
                    match section {
                        SettingsSection::General => {
                            ui.heading("General");
                            let previous_theme = self.theme_preference;
                            ui.horizontal(|ui| {
                                ui.radio_value(
                                    &mut self.theme_preference,
                                    egui::ThemePreference::System,
                                    "System",
                                );
                                ui.radio_value(
                                    &mut self.theme_preference,
                                    egui::ThemePreference::Light,
                                    "Light",
                                );
                                ui.radio_value(
                                    &mut self.theme_preference,
                                    egui::ThemePreference::Dark,
                                    "Dark",
                                );
                            });
                            if self.theme_preference != previous_theme {
                                ctx.set_theme(self.theme_preference);
                            }
                            ui.separator();
                            ui.label(format!("Window state: {:?}", crate::window_state::path()));
                        }
                        SettingsSection::AiProvider => {
                            ui.heading("AI Provider");
                            let mut settings = crate::ai_settings::ai_settings();
                    let original = settings.clone();
                    let provider_names = ["openai", "anthropic", "google", "deepseek", "glm", "grok"];
                    let mut provider_index = provider_names
                        .iter()
                        .position(|name| *name == settings.provider)
                        .unwrap_or(0);
                    egui::ComboBox::from_label("Provider")
                        .selected_text(settings.provider.clone())
                        .show_index(ui, &mut provider_index, provider_names.len(), |index| {
                            provider_names[index].to_owned()
                        });
                    let selected_provider = provider_names[provider_index];
                    if settings.provider != selected_provider {
                        settings.provider = selected_provider.to_owned();
                    }
                    let mut api_key = settings
                        .api_keys
                        .get(selected_provider)
                        .cloned()
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label("API key");
                        ui.add(
                            egui::TextEdit::singleline(&mut api_key)
                                .password(true)
                                .desired_width(260.0),
                        );
                    });
                    settings
                        .api_keys
                        .insert(selected_provider.to_owned(), api_key);
                    let mut language = settings.response_language.clone();
                    ui.horizontal(|ui| {
                        ui.label("Response language");
                        ui.add(egui::TextEdit::singleline(&mut language).desired_width(120.0));
                    });
                    settings.response_language = language;
                            if settings.provider != original.provider
                                || settings.api_keys != original.api_keys
                                || settings.response_language != original.response_language
                            {
                                crate::ai_settings::set_ai_settings(settings);
                            }
                        }
                    }
                        });
                    });
                    self.settings_section = section;
                });
            self.show_settings = open;
        }
        if self.show_about {
            let mut open = self.show_about;
            egui::Window::new("About Arc PDF")
                .open(&mut open)
                .default_size([420.0, 220.0])
                .show(ctx, |ui| {
                    ui.heading("Arc PDF");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("PDF reader and editor built with egui / eframe / egui-wgpu.");
                });
            self.show_about = open;
        }
        if self.tools_popover {
            use crate::workmode_toolbar::ToolsTool;
            let mut open = true;
            let mut action = None;
            egui::Window::new("Tools")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_size([320.0, 240.0])
                .show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Batch Processing").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Batch));
                        }
                        if ui.button("OCR").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Ocr));
                        }
                        if ui.button("Merge").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Combine));
                        }
                        if ui.button("Watermark").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Watermark));
                        }
                        if ui.button("Export").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Export));
                        }
                    });
                });
            if !open {
                self.tools_popover = false;
            }
            if let Some(action) = action {
                self.tools_popover = false;
                self.handle_work_toolbar_action(action);
            }
        }
        if self.watermark.active {
            let mut active = true;
            let title = "Watermark".to_owned();
            let page_sizes = self
                .active_tab
                .and_then(|index| self.tabs.get(index))
                .and_then(|tab| tab.reader.as_ref())
                .map(|reader| (0..reader.page_count()).filter_map(|page| reader.page_size(page)).collect::<Vec<_>>())
                .unwrap_or_default();
            let apply = egui::Window::new(title)
                .open(&mut active)
                .default_size([900.0, 600.0])
                .show(ctx, |ui| self.watermark.ui(ui, &page_sizes))
                .and_then(|response| response.inner)
                .unwrap_or(false);
            if apply {
                if let Some(index) = self.active_tab {
                    self.watermark.apply(&self.tabs[index].actor);
                }
            }
            if !active {
                self.watermark.close();
            }
        }
        let mut signature_index = None;
        self.signatures.ui(ctx, |name, bytes| {
            signature_index = Some((name.to_owned(), bytes.to_vec()));
        });
        if let Some((name, bytes)) = signature_index {
            if let Some(index) = self.active_tab {
                let tab = &mut self.tabs[index];
                if let Some(reader) = tab.reader.as_mut() {
                    let page = reader.current_page();
                    let point = arc_pdf_model::Vec2::new(72.0, 72.0);
                    reader.place_signature(&tab.actor, page, point, name, bytes);
                }
            }
        }
        if self.show_batch {
            let mut open = self.show_batch;
            let title = self.batch.title();
            egui::Window::new(title)
                .open(&mut open)
                .default_size([940.0, 620.0])
                .show(ctx, |ui| self.batch.ui(ui));
            self.show_batch = open;
        }
    }

    fn handle_pdf_toolbar_action(&mut self, action: PdfToolbarAction, ctx: &egui::Context) {
        match action {
            PdfToolbarAction::Home => {
                self.tabs.clear();
                self.active_tab = None;
                self.status = "Library".to_owned();
            }
            PdfToolbarAction::ToggleSidebar => {
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get_mut(index) {
                        tab.sidebar_open = !tab.sidebar_open;
                    }
                }
            }
            PdfToolbarAction::ToggleAi => {
                let Some(index) = self.active_tab else {
                    return;
                };
                let tab = &mut self.tabs[index];
                if tab.sidebar_open && tab.sidebar_mode == SidebarMode::Ai {
                    tab.sidebar_open = false;
                    return;
                }
                tab.sidebar_mode = SidebarMode::Ai;
                tab.sidebar_open = true;
                let title = tab.title.clone();
                let page_count = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                let current_page = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.current_page() + 1)
                    .unwrap_or(1);
                let selected_text = tab
                    .reader
                    .as_ref()
                    .and_then(|reader| reader.selected_text());
                let page_texts = tab.ai.page_texts();
                let annotations = tab.nav.annotations_text();
                let bookmarks = tab.nav.bookmarks_text();
                let document_id = tab.path.to_string_lossy().to_string();
                tab.ai.set_host(crate::ai_panel::AiHostSnapshot {
                    title,
                    page_count,
                    current_page,
                    selected_text,
                    page_texts,
                    annotations,
                    bookmarks,
                });
                tab.ai.set_document(document_id, ctx);
                tab.ai.prefetch_page_texts(&tab.actor, page_count);
                if tab.nav.width() < 300.0 {
                    tab.nav.set_width(300.0);
                }
            }
            PdfToolbarAction::SetWorkMode(mode) => {
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get_mut(index) {
                        tab.work_mode = mode;
                        self.tools_popover = mode == WorkMode::Tools;
                        if mode == WorkMode::Pages {
                            tab.pages.request_show();
                        } else {
                            tab.pages.request_dismiss();
                        }
                        if mode != WorkMode::Edit {
                            if let Some(session) = tab.text_session.take() {
                                let mut session = session;
                                session.end(&tab.actor);
                            }
                            tab.inspector.close();
                        }
                    }
                }
            }
            PdfToolbarAction::ShowInFinder => {
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get(index) {
                        let path = tab.path.clone();
                        std::thread::spawn(move || {
                            let _ = std::process::Command::new("open").arg(path).status();
                        });
                    }
                }
            }
            PdfToolbarAction::Save => self.perform_action(Action::Save, ctx),
            PdfToolbarAction::Share => {
                if let Some(index) = self.active_tab {
                    let path = self.tabs[index].path.clone();
                    let _ = std::process::Command::new("open").arg("-a").arg("Mail").arg(path).status();
                    self.status = "Opened in Mail for sharing".to_owned();
                }
            }
        }
    }

    fn handle_work_toolbar_action(&mut self, action: WorkToolbarAction) {
        match action {
            WorkToolbarAction::Markup(tool) => {
                if let Some(index) = self.active_tab {
                    let tab = &mut self.tabs[index];
                    if let Some(reader) = tab.reader.as_mut() {
                        reader.set_markup_style(
                            tool,
                            tab.work_toolbar.markup_color(),
                            tab.work_toolbar.markup_width(),
                        );
                    }
                }
            }
            WorkToolbarAction::Edit(tool) => {
                use crate::workmode_toolbar::EditTool;
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get_mut(index) {
                        match tool {
                            EditTool::Select => tab.inspector.close(),
                            EditTool::Text => tab.inspector.close(),
                            EditTool::Image => tab.inspector.close(),
                            EditTool::Link => tab.inspector.close(),
                        }
                    }
                }
            }
            WorkToolbarAction::FillSign(tool) => {
                if tool == crate::workmode_toolbar::FillSignTool::Signature {
                    self.signatures.open();
                }
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_fill_sign_tool(tool);
                    }
                }
            }
            WorkToolbarAction::Pages(tool) => {
                use crate::workmode_toolbar::PagesTool;
                let Some(index) = self.active_tab else {
                    return;
                };
                let page_count = self.tabs[index]
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                if tool == PagesTool::Exit {
                    self.tabs[index].pages.request_dismiss();
                    return;
                }
                let tab = &mut self.tabs[index];
                match tool {
                    PagesTool::Insert => {
                        let size = tab
                            .reader
                            .as_ref()
                            .and_then(|reader| reader.page_size(tab.pages.action_anchor(page_count)))
                            .unwrap_or(arc_pdf_model::Size::new(595.0, 842.0));
                        let actor = tab.actor.clone();
                        tab.pages.insert_page(&actor, page_count, size);
                    }
                    PagesTool::Append => {
                        let actor = tab.actor.clone();
                        if let Some(message) = tab.pages.append_file(&actor, page_count) {
                            self.status = message;
                        }
                    }
                    PagesTool::Rotate => {
                        let actor = tab.actor.clone();
                        tab.pages.rotate_selected(&actor);
                    }
                    PagesTool::Copy => {
                        let actor = tab.actor.clone();
                        tab.pages.copy_selected(&actor);
                    }
                    PagesTool::Paste => {
                        let actor = tab.actor.clone();
                        tab.pages.paste_after_anchor(&actor, page_count);
                    }
                    PagesTool::Extract => {
                        let actor = tab.actor.clone();
                        tab.pages.extract_selected(&actor);
                    }
                    PagesTool::Delete => {
                        let actor = tab.actor.clone();
                        tab.pages.delete_selected(&actor, page_count);
                    }
                    PagesTool::Exit => {}
                }
            }
            WorkToolbarAction::Tools(tool) => {
                use crate::batch_window::BatchTask;
                use crate::workmode_toolbar::ToolsTool;
                match tool {
                    ToolsTool::Batch => {
                        self.batch.present(None, Vec::new());
                        self.show_batch = true;
                    }
                    ToolsTool::Combine => {
                        self.batch.present(Some(BatchTask::Merge), Vec::new());
                        self.show_batch = true;
                    }
                    ToolsTool::Ocr => {
                        self.batch.present(Some(BatchTask::Ocr), Vec::new());
                        self.show_batch = true;
                    }
                    ToolsTool::Watermark => {
                        if let Some(index) = self.active_tab {
                            let tab = &self.tabs[index];
                            let current_page = tab
                                .reader
                                .as_ref()
                                .map(|reader| reader.current_page())
                                .unwrap_or(0);
                            let page_count = tab
                                .reader
                                .as_ref()
                                .map(|reader| reader.page_count())
                                .unwrap_or(0);
                            let document_id = tab.path.to_string_lossy().to_string();
                            self.watermark.open(current_page, page_count, document_id);
                        }
                    }
                    ToolsTool::Export => {
                        let Some(index) = self.active_tab else {
                            return;
                        };
                        let tab = &self.tabs[index];
                        let path = rfd::FileDialog::new()
                            .set_file_name(&tab.title)
                            .add_filter("PDF", &["pdf"])
                            .save_file();
                        if let Some(path) = path {
                            let mut rx = tab.actor.save(&path, Vec::new());
                            match rx.try_recv() {
                                Ok(Some(Ok(_))) => {
                                    self.status = format!("Exported to {}", path.display())
                                }
                                Ok(Some(Err(error))) => {
                                    self.status = format!("Export failed: {error}")
                                }
                                _ => self.status = "Exporting…".to_owned(),
                            }
                        }
                    }
                }
            }
        }
    }

    fn handle_library_action(&mut self, action: LibraryAction) {
        match action {
            LibraryAction::OpenPath(path) => self.open_document(path),
            LibraryAction::OpenFileDialog => self.open_file_dialog(),
            LibraryAction::BatchProcessing => {
                self.batch.present(None, Vec::new());
                self.show_batch = true;
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let page_label = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .and_then(|tab| tab.reader.as_ref())
            .map(|reader| format!("Page {} / {}", reader.current_page() + 1, reader.page_count()))
            .unwrap_or_default();
        egui::Panel::bottom("arc_status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                let dirty = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .and_then(|tab| tab.text_session.as_ref())
                    .is_some_and(|session| session.is_dirty());
                if dirty {
                    ui.label("•");
                }
                ui.label(page_label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("wgpu backend: {:?}", self.target_format));
                });
            });
        });
    }
}

impl ArcPdfApp {
    /// Library and PDFWindow each remember their own position and size, like
    /// the old GPUI `window_state.rs`.
    fn sync_window_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let mode = if self.tabs.is_empty() {
            WindowFrameKey::Library
        } else {
            WindowFrameKey::Pdf
        };
        self.window_frames.sync(ctx, frame, mode);
    }
}

impl App for ArcPdfApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if dock_reopen::take_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            self.tabs.clear();
            self.active_tab = None;
            self.status = "Library".to_owned();
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            if !self.allow_close {
                // macOS convention: close the window, keep the app resident so
                // the Dock icon remains. Quit actions use `allow_close`.
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }
        for action in self.actions.consume(ctx) {
            self.perform_action(action, ctx);
        }
        for action in crate::native_menu::take_actions() {
            self.handle_menu_action(action, ctx);
        }
        let mut watermark_status = None;
        if let Some(index) = self.active_tab {
            let tab = &mut self.tabs[index];
            watermark_status = self.watermark.poll(ctx, &tab.actor, tab.reader.as_mut());
        }
        if let Some(status) = watermark_status {
            self.status = status;
        }
        self.poll_tabs(ctx);
        self.aux_windows(ctx);
        self.sync_window_frame(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        window_chrome::sync_traffic_lights(frame, ui.ctx());
        if self.tabs.is_empty() {
            self.sidebar_glass.sync(
                self.library.sidebar_width(),
                frame,
                ui.visuals().dark_mode,
            );
            if let Some(action) = self.library.ui(ui) {
                self.handle_library_action(action);
            }
            return;
        }
        if self.tabs.len() > 1 {
            self.tab_strip(ui);
        }
        let root = ui.max_rect();
        let index = self.active_tab.expect("PDF branch requires an active tab");
        let sidebar_open = self.tabs[index].sidebar_open;
        let sidebar_width = if sidebar_open {
            self.tabs[index].nav.width()
        } else {
            0.0
        };
        let inspector_open = self.tabs[index].inspector.is_open();
        let inspector_width = if inspector_open {
            self.tabs[index].inspector.width()
        } else {
            0.0
        };
        self.sidebar_glass
            .sync(sidebar_width, frame, ui.visuals().dark_mode);
        self.inspector_glass
            .sync(inspector_width, frame, ui.visuals().dark_mode);

        let content_min = Pos2::new(root.min.x + sidebar_width, root.min.y);
        let content_max = Pos2::new(root.max.x - inspector_width, root.max.y);
        let titlebar_rect = Rect::from_min_max(
            content_min,
            Pos2::new(content_max.x, root.min.y + TITLEBAR_HEIGHT),
        );
        let window_titlebar_rect = Rect::from_min_max(
            root.min,
            Pos2::new(root.max.x, root.min.y + TITLEBAR_HEIGHT),
        );
        let content_rect = Rect::from_min_max(
            Pos2::new(content_min.x, titlebar_rect.max.y),
            content_max,
        );
        ui.painter()
            .rect_filled(titlebar_rect, 0.0, ui.visuals().panel_fill);
        ui.painter()
            .rect_filled(content_rect, 0.0, ui.visuals().panel_fill);

        if sidebar_open {
            let sidebar_rect = Rect::from_min_size(
                root.min,
                Vec2::new(sidebar_width, root.height()),
            );
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let ai_mode = tab.sidebar_mode == SidebarMode::Ai;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(sidebar_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
                |ui| {
                    if ai_mode {
                        let ctx = ui.ctx().clone();
                        tab.ai.ui(ui, &ctx);
                    } else {
                        tab.nav.ui(ui, &tab.actor, tab.reader.as_mut());
                    }
                },
            );
            if self.tabs[index].nav.take_collapse_request() {
                self.tabs[index].sidebar_open = false;
            }
            if let Some((page, annot_index, contents, color)) =
                self.tabs[index].nav.take_annotation_panel_request()
            {
                let pos = Pos2::new(root.min.x + sidebar_width + 12.0, root.min.y + 120.0);
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.overlays.open_annotation(pos, page, annot_index, contents, color);
                }
            }
            if self.tabs[index].nav.take_toggle_ai_request() {
                let ctx = ui.ctx().clone();
                self.handle_pdf_toolbar_action(PdfToolbarAction::ToggleAi, &ctx);
            }
        }

        let toolbar_output = {
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let icons = tab
                .pdf_icons
                .get_or_insert_with(|| PdfIcons::new(ui.ctx()));
            let left_inset = if sidebar_open {
                sidebar_width + 12.0
            } else {
                TRAFFIC_LIGHTS_WIDTH + 12.0
            };
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(window_titlebar_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    pdf_window::toolbar(
                        ui,
                        icons,
                        &tab.title,
                        tab.sidebar_open,
                        tab.work_mode,
                        left_inset,
                    )
                },
            )
            .inner
        };
        let ctx = ui.ctx().clone();
        window_chrome::titlebar_gesture(
            &ctx,
            ui,
            "pdf_titlebar",
            &toolbar_output.blank_rects,
        );
        ui.advance_cursor_after_rect(titlebar_rect);

        if inspector_open {
            let inspector_rect = Rect::from_min_size(
                Pos2::new(content_max.x, root.min.y),
                Vec2::new(inspector_width, root.height()),
            );
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inspector_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
                |ui| tab.inspector.ui(ui),
            );
        }
        let edit_active = self.tabs[index].work_mode == WorkMode::Edit;
        let edit_hint = if edit_active {
            use crate::workmode_toolbar::EditTool;
            match self.tabs[index].work_toolbar.edit_tool() {
                EditTool::Text => Some(InspectorPanel::Text),
                EditTool::Image => Some(InspectorPanel::Image),
                EditTool::Link => Some(InspectorPanel::Link),
                EditTool::Select => None,
            }
        } else {
            None
        };
        let ctx = ui.ctx().clone();
        {
            let tab = &mut self.tabs[index];
            let page_count = tab
                .reader
                .as_ref()
                .map(|reader| reader.page_count())
                .unwrap_or(0);
            let needs_show = tab.pages.needs_show();
            let needs_dismiss = tab.pages.needs_dismiss();
            if needs_show {
                if let Some(reader) = tab.reader.as_ref() {
                    tab.pages
                        .center_grid_on(reader.current_page(), content_rect, page_count);
                }
                let sources = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.visible_flight_sources())
                    .unwrap_or_default();
                let nav = &tab.nav;
                tab.pages.begin_show(&ctx, sources, content_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
            } else if needs_dismiss {
                let sources = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.visible_flight_sources())
                    .unwrap_or_default();
                let nav = &tab.nav;
                tab.pages.begin_dismiss(&ctx, sources, content_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
            }
            tab.pages.poll(&ctx);
            let pages_visible = tab.pages.is_active();
            let draw_reader = !pages_visible || tab.pages.dismissing();
            if draw_reader {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.set_edit_mode(edit_active, edit_hint);
                    if tab.work_mode == WorkMode::Markup {
                        reader.set_markup_style(
                            tab.work_toolbar.markup_tool(),
                            tab.work_toolbar.markup_color(),
                            tab.work_toolbar.markup_width(),
                        );
                    }
                    if tab.work_mode == WorkMode::FillSign {
                        reader.set_fill_sign_tool(tab.work_toolbar.fillsign_tool());
                    }
                    // Draw into the content column only; using the parent Ui
                    // lets FitWidth measure the whole window and paint pages
                    // over the expanded sidebar.
                    let actor = &tab.actor;
                    let path = &tab.path;
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(content_rect)
                            .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        |ui| reader.draw(ui, actor, path),
                    );
                }
            }
            if pages_visible {
                let nav = &tab.nav;
                let page_count = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                let output = tab.pages.ui(ui, content_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
                if output.exit {
                    tab.pages.request_dismiss();
                }
                if let Some((from, to)) = output.drag_commit {
                    let actor = tab.actor.clone();
                    tab.pages.commit_move(&actor, from, to);
                }
                if !tab.pages.is_active() && tab.work_mode == WorkMode::Pages {
                    tab.work_mode = WorkMode::Read;
                }
            }
        }
        let pending_panel = self.tabs[index]
            .reader
            .as_mut()
            .and_then(|reader| reader.take_inspector_panel());
        if let Some(panel) = pending_panel {
            self.tabs[index].inspector.open(panel);
        }
        let overlay_action = self.tabs[index].reader.as_mut().and_then(|reader| reader.pending_overlay_action.take());
        if let Some(action) = overlay_action {
            self.handle_overlay_action(action, index);
        }
        let text_click = self.tabs[index]
            .reader
            .as_mut()
            .and_then(|reader| reader.take_text_click());
        if let Some((page, point)) = text_click {
            let tab = &mut self.tabs[index];
            tab.pending_extract = Some((tab.actor.extract_text(arc_pdf_model::PageId(page as u32)), point));
        }

        // Paint the floating work-mode toolbar after the pages, otherwise the
        // page textures cover it even though the rect is inside content_rect.
        let work_toolbar_action = if self.tabs[index].work_mode != WorkMode::Read {
            let toolbar_rect = Rect::from_min_max(
                Pos2::new(content_min.x + 12.0, titlebar_rect.max.y + 10.0),
                Pos2::new(content_max.x - 12.0, titlebar_rect.max.y + 52.0),
            );
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let clipboard_ready = tab.pages.has_clipboard();
            tab.work_toolbar.set_pages_clipboard(clipboard_ready);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(toolbar_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    crate::workmode_toolbar::ui(
                        ui,
                        toolbar_rect,
                        tab.work_mode,
                        &mut tab.work_toolbar,
                    )
                },
            )
            .inner
        } else {
            None
        };

        if sidebar_open {
            let mut width = self.tabs[index].nav.width();
            let mut dragging = self.tabs[index].nav.is_dragging();
            window_chrome::vertical_split(
                ui,
                "pdf-sidebar-resize",
                SplitEdge::Left,
                root.min.x + sidebar_width,
                root,
                &mut dragging,
                &mut width,
                crate::navigation::SIDEBAR_MIN,
                crate::navigation::SIDEBAR_MAX,
            );
            let nav = &mut self.tabs[index].nav;
            nav.set_dragging(dragging);
            nav.set_width(width);
        }

        if inspector_open {
            let mut width = self.tabs[index].inspector.width();
            let mut dragging = self.tabs[index].inspector.is_dragging();
            window_chrome::vertical_split(
                ui,
                "pdf-inspector-resize",
                SplitEdge::Right,
                content_max.x,
                root,
                &mut dragging,
                &mut width,
                crate::inspector::INSPECTOR_MIN,
                crate::inspector::INSPECTOR_MAX,
            );
            let inspector = &mut self.tabs[index].inspector;
            inspector.set_dragging(dragging);
            inspector.set_width(width);
        }

        if let Some(action) = work_toolbar_action {
            self.handle_work_toolbar_action(action);
        }
        if let Some(action) = toolbar_output.action {
            self.handle_pdf_toolbar_action(action, ui.ctx());
        }
        self.status_bar(ui);
    }
}

fn urlencode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn canonical_pdf_path(path: PathBuf) -> Option<PathBuf> {
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        return None;
    }
    let canonical = std::fs::canonicalize(&path).unwrap_or(path);
    canonical.is_file().then_some(canonical)
}

fn is_pdf_argument(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

pub fn initial_pdf_paths() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|path| is_pdf_argument(path))
        .filter_map(canonical_pdf_path)
        .collect()
}
