//! Settings window, mirroring ArcPDF-macOS `SettingsWindowController` and
//! `SettingsSplitViewController`: a two-pane window (sidebar + detail) with
//! General and AI Provider sections.

use gpui::prelude::*;
use gpui::AppContext;
use gpui::*;

use crate::chrome::{chrome_window_options, observe_frame, ChromeOptions};
use crate::i18n::tr;
use crate::settings::{self, DefaultPageZoom};
use crate::window_state::WindowFrameKey;

const SETTINGS_MIN_SIZE: Size<Pixels> = size(px(700.), px(480.));
const SETTINGS_DEFAULT_SIZE: Size<Pixels> = size(px(1000.), px(660.));
const SIDEBAR_WIDTH: Pixels = px(220.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    AiProvider,
}

impl Section {
    fn title(self) -> String {
        match self {
            Self::General => tr("settings.section.general").into_owned(),
            Self::AiProvider => "AI Provider".to_string(),
        }
    }
}

pub struct SettingsWindow {
    section: Section,
    zoom: DefaultPageZoom,
    observed: bool,
    /// Native glass behind the sidebar, matching the Library window.
    chrome: crate::chrome::WindowChrome,
}

impl SettingsWindow {
    pub fn open(cx: &mut App) {
        let options = chrome_window_options(
            ChromeOptions {
                frame: Some(WindowFrameKey::Settings),
                title: tr("Preferences…").into_owned().into(),
                default_size: SETTINGS_DEFAULT_SIZE,
                frame_min: SETTINGS_MIN_SIZE,
                window_min_size: Some(SETTINGS_MIN_SIZE),
                linux_app_id: None,
            },
            cx,
        );
        cx.open_window(options, |_window, cx| {
            cx.new(|_| Self {
                section: Section::General,
                zoom: settings::default_page_zoom(),
                observed: false,
                chrome: Default::default(),
            })
        })
        .ok();
    }

    fn set_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: DefaultPageZoom, cx: &mut Context<Self>) {
        self.zoom = zoom;
        settings::set_default_page_zoom(zoom);
        cx.notify();
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.observed {
            self.observed = true;
            observe_frame(WindowFrameKey::Settings, window, cx);
        }
        let dark = crate::chrome::is_dark(window.appearance());
        self.chrome.glass.sync(
            f32::from(SIDEBAR_WIDTH),
            0.,
            window,
            crate::chrome::is_dark(window.appearance()),
        );
        let palette = crate::chrome::ChromePalette::new(dark);
        let pane_bg = palette.pane_bg;
        let content_bg = palette.content_bg;
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let muted = if dark { rgb(0x98989D) } else { rgb(0x6E6E73) };
        let border = palette.border;
        let hover_bg = if dark { rgb(0x2C2C2E) } else { rgb(0xE5E5EA) };

        let sidebar = div()
            .id("settings-sidebar")
            .group("settings-sidebar")
            .relative()
            .w(SIDEBAR_WIDTH)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(12.))
            .pt(px(40.))
            .bg(pane_bg)
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .right(px(-7.))
                    .w(px(15.))
                    .group("settings-split")
                    .child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .bottom(px(0.))
                            .left(px(6.))
                            .w(px(2.))
                            .rounded(px(1.))
                            .group_hover("settings-split", move |line| line.bg(palette.accent)),
                    ),
            )
            .child(self.sidebar_row(Section::General, dark, cx))
            .child(self.sidebar_row(Section::AiProvider, dark, cx));

        let detail = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(content_bg)
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(20.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(self.section.title()),
            )
            .child(
                div().flex_1().child(match self.section {
                    Section::General => self
                        .render_general(dark, fg, muted, border, hover_bg, cx)
                        .into_any_element(),
                    Section::AiProvider => self
                        .render_ai_provider(dark, fg, muted, border, cx)
                        .into_any_element(),
                }),
            );

        div()
            .id("settings-workspace")
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(palette.workspace_bg)
            .text_color(fg)
            .child(sidebar)
            .child(detail)
    }
}

impl SettingsWindow {
    fn sidebar_row(
        &self,
        section: Section,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.section == section;
        let hover_bg = if dark { rgb(0x2C2C2E) } else { rgb(0xE5E5EA) };
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let palette = crate::chrome::ChromePalette::new(dark);
        let accent = palette.accent;
        let selected_bg: Hsla = if dark {
            hsla(0.60, 0.95, 0.55, 0.15)
        } else {
            hsla(0.60, 0.95, 0.50, 0.15)
        };
        let id = match section {
            Section::General => "settings-nav-general",
            Section::AiProvider => "settings-nav-ai",
        };
        div()
            .id(id)
            .h(px(32.))
            .flex()
            .items_center()
            .px(px(10.))
            .gap(px(8.))
            .rounded(px(6.))
            .text_color(fg)
            .when(selected, |d| {
                d.bg(selected_bg).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_section(section, cx);
            }))
            .child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(if selected {
                accent
            } else {
                hsla(0., 0., 0., 0.)
            }))
            .child(section.title())
    }

    fn render_general(
        &self,
        _dark: bool,
        fg: Rgba,
        muted: Rgba,
        border: Rgba,
        hover_bg: Rgba,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let default_app_label = tr("settings.general.defaultPdfApp").into_owned();
        let zoom_label = tr("settings.general.defaultPageZoom").into_owned();
        let fit_width = tr("Fit Width").into_owned();
        let fit_page = tr("Fit Page").into_owned();

        div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(10.))
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(fg)
                            .child(default_app_label),
                    )
                    .child(
                        div()
                            .id("settings-default-app")
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(border)
                            .text_size(px(12.))
                            .text_color(fg)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|_, _, _, _| {
                                #[cfg(target_os = "macos")]
                                crate::platform::native_set_default_pdf_app();
                            }))
                            .child(tr("settings.general.setAsDefault").into_owned()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(10.))
                    .border_b_1()
                    .border_color(border)
                    .child(div().text_size(px(13.)).text_color(fg).child(zoom_label))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.zoom_option(
                                DefaultPageZoom::FitWidth,
                                fit_width,
                                fg,
                                border,
                                hover_bg,
                                cx,
                            ))
                            .child(self.zoom_option(
                                DefaultPageZoom::FitPage,
                                fit_page,
                                fg,
                                border,
                                hover_bg,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(tr("settings.general.defaultZoomHint").into_owned()),
            )
    }

    fn zoom_option(
        &self,
        zoom: DefaultPageZoom,
        label: String,
        fg: Rgba,
        border: Rgba,
        _hover_bg: Rgba,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.zoom == zoom;
        let id: &'static str = match zoom {
            DefaultPageZoom::FitWidth => "settings-zoom-fit-width",
            DefaultPageZoom::FitPage => "settings-zoom-fit-page",
        };
        div()
            .id(id)
            .px(px(12.))
            .py(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .bg(if selected {
                rgb(0x0A84FF)
            } else {
                rgb(0x00000000)
            })
            .text_color(if selected { rgb(0xFFFFFF) } else { fg })
            .text_size(px(12.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_zoom(zoom, cx);
            }))
            .child(label)
    }

    fn render_ai_provider(
        &self,
        _dark: bool,
        fg: Rgba,
        muted: Rgba,
        border: Rgba,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = crate::settings::ai_settings();
        let provider_ids = [
            ("openai", "OpenAI"),
            ("anthropic", "Anthropic (Claude)"),
            ("google", "Google (Gemini)"),
            ("deepseek", "DeepSeek"),
            ("glm", "GLM"),
            ("grok", "Grok"),
        ];
        let mut col = div().p(px(24.)).flex().flex_col().gap(px(4.));
        col = col.child(
            div()
                .text_size(px(13.))
                .text_color(muted)
                .mb(px(8.))
                .child("API keys are stored in plaintext in settings.json. Configure a key to enable a provider."),
        );
        for (id, name) in provider_ids {
            let configured = settings.api_keys.get(id).is_some_and(|k| !k.is_empty());
            let model = settings.models.get(id).cloned().unwrap_or_else(|| {
                arc_pdf_ai::models::default_models(match id {
                    "anthropic" => arc_pdf_ai::models::AIProviderType::Anthropic,
                    "google" => arc_pdf_ai::models::AIProviderType::Google,
                    "deepseek" => arc_pdf_ai::models::AIProviderType::Deepseek,
                    "glm" => arc_pdf_ai::models::AIProviderType::Glm,
                    "grok" => arc_pdf_ai::models::AIProviderType::Grok,
                    _ => arc_pdf_ai::models::AIProviderType::Openai,
                })[0]
                    .clone()
            });
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .py(px(8.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(13.))
                            .text_color(fg)
                            .child(name)
                            .child(if configured {
                                "Configured"
                            } else {
                                "Not configured"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child(SharedString::from(format!("Model: {model}"))),
                    ),
            );
        }
        col
    }
}
