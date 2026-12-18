//! Text-format inspector for Edit mode.
//!
//! Mirrors macOS `TextFormatPanelController`: the state, icon table and all
//! 15 control builders live here, so `pdf_window.rs` only mounts the panel.

use super::*;

/// Desktop 1–15 SVGs, renamed to semantic names but kept in the exact visual
/// order of macOS `TextFormatPanelController` (align×4, B/I/Sup/Sub,
/// line/paragraph/character spacing, then the four z-order buttons).
const TF_ICON_SVGS: [&[u8]; 15] = [
    include_bytes!("../../../../assets/svg/tf_align_left.svg"), // 1
    include_bytes!("../../../../assets/svg/tf_align_center.svg"), // 2
    include_bytes!("../../../../assets/svg/tf_align_right.svg"), // 3
    include_bytes!("../../../../assets/svg/tf_align_justify.svg"), // 4
    include_bytes!("../../../../assets/svg/tf_bold.svg"),       // 5
    include_bytes!("../../../../assets/svg/tf_italic.svg"),     // 6
    include_bytes!("../../../../assets/svg/tf_superscript.svg"), // 7
    include_bytes!("../../../../assets/svg/tf_subscript.svg"),  // 8
    include_bytes!("../../../../assets/svg/tf_line_spacing.svg"), // 9
    include_bytes!("../../../../assets/svg/tf_paragraph_after.svg"), // 10
    include_bytes!("../../../../assets/svg/tf_character_spacing.svg"), // 11
    include_bytes!("../../../../assets/svg/tf_bring_to_front.svg"), // 12
    include_bytes!("../../../../assets/svg/tf_bring_forward.svg"), // 13
    include_bytes!("../../../../assets/svg/tf_send_backward.svg"), // 14
    include_bytes!("../../../../assets/svg/tf_send_to_back.svg"), // 15
];

/// macOS `Constants.hoverBackgroundColor`: lightGray at 20% alpha.
const TF_HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

/// Live formatting state for the right-side text format inspector.
/// Mirrors the fields of macOS `TextFormatPanelController` that are not
/// already stored in `TextModel` (font name/size/spacing live there).
#[derive(Clone, Debug)]
pub(super) struct TextFormatState {
    alignment: TextAlignment,
    bold: bool,
    italic: bool,
    superscript: bool,
    subscript: bool,
    line_spacing: f32,
    paragraph_after: f32,
    character_spacing: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextAlignment {
    Left,
    Center,
    Right,
    Justify,
}

/// Actions behind the 12 icon buttons of the text-format panel.
#[derive(Clone, Copy)]
pub(super) enum TfAction {
    Align(TextAlignment),
    Bold,
    Italic,
    Superscript,
    Subscript,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
}

/// One click of a `StepperInputView`, mirroring the macOS min/max/increment.
#[derive(Clone, Copy)]
pub(super) enum TfStep {
    FontSize(f32),
    LineSpacing(f32),
    ParagraphAfter(f32),
    CharacterSpacing(f32),
}

impl Default for TextFormatState {
    fn default() -> Self {
        Self {
            alignment: TextAlignment::Left,
            bold: false,
            italic: false,
            superscript: false,
            subscript: false,
            line_spacing: 1.0,
            paragraph_after: 0.0,
            character_spacing: 0.0,
        }
    }
}

impl PdfWindow {
    /// Right-inspector content in Edit mode, mirroring macOS
    /// `TextFormatPanelController` (7 control groups, 16pt content inset).
    /// Desktop 1–15 icon, tinted the way `createIconButton` tints its NSImage.
    pub(super) fn tf_icon(index: usize, color: Hsla, size: Pixels) -> Svg {
        svg()
            .data(TF_ICON_SVGS[index - 1])
            .size(size)
            .text_color(color)
    }

    /// Apply one `StepperInputView` increment with the Swift min/max values.
    pub(super) fn tf_apply_step(&mut self, step: TfStep, cx: &mut Context<Self>) {
        match step {
            TfStep::FontSize(delta) => {
                let size = (self.text_size_of_caret() + delta).clamp(6.0, 200.0);
                self.set_text_font_size(size, cx);
            }
            TfStep::LineSpacing(delta) => {
                self.text_format.line_spacing =
                    (self.text_format.line_spacing + delta).clamp(0.5, 10.0);
            }
            TfStep::ParagraphAfter(delta) => {
                self.text_format.paragraph_after =
                    (self.text_format.paragraph_after + delta).clamp(0.0, 200.0);
            }
            TfStep::CharacterSpacing(delta) => {
                self.text_format.character_spacing =
                    (self.text_format.character_spacing + delta).clamp(-100.0, 200.0);
            }
        }
        cx.notify();
    }

    /// 56×28 `StatefulIconButton`, matching the Swift equal-spacer icon rows.
    pub(super) fn tf_icon_button(
        id: &'static str,
        icon: usize,
        active: bool,
        action: TfAction,
        fg: Hsla,
        accent: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(id))
            .w(px(56.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(if active { accent } else { surface })
            .border_1()
            .border_color(border)
            .cursor_pointer()
            // StatefulIconButton paints a 20% light-gray rounded wash on hover
            // (and when selected); keep the accent visible for active toggles.
            .hover(move |style| style.bg(if active { accent } else { TF_HOVER_BG }))
            .on_click(cx.listener(move |this, _, _, cx| {
                match action {
                    TfAction::Align(alignment) => this.text_format.alignment = alignment,
                    TfAction::Bold => this.text_format.bold = !this.text_format.bold,
                    TfAction::Italic => this.text_format.italic = !this.text_format.italic,
                    TfAction::Superscript => {
                        this.text_format.superscript = !this.text_format.superscript;
                        if this.text_format.superscript {
                            this.text_format.subscript = false;
                        }
                    }
                    TfAction::Subscript => {
                        this.text_format.subscript = !this.text_format.subscript;
                        if this.text_format.subscript {
                            this.text_format.superscript = false;
                        }
                    }
                    // Z-order has no PDF-engine command yet; the macOS panel
                    // exposes the four controls, so keep them present.
                    TfAction::BringToFront
                    | TfAction::BringForward
                    | TfAction::SendBackward
                    | TfAction::SendToBack => {}
                }
                cx.notify();
            }))
            .child(Self::tf_icon(
                icon,
                if active { hsla(0., 0., 1., 1.) } else { fg },
                px(20.),
            ))
            .into_any_element()
    }

    /// `StepperInputView`: 80×28/30 field with a paired up/down stepper.
    pub(super) fn tf_stepper(
        id: &'static str,
        value: String,
        height: Pixels,
        up: TfStep,
        down: TfStep,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let up_id: SharedString = format!("{id}-up").into();
        let down_id: SharedString = format!("{id}-down").into();
        div()
            .w(px(80.))
            .h(height)
            .flex()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .child(
                div()
                    .flex_1()
                    .pl(px(8.))
                    .text_size(px(13.))
                    .text_color(fg)
                    .child(SharedString::from(value)),
            )
            .child(
                div()
                    .w(px(16.))
                    .h_full()
                    .mr(px(4.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(up_id)
                            .h(px(10.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .text_color(fg)
                            .rounded(px(2.))
                            .cursor_pointer()
                            .hover(|style| style.bg(TF_HOVER_BG))
                            .on_click(cx.listener(move |this, _, _, cx| this.tf_apply_step(up, cx)))
                            .child("▲"),
                    )
                    .child(
                        div()
                            .id(down_id)
                            .h(px(10.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .text_color(fg)
                            .rounded(px(2.))
                            .cursor_pointer()
                            .hover(|style| style.bg(TF_HOVER_BG))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.tf_apply_step(down, cx)),
                            )
                            .child("▼"),
                    ),
            )
            .into_any_element()
    }

    /// One 32pt spacing row: 16pt icon, 6pt gap, 13pt label, 80×28 stepper.
    pub(super) fn tf_spacing_row(
        &self,
        id: &'static str,
        icon: usize,
        label: &'static str,
        value: String,
        up: TfStep,
        down: TfStep,
        fg: Hsla,
        muted: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .child(Self::tf_icon(icon, muted, px(16.)))
            .gap(px(6.))
            .child(div().text_size(px(13.)).text_color(fg).child(label))
            .child(div().flex_1().child(Self::tf_stepper(
                id,
                value,
                px(28.),
                up,
                down,
                fg,
                surface,
                border,
                cx,
            )))
            .into_any_element()
    }

    /// Strict transcription of macOS `TextFormatPanelController.setupLayout`:
    /// 16pt outer inset, 12pt between ordinary sections, 16pt around dividers,
    /// and the same control sizes / icon order.
    pub(super) fn render_text_format_panel(
        &self,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6B7380).into()
        };
        let border: Hsla = if dark {
            rgb(0x434343).into()
        } else {
            rgb(0xC9CDD4).into()
        };
        let accent: Hsla = if dark {
            rgb(0x0A84FF).into()
        } else {
            rgb(0x007AFF).into()
        };
        let surface: Hsla = if dark {
            rgb(0x2E2E2E).into()
        } else {
            rgb(0xFFFFFF).into()
        };
        let separator: Hsla = if dark {
            rgb(0x3B3B3D).into()
        } else {
            rgb(0xD6D6D8).into()
        };

        // TextFormatPanelController.updatePanelState(): font comes from the
        // character at the caret, falling back to a placeholder.
        let (font_name, font_size) = self
            .text_session
            .as_ref()
            .and_then(|session| {
                let character = session.current().characters.get(self.text_caret)?;
                Some((character.font_name.clone(), character.font_size))
            })
            .unwrap_or_else(|| ("—".into(), 12.0));
        let fmt = self.text_format.clone();

        let heading = |title: &'static str, height: Pixels| {
            div()
                .h(height)
                .flex()
                .items_center()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(title)
        };
        // 9pt wrapper + global 12pt gap gives the Swift 16pt around a divider.
        let divider = || {
            div()
                .h(px(9.))
                .w_full()
                .flex()
                .items_center()
                .child(div().h(px(1.)).w_full().bg(separator))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(16.))
            .pt(px(16.))
            .pb(px(36.))
            .gap(px(12.))
            // Section 2: Format heading (20pt, 12pt medium, hardcoded gray).
            .child(heading("Format", px(20.)))
            // Section 3: font dropdown + 80×30 stepper, 8pt gap.
            .child(
                div()
                    .h(px(30.))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("tf-font-select")
                            .flex_1()
                            .h(px(30.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(border)
                            .bg(surface)
                            .text_size(px(13.))
                            .text_color(fg)
                            .hover(|style| style.bg(TF_HOVER_BG))
                            .child(SharedString::from(font_name))
                            .child(svg().data(PDF_CHEVRON_SVG).size(px(12.)).text_color(muted)),
                    )
                    .child(Self::tf_stepper(
                        "tf-font-size",
                        format!("{:.0}", font_size),
                        px(30.),
                        TfStep::FontSize(1.),
                        TfStep::FontSize(-1.),
                        fg,
                        surface,
                        border,
                        cx,
                    )),
            )
            // Section 4: ColorSwatchRowView.defaultFormatPanel (24pt circles).
            .child(
                div()
                    .h(px(40.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(
                        [
                            hsla(0.07, 0., 0., 1.),
                            hsla(0.60, 0., 0., 1.),
                            hsla(0.92, 0.27, 0.27, 1.),
                            hsla(0.20, 0.60, 0.95, 1.),
                            hsla(0.18, 0.75, 0.45, 1.),
                            hsla(0.98, 0.75, 0.15, 1.),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, color)| {
                            div()
                                .id(SharedString::from(format!("tf-color-{i}")))
                                .w(px(24.))
                                .h(px(24.))
                                .rounded_full()
                                .border_1()
                                .border_color(border)
                                .bg(color)
                                .cursor_pointer()
                                .hover(move |style| style.border_color(accent))
                        })
                        .chain(std::iter::once(
                            div()
                                .id("tf-color-custom")
                                .w(px(24.))
                                .h(px(24.))
                                .rounded_full()
                                .border_1()
                                .border_color(border)
                                .bg(hsla(0.55, 0.35, 0.95, 1.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.))
                                .text_color(rgb(0xFFFFFF))
                                .cursor_pointer()
                                .hover(|style| style.border_color(accent))
                                .child("⌄"),
                        )),
                    ),
            )
            // Section 5: alignment icons 1–4, 56×28 with equal spacers.
            .child(
                div()
                    .h(px(32.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children([
                        Self::tf_icon_button(
                            "tf-align-left",
                            1,
                            fmt.alignment == TextAlignment::Left,
                            TfAction::Align(TextAlignment::Left),
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                        Self::tf_icon_button(
                            "tf-align-center",
                            2,
                            fmt.alignment == TextAlignment::Center,
                            TfAction::Align(TextAlignment::Center),
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                        Self::tf_icon_button(
                            "tf-align-right",
                            3,
                            fmt.alignment == TextAlignment::Right,
                            TfAction::Align(TextAlignment::Right),
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                        Self::tf_icon_button(
                            "tf-align-justify",
                            4,
                            fmt.alignment == TextAlignment::Justify,
                            TfAction::Align(TextAlignment::Justify),
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                    ]),
            )
            // Section 6: B / I / superscript / subscript, icons 5–8.
            .child(
                div()
                    .h(px(32.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children([
                        Self::tf_icon_button(
                            "tf-bold",
                            5,
                            fmt.bold,
                            TfAction::Bold,
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                        Self::tf_icon_button(
                            "tf-italic",
                            6,
                            fmt.italic,
                            TfAction::Italic,
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                        Self::tf_icon_button(
                            "tf-superscript",
                            7,
                            fmt.superscript,
                            TfAction::Superscript,
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                        Self::tf_icon_button(
                            "tf-subscript",
                            8,
                            fmt.subscript,
                            TfAction::Subscript,
                            fg,
                            accent,
                            surface,
                            border,
                            cx,
                        ),
                    ]),
            )
            .child(divider())
            // Sections 7–9: spacing rows, icons 9–11.
            .child(self.tf_spacing_row(
                "tf-line-spacing",
                9,
                "Line Spacing",
                format!("{:.1}", fmt.line_spacing),
                TfStep::LineSpacing(0.1),
                TfStep::LineSpacing(-0.1),
                fg,
                muted,
                surface,
                border,
                cx,
            ))
            .child(self.tf_spacing_row(
                "tf-paragraph-spacing",
                10,
                "Paragraph After Spacing",
                format!("{:.0}", fmt.paragraph_after),
                TfStep::ParagraphAfter(1.),
                TfStep::ParagraphAfter(-1.),
                fg,
                muted,
                surface,
                border,
                cx,
            ))
            .child(self.tf_spacing_row(
                "tf-character-spacing",
                11,
                "Character Spacing",
                format!("{:.1}", fmt.character_spacing),
                TfStep::CharacterSpacing(0.1),
                TfStep::CharacterSpacing(-0.1),
                fg,
                muted,
                surface,
                border,
                cx,
            ))
            .child(divider())
            // Arrange Objects: 17pt heading, 10pt gap, icons 12–15.
            .child(
                div()
                    .w_full()
                    .child(heading("Arrange Objects", px(17.)))
                    .child(
                        div()
                            .mt(px(10.))
                            .h(px(28.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .children([
                                Self::tf_icon_button(
                                    "tf-bring-front",
                                    12,
                                    false,
                                    TfAction::BringToFront,
                                    fg,
                                    accent,
                                    surface,
                                    border,
                                    cx,
                                ),
                                Self::tf_icon_button(
                                    "tf-bring-forward",
                                    13,
                                    false,
                                    TfAction::BringForward,
                                    fg,
                                    accent,
                                    surface,
                                    border,
                                    cx,
                                ),
                                Self::tf_icon_button(
                                    "tf-send-backward",
                                    14,
                                    false,
                                    TfAction::SendBackward,
                                    fg,
                                    accent,
                                    surface,
                                    border,
                                    cx,
                                ),
                                Self::tf_icon_button(
                                    "tf-send-back",
                                    15,
                                    false,
                                    TfAction::SendToBack,
                                    fg,
                                    accent,
                                    surface,
                                    border,
                                    cx,
                                ),
                            ]),
                    ),
            )
            .into_any_element()
    }
}
