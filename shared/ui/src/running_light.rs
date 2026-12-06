//! The running light: a faint border with a bright streak travelling round
//! it, drawn over a row or tab while what it stands for works (a command, an
//! agent's turn). Add it as the last child of a `relative()` element.

use std::f32::consts::{FRAC_PI_2, PI};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, BorderStyle, Bounds, ElementId, Hsla, IntoElement, Pixels, Point,
    canvas, div, fill, point, prelude::*, px, quad, size, transparent_black,
};

/// Time for the streak to go round once.
const LAP: Duration = Duration::from_millis(1600);
/// The streak's length, as a share of the way round.
const TAIL: f32 = 0.22;
/// Dots the streak is drawn with.
const DOTS: usize = 72;

/// Where a part of the border puts a point `d` px along it.
type Along<'a> = dyn Fn(f32) -> Point<Pixels> + 'a;

/// A point `s` (0..1) of the way round a rounded rectangle, clockwise from
/// the top-left corner's end.
fn point_at(bounds: Bounds<Pixels>, radius: f32, s: f32) -> Point<Pixels> {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let r = radius.min(w / 2.).min(h / 2.).max(0.);
    let (straight_w, straight_h) = (w - 2. * r, h - 2. * r);
    let arc = FRAC_PI_2 * r;
    let total = 2. * (straight_w + straight_h) + 4. * arc;
    let mut d = s.rem_euclid(1.) * total;
    let corner = |cx: f32, cy: f32, start: f32, d: f32| {
        let angle = start + if r > 0. { d / r } else { 0. };
        point(px(cx + r * angle.cos()), px(cy + r * angle.sin()))
    };
    // Top, top-right corner, right, bottom-right, bottom, bottom-left, left, top-left.
    let parts: [(f32, &Along); 8] = [
        (straight_w, &|d| point(px(x + r + d), px(y))),
        (arc, &|d| corner(x + w - r, y + r, -FRAC_PI_2, d)),
        (straight_h, &|d| point(px(x + w), px(y + r + d))),
        (arc, &|d| corner(x + w - r, y + h - r, 0., d)),
        (straight_w, &|d| point(px(x + w - r - d), px(y + h))),
        (arc, &|d| corner(x + r, y + h - r, FRAC_PI_2, d)),
        (straight_h, &|d| point(px(x), px(y + h - r - d))),
        (arc, &|d| corner(x + r, y + r, PI, d)),
    ];
    for (length, at) in parts {
        if d <= length {
            return at(d);
        }
        d -= length;
    }
    point(px(x + r), px(y))
}

/// The light over a parent with corners of `radius`, in `color`.
pub fn running_light(id: impl Into<ElementId>, color: Hsla, radius: Pixels) -> impl IntoElement {
    let radius = f32::from(radius);
    div().absolute().inset_0().with_animation(
        id,
        Animation::new(LAP).repeat_synced(),
        move |this, lap| {
            this.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let base = Hsla {
                            a: color.a * 0.35,
                            ..color
                        };
                        window.paint_quad(quad(
                            bounds,
                            px(radius),
                            transparent_black(),
                            px(1.),
                            base,
                            BorderStyle::Solid,
                        ));
                        // Inset half a dot, so the streak sits on the border line.
                        let path = Bounds::new(
                            point(bounds.origin.x + px(0.5), bounds.origin.y + px(0.5)),
                            size(bounds.size.width - px(1.), bounds.size.height - px(1.)),
                        );
                        for i in 0..DOTS {
                            let behind = i as f32 / DOTS as f32;
                            let at = point_at(path, radius, lap - behind * TAIL);
                            let strength = (1. - behind).powf(1.8);
                            // A soft halo near the head, the bright line inside it.
                            for (dot, alpha) in [(5.5 - 3. * behind, 0.18), (2.2, 1.)] {
                                window.paint_quad(
                                    fill(
                                        Bounds::new(
                                            point(at.x - px(dot / 2.), at.y - px(dot / 2.)),
                                            size(px(dot), px(dot)),
                                        ),
                                        Hsla {
                                            a: color.a * strength * alpha,
                                            ..color
                                        },
                                    )
                                    .corner_radii(px(dot / 2.)),
                                );
                            }
                        }
                    },
                )
                .size_full(),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(10.), px(20.)), size(px(100.), px(30.)))
    }

    #[test]
    fn walks_round_the_border() {
        let start = point_at(bounds(), 0., 0.);
        assert_eq!(start, point(px(10.), px(20.)));
        // 260 round: a quarter is 65 along the top, a half the bottom-right corner.
        assert_eq!(point_at(bounds(), 0., 0.25), point(px(75.), px(20.)));
        assert_eq!(point_at(bounds(), 0., 0.5), point(px(110.), px(50.)));
        assert_eq!(point_at(bounds(), 0., 1.), start);
    }

    #[test]
    fn rounds_the_corners() {
        let at = point_at(bounds(), 8., 0.);
        assert_eq!(at, point(px(18.), px(20.)));
        let p = point_at(bounds(), 8., 0.37);
        let (x, y) = (f32::from(p.x), f32::from(p.y));
        assert!((10. ..=110.).contains(&x) && (20. ..=50.).contains(&y));
    }
}
