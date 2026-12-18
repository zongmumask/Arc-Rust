//! Scrollbar copied from quiet-md `design::scroll::ScrollBar`: shadcn's
//! `bg-border` thumb with Radix `type="hover"` show/hide, fades, and drag.
//! A trackless rounded thumb, 7 wide, 1 in from the edge; shown while the
//! pointer is over the box, while scrolling, and for HIDE afterwards.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    canvas, fill, point, px, size, App, Bounds, DispatchPhase, EntityId, HitboxBehavior, Hsla,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba, ScrollHandle, Window,
};

const THUMB_W: f32 = 7.;
const PAD: f32 = 1.;
const BAR_W: f32 = 10.;
const MIN_THUMB: f32 = 24.;
const HIDE: Duration = Duration::from_millis(600);
const FADE: Duration = Duration::from_millis(150);
const HOVER: f32 = 0.5;
const HELD: f32 = 1.;

/// Drawn with `cx.background_executor().timer`: a paint can't ask for the next
/// frame (`refresh` is ignored while drawing), so a timer drives the fade.
fn wake(window: &mut Window, cx: &mut App, wait: Duration) {
    let (handle, view) = (window.window_handle(), window.current_view());
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        let _ = handle.update(cx, |_, window, cx| redraw(view, window, cx));
    })
    .detach();
}

fn redraw(view: EntityId, window: &mut Window, cx: &mut App) {
    cx.notify(view);
    window.refresh();
}

/// Opacity eased to its target; copied from quiet-md `Fade`.
#[derive(Default)]
struct Fade {
    at: Cell<Option<(f32, Instant)>>,
    moved: Cell<Option<(f32, Option<Instant>)>>,
    seen: Cell<Option<Instant>>,
}

impl Fade {
    fn step(&self, active: bool, offset: f32, window: &mut Window, cx: &mut App) -> f32 {
        let now = Instant::now();
        match self.moved.get() {
            Some((o, _)) if (o - offset).abs() < 0.5 => {}
            None => self.moved.set(Some((offset, None))),
            _ => self.moved.set(Some((offset, Some(now)))),
        }
        let scrolled = self
            .moved
            .get()
            .is_some_and(|(_, t)| t.is_some_and(|t| now.duration_since(t) < HIDE));
        if active || scrolled {
            self.seen.set(Some(now));
        }
        let lingering = self
            .seen
            .get()
            .is_some_and(|t| now.duration_since(t) < HIDE);
        let target = if active || scrolled || lingering {
            1.
        } else {
            0.
        };
        let (a, t) = self.at.get().unwrap_or((0., now));
        let step = now.duration_since(t).as_secs_f32() / FADE.as_secs_f32();
        let a = if target > a {
            (a + step).min(1.)
        } else if target < a {
            (a - step).max(0.)
        } else {
            a
        };
        self.at.set(Some((a, now)));
        let wait = if a != target {
            Some(Duration::from_millis(16))
        } else if lingering && !active {
            self.seen
                .get()
                .map(|t| HIDE.saturating_sub(now.duration_since(t)) + Duration::from_millis(1))
        } else {
            None
        };
        if let Some(wait) = wait {
            wake(window, cx, wait);
        }
        a
    }
}

/// Thumb tone eased toward hover/held, copied from quiet-md `Tone`.
#[derive(Default)]
struct Tone {
    at: Cell<Option<(f32, Instant)>>,
}

impl Tone {
    fn step(&self, target: f32, window: &mut Window, cx: &mut App) -> f32 {
        let now = Instant::now();
        let (v, t) = self.at.get().unwrap_or((target, now));
        let d = now.duration_since(t).as_secs_f32() / FADE.as_secs_f32();
        let v = if target > v {
            (v + d).min(target)
        } else if target < v {
            (v - d).max(target)
        } else {
            v
        };
        self.at.set(Some((v, now)));
        if v != target {
            wake(window, cx, Duration::from_millis(16));
        }
        v
    }
}

/// quiet-md `thumb_tone`: shadcn `border` toward `ring` in light; foreground
/// 10% -> 35% in dark.
fn thumb_tone(tone: f32, alpha: f32, dark: bool) -> Hsla {
    if dark {
        let a = 0.10 + 0.25 * tone.clamp(0., 1.);
        return gpui::hsla(0., 0., 1., a * alpha);
    }
    let a: Hsla = gpui::rgb(0xe5e5e5).into();
    let b: Hsla = gpui::rgb(0x737373).into();
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let t = tone.clamp(0., 1.);
    let c: Hsla = Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into();
    gpui::hsla(c.h, c.s, c.l, c.a * alpha)
}

#[derive(Default)]
struct ScrollBarState {
    grab: Cell<Option<(Pixels, Pixels, Pixels)>>,
    over: Cell<bool>,
    on_thumb: Cell<bool>,
    fade: Fade,
    tone: Tone,
}

pub struct ScrollBar {
    state: Rc<ScrollBarState>,
    handle: ScrollHandle,
}

impl ScrollBar {
    pub fn new(handle: ScrollHandle) -> Self {
        Self {
            state: Rc::new(ScrollBarState::default()),
            handle,
        }
    }

    pub fn render(&self, dark: bool) -> gpui::AnyElement {
        let (handle1, handle2) = (self.handle.clone(), self.handle.clone());
        let state1 = self.state.clone();
        let state2 = self.state.clone();
        let state3 = self.state.clone();

        canvas(
            move |_, window, _| {
                let area = handle1.bounds();
                let view = area.size.height;
                let content = view + handle1.max_offset().y;
                let offset = -handle1.offset().y;
                if content <= view + px(1.) {
                    return None;
                }
                let track = (view - px(2. * PAD)).max(px(1.));
                let h = match state1.grab.get() {
                    Some((_, _, h)) => h,
                    None => (track * (view / content)).max(px(MIN_THUMB)).min(track),
                };
                let top = area.top()
                    + px(PAD)
                    + (track - h) * (offset.as_f32() / (content - view).as_f32()).clamp(0., 1.);
                let zone = Bounds::new(
                    point(area.right() - px(BAR_W), area.top()),
                    size(px(BAR_W), view),
                );
                Some((
                    area,
                    top,
                    h,
                    offset.as_f32(),
                    window.insert_hitbox(zone, HitboxBehavior::BlockMouseExceptScroll),
                ))
            },
            move |_, layout, window, cx| {
                let Some((area, top, h, offset, hitbox)) = layout.as_ref() else {
                    state2.grab.set(None);
                    return;
                };
                let view_id = window.current_view();
                let mouse = window.mouse_position();
                let over = area.contains(&mouse);
                let on_thumb = hitbox.is_hovered(window) && mouse.y >= *top && mouse.y <= *top + *h;
                let held = state2.grab.get().is_some();
                state2.over.set(over);
                state2.on_thumb.set(on_thumb);
                // Like macOS: the thumb shows while scrolling and for HIDE
                // after; hovering the thumb or dragging keeps it, but merely
                // resting the pointer in the content area doesn't pin it open.
                let active = on_thumb || held;

                let alpha = state2.fade.step(active, *offset, window, cx);
                let tone = state2.tone.step(
                    if held {
                        HELD
                    } else if on_thumb {
                        HOVER
                    } else {
                        0.
                    },
                    window,
                    cx,
                );
                if alpha > 0. {
                    let thumb = Bounds::new(
                        point(area.right() - px(PAD + THUMB_W), *top),
                        size(px(THUMB_W), *h),
                    );
                    window.paint_quad(
                        fill(thumb, thumb_tone(tone, alpha, dark)).corner_radii(px(THUMB_W / 2.)),
                    );
                }

                window.on_mouse_event({
                    let (state, handle, hitbox) = (state2.clone(), handle2.clone(), hitbox.clone());
                    let (area, top, h) = (*area, *top, *h);
                    move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || ev.button != MouseButton::Left
                            || !hitbox.is_hovered(window)
                        {
                            return;
                        }
                        let on = ev.position.y >= top && ev.position.y <= top + h;
                        let dy = if on { ev.position.y - top } else { h / 2. };
                        if !on {
                            let travel = (area.size.height - px(2. * PAD) - h).max(px(1.));
                            let f = ((ev.position.y - dy - area.top() - px(PAD)).as_f32()
                                / travel.as_f32())
                            .clamp(0f32, 1f32);
                            handle.set_offset(point(handle.offset().x, -handle.max_offset().y * f));
                        }
                        state.grab.set(Some((dy, Pixels::ZERO, h)));
                        cx.stop_propagation();
                        cx.notify(view_id);
                        window.refresh();
                    }
                });
                window.on_mouse_event({
                    let (state, handle) = (state3.clone(), handle2.clone());
                    let (area, top, h) = (*area, *top, *h);
                    move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        match state.grab.get() {
                            Some((dy, _, h)) if ev.pressed_button == Some(MouseButton::Left) => {
                                let travel = (area.size.height - px(2. * PAD) - h).max(px(1.));
                                let f = ((ev.position.y - dy - area.top() - px(PAD)).as_f32()
                                    / travel.as_f32())
                                .clamp(0f32, 1f32);
                                handle.set_offset(point(
                                    handle.offset().x,
                                    -handle.max_offset().y * f,
                                ));
                                cx.notify(view_id);
                            }
                            Some(_) => {
                                state.grab.set(None);
                                redraw(view_id, window, cx);
                            }
                            None => {
                                // Hover changes must call redraw from the event
                                // handler: `refresh` in paint is ignored by GPUI.
                                let over_now = area.contains(&ev.position);
                                let on_thumb_now = ev.position.x >= area.right() - px(BAR_W)
                                    && ev.position.x <= area.right()
                                    && ev.position.y >= top
                                    && ev.position.y <= top + h;
                                if over_now != state.over.get()
                                    || on_thumb_now != state.on_thumb.get()
                                {
                                    redraw(view_id, window, cx);
                                }
                            }
                        }
                    }
                });
                window.on_mouse_event({
                    let state = state2.clone();
                    move |ev: &MouseUpEvent, phase, _window, cx| {
                        if phase == DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && state.grab.take().is_some()
                        {
                            cx.notify(view_id);
                        }
                    }
                });
            },
        )
        .absolute()
        .inset(px(0.))
        .into_any_element()
    }
}
