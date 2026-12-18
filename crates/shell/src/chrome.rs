//! Shared window chrome for the app's windows: frame persistence, window
//! options, palette, glass panes and split-pane mechanics.
//!
//! "Window chrome" is the standard UI term for a window's non-content area
//! (titlebar, toolbar, borders) — unrelated to the Chrome browser.

use gpui::prelude::*;
use gpui::*;

use crate::window_state::WindowFrameKey;

/// Whether an appearance counts as dark, including `VibrantDark`.
pub fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Colours shared by the chrome of every window. `pane_bg` and `workspace_bg`
/// go transparent where native glass is present so the material shows through.
#[derive(Clone, Copy)]
pub struct ChromePalette {
    pub fg: Hsla,
    pub muted: Hsla,
    pub border: Rgba,
    pub accent: Hsla,
    pub content_bg: Rgba,
    pub pane_bg: Hsla,
    pub workspace_bg: Hsla,
}

impl ChromePalette {
    pub fn new(dark: bool) -> Self {
        let glass = crate::platform::NativeSidebarGlass::supported();
        Self {
            fg: if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) }.into(),
            muted: if dark { rgb(0x98989D) } else { rgb(0x6E6E73) }.into(),
            border: if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) },
            accent: if dark { rgb(0x0A84FF) } else { rgb(0x007AFF) }.into(),
            content_bg: if dark { rgb(0x1C1C1C) } else { rgb(0xFFFFFF) },
            pane_bg: if glass {
                hsla(0., 0., 0., 0.)
            } else {
                hsla(0., 0., 0., if dark { 0.22 } else { 0.12 })
            },
            workspace_bg: if glass {
                hsla(0., 0., 0., 0.)
            } else if dark {
                rgb(0x1C1C1E).into()
            } else {
                rgb(0xF7F7F7).into()
            },
        }
    }
}

/// Native glass behind one or both side panes of a window.
#[derive(Default)]
pub struct GlassPanes {
    left: crate::platform::NativeSidebarGlass,
    right: crate::platform::NativeSidebarGlass,
}

impl GlassPanes {
    pub fn right() -> Self {
        Self {
            left: Default::default(),
            right: crate::platform::NativeSidebarGlass::right(),
        }
    }

    /// Call during `render`, before GPUI presents the frame.
    pub fn sync(&self, left_width: f32, right_width: f32, window: &Window, dark: bool) {
        self.left.sync(left_width, window, dark);
        self.right.sync(right_width, window, dark);
    }
}

/// Chrome state owned by a window: glass panes and split panes.
#[derive(Default)]
pub struct WindowChrome {
    pub glass: GlassPanes,
    pub left: Option<SplitPaneState>,
    pub right: Option<SplitPaneState>,
}

/// Which side pane a split belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaneEdge {
    Left,
    Right,
}

impl PaneEdge {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

#[derive(Clone, Copy)]
pub struct SplitSpec {
    pub edge: PaneEdge,
    pub min: Pixels,
    pub max: Pixels,
    pub center_min: Pixels,
}

/// Width / drag state for one split pane. Windows with animated widths keep
/// their animation fields outside and use `width` as the target width.
#[derive(Clone, Copy)]
pub struct SplitPaneState {
    pub width: Pixels,
    pub spec: SplitSpec,
    pub dragging: bool,
}

impl SplitPaneState {
    pub fn new(width: Pixels, spec: SplitSpec) -> Self {
        Self {
            width,
            spec,
            dragging: false,
        }
    }

    /// Pointer x → clamped pane width. `other_width` is 0 for windows that
    /// clamp only against the centre column.
    pub fn width_for_pointer(
        &self,
        pointer: Pixels,
        other_width: Pixels,
        viewport: Pixels,
    ) -> Pixels {
        let width = match self.spec.edge {
            PaneEdge::Left => pointer,
            PaneEdge::Right => viewport - pointer,
        };
        let max = self
            .spec
            .max
            .min(viewport - other_width - self.spec.center_min);
        width.clamp(self.spec.min, max.max(self.spec.min))
    }
}

/// Windows hosting the shared split helpers implement this trait over their
/// own state; GPUI listeners receive `&mut Self` and cannot target a substruct.
pub trait ChromeHost: 'static + Sized {
    fn chrome_split_width(&self, edge: PaneEdge) -> Pixels;
    fn chrome_split_spec(&self, edge: PaneEdge) -> SplitSpec;
    fn chrome_center_min(&self) -> Pixels;
    /// Width subtracted from the viewport when clamping a drag. PDF clamps
    /// only against the centre column, so it overrides this to zero.
    fn chrome_split_other_width(&self, edge: PaneEdge) -> Pixels {
        self.chrome_split_width(edge.other())
    }
    fn chrome_dragging(&self) -> Option<PaneEdge>;
    fn chrome_begin_drag(&mut self, edge: PaneEdge, cx: &mut Context<Self>);
    fn chrome_end_drag(&mut self, cx: &mut Context<Self>);
    /// Apply a clamped width. Host-specific side effects (settings writes,
    /// reader notifications) belong here.
    fn chrome_set_width(&mut self, edge: PaneEdge, width: Pixels, cx: &mut Context<Self>);
}

/// 15pt hit strip with a 2pt accent hairline, shown on hover or while dragging.
pub fn resize_strip<V: ChromeHost>(
    id: &'static str,
    edge: PaneEdge,
    width: Pixels,
    dragging: bool,
    accent: Hsla,
    cx: &mut Context<V>,
) -> AnyElement {
    let hover_group: SharedString = format!("{id}-hover").into();
    let strip = div()
        .id(id)
        .group(hover_group.clone())
        .absolute()
        .top(px(0.))
        .bottom(px(0.))
        .w(px(15.))
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| this.chrome_begin_drag(edge, cx)),
        );
    let strip = match edge {
        PaneEdge::Left => strip.left(width - px(6.)),
        PaneEdge::Right => strip.right(width - px(6.)),
    };
    strip
        .child(
            div()
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .left(px(5.))
                .w(px(2.))
                .rounded(px(1.))
                .when(dragging, |line| line.bg(accent))
                .group_hover(hover_group, move |line| line.bg(accent)),
        )
        .into_any_element()
}

/// Full-window occluding overlay used while a split is dragged.
pub fn resize_overlay<V: ChromeHost>(cx: &mut Context<V>) -> AnyElement {
    deferred(
        div()
            .id("chrome-resize-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some(edge) = this.chrome_dragging() else {
                    this.chrome_end_drag(cx);
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.chrome_end_drag(cx);
                    return;
                }
                let viewport = window.viewport_size().width;
                let other_width = this.chrome_split_other_width(edge);
                let split = SplitPaneState::new(px(0.), this.chrome_split_spec(edge));
                let width = split.width_for_pointer(event.position.x, other_width, viewport);
                this.chrome_set_width(edge, width, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.chrome_end_drag(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.chrome_end_drag(cx);
                }),
            ),
    )
    .with_priority(4)
    .into_any_element()
}

/// Parameters that differ between windows but share the same chrome setup.
pub struct ChromeOptions {
    /// `None` for windows that always open centred (About).
    pub frame: Option<WindowFrameKey>,
    pub title: SharedString,
    pub default_size: Size<Pixels>,
    /// Minimum used when validating a stored frame.
    pub frame_min: Size<Pixels>,
    pub window_min_size: Option<Size<Pixels>>,
    pub linux_app_id: Option<&'static str>,
}

/// Build the standard transparent-titlebar / blurred window options and bind
/// the frame to its persisted position when the window has one.
pub fn chrome_window_options(options: ChromeOptions, cx: &App) -> WindowOptions {
    let bounds = options
        .frame
        .and_then(|key| {
            crate::window_state::bounds_for(key, options.frame_min.width, options.frame_min.height)
        })
        .map(WindowBounds::Windowed)
        .unwrap_or_else(|| WindowBounds::centered(None, options.default_size, cx));
    #[allow(unused_mut)]
    let mut window = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: options.window_min_size,
        // An Opaque background paints the transparent titlebar row black in
        // light mode, so use the blurred material wherever it exists.
        window_background: if cfg!(target_os = "macos") {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        },
        titlebar: Some(TitlebarOptions {
            title: Some(options.title),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(14.))),
        }),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if let Some(app_id) = options.linux_app_id {
        window.icon = crate::platform::window_icon();
        window.app_id = Some(app_id.into());
    }
    window
}

/// Persist a window's frame whenever it moves or resizes.
pub fn observe_frame<V: 'static>(key: WindowFrameKey, window: &mut Window, cx: &mut Context<V>) {
    cx.observe_window_bounds(window, move |_, window, _| {
        crate::window_state::remember(key, window);
    })
    .detach();
}
