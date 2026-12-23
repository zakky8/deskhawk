//! Shapes as data: an icon is a few layers of path data with a view box, and
//! this module turns it into pixels. No operating-system calls.
//!
//! A path is a string of absolute `M`, `L`, `C` and `Z` commands, the subset
//! of SVG path data that every drawing program can write. Coverage is worked
//! out on 16 lines per pixel row, with the exact width covered on each, so a
//! shape stays clean at 16 pixels.

use crate::layout::Rect;
use crate::paint::{pixels, Canvas, Color, Fill};
use crate::style::Palette;

/// Which parts of a path that crosses itself are inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    NonZero,
    EvenOdd,
}

/// How a layer's path is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Draw {
    Fill(Rule),
    /// A line this wide, in view box units, with round ends and corners.
    Stroke(f32),
}

/// A colour by its role, so that one icon works in every palette.
///
/// These types are what a look can be made of, so all of it stays available
/// whether the present look uses it or not.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    /// This very colour. In high contrast the accent colour takes its place.
    Fixed(Color),
    Text,
    Quiet,
    Body,
    Accent,
    /// The light and the dark edge that keep a shape readable anywhere.
    Light,
    Dark,
    /// The colour the caller draws the icon in: of a state or an outcome.
    Given,
}

/// What a layer is filled with.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Flat(Tone),
    /// A linear gradient between two points of the view box. Stops run from
    /// 0 to 1, in order.
    Linear {
        from: [f32; 2],
        to: [f32; 2],
        stops: &'static [(f32, Tone)],
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub path: &'static str,
    pub draw: Draw,
    pub paint: Paint,
}

/// A picture made of layers, back to front.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Icon {
    /// The view box: left, top, width, height.
    pub view: [f32; 4],
    pub layers: &'static [Layer],
}

/// A run of points. A fill closes it by itself.
#[derive(Clone, Debug, PartialEq)]
struct Contour {
    points: Vec<(f32, f32)>,
    closed: bool,
}

/// From view box units to pixels.
#[derive(Clone, Copy, Debug)]
struct Fit {
    scale: f32,
    dx: f32,
    dy: f32,
    /// Quarter turns clockwise about the middle of the view box.
    turns: u8,
    middle: (f32, f32),
}

impl Fit {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (mut x, mut y) = (x - self.middle.0, y - self.middle.1);
        for _ in 0..self.turns % 4 {
            (x, y) = (-y, x);
        }
        (
            (x + self.middle.0) * self.scale + self.dx,
            (y + self.middle.1) * self.scale + self.dy,
        )
    }
}

/// How far a flattened curve may be from the true one, in pixels.
const TOLERANCE: f32 = 0.01;

/// Read path data. `None` when it holds anything but absolute M, L, C and Z
/// with the right count of numbers.
fn parse(path: &str, fit: Fit) -> Option<Vec<Contour>> {
    let mut contours: Vec<Contour> = Vec::new();
    let mut rest = path;
    let mut command = None;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        let Some(first) = rest.chars().next() else {
            return (!contours.is_empty()).then_some(contours);
        };
        if first.is_ascii_alphabetic() {
            rest = &rest[1..];
            match first {
                'M' => command = Some('M'),
                'L' | 'C' => {
                    contours.last()?;
                    command = Some(first);
                }
                'Z' | 'z' => {
                    contours.last_mut()?.closed = true;
                    command = None;
                    continue;
                }
                _ => return None,
            }
        }
        let mut pair = || -> Option<(f32, f32)> {
            let (x, after) = number(rest)?;
            let (y, after) = number(after)?;
            rest = after;
            Some(fit.at(x, y))
        };
        match command? {
            'M' => {
                contours.push(Contour {
                    points: vec![pair()?],
                    closed: false,
                });
                // More pairs after a move are lines, as in SVG.
                command = Some('L');
            }
            'L' => {
                let to = pair()?;
                open(&mut contours)?.points.push(to);
            }
            _ => {
                let (c1, c2, to) = (pair()?, pair()?, pair()?);
                curve(&mut open(&mut contours)?.points, c1, c2, to);
            }
        }
    }
}

/// The contour that is being drawn. After a `Z` a new one starts where the
/// last one did.
fn open(contours: &mut Vec<Contour>) -> Option<&mut Contour> {
    let last = contours.last()?;
    if last.closed {
        let points = vec![*last.points.first()?];
        contours.push(Contour {
            points,
            closed: false,
        });
    }
    contours.last_mut()
}

/// One number at the start of `text`, and what follows it.
fn number(text: &str) -> Option<(f32, &str)> {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    let mut end = 0;
    let mut dot = false;
    for (at, c) in text.char_indices() {
        match c {
            '-' | '+' if at == 0 => {}
            '.' if !dot => dot = true,
            '0'..='9' => {}
            _ => break,
        }
        end = at + c.len_utf8();
    }
    let value = text[..end].parse::<f32>().ok()?;
    Some((value, &text[end..]))
}

/// Add a cubic curve as short lines.
fn curve(points: &mut Vec<(f32, f32)>, c1: (f32, f32), c2: (f32, f32), to: (f32, f32)) {
    let from = *points.last().unwrap_or(&to);
    let bend = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
        (a.0 - 2.0 * b.0 + c.0).hypot(a.1 - 2.0 * b.1 + c.1)
    };
    let most = bend(from, c1, c2).max(bend(c1, c2, to));
    let steps = (most * 0.75 / TOLERANCE).sqrt().ceil().clamp(1.0, 200.0) as i32;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        points.push((
            a * from.0 + b * c1.0 + c * c2.0 + d * to.0,
            a * from.1 + b * c1.1 + c * c2.1 + d * to.1,
        ));
    }
}

/// Lines worked out per row of pixels.
const LINES: i32 = 16;

/// How much of each pixel of a `w` by `h` picture the filled path covers.
fn fill(contours: &[Contour], w: i32, h: i32, rule: Rule) -> Vec<u8> {
    let Some(count) = pixels(w, h) else {
        return Vec::new();
    };
    let mut out = vec![0u8; count];
    let edges: Vec<((f32, f32), (f32, f32))> = contours
        .iter()
        .flat_map(|contour| {
            let points = &contour.points;
            (0..points.len()).map(move |i| (points[i], points[(i + 1) % points.len()]))
        })
        .filter(|(a, b)| a.1 != b.1)
        .collect();
    let mut row = vec![0f32; w.max(0) as usize];
    let mut crossings: Vec<(f32, i32)> = Vec::new();
    for y in 0..h {
        row.fill(0.0);
        for line in 0..LINES {
            let at = y as f32 + (line as f32 + 0.5) / LINES as f32;
            crossings.clear();
            for ((ax, ay), (bx, by)) in &edges {
                let down = ay < by;
                let (low, high) = if down { (ay, by) } else { (by, ay) };
                if at >= *low && at < *high {
                    let x = ax + (at - ay) * (bx - ax) / (by - ay);
                    crossings.push((x, if down { 1 } else { -1 }));
                }
            }
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            for pair in crossings.windows(2) {
                winding += pair[0].1;
                let inside = match rule {
                    Rule::NonZero => winding != 0,
                    // Each crossing adds or takes one, so odd stays odd.
                    Rule::EvenOdd => winding % 2 != 0,
                };
                if inside {
                    cover(&mut row, pair[0].0, pair[1].0);
                }
            }
        }
        for (x, sum) in row.iter().enumerate() {
            let share = (sum / LINES as f32).clamp(0.0, 1.0);
            out[y as usize * w as usize + x] = (share * 255.0).round() as u8;
        }
    }
    out
}

/// Add the stretch from `from` to `to` to a row, pixel by pixel.
fn cover(row: &mut [f32], from: f32, to: f32) {
    let (from, to) = (from.max(0.0), to.min(row.len() as f32));
    let mut x = from.floor() as usize;
    while (x as f32) < to && x < row.len() {
        row[x] += (to.min(x as f32 + 1.0) - from.max(x as f32)).max(0.0);
        x += 1;
    }
}

/// How much of each pixel a line `width` pixels wide along the path covers.
fn stroke(contours: &[Contour], w: i32, h: i32, width: f32) -> Vec<u8> {
    let Some(count) = pixels(w, h) else {
        return Vec::new();
    };
    let mut out = vec![0u8; count];
    let half = width / 2.0;
    let mut segment = |a: (f32, f32), b: (f32, f32)| {
        let reach = half + 1.0;
        let left = (a.0.min(b.0) - reach).floor().max(0.0) as i32;
        let right = ((a.0.max(b.0) + reach).ceil() as i32).min(w);
        let top = (a.1.min(b.1) - reach).floor().max(0.0) as i32;
        let bottom = ((a.1.max(b.1) + reach).ceil() as i32).min(h);
        for y in top..bottom {
            for x in left..right {
                let d = segment_distance(a, b, x as f32 + 0.5, y as f32 + 0.5);
                let share = (0.5 + half - d).clamp(0.0, 1.0) * width.min(1.0);
                let at = (y * w + x) as usize;
                out[at] = out[at].max((share * 255.0).round() as u8);
            }
        }
    };
    for contour in contours {
        let points = &contour.points;
        if points.len() == 1 {
            segment(points[0], points[0]);
        }
        for pair in points.windows(2) {
            segment(pair[0], pair[1]);
        }
        if let (true, Some(first), Some(last)) = (contour.closed, points.first(), points.last()) {
            segment(*last, *first);
        }
    }
    out
}

/// The distance from a point to a line between two others.
pub fn segment_distance(a: (f32, f32), b: (f32, f32), x: f32, y: f32) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let long = dx * dx + dy * dy;
    let t = if long > 0.0 {
        (((x - a.0) * dx + (y - a.1) * dy) / long).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x - (a.0 + t * dx)).hypot(y - (a.1 + t * dy))
}

/// How far, in whole pixels, a blur asked to reach `radius` really does.
pub fn blur_reach(radius: f32) -> i32 {
    3 * (radius / 3.0).round().max(0.0) as i32
}

/// Blur coverage in place, over about `radius` pixels: three passes of a
/// running mean, which is close to a true blur.
pub fn blur(coverage: &mut [u8], w: usize, h: usize, radius: f32) {
    let each = (blur_reach(radius) / 3) as usize;
    if each == 0 || w == 0 || h == 0 || coverage.len() != w * h {
        return;
    }
    let mut line = Vec::new();
    for _ in 0..3 {
        for y in 0..h {
            mean(coverage, y * w, 1, w, each, &mut line);
        }
        for x in 0..w {
            mean(coverage, x, w, h, each, &mut line);
        }
    }
}

fn mean(all: &mut [u8], start: usize, step: usize, count: usize, reach: usize, line: &mut Vec<u8>) {
    line.clear();
    line.extend((0..count).map(|i| all[start + i * step]));
    let span = 2 * reach as u32 + 1;
    let mut sum: u32 = line.iter().take(reach).map(|v| *v as u32).sum();
    for i in 0..count {
        sum += line.get(i + reach).map_or(0, |v| *v as u32);
        if i > reach {
            sum -= line[i - reach - 1] as u32;
        }
        all[start + i * step] = ((sum + span / 2) / span) as u8;
    }
}

/// Where and how to draw an icon.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    /// The top-left corner of the view box and its height, in pixels.
    pub x: f32,
    pub y: f32,
    pub height: f32,
    /// Quarter turns clockwise.
    pub turns: u8,
    pub palette: &'a Palette,
    /// The colour for [`Tone::Given`].
    pub given: Color,
    /// 0 to 1.
    pub opacity: f32,
}

/// Draw an icon. A layer whose path cannot be read is left out; a test goes
/// through every path in the style, so that cannot happen to those.
pub fn draw(canvas: &mut Canvas<'_>, icon: &Icon, place: Place<'_>) {
    let [left, top, width, height] = icon.view;
    let scale = place.height / height;
    // Work on whole pixels around the icon, with room for a stroke that
    // reaches out of the view box.
    let spare = (place.height / 4.0).ceil() + 1.0;
    let turned = place.turns % 2 == 1;
    let (mid_x, mid_y) = (
        place.x + width * scale / 2.0,
        place.y + height * scale / 2.0,
    );
    let (half_w, half_h) = if turned {
        (height * scale / 2.0, width * scale / 2.0)
    } else {
        (width * scale / 2.0, height * scale / 2.0)
    };
    let x0 = (mid_x - half_w - spare).floor();
    let y0 = (mid_y - half_h - spare).floor();
    let w = (mid_x + half_w + spare).ceil() as i32 - x0 as i32;
    let h = (mid_y + half_h + spare).ceil() as i32 - y0 as i32;
    let fit = Fit {
        scale,
        dx: place.x - x0 - left * scale,
        dy: place.y - y0 - top * scale,
        turns: place.turns,
        middle: (left + width / 2.0, top + height / 2.0),
    };
    let area = Rect::new(x0 as i32, y0 as i32, w, h);
    let color = |tone: Tone| place.palette.tone(tone, place.given).faded(place.opacity);
    for layer in icon.layers {
        let Some(contours) = parse(layer.path, fit) else {
            continue;
        };
        let coverage = match layer.draw {
            Draw::Fill(rule) => fill(&contours, w, h, rule),
            Draw::Stroke(width) => stroke(&contours, w, h, width * scale),
        };
        match layer.paint {
            Paint::Flat(tone) => canvas.mask(area, &coverage, color(tone)),
            Paint::Linear { from, to, stops } => {
                let stops: Vec<(f32, Color)> =
                    stops.iter().map(|(at, tone)| (*at, color(*tone))).collect();
                let (a, b) = (fit.at(from[0], from[1]), fit.at(to[0], to[1]));
                let fill = Fill::Linear {
                    from: a,
                    to: b,
                    stops: &stops,
                };
                canvas.mask_with(area, &coverage, |x, y| fill.at(x - x0, y - y0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style;

    const PLAIN: Fit = Fit {
        scale: 1.0,
        dx: 0.0,
        dy: 0.0,
        turns: 0,
        middle: (0.0, 0.0),
    };

    fn filled(path: &str, side: i32, rule: Rule) -> Vec<u8> {
        fill(&parse(path, PLAIN).expect("a path"), side, side, rule)
    }

    fn area(coverage: &[u8]) -> f64 {
        coverage.iter().map(|c| *c as f64 / 255.0).sum()
    }

    #[test]
    fn a_rectangle_covers_exactly_its_area() {
        let c = filled("M 2 3 L 10 3 L 10 8 L 2 8 Z", 16, Rule::NonZero);
        assert_eq!(area(&c), 40.0);
        assert_eq!(c[3 * 16 + 2], 255);
        assert_eq!(c[3 * 16 + 1], 0);
        // Half a pixel in from the left, a quarter of one from the top.
        let c = filled("M 2.5 3.25 L 10 3.25 L 10 8 L 2.5 8 Z", 16, Rule::NonZero);
        assert_eq!(c[5 * 16 + 2], 128);
        assert_eq!(c[3 * 16 + 5], 191);
    }

    #[test]
    fn a_circle_of_curves_has_the_area_of_a_circle() {
        // Four curves with the usual handle length, radius 6 about 8,8.
        let circle = "M 14 8 C 14 11.3137 11.3137 14 8 14 C 4.6863 14 2 11.3137 2 8 \
                      C 2 4.6863 4.6863 2 8 2 C 11.3137 2 14 4.6863 14 8 Z";
        let c = filled(circle, 16, Rule::NonZero);
        let want = std::f64::consts::PI * 36.0;
        assert!((area(&c) - want).abs() < 0.3, "{} and {want}", area(&c));
        // The same on all four sides.
        for i in 0..16 {
            assert!(c[i].abs_diff(c[15 * 16 + i]) <= 1, "top and bottom at {i}");
            assert!(c[2 * 16 + i].abs_diff(c[i * 16 + 2]) <= 6, "turned at {i}");
        }
    }

    #[test]
    fn the_two_rules_differ_where_a_path_covers_twice() {
        let twice = "M 1 1 L 11 1 L 11 11 L 1 11 Z M 4 4 L 8 4 L 8 8 L 4 8 Z";
        assert_eq!(area(&filled(twice, 12, Rule::NonZero)), 100.0);
        assert_eq!(area(&filled(twice, 12, Rule::EvenOdd)), 84.0);
        let turned = "M 1 1 L 11 1 L 11 11 L 1 11 Z M 4 4 L 4 8 L 8 8 L 8 4 Z";
        assert_eq!(
            area(&filled(turned, 12, Rule::NonZero)),
            84.0,
            "a hole drawn the other way round"
        );
    }

    #[test]
    fn a_shape_past_the_edge_is_cut() {
        let c = filled("M -5 -5 L 50 -5 L 50 50 L -5 50 Z", 8, Rule::NonZero);
        assert!(c.iter().all(|v| *v == 255));
    }

    #[test]
    fn a_stroke_is_as_wide_as_asked_with_round_ends() {
        let line = parse("M 4 8 L 12 8", PLAIN).expect("a path");
        let c = stroke(&line, 16, 16, 2.0);
        assert_eq!((c[6 * 16 + 8], c[7 * 16 + 8]), (0, 255));
        assert_eq!((c[8 * 16 + 8], c[9 * 16 + 8]), (255, 0));
        let want = 8.0 * 2.0 + std::f64::consts::PI;
        assert!((area(&c) - want).abs() < 0.5, "{}", area(&c));
        let dot = stroke(&parse("M 8 8 Z", PLAIN).expect("a dot"), 16, 16, 4.0);
        assert!((area(&dot) - std::f64::consts::PI * 4.0).abs() < 0.5);
    }

    #[test]
    fn path_data_is_read_as_svg_reads_it() {
        assert_eq!(
            parse("M1,2 3,4L5-6", PLAIN),
            parse("M 1 2 L 3 4 L 5 -6", PLAIN)
        );
        let two = parse("M0 0L4 0Z L 1 1", PLAIN).expect("a path");
        assert_eq!(two.len(), 2);
        assert_eq!(two[1].points[0], (0.0, 0.0), "after Z it starts over");
        for wrong in [
            "",
            "L 1 1",
            "M 1",
            "M 0 0 l 1 1",
            "M 0 0 H 4",
            "M 0 0 C 1 1 2 2",
            "hello",
        ] {
            assert_eq!(parse(wrong, PLAIN), None, "{wrong:?}");
        }
    }

    #[test]
    fn every_path_in_the_style_can_be_read_and_draws_something() {
        let palette = Palette::STANDARD;
        for (name, icon) in style::icons() {
            for layer in icon.layers {
                assert!(parse(layer.path, PLAIN).is_some(), "{name}: {}", layer.path);
            }
            for side in [12, 16, 40] {
                let mut px = vec![0u32; (side * side) as usize];
                let mut canvas = Canvas::new(&mut px, side, side).expect("a canvas");
                draw(
                    &mut canvas,
                    icon,
                    Place {
                        x: 0.0,
                        y: 0.0,
                        height: side as f32,
                        turns: 0,
                        palette: &palette,
                        given: Color::rgb(255, 255, 255),
                        opacity: 1.0,
                    },
                );
                assert!(px.iter().any(|p| p >> 24 > 200), "{name} at {side}");
            }
        }
    }

    #[test]
    fn a_blur_keeps_the_amount_and_spreads_it_evenly() {
        let (w, h) = (41usize, 41usize);
        let mut c = vec![0u8; w * h];
        for y in 15..26 {
            for x in 15..26 {
                c[y * w + x] = 255;
            }
        }
        let before = area(&c);
        blur(&mut c, w, h, 9.0);
        assert!((area(&c) - before).abs() < before * 0.03, "{}", area(&c));
        assert!(c[20 * w + 13] > 0, "it reaches outside");
        assert_eq!(c[20 * w + 4], 0, "but no further than asked");
        for i in 0..w {
            assert_eq!(c[20 * w + i], c[20 * w + (w - 1 - i)], "left and right");
            let down = c[i * w + 20];
            assert!(c[20 * w + i].abs_diff(down) <= 2, "across and down");
        }
        let still = c.clone();
        blur(&mut c, w, h, 0.0);
        assert_eq!(c, still);
    }

    #[test]
    fn a_turned_icon_points_the_other_way() {
        const LEFT: Icon = Icon {
            view: [0.0, 0.0, 10.0, 10.0],
            layers: &[Layer {
                path: "M 0 0 L 4 0 L 4 10 L 0 10 Z",
                draw: Draw::Fill(Rule::NonZero),
                paint: Paint::Flat(Tone::Given),
            }],
        };
        let palette = Palette::STANDARD;
        let corner = |turns: u8, x: usize, y: usize| {
            let mut px = vec![0u32; 100];
            let mut canvas = Canvas::new(&mut px, 10, 10).expect("a canvas");
            draw(
                &mut canvas,
                &LEFT,
                Place {
                    x: 0.0,
                    y: 0.0,
                    height: 10.0,
                    turns,
                    palette: &palette,
                    given: Color::rgb(9, 9, 9),
                    opacity: 1.0,
                },
            );
            px[y * 10 + x] != 0
        };
        assert!(corner(0, 1, 5) && !corner(0, 8, 5), "left");
        assert!(corner(1, 5, 1) && !corner(1, 5, 8), "up");
        assert!(corner(2, 8, 5) && !corner(2, 1, 5), "right");
        assert!(corner(3, 5, 8) && !corner(3, 5, 1), "down");
    }
}
