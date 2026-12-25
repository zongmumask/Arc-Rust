#![allow(dead_code)]

use eframe::App;
use egui::{Align2, Color32, FontId, Id, IdSalt, Key, KeyboardShortcut, Modifiers, Pos2, Rect, Sense, Vec2};
use futures::channel::oneshot;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use arc_pdf_worker::{ActorError, DocumentInfo, PdfiumActor, SaveReport, UndoStatus};
use crate::pending_edit::EditId;
use crate::canvas::ReaderState;
use crate::inspector::{InspectorPanel, InspectorState};
use crate::library::{LibraryAction, LibraryState};
use crate::navigation::NavigationState;
use crate::pdf_toolbar::{self, PdfIcons, PdfToolbarAction, WorkMode};
use crate::workmode_toolbar::{WorkToolbarAction, WorkToolbarState};
use crate::dock_reopen;
use crate::native_glass::NativeSidebarGlass;
use crate::window_chrome::{self, SplitEdge};
use crate::theme::{TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_WIDTH};

const TAB_BAR_HEIGHT: f32 = 34.0;
const TAB_BAR_MARGIN: f32 = 20.0;
const TAB_HEIGHT: f32 = 26.0;
const TAB_GAP: f32 = 3.0;
const TAB_INSET: f32 = 6.0;
const TAB_PAD_X: f32 = 8.0;
const TAB_CHILD_GAP: f32 = 6.0;
const TAB_CLOSE_SIZE: f32 = 18.0;
const TAB_CLOSE_ICON: f32 = 12.0;
const TAB_SPACER_WIDTH: f32 = 18.0;
const TAB_TEXT_SIZE: f32 = 11.0;
const TAB_TITLE_MAX_CHARS: usize = 30;
const TAB_CLOSE_SVG: &[u8] = include_bytes!("../../../assets/svg/tab_close.svg");

pub(crate) const SIDEBAR_MIN: f32 = 180.0;
pub(crate) const SIDEBAR_MAX: f32 = 400.0;

const SPLIT_STORAGE_KEY: &str = "arc_pdf_split_state";

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct SplitState {
    pub open: bool,
    pub width: f32,
    #[serde(skip)]
    pub dragging: bool,
    #[serde(skip)]
    anim: window_chrome::SidebarAnimation,
}

impl Default for SplitState {
    fn default() -> Self {
        Self {
            open: true,
            width: 220.0,
            dragging: false,
            anim: Default::default(),
        }
    }
}

impl SplitState {
    pub fn width(&self) -> f32 {
        if self.open {
            self.width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
        } else {
            0.0
        }
    }

    pub fn animated_width(&mut self, ctx: &egui::Context) -> f32 {
        if self.dragging {
            self.anim.snap(self.width());
            return self.width();
        }
        self.anim.width(ctx, self.width())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Library,
    Document,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryRequest {
    Undo {
        failure_baseline: usize,
        edit_boundary: EditId,
    },
    Redo {
        failure_baseline: usize,
        edit_boundary: EditId,
    },
}

impl HistoryRequest {
    fn label(self) -> &'static str {
        match self {
            Self::Undo { .. } => "Undo",
            Self::Redo { .. } => "Redo",
        }
    }

    fn failure_baseline(self) -> usize {
        match self {
            Self::Undo { failure_baseline, .. } | Self::Redo { failure_baseline, .. } => {
                failure_baseline
            }
        }
    }

    fn edit_boundary(self) -> EditId {
        match self {
            Self::Undo { edit_boundary, .. } | Self::Redo { edit_boundary, .. } => edit_boundary,
        }
    }
}

#[derive(Clone, Debug)]
struct DeferredSave {
    path: PathBuf,
    boundary: EditId,
}

fn advance_pending_history(tab: &mut DocumentTab) -> Option<String> {
    let request = tab.pending_history_request?;
    if tab.pending_history.is_some() {
        return None;
    }
    if let Some(reader) = tab.reader.as_ref() {
        if !reader
            .pending_edits
            .is_idle_before(request.edit_boundary())
        {
            return None;
        }
    }
    tab.pending_history_request = None;
    let actor = tab.actor.clone();
    let failure = tab.reader.as_ref().and_then(|reader| {
        reader
            .pending_edits
            .failure_summary_before(request.edit_boundary(), request.failure_baseline())
    });
    if let Some(reader) = tab.reader.as_mut() {
        reader.pending_edits.release_flush_barrier();
    }
    if let Some(summary) = failure {
        return Some(format!("{} cancelled: {summary}", request.label()));
    }
    tab.pending_history = Some(match request {
        HistoryRequest::Undo { .. } => actor.undo(),
        HistoryRequest::Redo { .. } => actor.redo(),
    });
    None
}

struct DocumentTab {
    actor: PdfiumActor,
    path: PathBuf,
    title: String,
    load: TabLoadState,
    reader: Option<ReaderState>,
    sidebar_mode: SidebarMode,
    ai: crate::ai_panel::AiPanelState,
    work_mode: WorkMode,
    pdf_icons: Option<PdfIcons>,
    nav: NavigationState,
    inspector: InspectorState,
    work_toolbar: WorkToolbarState,
    pages: crate::pages_view::PagesViewState,
    text_session: Option<crate::edit_session::TextEditSession>,
    retired_text_sessions: Vec<crate::edit_session::TextEditSession>,
    pending_extract: Option<(
        oneshot::Receiver<Result<arc_pdf_model::TextModel, ActorError>>,
        arc_pdf_model::Vec2,
    )>,
    pending_history: Option<oneshot::Receiver<Result<UndoStatus, ActorError>>>,
    pending_save: Option<oneshot::Receiver<Result<SaveReport, ActorError>>>,
    pending_save_path: Option<PathBuf>,
    pending_save_marker: Option<EditId>,
    pending_save_edit_after: bool,
    pending_save_deferred: Option<DeferredSave>,
    pending_history_request: Option<HistoryRequest>,
    dirty: bool,
    page_history: Vec<(usize, f32)>,
    page_history_index: usize,
}

#[derive(Clone, Debug)]
struct ClosePrompt {
    tabs: Vec<usize>,
    window: bool,
    quit: bool,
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
            sidebar_mode: SidebarMode::Navigation,
            ai: crate::ai_panel::AiPanelState::new(),
            work_mode: WorkMode::Read,
            pdf_icons: None,
            nav: NavigationState::new(),
            inspector: InspectorState::default(),
            work_toolbar: WorkToolbarState::default(),
            pages: crate::pages_view::PagesViewState::default(),
            text_session: None,
            retired_text_sessions: Vec::new(),
            pending_extract: None,
            pending_history: None,
            pending_save: None,
            pending_save_path: None,
            pending_save_marker: None,
            pending_save_edit_after: false,
            pending_save_deferred: None,
            pending_history_request: None,
            dirty: false,
            page_history: vec![(0, 0.0)],
            page_history_index: 0,
        }
    }
}

fn settle_history_barrier_blocking(
    tab: &mut DocumentTab,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    let mut messages = Vec::new();
    let actor = tab.actor.clone();
    let deadline = Instant::now() + timeout;
    loop {
        let Some(request) = tab.pending_history_request else {
            break;
        };
        if tab.pending_history.is_some() {
            break;
        }
        let ready = {
            let Some(reader) = tab.reader.as_mut() else {
                break;
            };
            reader.pending_edits.flush(&actor);
            let completed = reader.pending_edits.poll();
            reader.apply_completed_edits(&actor, completed);
            reader
                .pending_edits
                .is_idle_before(request.edit_boundary())
        };
        if !ready {
            if Instant::now() >= deadline {
                return Err("Pending history edits did not settle".to_owned());
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        if let Some(message) = advance_pending_history(tab) {
            messages.push(message);
        }
        break;
    }
    Ok(messages)
}

fn drain_tab_pending_edits(tab: &mut DocumentTab, timeout: Duration) -> Result<Vec<String>, String> {
    let actor = tab.actor.clone();
    let mut messages = settle_history_barrier_blocking(tab, timeout)?;
    let Some(reader) = tab.reader.as_mut() else {
        return Ok(messages);
    };
    reader.cancel_gesture();
    let completions = reader
        .pending_edits
        .wait_idle_blocking(&actor, timeout)
        .map_err(|error| format!("Pending edits did not settle: {error}"))?;
    reader.apply_completed_edits(&actor, completions);
    let applied = std::mem::take(&mut reader.pending_edit_applied);
    messages.extend(std::mem::take(&mut reader.pending_edit_messages));
    if !applied.is_empty() {
        tab.dirty = true;
    }
    tab.pending_save_marker = None;
    tab.pending_save_edit_after = false;
    Ok(messages)
}

fn tab_edit_failure_summary(tab: &DocumentTab) -> Option<String> {
    tab.reader
        .as_ref()
        .and_then(|reader| reader.pending_edits.failure_summary())
}

fn acknowledge_tab_edit_failures(tab: &mut DocumentTab) {
    if let Some(reader) = tab.reader.as_mut() {
        reader.pending_edits.clear_failures();
        reader.pending_edit_messages.clear();
    }
}

fn set_tab_path(tab: &mut DocumentTab, path: PathBuf) {
    if tab.path == path {
        return;
    }
    tab.title = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled.pdf".to_owned());
    tab.path = path;
}

fn apply_pending_text_format(tab: &mut DocumentTab) -> Result<bool, String> {
    if tab.work_mode != WorkMode::Edit || tab.text_session.is_none() {
        tab.inspector.pending_format = None;
        return Ok(false);
    }
    if tab
        .text_session
        .as_ref()
        .is_some_and(|session| session.is_closed())
    {
        tab.text_session = None;
        tab.inspector.pending_format = None;
        return Ok(false);
    }
    let Some(change) = tab.inspector.pending_format.take() else {
        return Ok(false);
    };
    let Some(session) = tab.text_session.as_mut() else {
        return Ok(false);
    };
    if let Err(error) = session.apply(change.clone()) {
        tab.inspector.pending_format = Some(change);
        return Err(format!("Text format change failed: {error}"));
    }
    session.preview(&tab.actor);
    Ok(true)
}

pub struct ArcPdfApp {
    actions: ActionRegistry,
    target_format: egui_wgpu::wgpu::TextureFormat,
    tabs: Vec<DocumentTab>,
    active_tab: Option<usize>,
    last_active_tab: Option<usize>,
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
    pending_close_tab: Option<usize>,
    close_prompt: Option<ClosePrompt>,
    view: View,
    split: SplitState,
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
        for (theme, dark) in [(egui::Theme::Dark, true), (egui::Theme::Light, false)] {
            let mut visuals = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            visuals.panel_fill = if dark {
                Color32::from_rgb(0x1C, 0x1C, 0x1C)
            } else {
                Color32::WHITE
            };
            visuals.window_fill = visuals.panel_fill;
            visuals.extreme_bg_color = if dark {
                Color32::from_rgb(0x1C, 0x1C, 0x1E)
            } else {
                Color32::from_rgb(0xF7, 0xF7, 0xF7)
            };
            visuals.override_text_color = Some(if dark {
                Color32::from_rgb(0xE7, 0xE7, 0xE7)
            } else {
                Color32::from_rgb(0x1D, 0x1D, 0x1F)
            });
            visuals.weak_text_color = Some(if dark {
                Color32::from_rgb(0x98, 0x98, 0x9D)
            } else {
                Color32::from_rgb(0x6E, 0x6E, 0x73)
            });
            cc.egui_ctx.set_visuals_of(theme, visuals);
        }
        if let Ok(bytes) = std::fs::read("/Library/Fonts/SF-Pro-Text-Semibold.otf") {
            cc.egui_ctx.add_font(egui::FontInsert {
                name: "ArcTitleSemibold".to_owned(),
                data: egui::FontData::from_owned(bytes),
                families: vec![egui::InsertFontFamily {
                    family: egui::FontFamily::Name("ArcTitleSemibold".into()),
                    priority: egui::FontPriority::Highest,
                }],
            });
        }
        // eframe feeds RawInput::system_theme into egui only on the first pass,
        // so ctx.theme() is still the Dark fallback at creation time.
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let target_format = crate::paint::install(cc);
        let split = cc
            .storage
            .and_then(|storage| eframe::get_value::<SplitState>(storage, SPLIT_STORAGE_KEY))
            .map(|mut split| {
                split.dragging = false;
                split
            })
            .unwrap_or_default();
        let mut app = Self {
            actions: ActionRegistry::new(),
            target_format,
            tabs: Vec::new(),
            active_tab: None,
            last_active_tab: None,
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
            pending_close_tab: None,
            close_prompt: None,
            view: if initial_paths.is_empty() {
                View::Library
            } else {
                View::Document
            },
            split,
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
        self.persist_reading_position();
        arc_pdf_library::record(&path);
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active_tab = Some(index);
            return;
        }
        let actor = PdfiumActor::spawn_thread();
        self.tabs.push(DocumentTab::new(actor, path));
        self.active_tab = Some(self.tabs.len() - 1);
        self.view = View::Document;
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

    fn request_close(&mut self, window: bool, quit: bool, tabs: Vec<usize>, ctx: &egui::Context) {
        for &index in &tabs {
            if let Some(tab) = self.tabs.get_mut(index) {
                let _ = drain_tab_pending_edits(tab, Duration::from_secs(2));
            }
        }
        let dirty: Vec<usize> = tabs
            .iter()
            .copied()
            .filter(|&index| {
                self.tabs.get(index).is_some_and(|tab| {
                    let actor_dirty = futures::executor::block_on(tab.actor.is_dirty())
                        .unwrap_or(Ok(tab.dirty))
                        .unwrap_or(tab.dirty);
                    let edit_pending = tab.reader.as_ref().is_some_and(|reader| {
                        !reader.pending_edits.is_idle() || reader.pending_edits.has_failures()
                    });
                    actor_dirty
                        || tab.dirty
                        || edit_pending
                        || tab.pending_save.is_some()
                        || tab.pending_save_deferred.is_some()
                        || tab.pending_history.is_some()
                        || tab.pending_history_request.is_some()
                        || tab.inspector.pending_format.is_some()
                        || tab
                            .text_session
                            .as_ref()
                            .is_some_and(|session| session.has_local_changes())
                        || tab
                            .retired_text_sessions
                            .iter()
                            .any(|session| session.has_local_changes())
                })
            })
            .collect();
        if dirty.is_empty() {
            if let Err(error) = self.finish_close(window, &tabs, quit, ctx) {
                self.status = error;
            }
        } else {
            self.close_prompt = Some(ClosePrompt {
                tabs: dirty,
                window,
                quit,
            });
        }
    }

    fn finish_close(
        &mut self,
        window: bool,
        tabs: &[usize],
        quit: bool,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        if window {
            self.persist_reading_position();
            for &index in tabs.iter().rev() {
                self.close_tab(index)?;
            }
            self.allow_close = true;
            if quit {
                crate::request_quit();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            for &index in tabs.iter().rev() {
                self.close_tab(index)?;
            }
        }
        Ok(())
    }

    fn close_tab(&mut self, index: usize) -> Result<(), String> {
        if index >= self.tabs.len() {
            return Ok(());
        }
        if self.active_tab == Some(index) {
            self.persist_reading_position();
        }
        let actor = self.tabs[index].actor.clone();
        if let Some(reader) = self.tabs[index].reader.as_mut() {
            reader.cancel_gesture();
            let completions = reader
                .pending_edits
                .wait_idle_blocking(&actor, Duration::from_secs(5))
                .map_err(|error| format!("Close failed: {error}"))?;
            reader.apply_completed_edits(&actor, completions);
            if let Some(summary) = reader.pending_edits.failure_summary() {
                return Err(format!("Close blocked by unapplied edits: {summary}"));
            }
        }
        if let Some(mut session) = self.tabs[index].text_session.take() {
            if let Err(error) = session.commit_and_end_blocking(&actor) {
                self.tabs[index].text_session = Some(session);
                return Err(error);
            }
        }
        while let Some(mut session) = self.tabs[index].retired_text_sessions.pop() {
            if let Err(error) = session.commit_and_end_blocking(&actor) {
                self.tabs[index].retired_text_sessions.push(session);
                return Err(error);
            }
        }
        self.tabs.remove(index);
        self.active_tab = match self.tabs.len() {
            0 => None,
            len if index >= len => Some(len - 1),
            _ => Some(index),
        };
        if self.tabs.is_empty() {
            self.view = View::Library;
            self.status = "Library".to_owned();
        }
        Ok(())
    }

    fn close_active_tab(&mut self, ctx: &egui::Context) {
        if let Some(index) = self.active_tab {
            self.request_close(false, false, vec![index], ctx);
        }
    }

    fn discard_tab_text_changes(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.inspector.pending_format = None;
        let actor = tab.actor.clone();
        if let Some(reader) = tab.reader.as_mut() {
            reader.cancel_gesture();
            reader.pending_edits.discard_all();
            reader.pending_edit_applied.clear();
            reader.pending_edit_messages.clear();
            reader.pending_page_edit_completions.clear();
        }
        tab.pending_history_request = None;
        tab.pending_save_marker = None;
        tab.pending_save_edit_after = false;
        tab.pending_save_deferred = None;
        if let Some(mut session) = tab.text_session.take() {
            if !session.cancel(&actor) {
                tab.retired_text_sessions.push(session);
            }
        }
        let mut remaining = Vec::new();
        for mut session in tab.retired_text_sessions.drain(..) {
            if !session.cancel(&actor) {
                remaining.push(session);
            }
        }
        tab.retired_text_sessions = remaining;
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
            // Runs even when the sidebar is hidden (Pages view), so thumbnail
            // and other async results requested by Pages view are delivered.
            tab.nav.poll(&tab.actor, ctx, tab.reader.as_mut());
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
                        if tab.work_mode != WorkMode::Edit {
                            status = Some("Text edit cancelled".to_owned());
                        } else {
                            let object_index = model
                                .characters
                                .iter()
                                .find(|character| {
                                    character.rect.origin.x <= point.x
                                        && point.x
                                            <= character.rect.origin.x + character.rect.size.width
                                        && character.rect.origin.y <= point.y
                                        && point.y
                                            <= character.rect.origin.y + character.rect.size.height
                                })
                                .map(|character| character.object_index)
                                .unwrap_or(0);
                            if let Some(mut previous) = tab.text_session.take() {
                                let _ = previous.commit_and_end_blocking(&tab.actor);
                                if !previous.is_closed() {
                                    tab.retired_text_sessions.push(previous);
                                }
                            }
                            let mut session =
                                crate::edit_session::TextEditSession::new(model, object_index);
                            session.begin(&tab.actor);
                            tab.text_session = Some(session);
                            status = Some("Text session started".to_owned());
                        }
                    }
                    Ok(Some(Err(error))) => status = Some(format!("Extract text failed: {error}")),
                    Ok(None) => tab.pending_extract = Some((receiver, point)),
                    Err(_) => {}
                }
            }
            let mut edit_applied = Vec::new();
            let mut edit_messages = Vec::new();
            let mut page_completions = Vec::new();
            if let Some(reader) = tab.reader.as_mut() {
                let actor = tab.actor.clone();
                reader.poll_pending_edits(&actor);
                edit_applied = std::mem::take(&mut reader.pending_edit_applied);
                edit_messages = std::mem::take(&mut reader.pending_edit_messages);
                page_completions = std::mem::take(&mut reader.pending_page_edit_completions);
            }
            if !edit_applied.is_empty() {
                tab.dirty = true;
                if let Some(marker) = tab.pending_save_marker {
                    if edit_applied.iter().any(|edit_id| *edit_id >= marker) {
                        tab.pending_save_edit_after = true;
                    }
                }
            }
            if let Some(message) = edit_messages.last() {
                status = Some(message.clone());
            }
            if let Some(message) = advance_pending_history(tab) {
                status = Some(message);
            }
            if let Some(save) = tab.pending_save_deferred.take() {
                if tab.pending_history_request.is_some() {
                    tab.pending_save_deferred = Some(save);
                } else {
                    let actor = tab.actor.clone();
                    if let Some(reader) = tab.reader.as_mut() {
                        reader.pending_edits.hold_flush_before(save.boundary);
                        reader.pending_edits.flush(&actor);
                        reader.pending_edits.release_flush_barrier();
                    }
                    tab.pending_save_marker = Some(save.boundary);
                    tab.pending_save_edit_after = false;
                    tab.pending_save = Some(actor.save(&save.path, Vec::new()));
                    tab.pending_save_path = Some(save.path);
                }
            }
            if tab
                .reader
                .as_ref()
                .is_some_and(|reader| !reader.pending_edits.is_idle())
                || tab.pending_history_request.is_some()
                || tab.pending_history.is_some()
                || tab.pending_save.is_some()
                || tab.pending_save_deferred.is_some()
            {
                pending = true;
            }
            if let Some(mut rx) = tab.pending_history.take() {
                match rx.try_recv() {
                    Ok(Some(Ok(history))) => {
                        if let Some(reader) = tab.reader.as_mut() {
                            if let Some(impact) = history.impact.as_ref() {
                                reader.apply_edit_generation(history.generation);
                                if impact.affects_annotations() || impact.affects_structure() {
                                    if impact.affects_structure() {
                                        reader.refresh_annotations(&tab.actor);
                                    } else {
                                        reader.apply_impact_refresh(&tab.actor, impact);
                                    }
                                    reader.annotations_changed = true;
                                }
                            }
                        }
                        if history.applied {
                            tab.dirty = true;
                        }
                        status = Some(if history.applied {
                            "Undo/Redo applied".to_owned()
                        } else {
                            "Nothing to undo/redo".to_owned()
                        });
                        ctx.request_repaint();
                    }
                    Ok(Some(Err(error))) => status = Some(format!("History failed: {error}")),
                    Ok(None) => tab.pending_history = Some(rx),
                    Err(_) => {}
                }
            }
            if let Some(mut rx) = tab.pending_save.take() {
                match rx.try_recv() {
                    Ok(Some(Ok(report))) => {
                        if let Some(reader) = tab.reader.as_mut() {
                            reader.apply_edit_generation(report.outcome.generation);
                            reader.refresh_annotations(&tab.actor);
                        }
                        if let Some(path) = tab.pending_save_path.take() {
                            set_tab_path(tab, path);
                        }
                        let edits_still_pending = tab
                            .reader
                            .as_ref()
                            .is_some_and(|reader| !reader.pending_edits.is_idle());
                        let edited_after = tab.pending_save_edit_after || edits_still_pending;
                        tab.dirty = edited_after;
                        tab.pending_save_marker = None;
                        tab.pending_save_edit_after = false;
                        let failures = tab_edit_failure_summary(tab);
                        status = Some(match (failures, edited_after) {
                            (Some(summary), true) => {
                                format!("Saved document; {summary}; newer edits pending")
                            }
                            (Some(summary), false) => format!("Saved document; {summary}"),
                            (None, true) => "Saved document; newer edits pending".to_owned(),
                            (None, false) => "Saved document".to_owned(),
                        });
                        ctx.request_repaint();
                    }
                    Ok(Some(Err(error))) => {
                        tab.pending_save_path = None;
                        tab.pending_save_marker = None;
                        tab.pending_save_edit_after = false;
                        status = Some(format!("Save failed: {error}"));
                    }
                    Ok(None) => tab.pending_save = Some(rx),
                    Err(_) => {
                        tab.pending_save_path = None;
                        tab.pending_save_marker = None;
                        tab.pending_save_edit_after = false;
                    }
                }
            }
            if tab.inspector.pending_format.is_some() {
                if let Err(error) = apply_pending_text_format(tab) {
                    status = Some(error);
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
            let mut saved_path = None;
            let mut session_generation = None;
            if let Some(session) = tab.text_session.as_mut() {
                if let Some(message) = session.poll(ctx, &tab.actor) {
                    status = Some(message);
                }
                saved_path = session.take_saved_path();
                session_generation = session.last_generation.take();
            }
            if let Some(path) = saved_path {
                set_tab_path(tab, path);
                if let Some(reader) = tab.reader.as_mut() {
                    reader.refresh_annotations(&tab.actor);
                }
            }
            if let Some(generation) = session_generation {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.apply_edit_generation(generation);
                }
            }
            if tab
                .text_session
                .as_ref()
                .is_some_and(|session| session.is_closed())
            {
                tab.text_session = None;
            }
            let mut retired_generations = Vec::new();
            for session in &mut tab.retired_text_sessions {
                if let Some(message) = session.poll(ctx, &tab.actor) {
                    let commit_failed = message.starts_with("Text commit failed");
                    if message.contains("failed") {
                        status = Some(message);
                    }
                    if commit_failed {
                        let _ = session.cancel(&tab.actor);
                    }
                }
                if let Some(generation) = session.last_generation.take() {
                    retired_generations.push(generation);
                }
            }
            for generation in retired_generations {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.apply_edit_generation(generation);
                }
            }
            tab.retired_text_sessions
                .retain(|session| !session.is_closed());
            if let Some(message) = tab.pages.poll_tasks(
                ctx,
                &tab.actor,
                &mut tab.reader,
                &mut tab.nav,
                &page_completions,
            ) {
                status = Some(message);
            }
            if let Some(reader) = tab.reader.as_ref() {
                let selected = reader.overlays.selected_annotation();
                if tab.nav.annotation_selected() != selected {
                    tab.nav.set_annotation_selected(selected);
                }
            }
            if tab.reader.as_ref().is_some_and(|reader| reader.annotations_changed) {
                tab.nav.invalidate_annotations();
                if let Some(reader) = tab.reader.as_mut() {
                    reader.annotations_changed = false;
                }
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
                let mut reader = ReaderState::new(info, &tab.actor, target_format);
                if let Some((page, offset)) = arc_pdf_library::reading_position(&tab.path) {
                    reader.restore_reading_position(page, offset);
                    arc_pdf_library::touch_last_opened_at(&tab.path);
                }
                tab.reader = Some(reader);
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

    fn request_save_to(&mut self, index: usize, path: PathBuf) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(index) else {
            return Err("No active tab".to_owned());
        };
        apply_pending_text_format(tab)?;
        let actor = tab.actor.clone();
        let session_usable = tab.work_mode == WorkMode::Edit
            && tab
                .text_session
                .as_ref()
                .is_some_and(|session| !session.is_closed());
        if tab.work_mode == WorkMode::Edit
            && tab
                .text_session
                .as_ref()
                .is_some_and(|session| session.is_closed())
        {
            tab.text_session = None;
        }
        if !session_usable && tab.pending_history_request.is_some() {
            let boundary = tab
                .reader
                .as_ref()
                .map(|reader| reader.pending_edits.next_edit_id())
                .unwrap_or(0);
            if let Some(reader) = tab.reader.as_mut() {
                reader.cancel_gesture();
                reader.pending_edits.hold_flush_before(boundary);
                tab.pending_save_marker = Some(boundary);
                tab.pending_save_edit_after = false;
            }
            tab.pending_save_deferred = Some(DeferredSave { path, boundary });
            return Ok(());
        }
        if let Some(reader) = tab.reader.as_mut() {
            reader.cancel_gesture();
            reader.pending_edits.flush(&actor);
            tab.pending_save_marker = Some(reader.pending_edits.next_edit_id());
            tab.pending_save_edit_after = false;
        }
        if session_usable {
            let session = tab.text_session.as_mut().expect("checked above");
            if !session.save(&actor, &path) {
                return Err("Text session could not start save".to_owned());
            }
            tab.pending_save_marker = None;
        } else {
            tab.pending_save = Some(actor.save(&path, Vec::new()));
            tab.pending_save_path = Some(path);
        }
        Ok(())
    }

    fn save_as_to(&mut self, path: PathBuf) {
        if let Some(index) = self.active_tab {
            match self.request_save_to(index, path) {
                Ok(()) => self.status = "Saving…".to_owned(),
                Err(error) => self.status = error,
            }
        }
    }

    fn save_tab_blocking(&mut self, index: usize) -> Result<Option<String>, String> {
        let tab = self
            .tabs
            .get_mut(index)
            .ok_or_else(|| "Tab closed".to_owned())?;
        apply_pending_text_format(tab)?;
        let path = tab.path.clone();
        let actor = tab.actor.clone();
        drain_tab_pending_edits(tab, Duration::from_secs(5))?;
        tab.pending_save_deferred = None;
        let failure_warning = tab_edit_failure_summary(tab)
            .map(|summary| format!("Saved document; {summary}"));
        if tab.work_mode == WorkMode::Edit
            && tab
                .text_session
                .as_ref()
                .is_some_and(|session| !session.is_closed())
        {
            if let Some(session) = tab.text_session.as_mut() {
                let generation = session.save_blocking(&actor, &path)?;
                if let Some(reader) = tab.reader.as_mut() {
                    reader.apply_edit_generation(generation);
                    reader.refresh_annotations(&actor);
                }
                tab.dirty = false;
                return Ok(failure_warning);
            }
        }
        let rx = actor.save(&path, Vec::new());
        match futures::executor::block_on(rx) {
            Ok(Ok(report)) => {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.apply_edit_generation(report.outcome.generation);
                    reader.refresh_annotations(&actor);
                }
                tab.dirty = false;
                Ok(failure_warning)
            }
            Ok(Err(error)) => Err(format!("Save failed: {error}")),
            Err(_) => Err("Save failed".to_owned()),
        }
    }

    fn perform_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Open => self.open_file_dialog(),
            Action::CloseTab => self.close_active_tab(ctx),
            Action::NextTab => self.select_next_tab(),
            Action::PreviousTab => self.select_previous_tab(),
            Action::Library => {
                self.persist_reading_position();
                self.view = View::Library;
                self.status = "Library".to_owned();
            }
            Action::Settings => self.show_settings = !self.show_settings,
            Action::About => self.show_about = !self.show_about,
            Action::CancelTool => {
                if let Some(index) = self.active_tab {
                    let tab = &mut self.tabs[index];
                    let cancelled_gesture = tab
                        .reader
                        .as_mut()
                        .is_some_and(|reader| reader.cancel_gesture());
                    if tab.work_mode == WorkMode::Pages {
                        tab.pages.request_dismiss();
                        tab.work_mode = WorkMode::Read;
                    } else if !cancelled_gesture && tab.work_mode == WorkMode::Edit {
                        let had_session = tab.text_session.is_some();
                        let had_inspector = tab.inspector.is_open();
                        tab.inspector.pending_format = None;
                        if let Some(mut session) = tab.text_session.take() {
                            session.cancel(&tab.actor);
                            if !session.is_closed() {
                                tab.retired_text_sessions.push(session);
                            }
                        }
                        tab.inspector.close();
                        if had_session || had_inspector {
                            tab.work_mode = WorkMode::Read;
                        }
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
                if let Some(index) = self.active_tab {
                    let path = self.tabs[index].path.clone();
                    match self.request_save_to(index, path) {
                        Ok(()) => self.status = "Saving…".to_owned(),
                        Err(error) => self.status = error,
                    }
                }
            }
            Action::Undo => {
                if let Some(index) = self.active_tab {
                    let actor = self.tabs[index].actor.clone();
                    let session = if self.tabs[index].work_mode == WorkMode::Edit {
                        self.tabs[index].text_session.as_mut()
                    } else {
                        None
                    };
                    if let Some(session) = session {
                        session.undo(&actor);
                    } else if self.tabs[index].pending_history_request.is_none() {
                        let (failure_baseline, edit_boundary) = self.tabs[index]
                            .reader
                            .as_ref()
                            .map(|reader| {
                                (
                                    reader.pending_edits.failures().len(),
                                    reader.pending_edits.next_edit_id(),
                                )
                            })
                            .unwrap_or((0, 0));
                        if let Some(reader) = self.tabs[index].reader.as_mut() {
                            reader.pending_edits.hold_flush_before(edit_boundary);
                            reader.pending_edits.flush(&actor);
                        }
                        self.tabs[index].pending_history_request = Some(HistoryRequest::Undo {
                            failure_baseline,
                            edit_boundary,
                        });
                    }
                    self.status = "Undo…".to_owned();
                }
            }
            Action::Redo => {
                if let Some(index) = self.active_tab {
                    let actor = self.tabs[index].actor.clone();
                    let session = if self.tabs[index].work_mode == WorkMode::Edit {
                        self.tabs[index].text_session.as_mut()
                    } else {
                        None
                    };
                    if let Some(session) = session {
                        session.redo(&actor);
                    } else if self.tabs[index].pending_history_request.is_none() {
                        let (failure_baseline, edit_boundary) = self.tabs[index]
                            .reader
                            .as_ref()
                            .map(|reader| {
                                (
                                    reader.pending_edits.failures().len(),
                                    reader.pending_edits.next_edit_id(),
                                )
                            })
                            .unwrap_or((0, 0));
                        if let Some(reader) = self.tabs[index].reader.as_mut() {
                            reader.pending_edits.hold_flush_before(edit_boundary);
                            reader.pending_edits.flush(&actor);
                        }
                        self.tabs[index].pending_history_request = Some(HistoryRequest::Redo {
                            failure_baseline,
                            edit_boundary,
                        });
                    }
                    self.status = "Redo…".to_owned();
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
                let indices = (0..self.tabs.len()).collect();
                self.request_close(true, true, indices, ctx);
            }
        }
    }

    fn handle_overlay_action(&mut self, action: crate::overlays::OverlayAction, index: usize) {
        use crate::overlays::OverlayAction;
        let text = self.tabs[index]
            .reader
            .as_ref()
            .and_then(|reader| {
                reader
                    .selected_text()
                    .filter(|text| !text.is_empty())
                    .or_else(|| {
                        let contents = reader.overlays.annotation_contents();
                        (!contents.is_empty()).then_some(contents)
                    })
            })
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
            OverlayAction::OpenUri(url) => {
                let _ = std::process::Command::new("open").arg(&url).status();
            }
            OverlayAction::GoToDestination { page, y } => {
                let tab = &mut self.tabs[index];
                let Some(reader) = tab.reader.as_mut() else {
                    return;
                };
                let count = reader.page_count();
                if count == 0 {
                    return;
                }
                let page = page.min(count - 1);
                // Link destinations carry PDF bottom-left y; the reader scroll
                // offset is measured from the page top (macOS DocumentView.go).
                let page_height = reader
                    .page_size(page)
                    .map(|size| size.height)
                    .unwrap_or(792.0);
                let top_offset = (page_height - y).max(0.0);
                let source = reader.current_page();
                let source_offset = reader.reading_position().1;
                tab.page_history.truncate(tab.page_history_index + 1);
                if tab.page_history.last().map(|entry| entry.0) != Some(source) {
                    tab.page_history.push((source, source_offset));
                }
                tab.page_history
                    .push((page, top_offset));
                tab.page_history_index = tab.page_history.len().saturating_sub(1);
                reader.go_to_page_with_offset(page, top_offset);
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
                let indices = (0..self.tabs.len()).collect();
                self.request_close(true, true, indices, ctx);
            }
            MenuAction::NewTab | MenuAction::Open => self.open_file_dialog(),
            MenuAction::CloseTab => self.close_active_tab(ctx),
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
                    self.save_as_to(path);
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
                    self.split.open = true;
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
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            MenuAction::MainWindow | MenuAction::BringAllToFront => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
            MenuAction::Help => self.show_about = true,
        }
    }

    fn tab_title_text(
        ui: &egui::Ui,
        title: &str,
        max_width: f32,
        font_id: &FontId,
        color: Color32,
    ) -> String {
        let chars: Vec<char> = title.chars().collect();
        let mut text = if chars.len() > TAB_TITLE_MAX_CHARS {
            let keep = TAB_TITLE_MAX_CHARS - 1;
            let left = keep / 2;
            let right = keep - left;
            format!(
                "{}…{}",
                chars[..left].iter().collect::<String>(),
                chars[chars.len() - right..].iter().collect::<String>()
            )
        } else {
            title.to_owned()
        };
        while ui
            .painter()
            .layout_no_wrap(text.clone(), font_id.clone(), color)
            .size()
            .x
            > max_width
        {
            let len = text.chars().count();
            if len <= 1 {
                return "…".to_owned();
            }
            text = format!("{}…", text.chars().take(len - 1).collect::<String>());
        }
        text
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if self.tabs.is_empty() {
            return;
        }
        let dark = ui.visuals().dark_mode;
        let (bar_bg, tab_bg, active_text, muted, hover_bg) = if dark {
            (
                Color32::from_rgb(0x2C, 0x2E, 0x2D),
                Color32::from_rgb(0x45, 0x49, 0x47),
                Color32::from_rgb(0xF2, 0xF3, 0xF2),
                Color32::from_rgb(0xA8, 0xAB, 0xAA),
                Color32::from_rgb(0x3A, 0x3D, 0x3B),
            )
        } else {
            (
                Color32::from_rgb(0xE4, 0xE5, 0xE6),
                Color32::from_rgb(0xFF, 0xFF, 0xFF),
                Color32::from_rgb(0x1D, 0x1D, 0x1F),
                Color32::from_rgb(0x6E, 0x6E, 0x73),
                Color32::from_rgb(0xF3, 0xF3, 0xF4),
            )
        };

        let bar_rect = rect.shrink2(Vec2::new(TAB_BAR_MARGIN, 0.0));
        ui.painter().rect_filled(bar_rect, 16.0, bar_bg);

        let count = self.tabs.len();
        let inner = bar_rect.shrink2(Vec2::new(TAB_INSET, 0.0));
        let tab_width = (inner.width() - (count - 1) as f32 * TAB_GAP) / count as f32;
        let tab_top = bar_rect.center().y - TAB_HEIGHT * 0.5;
        let close_icon =
            crate::icons::white_icon(ui.ctx(), TAB_CLOSE_SVG, "pdf_tab_close", TAB_CLOSE_ICON);
        let font_id = FontId::proportional(TAB_TEXT_SIZE);

        let mut activate = None;
        let mut close = None;

        for index in 0..count {
            let selected = self.active_tab == Some(index);
            let tab_rect = Rect::from_min_size(
                Pos2::new(inner.min.x + index as f32 * (tab_width + TAB_GAP), tab_top),
                Vec2::new(tab_width, TAB_HEIGHT),
            );
            let tab_response = ui.interact(
                tab_rect,
                Id::unique(IdSalt::new(("pdf-document-tab", index))),
                Sense::click(),
            );
            if tab_response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let fill = if selected {
                tab_bg
            } else if tab_response.hovered() {
                hover_bg
            } else {
                bar_bg
            };
            ui.painter().rect_filled(tab_rect, 13.0, fill);

            let text_color = if selected { active_text } else { muted };

            let close_rect = Rect::from_min_size(
                Pos2::new(
                    tab_rect.min.x + TAB_PAD_X,
                    tab_rect.center().y - TAB_CLOSE_SIZE * 0.5,
                ),
                Vec2::new(TAB_CLOSE_SIZE, TAB_CLOSE_SIZE),
            );
            let close_response = ui.interact(
                close_rect,
                Id::unique(IdSalt::new(("pdf-document-tab-close", index))),
                Sense::click(),
            );
            if close_response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if let Some(texture) = &close_icon {
                let icon_rect =
                    Rect::from_center_size(close_rect.center(), Vec2::splat(TAB_CLOSE_ICON));
                ui.painter().image(
                    texture.id(),
                    icon_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    text_color,
                );
            }
            if close_response.clicked() {
                close = Some(index);
                continue;
            }

            let title_left = close_rect.max.x + TAB_CHILD_GAP;
            let title_right = tab_rect.max.x - TAB_PAD_X - TAB_SPACER_WIDTH;
            let title_width = (title_right - title_left).max(0.0);
            let title =
                Self::tab_title_text(ui, &self.tabs[index].title, title_width, &font_id, text_color);
            ui.painter().text(
                Pos2::new(title_left + title_width * 0.5, tab_rect.center().y),
                Align2::CENTER_CENTER,
                title,
                font_id.clone(),
                text_color,
            );

            if tab_response.clicked() {
                activate = Some(index);
            }
        }

        if let Some(index) = activate {
            self.active_tab = Some(index);
        }
        if let Some(index) = close {
            self.pending_close_tab = Some(index);
        }
    }

    fn aux_windows(&mut self, ctx: &egui::Context) {
        if let Some(prompt) = self.close_prompt.clone() {
            let mut open = true;
            egui::Window::new("Unsaved Changes")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    let names = prompt
                        .tabs
                        .iter()
                        .filter_map(|&index| self.tabs.get(index).map(|tab| tab.title.clone()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(format!("Save changes to {names} before closing?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            let mut ok = true;
                            let mut warnings = Vec::new();
                            for &index in &prompt.tabs {
                                match self.save_tab_blocking(index) {
                                    Ok(warning) => {
                                        if let Some(warning) = warning {
                                            warnings.push(warning);
                                        }
                                    }
                                    Err(error) => {
                                        self.status = error;
                                        ok = false;
                                    }
                                }
                            }
                            if ok {
                                if let Some(tab) = warnings.first() {
                                    self.status = tab.clone();
                                }
                                for &index in &prompt.tabs {
                                    if let Some(tab) = self.tabs.get_mut(index) {
                                        acknowledge_tab_edit_failures(tab);
                                    }
                                }
                                self.close_prompt = None;
                                if let Err(error) =
                                    self.finish_close(prompt.window, &prompt.tabs, prompt.quit, ctx)
                                {
                                    self.status = error;
                                }
                            }
                        }
                        if ui.button("Don't Save").clicked() {
                            self.close_prompt = None;
                            for &index in &prompt.tabs {
                                self.discard_tab_text_changes(index);
                            }
                            if let Err(error) =
                                self.finish_close(prompt.window, &prompt.tabs, prompt.quit, ctx)
                            {
                                self.status = error;
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.close_prompt = None;
                        }
                    });
                });
            if !open {
                self.close_prompt = None;
            }
        }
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
                self.perform_action(Action::Library, ctx);
            }
            PdfToolbarAction::ToggleSidebar => {
                self.split.open = !self.split.open;
            }
            PdfToolbarAction::ToggleAi => {
                let Some(index) = self.active_tab else {
                    return;
                };
                let tab = &mut self.tabs[index];
                if self.split.open && tab.sidebar_mode == SidebarMode::Ai {
                    self.split.open = false;
                    return;
                }
                tab.sidebar_mode = SidebarMode::Ai;
                self.split.open = true;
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
                if self.split.width < 300.0 {
                    self.split.width = 300.0;
                }
                self.split.open = true;
            }
            PdfToolbarAction::SetWorkMode(requested) => {
                if let Some(index) = self.active_tab {
                    let mut format_error = None;
                    if let Some(tab) = self.tabs.get_mut(index) {
                        let mode = if tab.work_mode == requested {
                            WorkMode::Read
                        } else {
                            requested
                        };
                        if tab.work_mode == WorkMode::Edit && mode != WorkMode::Edit {
                            if let Err(error) = apply_pending_text_format(tab) {
                                format_error = Some(error);
                            }
                        }
                        if format_error.is_none() {
                            tab.work_mode = mode;
                            self.tools_popover = mode == WorkMode::Tools;
                            if mode == WorkMode::Pages {
                                tab.pages.request_show();
                            } else {
                                tab.pages.request_dismiss();
                            }
                            if mode != WorkMode::Edit {
                                tab.inspector.pending_format = None;
                                if let Some(mut session) = tab.text_session.take() {
                                    if !session.commit_and_end(&tab.actor) {
                                        tab.retired_text_sessions.push(session);
                                    }
                                }
                                tab.inspector.close();
                            }
                        }
                    }
                    if let Some(error) = format_error {
                        self.status = error;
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
                    self.tabs[index].work_mode = WorkMode::Read;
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
                        if let Some(reader) = tab.reader.as_mut() {
                            tab.pages
                                .insert_page(&mut reader.pending_edits, page_count, size);
                        }
                    }
                    PagesTool::Append => {
                        if let Some(reader) = tab.reader.as_mut() {
                            if let Some(message) =
                                tab.pages.append_file(&mut reader.pending_edits, page_count)
                            {
                                self.status = message;
                            }
                        }
                    }
                    PagesTool::Rotate => {
                        if let Some(reader) = tab.reader.as_mut() {
                            tab.pages.rotate_selected(&mut reader.pending_edits);
                        }
                    }
                    PagesTool::Copy => {
                        let actor = tab.actor.clone();
                        tab.pages.copy_selected(&actor);
                    }
                    PagesTool::Paste => {
                        if let Some(reader) = tab.reader.as_mut() {
                            tab.pages
                                .paste_after_anchor(&mut reader.pending_edits, page_count);
                        }
                    }
                    PagesTool::Extract => {
                        let actor = tab.actor.clone();
                        tab.pages.extract_selected(&actor);
                    }
                    PagesTool::Delete => {
                        if let Some(reader) = tab.reader.as_mut() {
                            tab.pages
                                .delete_selected(&mut reader.pending_edits, page_count);
                        }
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
            LibraryAction::BackToApp => self.show_document_view(),
            LibraryAction::BatchProcessing => {
                self.batch.present(None, Vec::new());
                self.show_batch = true;
            }
        }
    }

    fn show_document_view(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        self.active_tab = Some(self.active_tab.unwrap_or(0).min(self.tabs.len() - 1));
        self.view = View::Document;
        self.status = "Document".to_owned();
    }

    fn persist_reading_position(&self) {
        if let Some(index) = self.active_tab {
            if let Some(tab) = self.tabs.get(index) {
                if let Some(reader) = tab.reader.as_ref() {
                    let (page, offset) = reader.reading_position();
                    arc_pdf_library::update_reading_position(&tab.path, page, offset);
                }
            }
        }
    }

}

impl ArcPdfApp {
    fn persist_split(&self, frame: &mut eframe::Frame) {
        if let Some(storage) = frame.storage_mut() {
            eframe::set_value(storage, SPLIT_STORAGE_KEY, &self.split);
            storage.flush();
        }
    }
}

/// Only Command/Ctrl + physical mouse wheel zooms (pinch stays `Event::Zoom`).
/// macOS can deliver a zoom gesture together with stray `MouseWheel` events;
/// egui would otherwise scroll the reader at the same time as zooming it.
/// Keep zoom-modifier wheel events (egui derives `zoom_delta` from them) and
/// drop everything else on zoom frames.
///
/// Trackpad two-finger scrolling and its momentum phase are also reported as
/// `MouseWheel` events, even when Command is held. Strip the zoom modifier from
/// `Trackpad` / `Momentum` events so they always scroll instead of zooming.
fn filter_zoom_scroll_events(raw_input: &mut egui::RawInput) {
    use egui::{Event, MouseWheelSource};

    let zoom_modifier = |modifiers: Modifiers| modifiers.command || modifiers.ctrl;
    let is_mouse_wheel = |source: MouseWheelSource| {
        matches!(source, MouseWheelSource::Wheel | MouseWheelSource::Unknown)
    };
    let has_zoom_event = raw_input
        .events
        .iter()
        .any(|event| matches!(event, Event::Zoom(_)));

    let mut trackpad_scroll = false;
    for event in &mut raw_input.events {
        if let Event::MouseWheel {
            source,
            modifiers,
            ..
        } = event
        {
            if !is_mouse_wheel(*source) {
                trackpad_scroll = true;
                modifiers.command = false;
                modifiers.ctrl = false;
                modifiers.mac_cmd = false;
            }
        }
    }

    let zoom_active = has_zoom_event
        || raw_input.events.iter().any(|event| match event {
            Event::MouseWheel { modifiers, .. } => zoom_modifier(*modifiers),
            Event::ModifiersChanged(modifiers) => zoom_modifier(*modifiers) && !trackpad_scroll,
            _ => false,
        });
    if zoom_active {
        raw_input.events.retain(|event| match event {
            Event::MouseWheel { modifiers, .. } => !has_zoom_event && zoom_modifier(*modifiers),
            _ => true,
        });
    }
}

impl App for ArcPdfApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        filter_zoom_scroll_events(raw_input);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.persist_reading_position();
        eframe::set_value(storage, SPLIT_STORAGE_KEY, &self.split);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::dock_reopen::clear_request();
        if let Some(index) = self.pending_close_tab.take() {
            self.request_close(false, false, vec![index], ctx);
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.allow_close {
                self.persist_reading_position();
                #[cfg(not(target_os = "macos"))]
                crate::request_quit();
            } else {
                let indices = (0..self.tabs.len()).collect();
                self.request_close(true, false, indices, ctx);
                if self.close_prompt.is_some() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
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
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        window_chrome::sync_traffic_lights(frame, ui.ctx());
        if self.active_tab != self.last_active_tab {
            self.last_active_tab = self.active_tab;
            if let Some(reader) = self
                .active_tab
                .and_then(|index| self.tabs.get_mut(index))
                .and_then(|tab| tab.reader.as_mut())
            {
                reader.on_document_switched();
            }
        }
        if self.view == View::Library || self.tabs.is_empty() {
            let sidebar_width = self.split.animated_width(ui.ctx());
            self.sidebar_glass
                .sync(sidebar_width, frame, ui.visuals().dark_mode);
            let was_dragging = self.split.dragging;
            if let Some(action) = self.library.ui(ui, &mut self.split, !self.tabs.is_empty()) {
                self.handle_library_action(action);
            }
            if was_dragging && !self.split.dragging {
                self.persist_split(frame);
            }
            return;
        }
        let root = ui.max_rect();
        let index = self.active_tab.expect("PDF branch requires an active tab");
        // Advance the Pages transition before deriving this frame's layout:
        // otherwise the final dismiss frame still uses the stale
        // `pages_active == true` after `poll` deactivates the view, skipping
        // the reader and flashing a blank frame.
        self.tabs[index].pages.poll(ui.ctx());
        let pages_active = self.tabs[index].pages.is_active();
        let pages_dismissing = self.tabs[index].pages.dismissing();
        let pages_bg = crate::pages_view::pages_background(ui.visuals().dark_mode);
        // The toolbar is a floating pill over the grid, not a reserved band.
        const PAGES_TOOLBAR_HEIGHT: f32 = 62.0;
        let pages_toolbar_rect = Rect::from_min_max(
            Pos2::new(root.min.x, root.min.y + TITLEBAR_HEIGHT),
            Pos2::new(root.max.x, root.min.y + TITLEBAR_HEIGHT + PAGES_TOOLBAR_HEIGHT),
        );
        let pages_grid_rect = Rect::from_min_max(
            Pos2::new(root.min.x, root.min.y + TITLEBAR_HEIGHT),
            root.max,
        );
        let sidebar_open = self.split.open;
        // `sidebar_width` is the animated column width (content column follows
        // it). The panel itself keeps its full width and slides in/out from the
        // left edge so its content translates horizontally without resizing.
        let sidebar_full_width = self.split.width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        // Snap the animated boundary to whole physical pixels so the sliding
        // panel keeps a constant subpixel phase across frames; otherwise egui
        // text/textures and the native glass view snap independently and jitter.
        let ppp = ui.ctx().pixels_per_point();
        let sidebar_width = ((self.split.animated_width(ui.ctx()) * ppp).round() / ppp)
            .clamp(0.0, sidebar_full_width);
        let sidebar_x = root.min.x + sidebar_width - sidebar_full_width;
        let inspector_open = self.tabs[index].inspector.is_open();
        let inspector_width = self.tabs[index].inspector.animated_width(ui.ctx());
        self.sidebar_glass.sync_at(
            sidebar_width,
            sidebar_full_width,
            sidebar_x - root.min.x,
            frame,
            ui.visuals().dark_mode,
        );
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
        // The document tab bar lives below the titlebar toolbar, inside the
        // content column between the left sidebar and the right inspector.
        let tab_bar_height = if !pages_active && self.tabs.len() > 1 {
            TAB_BAR_HEIGHT
        } else {
            0.0
        };
        let tab_bar_left = content_min.x.max(root.min.x + TRAFFIC_LIGHTS_WIDTH);
        let tab_bar_rect = Rect::from_min_max(
            Pos2::new(tab_bar_left, titlebar_rect.max.y),
            Pos2::new(content_max.x, titlebar_rect.max.y + tab_bar_height),
        );
        let content_rect = Rect::from_min_max(
            Pos2::new(content_min.x, tab_bar_rect.max.y),
            content_max,
        );
        crate::logger::layout_log_throttled(
            "pdf-layout",
            8,
            format_args!(
                "sidebar_open={sidebar_open} sidebar_w={sidebar_width:.3} sidebar_x={sidebar_x:.3} phys_x={:.3} panel_w={sidebar_full_width:.3} ppp={ppp:.2} content={content_rect:?} size={:?}",
                sidebar_x * ppp,
                content_rect.size()
            ),
        );
        if pages_active {
            // Avoid a seam between the closed sidebar column (native window
            // background) and the content column in Pages view.
            ui.painter()
                .rect_filled(root, 0.0, ui.visuals().panel_fill);
        }
        ui.painter()
            .rect_filled(content_rect, 0.0, ui.visuals().panel_fill);
        ui.painter()
            .rect_filled(titlebar_rect, 0.0, ui.visuals().panel_fill);
        if tab_bar_height > 0.0 {
            ui.painter()
                .rect_filled(tab_bar_rect, 0.0, ui.visuals().panel_fill);
            self.tab_strip(ui, tab_bar_rect);
        }

        if pages_active {
            // Backdrop for the top toolbar strip (full width: left panel +
            // content block), painted before the toolbar so the toolbar stays
            // visible on top of it.
            let mut pages_painter = ui.painter().clone();
            pages_painter.set_opacity(self.tabs[index].pages.overlay_opacity());
            pages_painter.rect_filled(window_titlebar_rect, 0.0, pages_bg);
        }
        let toolbar_output = {
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let icons = tab
                .pdf_icons
                .get_or_insert_with(|| PdfIcons::new(ui.ctx()));
            let left_inset = sidebar_width.max(TRAFFIC_LIGHTS_WIDTH) + 12.0;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(window_titlebar_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    pdf_toolbar::toolbar(
                        ui,
                        icons,
                        &tab.title,
                        sidebar_width > 0.5,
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

        if !pages_active && inspector_width > 0.5 {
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
                        .center_grid_on(reader.current_page(), pages_grid_rect, page_count);
                }
                let sources = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.visible_flight_sources())
                    .unwrap_or_default();
                let nav = &tab.nav;
                tab.pages.begin_show(&ctx, sources, pages_grid_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
            } else if needs_dismiss {
                let sources = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.visible_flight_sources())
                    .unwrap_or_default();
                let nav = &tab.nav;
                tab.pages.begin_dismiss(&ctx, sources, pages_grid_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
            }
            let pages_visible = tab.pages.is_active();
            let draw_reader = !pages_visible || tab.pages.dismissing();
            if draw_reader {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.set_work_mode(tab.work_mode);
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
                    let reader_opacity = tab.pages.dismiss_reader_opacity();
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(content_rect)
                            .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        |ui| {
                            ui.set_opacity(reader_opacity);
                            reader.draw(ui, actor, path);
                        },
                    );
                }
            }
            if pages_visible {
                let page_count = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                let visible = crate::pages_view::visible_page_range(
                    pages_grid_rect,
                    tab.pages.scroll_offset(),
                    page_count,
                );
                tab.nav.request_thumbnails(&tab.actor, visible);
                let nav = &tab.nav;
                let output = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(pages_grid_rect)
                            .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        |ui| {
                            tab.pages.ui(ui, pages_grid_rect, page_count, |page| {
                                nav.thumbnail(page)
                            })
                        },
                    )
                    .inner;
                if output.exit {
                    tab.pages.request_dismiss();
                    tab.work_mode = WorkMode::Read;
                }
                if let Some((from, to)) = output.drag_commit {
                    if let Some(reader) = tab.reader.as_mut() {
                        tab.pages
                            .commit_move(&mut reader.pending_edits, from, to);
                    }
                }
                if !tab.pages.is_active() && tab.work_mode == WorkMode::Pages {
                    tab.work_mode = WorkMode::Read;
                }
            }
        }
        // Paint the sidebar after the Pages grid so it fades back in over the
        // grid during fly-out instead of popping in only after the transition.
        if (!pages_active || pages_dismissing) && sidebar_width > 0.5 {
            let sidebar_rect = Rect::from_min_size(
                Pos2::new(sidebar_x, root.min.y),
                Vec2::new(sidebar_full_width, root.height()),
            );
            let sidebar_opacity = if pages_dismissing {
                1.0 - self.tabs[index].pages.overlay_opacity()
            } else {
                1.0
            };
            crate::logger::layout_log_throttled(
                "sidebar-rect",
                8,
                format_args!(
                    "rect={sidebar_rect:?} opacity={sidebar_opacity:.3} pages_dismissing={pages_dismissing}"
                ),
            );
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let ai_mode = tab.sidebar_mode == SidebarMode::Ai;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(sidebar_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
                |ui| {
                    ui.set_opacity(sidebar_opacity);
                    if pages_dismissing {
                        // Fade an opaque backdrop over the Pages grid only
                        // while the sidebar returns; otherwise keep the area
                        // transparent so the native glass shows through.
                        ui.painter()
                            .rect_filled(sidebar_rect, 0.0, ui.visuals().panel_fill);
                    }
                    if ai_mode {
                        let ctx = ui.ctx().clone();
                        tab.ai.ui(ui, &ctx);
                    } else {
                        tab.nav.ui(ui, &tab.actor, tab.reader.as_mut());
                    }
                },
            );
            if self.tabs[index].nav.take_collapse_request() {
                self.split.open = false;
            }
            if let Some((page, annot_index, contents, color, style)) =
                self.tabs[index].nav.take_annotation_panel_request()
            {
                self.tabs[index].nav.set_annotation_selected(Some((page, annot_index)));
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.begin_edit_preview();
                    reader
                        .overlays
                        .open_annotation(page, annot_index, style, contents, color);
                }
            }
            if self.tabs[index].nav.take_toggle_ai_request() {
                let ctx = ui.ctx().clone();
                self.handle_pdf_toolbar_action(PdfToolbarAction::ToggleAi, &ctx);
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
            let toolbar_rect = if pages_active {
                pages_toolbar_rect
            } else {
                Rect::from_min_max(
                    Pos2::new(content_min.x + 12.0, content_rect.min.y + 10.0),
                    Pos2::new(content_max.x - 12.0, content_rect.min.y + 52.0),
                )
            };
            let blur_source = self.tabs[index]
                .reader
                .as_ref()
                .and_then(|reader| {
                    reader
                        .visible_page_texture_at(Pos2::new(
                            (content_min.x + content_max.x) * 0.5,
                            content_rect.min.y + 90.0,
                        ))
                        .map(|(handle, rect)| (handle.id(), rect))
                });
            if let Some((texture_id, _)) = blur_source {
                crate::paint::cache_blur_source(texture_id);
            }
            let target_format = self.target_format;
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let clipboard_ready = tab.pages.has_clipboard();
            tab.work_toolbar.set_pages_clipboard(clipboard_ready);
            tab.work_toolbar
                .set_pages_selected(tab.pages.selected_indices().len());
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
                        blur_source,
                        target_format,
                    )
                },
            )
            .inner
        } else {
            None
        };

        if (!pages_active || pages_dismissing) && sidebar_open {
            let was_dragging = self.split.dragging;
            window_chrome::vertical_split(
                ui,
                "pdf-sidebar-resize",
                SplitEdge::Left,
                root.min.x + sidebar_width,
                root,
                &mut self.split.dragging,
                &mut self.split.width,
                SIDEBAR_MIN,
                SIDEBAR_MAX,
            );
            if was_dragging && !self.split.dragging {
                self.persist_split(frame);
            }
        }

        if !pages_active && inspector_open {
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, MouseWheelSource, MouseWheelUnit, TouchPhase};

    fn wheel_with(
        phase: TouchPhase,
        source: MouseWheelSource,
        modifiers: Modifiers,
    ) -> Event {
        Event::MouseWheel {
            unit: match source {
                MouseWheelSource::Wheel => MouseWheelUnit::Line,
                _ => MouseWheelUnit::Point,
            },
            delta: Vec2::new(0.0, -12.0),
            phase,
            source,
            modifiers,
        }
    }

    fn wheel(modifiers: Modifiers) -> Event {
        wheel_with(TouchPhase::Move, MouseWheelSource::Trackpad, modifiers)
    }

    fn frame(events: Vec<Event>) -> Vec<Event> {
        let mut input = egui::RawInput {
            time: Some(1.0),
            events,
            ..Default::default()
        };
        filter_zoom_scroll_events(&mut input);
        input.events
    }

    #[test]
    fn cmd_wheel_drops_trackpad_scroll_but_keeps_zoom_wheel() {
        let events = frame(vec![
            Event::ModifiersChanged(Modifiers::COMMAND),
            wheel_with(TouchPhase::Move, MouseWheelSource::Wheel, Modifiers::COMMAND),
            wheel(Modifiers::NONE),
        ]);
        assert_eq!(events.len(), 2);
        assert!(matches!(events[1], Event::MouseWheel { modifiers, .. } if modifiers.command));
    }

    #[test]
    fn pinch_zoom_drops_all_wheel_events() {
        let events = frame(vec![Event::Zoom(1.1), wheel(Modifiers::NONE)]);
        assert_eq!(events, vec![Event::Zoom(1.1)]);
    }

    fn test_app_with_fixture() -> (ArcPdfApp, PdfiumActor, PathBuf) {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let (app, actor) = test_app_with_path(&fixture);
        (app, actor, fixture)
    }

    fn test_app_with_path(path: &Path) -> (ArcPdfApp, PdfiumActor) {
        let actor = PdfiumActor::spawn_thread();
        let info = futures::executor::block_on(actor.open(path))
            .expect("actor open")
            .expect("document info");
        let mut tab = DocumentTab::new(actor.clone(), path.to_path_buf());
        tab.load = TabLoadState::Ready;
        tab.reader = Some(ReaderState::new(
            info,
            &actor,
            crate::paint::TextureFormat::Rgba8Unorm,
        ));
        let app = ArcPdfApp {
            actions: ActionRegistry::new(),
            target_format: crate::paint::TextureFormat::Rgba8Unorm,
            tabs: vec![tab],
            active_tab: Some(0),
            last_active_tab: None,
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
            status: String::new(),
            allow_close: false,
            pending_close_tab: None,
            close_prompt: None,
            view: View::Document,
            split: SplitState::default(),
        };
        (app, actor)
    }

    fn temp_pdf() -> PathBuf {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let unique = format!(
            "arc-pdf-app-session-{}-{}.pdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let destination = std::env::temp_dir().join(unique);
        std::fs::copy(&fixture, &destination).expect("copy fixture");
        destination
    }

    fn wait_status(
        app: &mut ArcPdfApp,
        ctx: &egui::Context,
        predicate: impl Fn(&str) -> bool,
    ) -> String {
        for _ in 0..2000 {
            app.poll_tabs(ctx);
            if predicate(&app.status) {
                return app.status.clone();
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("expected status did not arrive; status={}", app.status);
    }

    fn start_text_session(app: &mut ArcPdfApp, ctx: &egui::Context) {
        let actor = app.tabs[0].actor.clone();
        let model = futures::executor::block_on(actor.extract_text(arc_pdf_model::PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let mut session = crate::edit_session::TextEditSession::new(model, 0);
        session.begin(&actor);
        app.tabs[0].text_session = Some(session);
        for _ in 0..2000 {
            let started = app.tabs[0].text_session.as_mut().is_some_and(|session| {
                session
                    .poll(ctx, &actor)
                    .is_some_and(|message| message == "Text session started")
            });
            if started {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("text session did not start");
    }

    #[test]
    fn escape_key_is_bound_to_cancel_tool() {
        let ctx = egui::Context::default();
        let actions = ActionRegistry::new();
        let input = egui::RawInput {
            events: vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            let consumed = actions.consume(&ctx);
            assert_eq!(consumed.len(), 1);
            assert!(matches!(consumed[0], Action::CancelTool));
        });
        output.textures_delta.clear();
    }

    #[test]
    fn cancel_tool_cancels_canvas_gesture_before_text_session() {
        let (mut app, actor, fixture) = test_app_with_fixture();
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));
        app.tabs[0]
            .reader
            .as_mut()
            .expect("reader")
            .overlays
            .open_context(Pos2::new(10.0, 10.0), "text".into(), fixture);

        app.perform_action(Action::CancelTool, &ctx);
        {
            let tab = &app.tabs[0];
            assert!(!tab
                .reader
                .as_ref()
                .expect("reader")
                .overlays
                .covers(Pos2::new(20.0, 20.0)));
            assert!(
                tab.text_session.is_some(),
                "gesture cancel leaves the session"
            );
            assert_eq!(tab.work_mode, WorkMode::Edit);
            assert!(tab.inspector.pending_format.is_some());
        }

        app.perform_action(Action::CancelTool, &ctx);
        {
            let tab = &app.tabs[0];
            assert!(tab.text_session.is_none());
            assert!(!tab.inspector.is_open());
            assert_eq!(tab.work_mode, WorkMode::Read);
            assert!(tab.inspector.pending_format.is_none());
        }
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(!snapshot.can_undo, "cancelled text session must not write");
        assert_eq!(snapshot.content_generation.0, 0);
        assert!(!futures::executor::block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));
    }

    #[test]
    fn switching_work_mode_commits_pending_text_format_change() {
        let (mut app, actor, _fixture) = test_app_with_fixture();
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));

        app.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Read), &ctx);
        {
            let tab = &app.tabs[0];
            assert_eq!(tab.work_mode, WorkMode::Read);
            assert!(!tab.inspector.is_open());
            assert!(tab.text_session.is_none(), "committed session should close");
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            if app.tabs[0].retired_text_sessions.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].retired_text_sessions.is_empty());
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(
            snapshot.can_undo,
            "mode switch must flush the pending text change into history"
        );
        assert!(snapshot.content_generation.0 > 0);
        assert!(futures::executor::block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));
    }

    #[test]
    fn save_action_flushes_pending_format_and_preview() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));

        app.perform_action(Action::Save, &ctx);
        assert_eq!(app.status, "Saving…");
        wait_status(&mut app, &ctx, |status| status == "Saved document");
        assert!(app.tabs[0].inspector.pending_format.is_none());
        assert!(!app.tabs[0].dirty);
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_undo);
        assert!(snapshot.content_generation.0 > 0);

        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&source))
            .expect("open reply")
            .expect("document info");
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn save_as_uses_unified_pending_text_path_and_updates_tab_path() {
        let source = temp_pdf();
        let destination = temp_pdf();
        let _ = std::fs::remove_file(&destination);
        let original_bytes = std::fs::read(&source).expect("read source");
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));

        app.save_as_to(destination.clone());
        wait_status(&mut app, &ctx, |status| status == "Saved document");
        assert_eq!(app.tabs[0].path, destination);
        assert_eq!(
            app.tabs[0].title,
            destination.file_name().unwrap().to_string_lossy()
        );
        assert_eq!(std::fs::read(&source).expect("read source"), original_bytes);
        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&destination))
            .expect("open reply")
            .expect("document info");
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_undo);
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&destination);
    }

    #[test]
    fn close_prompt_save_flushes_pending_text_change() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));

        app.save_tab_blocking(0).expect("close save succeeds");
        assert!(app.tabs[0].inspector.pending_format.is_none());
        assert!(!app.tabs[0].dirty);
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_undo);
        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&source))
            .expect("open reply")
            .expect("document info");
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn failed_pending_format_reports_error_and_blocks_save_close_and_mode_switch() {
        let source = temp_pdf();
        let destination = temp_pdf();
        let _ = std::fs::remove_file(&destination);
        let original_bytes = std::fs::read(&source).expect("read source");
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        let mut model = futures::executor::block_on(actor.extract_text(arc_pdf_model::PageId(0)))
            .expect("extract reply")
            .expect("text model");
        model.objects[0].char_end = model.characters.len() + 1;
        let mut session = crate::edit_session::TextEditSession::new(model, 0);
        session.begin(&actor);
        app.tabs[0].text_session = Some(session);
        for _ in 0..2000 {
            let started = app.tabs[0].text_session.as_mut().is_some_and(|session| {
                session
                    .poll(&ctx, &actor)
                    .is_some_and(|message| message == "Text session started")
            });
            if started {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0]
            .text_session
            .as_ref()
            .is_some_and(|session| !session.is_closed()));
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));

        let error = app.save_tab_blocking(0).expect_err("close save must fail");
        assert!(error.contains("Text format change failed"), "error={error}");
        assert_eq!(std::fs::read(&source).expect("read source"), original_bytes);
        assert!(app.tabs[0].inspector.pending_format.is_some());

        app.perform_action(Action::Save, &ctx);
        assert!(
            app.status.contains("Text format change failed"),
            "status={}",
            app.status
        );
        assert!(app.tabs[0].pending_save.is_none());

        app.save_as_to(destination.clone());
        assert!(
            app.status.contains("Text format change failed"),
            "status={}",
            app.status
        );
        assert!(!destination.exists());

        app.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Read), &ctx);
        assert!(
            app.status.contains("Text format change failed"),
            "status={}",
            app.status
        );
        assert_eq!(app.tabs[0].work_mode, WorkMode::Edit);
        assert!(app.tabs[0].text_session.is_some());
        assert!(app.tabs[0].inspector.is_open());
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&destination);
    }

    #[test]
    fn close_prompt_includes_unapplied_local_text_change_before_actor_dirty() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0]
            .text_session
            .as_mut()
            .expect("session")
            .apply(crate::edit_session::TextFormatChange::FontSize(24.0))
            .expect("local format change");
        assert!(!futures::executor::block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));
        assert!(app.tabs[0]
            .text_session
            .as_ref()
            .expect("session")
            .has_local_changes());

        app.request_close(false, false, vec![0], &ctx);
        assert!(app.close_prompt.is_some());
        assert_eq!(app.tabs.len(), 1);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn close_prompt_includes_pending_format_before_actor_dirty() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        app.tabs[0].inspector.pending_format =
            Some(crate::edit_session::TextFormatChange::FontSize(24.0));
        assert!(!futures::executor::block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));

        app.request_close(false, false, vec![0], &ctx);
        assert!(app.close_prompt.is_some());
        assert_eq!(app.tabs.len(), 1);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn close_tab_commit_failure_keeps_tab_and_reports_error() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0].work_mode = WorkMode::Edit;
        app.tabs[0]
            .inspector
            .open(crate::inspector::InspectorPanel::Text);
        start_text_session(&mut app, &ctx);
        let mut model = futures::executor::block_on(actor.extract_text(arc_pdf_model::PageId(0)))
            .expect("extract reply")
            .expect("text model");
        model.objects[0].char_end = model.characters.len() + 1;
        app.tabs[0]
            .text_session
            .as_mut()
            .expect("session")
            .replace_current_for_test(model);
        assert!(!futures::executor::block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));

        let error = app
            .close_tab(0)
            .expect_err("commit failure must not remove the tab");
        assert!(error.contains("Text commit failed"), "error={error}");
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].text_session.is_some());
        assert!(app.tabs[0]
            .text_session
            .as_ref()
            .expect("session")
            .has_local_changes());

        app.close_active_tab(&ctx);
        assert!(
            app.close_prompt.is_some(),
            "dirty tab must prompt before closing"
        );
        assert_eq!(app.tabs.len(), 1);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn request_close_removes_clean_tab_without_prompt() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.request_close(false, false, vec![0], &ctx);
        assert!(app.close_prompt.is_none());
        assert!(app.tabs.is_empty());
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    fn p2_markup_request(page: u32) -> crate::pending_edit::EditRequest {
        use arc_pdf_model::MarkupSubtype;
        p2_markup_request_with(page, MarkupSubtype::Highlight)
    }

    fn p2_markup_request_with(
        page: u32,
        subtype: arc_pdf_model::MarkupSubtype,
    ) -> crate::pending_edit::EditRequest {
        use arc_pdf_model::{MarkupStyle, PageId, Rect};
        crate::pending_edit::EditRequest::Markup(arc_pdf_worker::MarkupEdit {
            page: PageId(page),
            style: MarkupStyle {
                subtype,
                color: (0.98, 0.82, 0.25),
            },
            quads: vec![Rect::new(36.55, 35.16, 15.52, 6.97)],
        })
    }

    #[test]
    fn edit_then_immediate_save_flushes_pending_edit_before_writing() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            assert!(reader.pending_edits.has_unsent());
        }
        app.perform_action(Action::Save, &ctx);
        assert!(!app.tabs[0]
            .reader
            .as_ref()
            .expect("reader")
            .pending_edits
            .has_unsent());
        let status = wait_status(&mut app, &ctx, |status| status.contains("Saved document"));
        assert!(!status.contains("not applied"), "status={status}");
        assert!(!app.tabs[0].dirty);
        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&source))
            .expect("open reply")
            .expect("document info");
        let annotations = futures::executor::block_on(reopened.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(annotations.len(), 1);
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn edit_then_immediate_undo_waits_for_pending_edit_result() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            assert!(reader.pending_edits.has_unsent());
        }
        app.perform_action(Action::Undo, &ctx);
        wait_status(&mut app, &ctx, |status| status == "Undo/Redo applied");
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert!(annotations.is_empty());
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(!snapshot.can_undo);
        assert!(app.tabs[0].dirty);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn edit_then_immediate_close_settles_edit_and_prompts_then_saves() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.tabs[0]
            .reader
            .as_mut()
            .expect("reader")
            .enqueue_edit(p2_markup_request(0));
        app.request_close(false, false, vec![0], &ctx);
        let prompt = app.close_prompt.clone().expect("unsaved edit must prompt");
        assert_eq!(prompt.tabs, vec![0]);
        assert!(app.tabs[0].dirty);
        let warning = app.save_tab_blocking(0).expect("save succeeds");
        assert!(warning.is_none(), "warning={warning:?}");
        assert!(!app.tabs[0].dirty);
        app.finish_close(false, &[0], false, &ctx)
            .expect("close after save");
        assert!(app.tabs.is_empty());
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn failed_edit_is_reported_on_save_and_blocks_close_until_handled() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(999));
            assert!(reader.pending_edits.has_unsent());
        }
        app.perform_action(Action::Save, &ctx);
        let status = wait_status(&mut app, &ctx, |status| {
            status.contains("Saved document") && status.contains("not applied")
        });
        assert!(status.contains("Markup"), "status={status}");
        assert!(app.tabs[0]
            .reader
            .as_ref()
            .expect("reader")
            .pending_edits
            .has_failures());
        assert!(!app.tabs[0].dirty);

        app.request_close(false, false, vec![0], &ctx);
        let prompt = app.close_prompt.clone().expect("failed edit must prompt");
        assert_eq!(prompt.tabs, vec![0]);
        app.close_prompt = None;
        app.discard_tab_text_changes(0);
        app.finish_close(false, &[0], false, &ctx)
            .expect("close after discarding failed edit");
        assert!(app.tabs.is_empty());
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn edit_then_tab_switch_delivers_reply_to_original_tab() {
        let source = temp_pdf();
        let other = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        app.open_document(other.clone());
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            if app.tabs.get(1).is_some_and(|tab| tab.reader.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[1].reader.is_some());
        app.active_tab = Some(1);
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            reader.pending_edits.flush(&actor);
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            if app.tabs[0].dirty {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].dirty);
        assert!(!app.tabs[1].dirty);
        assert_eq!(app.active_tab, Some(1));
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(annotations.len(), 1);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn edit_then_undo_then_edit_then_immediate_save_keeps_order() {
        use arc_pdf_model::MarkupSubtype;
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request_with(0, MarkupSubtype::Highlight));
            reader.pending_edits.flush(&actor);
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let idle = app.tabs[0]
                .reader
                .as_ref()
                .is_some_and(|reader| reader.pending_edits.is_idle());
            if idle && app.tabs[0].dirty {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].dirty);

        app.perform_action(Action::Undo, &ctx);
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request_with(0, MarkupSubtype::Strikeout));
            reader.pending_edits.flush(&actor);
        }
        app.perform_action(Action::Save, &ctx);
        let status = wait_status(&mut app, &ctx, |status| status.contains("Saved document"));
        assert!(!status.contains("not applied"), "status={status}");
        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&source))
            .expect("open reply")
            .expect("document info");
        let annotations = futures::executor::block_on(reopened.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(annotations.len(), 1);
        assert_eq!(
            annotations[0].subtype,
            arc_pdfium::AnnotationSubtype::Strikeout,
            "undo must run before the later edit, and the later edit must be saved"
        );
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn edit_then_undo_then_immediate_save_writes_undone_state() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            reader.pending_edits.flush(&actor);
        }
        app.perform_action(Action::Undo, &ctx);
        app.perform_action(Action::Save, &ctx);
        let status = wait_status(&mut app, &ctx, |status| status.contains("Saved document"));
        assert!(!status.contains("not applied"), "status={status}");
        assert!(!app.tabs[0].dirty);
        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&source))
            .expect("open reply")
            .expect("document info");
        let annotations = futures::executor::block_on(reopened.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert!(
            annotations.is_empty(),
            "save must wait for the pending undo to reach the actor first"
        );
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn edit_then_undo_then_redo_then_immediate_save_writes_redone_state() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            reader.pending_edits.flush(&actor);
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let idle = app.tabs[0]
                .reader
                .as_ref()
                .is_some_and(|reader| reader.pending_edits.is_idle());
            if idle && app.tabs[0].dirty {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].dirty);
        app.perform_action(Action::Undo, &ctx);
        wait_status(&mut app, &ctx, |status| status == "Undo/Redo applied");
        app.perform_action(Action::Redo, &ctx);
        app.perform_action(Action::Save, &ctx);
        let status = wait_status(&mut app, &ctx, |status| status.contains("Saved document"));
        assert!(!status.contains("not applied"), "status={status}");
        assert!(!app.tabs[0].dirty);
        let reopened = PdfiumActor::spawn_thread();
        futures::executor::block_on(reopened.open(&source))
            .expect("open reply")
            .expect("document info");
        let annotations = futures::executor::block_on(reopened.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(
            annotations.len(),
            1,
            "save must wait for the pending redo to reach the actor first"
        );
        drop(app);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn history_request_does_not_wait_for_later_edits_and_keeps_order() {
        use arc_pdf_model::MarkupSubtype;
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request_with(0, MarkupSubtype::Highlight));
            reader.pending_edits.flush(&actor);
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let idle = app.tabs[0]
                .reader
                .as_ref()
                .is_some_and(|reader| reader.pending_edits.is_idle());
            if idle && app.tabs[0].dirty {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].dirty);

        app.perform_action(Action::Undo, &ctx);
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request_with(0, MarkupSubtype::Strikeout));
            reader.pending_edits.flush(&actor);
            assert!(
                reader.pending_edits.has_unsent(),
                "later edit must wait behind the pending history barrier"
            );
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let settled = app.tabs[0].reader.as_ref().is_some_and(|reader| {
                reader.pending_edits.is_idle()
            }) && app.tabs[0].pending_history.is_none()
                && app.tabs[0].pending_history_request.is_none();
            if settled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(annotations.len(), 1);
        assert_eq!(
            annotations[0].subtype,
            arc_pdfium::AnnotationSubtype::Strikeout,
            "undo must remove the earlier edit and leave the later edit"
        );
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn history_request_ignores_later_edit_failure() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            reader.pending_edits.flush(&actor);
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let idle = app.tabs[0]
                .reader
                .as_ref()
                .is_some_and(|reader| reader.pending_edits.is_idle());
            if idle && app.tabs[0].dirty {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].dirty);

        app.perform_action(Action::Undo, &ctx);
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(999));
            reader.pending_edits.flush(&actor);
            assert!(
                reader.pending_edits.has_unsent(),
                "later failing edit must wait behind the pending history barrier"
            );
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let settled = app.tabs[0].reader.as_ref().is_some_and(|reader| {
                reader.pending_edits.is_idle() && reader.pending_edits.has_failures()
            }) && app.tabs[0].pending_history.is_none()
                && app.tabs[0].pending_history_request.is_none();
            if settled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            app.tabs[0]
                .reader
                .as_ref()
                .expect("reader")
                .pending_edits
                .has_failures()
        );
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert!(
            annotations.is_empty(),
            "later edit failure must not cancel the history request"
        );
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(!snapshot.can_undo);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn close_tab_menu_and_shortcut_prompt_for_unsaved_edits() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
        }
        app.perform_action(Action::CloseTab, &ctx);
        assert!(
            app.close_prompt.is_some(),
            "shortcut close must prompt for unsaved edits"
        );
        assert_eq!(app.tabs.len(), 1);
        app.close_prompt = None;

        app.handle_menu_action(crate::native_menu::MenuAction::CloseTab, &ctx);
        assert!(
            app.close_prompt.is_some(),
            "menu close must prompt for unsaved edits"
        );
        assert_eq!(app.tabs.len(), 1);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn failed_pending_edit_cancels_undo_and_redo() {
        let source = temp_pdf();
        let (mut app, actor) = test_app_with_path(&source);
        let ctx = egui::Context::default();
        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(0));
            reader.pending_edits.flush(&actor);
        }
        for _ in 0..2000 {
            app.poll_tabs(&ctx);
            let idle = app.tabs[0]
                .reader
                .as_ref()
                .is_some_and(|reader| reader.pending_edits.is_idle());
            if idle && app.tabs[0].dirty {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.tabs[0].dirty);
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(annotations.len(), 1);

        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(999));
            reader.pending_edits.flush(&actor);
        }
        app.perform_action(Action::Undo, &ctx);
        let status = wait_status(&mut app, &ctx, |status| status.contains("Undo cancelled"));
        assert!(status.contains("Markup"), "status={status}");
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert_eq!(
            annotations.len(),
            1,
            "failed pending edit must not undo the previous valid edit"
        );
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_undo);

        app.perform_action(Action::Undo, &ctx);
        wait_status(&mut app, &ctx, |status| status == "Undo/Redo applied");
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert!(annotations.is_empty());
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_redo);

        {
            let reader = app.tabs[0].reader.as_mut().expect("reader");
            reader.enqueue_edit(p2_markup_request(999));
            reader.pending_edits.flush(&actor);
        }
        app.perform_action(Action::Redo, &ctx);
        let status = wait_status(&mut app, &ctx, |status| status.contains("Redo cancelled"));
        assert!(status.contains("Markup"), "status={status}");
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations reply")
            .expect("annotations");
        assert!(
            annotations.is_empty(),
            "failed pending edit must not redo the previous valid edit"
        );
        let snapshot = futures::executor::block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_redo);
        drop(app);
        drop(actor);
        let _ = std::fs::remove_file(&source);
    }

    #[test]
    fn plain_scroll_is_untouched() {
        let events = frame(vec![wheel(Modifiers::NONE)]);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn command_trackpad_scroll_never_zooms() {
        for (phase, source) in [
            (TouchPhase::Start, MouseWheelSource::Trackpad),
            (TouchPhase::Move, MouseWheelSource::Trackpad),
            (TouchPhase::Start, MouseWheelSource::Momentum),
        ] {
            let events = frame(vec![
                Event::ModifiersChanged(Modifiers::COMMAND),
                wheel_with(phase, source, Modifiers::COMMAND),
            ]);
            assert_eq!(events.len(), 2, "{phase:?} {source:?}");
            assert!(
                matches!(events[1], Event::MouseWheel { modifiers, .. } if !modifiers.command && !modifiers.ctrl && !modifiers.mac_cmd),
                "{phase:?} {source:?}: {events:?}"
            );
        }
    }

    #[test]
    fn command_physical_mouse_wheel_zooms() {
        let events = frame(vec![
            Event::ModifiersChanged(Modifiers::COMMAND),
            wheel_with(
                TouchPhase::Move,
                MouseWheelSource::Wheel,
                Modifiers::COMMAND,
            ),
        ]);
        assert_eq!(events.len(), 2);
        assert!(matches!(events[1], Event::MouseWheel { modifiers, .. } if modifiers.command));
    }
}

pub fn initial_pdf_paths() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|path| is_pdf_argument(path))
        .filter_map(canonical_pdf_path)
        .collect()
}
