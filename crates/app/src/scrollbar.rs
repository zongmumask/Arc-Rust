//! Scroll area (vertical or both axes) with scrollbars matching the old GPUI
//! `crates/shell/src/scrollbar.rs` (shadcn `bg-border` thumb, Radix `type="hover"`).
//!
//! A trackless rounded 7pt thumb, 1pt in from the right edge, 10pt hit zone,
//! minimum 24pt length. Shown while scrolling or while hovering/dragging the
//! thumb, lingering for 600ms, then fading out over 150ms. Tone eases toward
//! 0.5 on hover and 1.0 while held.

use std::time::{Duration, Instant};

use egui::containers::scroll_area::ScrollBarVisibility;
use egui::{AsIdSalt, Color32, Id, IdSalt, Rect, Sense, Ui, Vec2, Vec2b, pos2};

const THUMB_W: f32 = 7.0;
const PAD: f32 = 1.0;
const BAR_W: f32 = 10.0;
const MIN_THUMB: f32 = 24.0;
const HIDE: Duration = Duration::from_millis(600);
const FADE: Duration = Duration::from_millis(150);
const FRAME: Duration = Duration::from_millis(16);
const HOVER: f32 = 0.5;
const HELD: f32 = 1.0;

#[derive(Clone, Copy, Debug)]
pub struct ArcScrollBarState {
    grab: Option<(f32, f32)>,
    seen: Option<Instant>,
    alpha: f32,
    alpha_at: Option<(f32, Instant)>,
    tone: f32,
    tone_at: Option<(f32, Instant)>,
    last_offset: f32,
    offset_changed_at: Option<Instant>,
    desired_offset: f32,
    over: bool,
    on_thumb: bool,
}

impl Default for ArcScrollBarState {
    fn default() -> Self {
        Self {
            grab: None,
            seen: None,
            alpha: 0.0,
            alpha_at: None,
            tone: 0.0,
            tone_at: None,
            last_offset: 0.0,
            offset_changed_at: None,
            desired_offset: 0.0,
            over: false,
            on_thumb: false,
        }
    }
}

impl ArcScrollBarState {
    /// Opacity eased to its target, mirroring old `Fade::step`.
    fn step_fade(&mut self, active: bool, offset: f32, now: Instant) -> Option<Duration> {
        if (self.last_offset - offset).abs() >= 0.5 {
            self.offset_changed_at = Some(now);
            self.last_offset = offset;
        }
        let scrolled = self
            .offset_changed_at
            .is_some_and(|t| now.duration_since(t) < HIDE);
        if active || scrolled {
            self.seen = Some(now);
        }
        let lingering = self.seen.is_some_and(|t| now.duration_since(t) < HIDE);
        let target = if active || scrolled || lingering { 1.0 } else { 0.0 };
        let (a, t) = self.alpha_at.unwrap_or((0.0, now));
        let step = now.duration_since(t).as_secs_f32() / FADE.as_secs_f32();
        let a = if target > a {
            (a + step).min(1.0)
        } else if target < a {
            (a - step).max(0.0)
        } else {
            a
        };
        self.alpha = a;
        self.alpha_at = Some((a, now));
        if a != target {
            Some(FRAME)
        } else if lingering && !active {
            self.seen
                .map(|t| HIDE.saturating_sub(now.duration_since(t)) + Duration::from_millis(1))
        } else {
            None
        }
    }

    /// Thumb tone eased toward hover/held, mirroring old `Tone::step`.
    fn step_tone(&mut self, target: f32, now: Instant) -> Option<Duration> {
        let (v, t) = self.tone_at.unwrap_or((target, now));
        let step = now.duration_since(t).as_secs_f32() / FADE.as_secs_f32();
        let v = if target > v {
            (v + step).min(target)
        } else if target < v {
            (v - step).max(target)
        } else {
            v
        };
        self.tone = v;
        self.tone_at = Some((v, now));
        (v != target).then_some(FRAME)
    }
}

/// Mirrors old `thumb_tone`: `#e5e5e5 -> #737373` in light mode,
/// foreground white `10% -> 35%` in dark mode.
fn thumb_tone(tone: f32, alpha: f32, dark: bool) -> Color32 {
    let t = tone.clamp(0.0, 1.0);
    let (r, g, b) = if dark {
        (255, 255, 255)
    } else {
        let a = Color32::from_rgb(0xe5, 0xe5, 0xe5);
        let b = Color32::from_rgb(0x73, 0x73, 0x73);
        (
            (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8,
            (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8,
            (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8,
        )
    };
    let a = if dark {
        (0.10 + 0.25 * t) * alpha
    } else {
        alpha
    };
    Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// A vertical `ScrollArea` whose built-in bars are hidden and replaced with the
/// old GPUI scrollbar.
pub struct ArcScrollArea {
    salt: IdSalt,
    auto_shrink: Option<Vec2b>,
    offset_y: Option<f32>,
    offset_x: Option<f32>,
    both: bool,
}

impl ArcScrollArea {
    pub fn vertical() -> Self {
        Self {
            salt: IdSalt::new("arc_scroll_area"),
            auto_shrink: None,
            offset_y: None,
            offset_x: None,
            both: false,
        }
    }

    pub fn both() -> Self {
        Self {
            both: true,
            ..Self::vertical()
        }
    }

    pub fn id_salt(mut self, salt: impl AsIdSalt) -> Self {
        self.salt = IdSalt::new(salt);
        self
    }

    pub fn auto_shrink(mut self, auto_shrink: impl Into<Vec2b>) -> Self {
        self.auto_shrink = Some(auto_shrink.into());
        self
    }

    pub fn vertical_scroll_offset(mut self, offset: f32) -> Self {
        self.offset_y = Some(offset);
        self
    }

    pub fn horizontal_scroll_offset(mut self, offset: f32) -> Self {
        self.offset_x = Some(offset);
        self
    }

    pub fn show<R>(self, ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
        self.show_output(ui, add_contents).inner
    }

    pub fn show_output<R>(
        self,
        ui: &mut Ui,
        add_contents: impl FnOnce(&mut Ui) -> R,
    ) -> egui::containers::scroll_area::ScrollAreaOutput<R> {
        let bar_id = ui.make_persistent_id(self.salt).with("arc_scrollbar");
        let bar_id_h = bar_id.with("horizontal");
        let mut state = ui
            .ctx()
            .data_mut(|d| d.get_temp::<ArcScrollBarState>(bar_id))
            .unwrap_or_default();
        let mut state_h = ui
            .ctx()
            .data_mut(|d| d.get_temp::<ArcScrollBarState>(bar_id_h))
            .unwrap_or_default();
        let outer_rect = ui.available_rect_before_wrap();
        let clip_rect = ui.clip_rect();

        let mut area = if self.both {
            egui::ScrollArea::both()
        } else {
            egui::ScrollArea::vertical()
        }
        .id_salt(self.salt)
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .vertical_scroll_offset(self.offset_y.unwrap_or(state.desired_offset));
        if self.both {
            area = area.horizontal_scroll_offset(self.offset_x.unwrap_or(state_h.desired_offset));
        }
        if let Some(auto_shrink) = self.auto_shrink {
            area = area.auto_shrink(auto_shrink);
        }
        let output = area.show(ui, add_contents);

        let rect = outer_rect.intersect(clip_rect);
        if output.content_size.y > rect.height() + 1.0 && rect.height() > 0.0 {
            paint_vertical_bar(ui, bar_id, rect, &output, &mut state);
        } else {
            state.grab = None;
            state.desired_offset = output.state.clamped_offset().y;
            store(ui, bar_id, state);
        }
        if self.both {
            if output.content_size.x > rect.width() + 1.0 && rect.width() > 0.0 {
                paint_horizontal_bar(ui, bar_id_h, rect, &output, &mut state_h);
            } else {
                state_h.grab = None;
                state_h.desired_offset = output.state.clamped_offset().x;
                store(ui, bar_id_h, state_h);
            }
        }
        output
    }
}

fn paint_vertical_bar<R>(
    ui: &Ui,
    bar_id: Id,
    rect: Rect,
    output: &egui::containers::scroll_area::ScrollAreaOutput<R>,
    state: &mut ArcScrollBarState,
) {
    let view = rect.height();
    let content = output.content_size.y;
    let max_offset = (content - view).max(0.0);

        let track = (view - 2.0 * PAD).max(1.0);
        let thumb_h = match state.grab {
            Some((_, h)) => h,
            None => (track * (view / content.max(1.0))).max(MIN_THUMB).min(track),
        };
        let zone = Rect::from_min_size(
            pos2(rect.right() - BAR_W, rect.top()),
            Vec2::new(BAR_W, view),
        );
        // DRAG only (no CLICK) so the grab starts on mouse-down, like old GPUI.
        let response = ui.interact(zone, bar_id.with("hit"), Sense::DRAG);
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let over = pointer.is_some_and(|p| rect.contains(p));
        let initial_offset = output.state.clamped_offset().y.clamp(0.0, max_offset);
        let initial_top = thumb_top(rect, track, thumb_h, initial_offset, max_offset);
        let on_thumb = response.hovered()
            && pointer.is_some_and(|p| p.y >= initial_top && p.y <= initial_top + thumb_h);

        if response.drag_started() {
            let pos = response
                .interact_pointer_pos()
                .or_else(|| ui.input(|i| i.pointer.press_origin()));
            if let Some(pos) = pos {
                let on = pos.y >= initial_top && pos.y <= initial_top + thumb_h;
                let dy = if on { pos.y - initial_top } else { thumb_h / 2.0 };
                if !on {
                    let travel = (view - 2.0 * PAD - thumb_h).max(1.0);
                    let f = ((pos.y - dy - rect.top() - PAD) / travel).clamp(0.0, 1.0);
                    state.desired_offset = max_offset * f;
                }
                state.grab = Some((dy, thumb_h));
            }
        }

        let held = state.grab.is_some();
        if let Some((dy, h)) = state.grab {
            if ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary)) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    let travel = (view - 2.0 * PAD - h).max(1.0);
                    let f = ((pos.y - dy - rect.top() - PAD) / travel).clamp(0.0, 1.0);
                    state.desired_offset = max_offset * f;
                }
            } else {
                state.grab = None;
            }
        }

        let current_offset = if state.grab.is_some() {
            state.desired_offset
        } else {
            state.desired_offset = output.state.clamped_offset().y;
            output.state.clamped_offset().y
        };
        let top = thumb_top(rect, track, thumb_h, current_offset, max_offset);

        let active = on_thumb || held;
        let now = Instant::now();
        let wait_fade = state.step_fade(active, current_offset, now);
        let tone_target = if held {
            HELD
        } else if on_thumb {
            HOVER
        } else {
            0.0
        };
        let wait_tone = state.step_tone(tone_target, now);
        if let Some(wait) = wait_fade.into_iter().chain(wait_tone).min() {
            ui.ctx().request_repaint_after(wait);
        }
        if over != state.over || on_thumb != state.on_thumb {
            ui.ctx().request_repaint();
        }
        state.over = over;
        state.on_thumb = on_thumb;

        if state.alpha > 0.0 {
            let thumb = Rect::from_min_size(
                pos2(rect.right() - PAD - THUMB_W, top),
                Vec2::new(THUMB_W, thumb_h),
            );
            ui.painter().rect_filled(
                thumb,
                THUMB_W / 2.0,
                thumb_tone(state.tone, state.alpha, ui.visuals().dark_mode),
            );
        }
    store(ui, bar_id, *state);
}

fn paint_horizontal_bar<R>(
    ui: &Ui,
    bar_id: Id,
    rect: Rect,
    output: &egui::containers::scroll_area::ScrollAreaOutput<R>,
    state: &mut ArcScrollBarState,
) {
    let view = rect.width();
    let content = output.content_size.x;
    let max_offset = (content - view).max(0.0);
    let track = (view - 2.0 * PAD).max(1.0);
    let thumb_w = match state.grab {
        Some((_, w)) => w,
        None => (track * (view / content.max(1.0))).max(MIN_THUMB).min(track),
    };
    let zone = Rect::from_min_size(
        pos2(rect.left(), rect.bottom() - BAR_W),
        Vec2::new(view, BAR_W),
    );
    let response = ui.interact(zone, bar_id.with("hit"), Sense::DRAG);
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let over = pointer.is_some_and(|p| rect.contains(p));
    let initial_offset = output.state.clamped_offset().x.clamp(0.0, max_offset);
    let initial_left = thumb_left(rect, track, thumb_w, initial_offset, max_offset);
    let on_thumb = response.hovered()
        && pointer.is_some_and(|p| p.x >= initial_left && p.x <= initial_left + thumb_w);

    if response.drag_started() {
        let pos = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.press_origin()));
        if let Some(pos) = pos {
            let on = pos.x >= initial_left && pos.x <= initial_left + thumb_w;
            let dx = if on { pos.x - initial_left } else { thumb_w / 2.0 };
            if !on {
                let travel = (view - 2.0 * PAD - thumb_w).max(1.0);
                let f = ((pos.x - dx - rect.left() - PAD) / travel).clamp(0.0, 1.0);
                state.desired_offset = max_offset * f;
            }
            state.grab = Some((dx, thumb_w));
        }
    }

    let held = state.grab.is_some();
    if let Some((dx, w)) = state.grab {
        if ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary)) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let travel = (view - 2.0 * PAD - w).max(1.0);
                let f = ((pos.x - dx - rect.left() - PAD) / travel).clamp(0.0, 1.0);
                state.desired_offset = max_offset * f;
            }
        } else {
            state.grab = None;
        }
    }

    let current_offset = if state.grab.is_some() {
        state.desired_offset
    } else {
        state.desired_offset = output.state.clamped_offset().x;
        output.state.clamped_offset().x
    };
    let left = thumb_left(rect, track, thumb_w, current_offset, max_offset);

    let active = on_thumb || held;
    let now = Instant::now();
    let wait_fade = state.step_fade(active, current_offset, now);
    let tone_target = if held {
        HELD
    } else if on_thumb {
        HOVER
    } else {
        0.0
    };
    let wait_tone = state.step_tone(tone_target, now);
    if let Some(wait) = wait_fade.into_iter().chain(wait_tone).min() {
        ui.ctx().request_repaint_after(wait);
    }
    if over != state.over || on_thumb != state.on_thumb {
        ui.ctx().request_repaint();
    }
    state.over = over;
    state.on_thumb = on_thumb;

    if state.alpha > 0.0 {
        let thumb = Rect::from_min_size(
            pos2(left, rect.bottom() - PAD - THUMB_W),
            Vec2::new(thumb_w, THUMB_W),
        );
        ui.painter().rect_filled(
            thumb,
            THUMB_W / 2.0,
            thumb_tone(state.tone, state.alpha, ui.visuals().dark_mode),
        );
    }
    store(ui, bar_id, *state);
}

fn thumb_top(rect: Rect, track: f32, thumb_h: f32, offset: f32, max_offset: f32) -> f32 {
    let ratio = if max_offset > 0.0 {
        (offset / max_offset).clamp(0.0, 1.0)
    } else {
        0.0
    };
    rect.top() + PAD + (track - thumb_h) * ratio
}

fn thumb_left(rect: Rect, track: f32, thumb_w: f32, offset: f32, max_offset: f32) -> f32 {
    let ratio = if max_offset > 0.0 {
        (offset / max_offset).clamp(0.0, 1.0)
    } else {
        0.0
    };
    rect.left() + PAD + (track - thumb_w) * ratio
}

fn store(ui: &Ui, id: Id, state: ArcScrollBarState) {
    ui.ctx().data_mut(|d| d.insert_temp(id, state));
}
