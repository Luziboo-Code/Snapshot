use crate::theme;
use gpui::{
    App, BorderStyle, Bounds, CursorStyle, DispatchPhase, Hitbox, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Window, canvas,
    fill, point, prelude::*, px, quad, rgba, size, transparent_black,
};
use std::cell::Cell;
use std::rc::Rc;
use video_shot_assistant::diff::ImageRegion;

const SLIDER_PAD: f32 = 10.0;
const KNOB_RADIUS: f32 = 9.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct RoiDrag {
    start_x: u32,
    start_y: u32,
    current_x: u32,
    current_y: u32,
}

#[derive(Clone, Default)]
pub struct SliderDrag(Rc<Cell<bool>>);

impl SliderDrag {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Clone, Default)]
pub struct ScrollbarDrag(Rc<Cell<Option<Pixels>>>);

fn slider_value_at(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    let left = bounds.left() + px(SLIDER_PAD);
    let right = bounds.right() - px(SLIDER_PAD);
    let span = right - left;
    if span <= px(0.) {
        return 0.0;
    }
    (((x - left) / span) * 100.0).clamp(0.0, 100.0)
}

fn rounded_percent(value: f32) -> f32 {
    ((value * 2.0).round() / 2.0).clamp(0.0, 100.0)
}

pub fn percent_slider<F>(value: f32, drag: SliderDrag, on_change: F) -> impl IntoElement
where
    F: Fn(f32, &mut Window, &mut App) + 'static,
{
    let on_change: Rc<dyn Fn(f32, &mut Window, &mut App)> = Rc::new(on_change);
    let value = value.clamp(0.0, 100.0);

    canvas(
        move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            let left = bounds.left() + px(SLIDER_PAD);
            let right = bounds.right() - px(SLIDER_PAD);
            let center_y = bounds.center().y;
            let track_h = px(6.0);
            let track_bounds = Bounds::new(
                point(left, center_y - track_h / 2.0),
                size(right - left, track_h),
            );
            window.paint_quad(quad(
                track_bounds,
                track_h / 2.0,
                theme::scrollbar_track(),
                px(0.),
                transparent_black(),
                BorderStyle::Solid,
            ));

            let ratio = value / 100.0;
            let filled = (right - left) * ratio;
            if filled > px(1.0) {
                let fill_bounds =
                    Bounds::new(point(left, center_y - track_h / 2.0), size(filled, track_h));
                window.paint_quad(quad(
                    fill_bounds,
                    track_h / 2.0,
                    theme::accent(),
                    px(0.),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }

            let knob_x = left + (right - left) * ratio;
            let knob = Bounds::new(
                point(knob_x - px(KNOB_RADIUS), center_y - px(KNOB_RADIUS)),
                size(px(KNOB_RADIUS * 2.0), px(KNOB_RADIUS * 2.0)),
            );
            let active = drag.0.get();
            window.paint_quad(quad(
                knob,
                px(KNOB_RADIUS),
                if active {
                    theme::accent_hover()
                } else {
                    theme::accent()
                },
                px(2.5),
                theme::panel(),
                BorderStyle::Solid,
            ));
            let dot = Bounds::new(
                point(knob_x - px(3.0), center_y - px(3.0)),
                size(px(6.0), px(6.0)),
            );
            window.paint_quad(fill(dot, theme::panel()));

            let down_drag = drag.clone();
            let down_change = on_change.clone();
            let down_hitbox = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && down_hitbox.is_hovered(window)
                    && event.button == MouseButton::Left
                {
                    down_drag.0.set(true);
                    down_change(
                        rounded_percent(slider_value_at(bounds, event.position.x)),
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }
            });

            let move_drag = drag.clone();
            let move_change = on_change.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && move_drag.0.get() {
                    move_change(
                        rounded_percent(slider_value_at(bounds, event.position.x)),
                        window,
                        cx,
                    );
                }
            });

            let up_drag = drag;
            window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, _cx| {
                if phase == DispatchPhase::Bubble && up_drag.0.get() {
                    up_drag.0.set(false);
                }
            });
        },
    )
    .w_full()
    .h(px(24.0))
}

fn fitted_image_bounds(
    container: Bounds<Pixels>,
    image_width: u32,
    image_height: u32,
) -> Bounds<Pixels> {
    let image_w = px(image_width.max(1) as f32);
    let image_h = px(image_height.max(1) as f32);
    let scale = (container.size.width / image_w).min(container.size.height / image_h);
    if !scale.is_finite() || scale <= 0.0 {
        return Bounds::new(container.origin, size(px(0.0), px(0.0)));
    }
    let width = image_w * scale;
    let height = image_h * scale;
    let left = container.left() + (container.size.width - width) * 0.5;
    let top = container.top() + (container.size.height - height) * 0.5;
    Bounds::new(point(left, top), size(width, height))
}

fn image_point_at(
    fitted: Bounds<Pixels>,
    image_width: u32,
    image_height: u32,
    position: Point<Pixels>,
) -> (u32, u32) {
    if fitted.size.width <= px(0.0) || fitted.size.height <= px(0.0) {
        return (0, 0);
    }
    let rel_x = ((position.x - fitted.left()) / fitted.size.width).clamp(0.0, 1.0);
    let rel_y = ((position.y - fitted.top()) / fitted.size.height).clamp(0.0, 1.0);
    let x = (rel_x * image_width as f32).round() as u32;
    let y = (rel_y * image_height as f32).round() as u32;
    (x.min(image_width), y.min(image_height))
}

fn normalized_drag_region(drag: RoiDrag) -> Option<ImageRegion> {
    let x0 = drag.start_x.min(drag.current_x);
    let y0 = drag.start_y.min(drag.current_y);
    let x1 = drag.start_x.max(drag.current_x);
    let y1 = drag.start_y.max(drag.current_y);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(ImageRegion {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

fn image_region_bounds(
    fitted: Bounds<Pixels>,
    image_width: u32,
    image_height: u32,
    region: ImageRegion,
) -> Bounds<Pixels> {
    let width_ratio = region.width as f32 / image_width.max(1) as f32;
    let height_ratio = region.height as f32 / image_height.max(1) as f32;
    let x_ratio = region.x as f32 / image_width.max(1) as f32;
    let y_ratio = region.y as f32 / image_height.max(1) as f32;
    Bounds::new(
        point(
            fitted.left() + fitted.size.width * x_ratio,
            fitted.top() + fitted.size.height * y_ratio,
        ),
        size(
            fitted.size.width * width_ratio,
            fitted.size.height * height_ratio,
        ),
    )
}

pub fn preview_region_selector<N, C>(
    image_width: u32,
    image_height: u32,
    current: Option<ImageRegion>,
    drag: Rc<Cell<Option<RoiDrag>>>,
    notify: N,
    commit: C,
) -> impl IntoElement
where
    N: Fn(&mut Window, &mut App) + 'static,
    C: Fn(ImageRegion, &mut Window, &mut App) + 'static,
{
    let notify: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(notify);
    let commit: Rc<dyn Fn(ImageRegion, &mut Window, &mut App)> = Rc::new(commit);

    canvas(
        move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            let fitted = fitted_image_bounds(bounds, image_width, image_height);
            let dragging = drag.get().is_some();
            let selection = if dragging {
                drag.get().and_then(normalized_drag_region)
            } else {
                current.and_then(|region| region.intersect(image_width, image_height))
            };

            if let Some(region) = selection {
                let rect = image_region_bounds(fitted, image_width, image_height, region);
                let dim = rgba(0x0F172A99);
                if rect.top() > fitted.top() + px(0.5) {
                    window.paint_quad(fill(
                        Bounds::new(
                            fitted.origin,
                            size(fitted.size.width, rect.top() - fitted.top()),
                        ),
                        dim,
                    ));
                }
                if rect.bottom() < fitted.bottom() - px(0.5) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(fitted.left(), rect.bottom()),
                            size(fitted.size.width, fitted.bottom() - rect.bottom()),
                        ),
                        dim,
                    ));
                }
                if rect.left() > fitted.left() + px(0.5) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(fitted.left(), rect.top()),
                            size(rect.left() - fitted.left(), rect.size.height),
                        ),
                        dim,
                    ));
                }
                if rect.right() < fitted.right() - px(0.5) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(rect.right(), rect.top()),
                            size(fitted.right() - rect.right(), rect.size.height),
                        ),
                        dim,
                    ));
                }
                window.paint_quad(quad(
                    rect,
                    px(2.0),
                    rgba(0x3B82F626),
                    px(2.0),
                    theme::accent(),
                    BorderStyle::Solid,
                ));
            }

            if hitbox.is_hovered(window) && fitted.contains(&window.mouse_position()) {
                window.set_cursor_style(CursorStyle::Crosshair, &hitbox);
            }

            let down_drag = drag.clone();
            let down_notify = notify.clone();
            let down_hitbox: Hitbox = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !down_hitbox.is_hovered(window)
                {
                    return;
                }
                let fitted = fitted_image_bounds(bounds, image_width, image_height);
                if !fitted.contains(&event.position) {
                    return;
                }
                let (x, y) = image_point_at(fitted, image_width, image_height, event.position);
                down_drag.set(Some(RoiDrag {
                    start_x: x,
                    start_y: y,
                    current_x: x,
                    current_y: y,
                }));
                down_notify(window, cx);
                cx.stop_propagation();
            });

            let move_drag = drag.clone();
            let move_notify = notify.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let Some(mut active) = move_drag.get() else {
                    return;
                };
                let fitted = fitted_image_bounds(bounds, image_width, image_height);
                let (x, y) = image_point_at(fitted, image_width, image_height, event.position);
                if active.current_x != x || active.current_y != y {
                    active.current_x = x;
                    active.current_y = y;
                    move_drag.set(Some(active));
                    move_notify(window, cx);
                }
            });

            let up_drag = drag;
            let up_notify = notify;
            let up_commit = commit;
            window.on_mouse_event(move |_event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let Some(active) = up_drag.get() else {
                    return;
                };
                up_drag.set(None);
                match normalized_drag_region(active) {
                    Some(region) if region.width >= 3 && region.height >= 3 => {
                        up_commit(region, window, cx);
                    }
                    _ => up_notify(window, cx),
                }
            });
        },
    )
    .absolute()
    .top(px(0.0))
    .left(px(0.0))
    .w_full()
    .h_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_coordinates_follow_contain_fit() {
        let container = Bounds::new(point(px(10.0), px(20.0)), size(px(400.0), px(300.0)));
        let fitted = fitted_image_bounds(container, 800, 600);
        assert_eq!(fitted.left(), px(10.0));
        assert_eq!(fitted.top(), px(20.0));
        assert_eq!(fitted.size.width, px(400.0));
        assert_eq!(fitted.size.height, px(300.0));

        let wide = fitted_image_bounds(container, 800, 400);
        assert_eq!(wide.left(), px(10.0));
        assert_eq!(wide.top(), px(70.0));
        assert_eq!(wide.size.width, px(400.0));
        assert_eq!(wide.size.height, px(200.0));

        assert_eq!(
            image_point_at(fitted, 800, 600, point(px(10.0), px(20.0))),
            (0, 0)
        );
        assert_eq!(
            image_point_at(fitted, 800, 600, point(px(210.0), px(170.0))),
            (400, 300)
        );
        assert_eq!(
            image_point_at(fitted, 800, 600, point(px(410.0), px(320.0))),
            (800, 600)
        );
        assert_eq!(
            image_point_at(fitted, 800, 600, point(px(0.0), px(0.0))),
            (0, 0)
        );
    }

    #[test]
    fn drag_region_normalizes_reverse_direction_and_maps_to_display() {
        let drag = RoiDrag {
            start_x: 500,
            start_y: 400,
            current_x: 200,
            current_y: 100,
        };
        let region = normalized_drag_region(drag).expect("valid region");
        assert_eq!(
            region,
            ImageRegion {
                x: 200,
                y: 100,
                width: 300,
                height: 300,
            }
        );
        let fitted = Bounds::new(point(px(10.0), px(20.0)), size(px(400.0), px(400.0)));
        let rect = image_region_bounds(fitted, 1000, 1000, region);
        assert!((rect.left() - px(90.0)).abs() < px(0.01));
        assert!((rect.top() - px(60.0)).abs() < px(0.01));
        assert!((rect.size.width - px(120.0)).abs() < px(0.01));
        assert!((rect.size.height - px(120.0)).abs() < px(0.01));
        assert!(normalized_drag_region(RoiDrag::default()).is_none());
    }
}

struct ScrollMetrics {
    track_top: Pixels,
    track_len: Pixels,
    thumb_len: Pixels,
    max_offset: Pixels,
}

fn scroll_metrics(handle: &ScrollHandle, bounds: Bounds<Pixels>) -> ScrollMetrics {
    let viewport = bounds.size.height - px(4.0);
    let max_offset = handle.max_offset().y.max(px(0.0));
    let content = viewport + max_offset;
    let thumb_len = if content > px(0.) && max_offset > px(0.) {
        (viewport * (viewport / content)).clamp(px(26.0), viewport)
    } else {
        viewport
    };
    ScrollMetrics {
        track_top: bounds.top() + px(2.0),
        track_len: viewport,
        thumb_len,
        max_offset,
    }
}

fn apply_thumb_top(
    metrics: &ScrollMetrics,
    handle: &ScrollHandle,
    thumb_top: Pixels,
    on_change: &Rc<dyn Fn(&mut Window, &mut App)>,
    window: &mut Window,
    cx: &mut App,
) {
    let range = metrics.track_len - metrics.thumb_len;
    if range <= px(0.) || metrics.max_offset <= px(0.) {
        return;
    }
    let offset_in_track = thumb_top - metrics.track_top;
    let clamped = if offset_in_track < px(0.) {
        px(0.)
    } else if offset_in_track > range {
        range
    } else {
        offset_in_track
    };
    let ratio = clamped / range;
    let mut new_offset = -(metrics.max_offset * ratio);
    if new_offset < -metrics.max_offset {
        new_offset = -metrics.max_offset;
    }
    let before = handle.offset().y;
    handle.set_offset(point(px(0.), new_offset));
    if (before - new_offset).abs() > px(0.1) {
        on_change(window, cx);
    }
}

pub fn vertical_scrollbar<F>(
    handle: ScrollHandle,
    drag: ScrollbarDrag,
    on_change: F,
) -> impl IntoElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let on_change: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_change);

    canvas(
        move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            let metrics = scroll_metrics(&handle, bounds);
            if metrics.max_offset <= px(0.) {
                return;
            }
            let active = drag.0.get().is_some();
            let inset = px(1.5);
            let track_bounds = Bounds::new(
                point(bounds.left() + inset, metrics.track_top),
                size(bounds.size.width - inset * 2.0, metrics.track_len),
            );
            window.paint_quad(quad(
                track_bounds,
                (bounds.size.width - inset * 2.0) / 2.0,
                theme::scrollbar_track(),
                px(0.),
                transparent_black(),
                BorderStyle::Solid,
            ));

            let offset_ratio = ((-handle.offset().y) / metrics.max_offset).clamp(0.0, 1.0);
            let thumb_top =
                metrics.track_top + (metrics.track_len - metrics.thumb_len) * offset_ratio;
            let thumb_bounds = Bounds::new(
                point(bounds.left() + inset, thumb_top),
                size(bounds.size.width - inset * 2.0, metrics.thumb_len),
            );
            window.paint_quad(quad(
                thumb_bounds,
                (bounds.size.width - inset * 2.0) / 2.0,
                if active {
                    theme::scrollbar_thumb_hover()
                } else {
                    theme::scrollbar_thumb()
                },
                px(0.),
                transparent_black(),
                BorderStyle::Solid,
            ));

            let down_handle = handle.clone();
            let down_change = on_change.clone();
            let down_hitbox: Hitbox = hitbox.clone();
            let down_drag = drag.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || !down_hitbox.is_hovered(window)
                    || event.button != MouseButton::Left
                {
                    return;
                }
                let metrics = scroll_metrics(&down_handle, bounds);
                if metrics.max_offset <= px(0.) {
                    return;
                }
                let ratio = ((-down_handle.offset().y) / metrics.max_offset).clamp(0.0, 1.0);
                let thumb_top = metrics.track_top + (metrics.track_len - metrics.thumb_len) * ratio;
                let is_on_thumb = event.position.y >= thumb_top
                    && event.position.y <= thumb_top + metrics.thumb_len;
                let grab = if is_on_thumb {
                    event.position.y - thumb_top
                } else {
                    metrics.thumb_len / 2.0
                };
                down_drag.0.set(Some(grab));
                apply_thumb_top(
                    &metrics,
                    &down_handle,
                    event.position.y - grab,
                    &down_change,
                    window,
                    cx,
                );
                cx.stop_propagation();
            });

            let move_handle = handle.clone();
            let move_change = on_change.clone();
            let move_drag = drag.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let Some(grab) = move_drag.0.get() else {
                    return;
                };
                let metrics = scroll_metrics(&move_handle, bounds);
                apply_thumb_top(
                    &metrics,
                    &move_handle,
                    event.position.y - grab,
                    &move_change,
                    window,
                    cx,
                );
            });

            let up_drag = drag;
            window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, _cx| {
                if phase == DispatchPhase::Bubble && up_drag.0.get().is_some() {
                    up_drag.0.set(None);
                }
            });
        },
    )
    .w(px(11.0))
    .h_full()
    .flex_none()
}
