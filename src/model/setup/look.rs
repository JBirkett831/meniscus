//! How the first-start setup looks: the login screen's page, drop, type and
//! motion, holding the Wi-Fi networks or the name and password fields.
//!
//! The only words are `your name`, `password` and `not now` (and the power
//! beads' names, from the login screen). The eye, the finish arrow and the
//! lock are drawn with the wires' thread and a bead, never with letters.

use super::account::valid_display;
use super::flow::{Field, RISE_MS, SHAKE_MS, Setup, SetupTarget, ShakeWhat, Stage};
use super::protocol::Network;
use crate::model::greeter::look::{
    DROP_SIDE, MAX_BEADS, RIPPLE_PX, SENT_ALPHA, Shape, TYPED_BEAD, TYPED_GAP, drop_centre,
    power_shapes, shake_offset,
};
use crate::model::greeter::{ARM_MS, FADE_MS, PowerAction, SWELL_MS};
use crate::model::motion::{Ring, ease_in, ease_out};
use crate::model::{Curve, Drop, Point, Size};

// The name drop, from the drop's centre: two fields, the eye at the right
// of the password, and the finish arrow under them.
const NAME_Y: f64 = -60.0;
const PASSWORD_Y: f64 = -2.0;
/// A field's line, this far under its words, and half as long (one
/// thread piece: longer ones are drawn in overlapping pieces).
const LINE_BELOW: f64 = 24.0;
const LINE_HALF: f64 = 78.0;
const EYE_X: f64 = 108.0;
const FINISH_Y: f64 = 64.0;
/// What a field holds: the name as the login screen shows it, the shown
/// password a little smaller; the placeholder words smaller and faint.
const NAME_SIZE: f64 = 22.0;
const SHOWN_SIZE: f64 = 18.0;
const WORD_SIZE: f64 = 18.0;
const WORD_GREY: f32 = 0.62;
const INK_GREY: f32 = 0.1;
/// The longest name or shown password drawn (its end is kept).
const NAME_CHARS: usize = 15;
const SHOWN_CHARS: usize = 18;
/// Beads that fit on a field's line.
const FIELD_BEADS: usize = (2.0 * LINE_HALF / TYPED_GAP) as usize;
/// Lines: the field being typed in, the other one.
const LINE_FOCUS: f32 = 0.42;
const LINE_REST: f32 = 0.14;
/// The marks: the eye, the arrow when finishing would work, and when not.
const MARK: f32 = 0.5;
const MARK_READY: f32 = 0.8;
const MARK_WAIT: f32 = 0.3;

// The Wi-Fi networks: small drops in rows of four, strongest first, each
// with its name under it and a lock in it when secured.
const MAX_NETWORKS: usize = 8;
const PER_ROW: usize = 4;
const CELL_W: f64 = 190.0;
const ROW_H: f64 = 124.0;
const NET_NAME_BELOW: f64 = 46.0;
const NET_NAME_SIZE: f64 = 15.0;
const NET_NAME_GREY: f32 = 0.25;
const NET_NAME_CHARS: usize = 18;
const NOT_NOW_BELOW: f64 = 64.0;
const NOT_NOW_SIZE: f64 = 15.0;
const NOT_NOW_GREY: f32 = 0.45;
/// A network's drop grows with its signal.
const NET_SIDE: f64 = 34.0;
const NET_SIDE_SIGNAL: f64 = 24.0;
/// The chosen network's name and field, as in the login drop.
const CHOSEN_NAME_Y: f64 = -48.0;
const CHOSEN_FIELD_Y: f64 = 8.0;

/// Rising in: from this far below, each network this much after the last.
const RISE_PX: f64 = 40.0;
const RISE_STAGGER: u64 = 20;
const RISE_ONE: u64 = RISE_MS - RISE_STAGGER * (MAX_NETWORKS as u64 - 1);

fn clamp01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

/// A straight thread from `a` to `b`.
fn line(a: Point, b: Point) -> Curve {
    Curve {
        from: a,
        control: Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0),
        to: b,
    }
}

fn thread(out: &mut Vec<Shape>, curve: Curve, alpha: f32) {
    out.push(Shape::Thread { curve, alpha });
}

fn words(out: &mut Vec<Shape>, t: &str, size: f64, grey: f32, centre: Point, alpha: f32) {
    out.push(Shape::Text {
        text: t.to_string(),
        size,
        grey,
        centre,
        outlined: false,
        alpha,
    });
}

/// The last `n` characters of `t`.
fn tail(t: &str, n: usize) -> String {
    let len = t.chars().count();
    t.chars().skip(len.saturating_sub(n)).collect()
}

/// The first `n` characters of `t`, with `…` when cut.
fn head(t: &str, n: usize) -> String {
    if t.chars().count() <= n {
        t.to_string()
    } else {
        let mut s: String = t.chars().take(n - 1).collect();
        s.push('…');
        s
    }
}

/// `n` typed beads in a row centred on `at`.
fn beads(out: &mut Vec<Shape>, n: usize, at: Point, alpha: f32) {
    for i in 0..n {
        out.push(Shape::Bead {
            at: Point::new(at.x + (i as f64 - (n as f64 - 1.0) / 2.0) * TYPED_GAP, at.y),
            size: TYPED_BEAD,
            alpha,
        });
    }
}

/// The eye at `c`: open (two lids and a pupil) while the password shows,
/// closed (one lid with lashes) while it is hidden.
fn eye(out: &mut Vec<Shape>, c: Point, open: bool, alpha: f32) {
    let (w, h) = (10.0, 11.0);
    if open {
        for dy in [-h, h] {
            thread(
                out,
                Curve {
                    from: Point::new(c.x - w, c.y),
                    control: Point::new(c.x, c.y + dy),
                    to: Point::new(c.x + w, c.y),
                },
                alpha,
            );
        }
        out.push(Shape::Bead {
            at: c,
            size: 0.42,
            alpha,
        });
    } else {
        let lid = Curve {
            from: Point::new(c.x - w, c.y - 2.0),
            control: Point::new(c.x, c.y + h - 2.0),
            to: Point::new(c.x + w, c.y - 2.0),
        };
        thread(out, lid, alpha);
        for (t, dx) in [(0.22, -2.0), (0.5, 0.0), (0.78, 2.0)] {
            let p = lid.at(t);
            thread(out, line(p, Point::new(p.x + dx, p.y + 4.0)), alpha);
        }
    }
}

/// The finish arrow, pointing right, centred on `c`.
fn arrow(out: &mut Vec<Shape>, c: Point, alpha: f32) {
    let (w, head) = (12.0, 6.0);
    let tip = Point::new(c.x + w, c.y);
    thread(out, line(Point::new(c.x - w, c.y), tip), alpha);
    thread(out, line(tip, Point::new(tip.x - head, c.y - head)), alpha);
    thread(out, line(tip, Point::new(tip.x - head, c.y + head)), alpha);
}

/// A small padlock centred on `c`, drawn in thread like the eye: a
/// shackle (two legs and an arch) over the outline of its body.
fn lock(out: &mut Vec<Shape>, c: Point, alpha: f32) {
    let (w, top, bottom) = (5.0, c.y - 1.0, c.y + 6.0);
    let (leg, rise) = (3.2, 3.0);
    for dx in [-leg, leg] {
        thread(
            out,
            line(Point::new(c.x + dx, top), Point::new(c.x + dx, top - rise)),
            alpha,
        );
    }
    thread(
        out,
        Curve {
            from: Point::new(c.x - leg, top - rise),
            control: Point::new(c.x, top - rise - 2.0 * leg),
            to: Point::new(c.x + leg, top - rise),
        },
        alpha,
    );
    let corners = [
        Point::new(c.x - w, top),
        Point::new(c.x + w, top),
        Point::new(c.x + w, bottom),
        Point::new(c.x - w, bottom),
    ];
    for i in 0..4 {
        thread(out, line(corners[i], corners[(i + 1) % 4]), alpha);
    }
}

/// The networks drawn (the strongest few) and each one's drop centre.
fn network_points(networks: &[Network], page: Size) -> Vec<Point> {
    let n = networks.len().min(MAX_NETWORKS);
    let rows = n.div_ceil(PER_ROW);
    let top = drop_centre(page).y - 30.0 - (rows as f64 - 1.0) * ROW_H / 2.0;
    // Rows as even as they can be (five is three and two, not four and one).
    let mut out = Vec::with_capacity(n);
    for row in 0..rows {
        let in_row = n / rows + usize::from(row < n % rows);
        for col in 0..in_row {
            out.push(Point::new(
                page.w / 2.0 + (col as f64 - (in_row as f64 - 1.0) / 2.0) * CELL_W,
                top + row as f64 * ROW_H,
            ));
        }
    }
    out
}

fn net_side(n: &Network) -> f64 {
    NET_SIDE + NET_SIDE_SIGNAL * f64::from(n.signal.min(100)) / 100.0
}

/// Where `not now` sits: under the network rows, or under the chosen
/// network's drop.
fn not_now_point(networks: &[Network], chosen: Option<usize>, page: Size) -> Point {
    let c = drop_centre(page);
    match chosen {
        Some(_) => {
            let rim = Drop::new(c, Size::new(DROP_SIDE, DROP_SIDE)).ring();
            Point::new(c.x, c.y + DROP_SIDE / 2.0 + rim + 44.0)
        }
        None => {
            let last = network_points(networks, page).last().map_or(c.y, |p| p.y);
            Point::new(c.x, last + NET_NAME_BELOW + NOT_NOW_BELOW)
        }
    }
}

/// Where `t` is drawn (at rest), if it is on screen now.
pub fn target_point(s: &Setup, t: SetupTarget, page: Size) -> Option<Point> {
    let c = drop_centre(page);
    match (&s.stage, t) {
        (Stage::Wifi { networks, chosen }, SetupTarget::NotNow) => {
            Some(not_now_point(networks, *chosen, page))
        }
        (
            Stage::Wifi {
                networks,
                chosen: None,
            },
            SetupTarget::Network(i),
        ) => network_points(networks, page).get(i).copied(),
        (Stage::Name { .. } | Stage::Creating, t) => match t {
            SetupTarget::Field(Field::Name) => Some(Point::new(c.x, c.y + NAME_Y)),
            SetupTarget::Field(Field::Password) => Some(Point::new(c.x, c.y + PASSWORD_Y)),
            SetupTarget::Eye => Some(Point::new(c.x + EYE_X, c.y + PASSWORD_Y)),
            SetupTarget::Finish => Some(Point::new(c.x, c.y + FINISH_Y)),
            _ => None,
        },
        _ => None,
    }
}

/// What is under `p`. Power beads are not setup targets: see `power_hit`.
pub fn hit(s: &Setup, p: Point, page: Size) -> Option<SetupTarget> {
    let near = |t: SetupTarget, r: f64| {
        target_point(s, t, page).is_some_and(|q| (q.x - p.x).hypot(q.y - p.y) <= r)
    };
    match &s.stage {
        Stage::Wifi { networks, chosen } => {
            let n = not_now_point(networks, *chosen, page);
            if (p.x - n.x).abs() <= 44.0 && (p.y - n.y).abs() <= 16.0 {
                return Some(SetupTarget::NotNow);
            }
            // A network's cell: its drop and the name under it.
            (0..networks.len()).map(SetupTarget::Network).find(|t| {
                target_point(s, *t, page).is_some_and(|q| {
                    (p.x - q.x).abs() <= CELL_W / 2.0 - 12.0
                        && p.y >= q.y - 34.0
                        && p.y <= q.y + NET_NAME_BELOW + 14.0
                })
            })
        }
        Stage::Name { .. } => {
            if near(SetupTarget::Eye, 16.0) {
                return Some(SetupTarget::Eye);
            }
            if near(SetupTarget::Finish, 20.0) {
                return Some(SetupTarget::Finish);
            }
            [Field::Name, Field::Password]
                .into_iter()
                .map(SetupTarget::Field)
                .find(|t| {
                    target_point(s, *t, page).is_some_and(|q| {
                        (p.x - q.x).abs() <= LINE_HALF + 8.0
                            && p.y >= q.y - 20.0
                            && p.y <= q.y + LINE_BELOW + 8.0
                    })
                })
        }
        _ => None,
    }
}

/// The power bead under `p`, laid out as on the login screen. The shell
/// arms and fires it as the login screen does.
pub fn power_hit(p: Point, page: Size) -> Option<PowerAction> {
    crate::model::greeter::look::power_hit(p, page)
}

/// How far `what` is shaken now (0 when it isn't).
fn shaken(s: &Setup, what: ShakeWhat, now: u64) -> f64 {
    match s.shake {
        Some((w, at)) if w == what && now.saturating_sub(at) < SHAKE_MS => {
            shake_offset(now.saturating_sub(at) as f64)
        }
        _ => 0.0,
    }
}

/// How far into rising in `ms` after `start` (0 = just started, 1 = there).
fn risen(now: u64, start: u64, ms: u64) -> f64 {
    ease_out(clamp01(now.saturating_sub(start) as f64 / ms as f64))
}

pub fn scene(s: &Setup, page: Size, now: u64) -> Vec<Shape> {
    let mut out = Vec::new();
    let mut rest_alpha = 1.0f32;
    match &s.stage {
        Stage::Waiting => {}
        Stage::Wifi { networks, chosen } => wifi(&mut out, s, networks, *chosen, page, now),
        Stage::Name { field, show } => name_drop(&mut out, s, Some(*field), *show, page, now),
        Stage::Creating => name_drop(&mut out, s, None, false, page, now),
        Stage::Created { .. } => {
            // The login screen's right password: swell, then fade.
            let m = now.saturating_sub(s.since()) as f64;
            let (swell, fade) = (SWELL_MS as f64, FADE_MS as f64);
            if m >= swell + fade {
                return out;
            }
            let diameter = page.w.hypot(page.h) + 40.0;
            let side = DROP_SIDE + (diameter - DROP_SIDE) * ease_in(clamp01(m / swell));
            let mut drop = Drop::new(drop_centre(page), Size::new(side, side));
            drop.round = true;
            out.push(Shape::Drop {
                drop,
                alpha: (1.0 - clamp01((m - swell) / fade)) as f32,
            });
            rest_alpha = (1.0 - clamp01(m / 200.0)) as f32;
        }
    }
    let armed = s
        .power_armed
        .filter(|(_, t)| now.saturating_sub(*t) < ARM_MS)
        .map(|(a, _)| a);
    out.extend(power_shapes(s.power_hover, armed, page, rest_alpha));
    out
}

/// The name drop. `field` is the one being typed in (`None` while the
/// account is being made: then everything is dimmed, as the login
/// screen's beads are while a password is checked).
fn name_drop(
    out: &mut Vec<Shape>,
    s: &Setup,
    field: Option<Field>,
    show: bool,
    page: Size,
    now: u64,
) {
    // Rise in, unless the stage came back with a shake (a refused account).
    let fresh = !s.shake.is_some_and(|(_, at)| at >= s.since());
    let t = if fresh {
        risen(now, s.since(), RISE_MS)
    } else {
        1.0
    };
    let alpha = t as f32;
    let mut c = drop_centre(page);
    c.y += RISE_PX * (1.0 - t);
    let mut drop = Drop::new(c, Size::new(DROP_SIDE, DROP_SIDE));
    drop.round = true;
    out.push(Shape::Drop { drop, alpha });
    let ink = if field.is_some() {
        alpha
    } else {
        alpha * SENT_ALPHA
    };

    // Your name.
    let dx = shaken(s, ShakeWhat::Field(Field::Name), now);
    let at = Point::new(c.x + dx, c.y + NAME_Y);
    let name = s.shown_name();
    if name.is_empty() {
        words(out, "your name", WORD_SIZE, WORD_GREY, at, ink);
    } else {
        words(out, &tail(name, NAME_CHARS), NAME_SIZE, INK_GREY, at, ink);
    }
    field_line(out, at, field == Some(Field::Name), ink);

    // Password: beads, or the letters while the eye is open.
    let dx = shaken(s, ShakeWhat::Field(Field::Password), now);
    let at = Point::new(c.x + dx, c.y + PASSWORD_Y);
    match (s.password_len(), s.shown_password()) {
        (0, _) => words(out, "password", WORD_SIZE, WORD_GREY, at, ink),
        (_, Some(p)) if show => words(out, &tail(p, SHOWN_CHARS), SHOWN_SIZE, INK_GREY, at, ink),
        (n, _) => beads(out, n.min(FIELD_BEADS), at, ink),
    }
    field_line(out, at, field == Some(Field::Password), ink);

    eye(
        out,
        Point::new(c.x + EYE_X, c.y + PASSWORD_Y),
        show,
        ink * MARK,
    );
    let ready = valid_display(s.shown_name()) && s.password_len() > 0;
    arrow(
        out,
        Point::new(c.x, c.y + FINISH_Y),
        ink * if ready { MARK_READY } else { MARK_WAIT },
    );
}

/// The line under a field's words at `at`: darker under the one being
/// typed in.
fn field_line(out: &mut Vec<Shape>, at: Point, focus: bool, alpha: f32) {
    let y = at.y + LINE_BELOW;
    thread(
        out,
        line(
            Point::new(at.x - LINE_HALF, y),
            Point::new(at.x + LINE_HALF, y),
        ),
        alpha * if focus { LINE_FOCUS } else { LINE_REST },
    );
}

fn wifi(
    out: &mut Vec<Shape>,
    s: &Setup,
    networks: &[Network],
    chosen: Option<usize>,
    page: Size,
    now: u64,
) {
    let shake = shaken(s, ShakeWhat::Network, now);
    if let Some(i) = chosen
        && let Some(n) = networks.get(i)
    {
        // The chosen network as the login drop, with the login screen's
        // wrong-password motion.
        let mut c = drop_centre(page);
        c.x += shake;
        let mut drop = Drop::new(c, Size::new(DROP_SIDE, DROP_SIDE));
        drop.round = true;
        out.push(Shape::Drop { drop, alpha: 1.0 });
        if let Some((ShakeWhat::Network, at)) = s.shake
            && now.saturating_sub(at) < SHAKE_MS
        {
            let t = clamp01(now.saturating_sub(at) as f64 / SHAKE_MS as f64);
            out.push(Shape::Ring(Ring {
                centre: c,
                radius: drop.outline_half(page).w + RIPPLE_PX * ease_out(t),
                strength: 1.0 - t,
            }));
        }
        words(
            out,
            &head(&n.ssid, NET_NAME_CHARS),
            NAME_SIZE,
            INK_GREY,
            Point::new(c.x, c.y + CHOSEN_NAME_Y),
            1.0,
        );
        let at = Point::new(c.x, c.y + CHOSEN_FIELD_Y);
        match s.wifi_password_len() {
            0 => words(out, "password", WORD_SIZE, WORD_GREY, at, 1.0),
            n => beads(out, n.min(MAX_BEADS), at, 1.0),
        }
        words(
            out,
            "not now",
            NOT_NOW_SIZE,
            NOT_NOW_GREY,
            not_now_point(networks, chosen, page),
            1.0,
        );
        return;
    }
    let points = network_points(networks, page);
    let mut last = 1.0;
    for (i, (n, p)) in networks.iter().zip(&points).enumerate() {
        let t = risen(now, s.since() + RISE_STAGGER * i as u64, RISE_ONE);
        let alpha = t as f32;
        let c = Point::new(p.x + shake, p.y + RISE_PX * (1.0 - t));
        let side = net_side(n);
        let mut drop = Drop::new(c, Size::new(side, side));
        drop.round = true;
        out.push(Shape::Drop { drop, alpha });
        if n.secured {
            lock(out, c, alpha * MARK);
        }
        words(
            out,
            &head(&n.ssid, NET_NAME_CHARS),
            NET_NAME_SIZE,
            NET_NAME_GREY,
            Point::new(c.x, c.y + NET_NAME_BELOW),
            alpha,
        );
        last = alpha;
    }
    words(
        out,
        "not now",
        NOT_NOW_SIZE,
        NOT_NOW_GREY,
        not_now_point(networks, None, page),
        last,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Drop;
    use crate::model::greeter::flow::Key;
    use crate::model::greeter::{FADE_MS, SWELL_MS};
    use crate::model::setup::flow::{RISE_MS, ShakeWhat, Stage};
    use crate::model::setup::protocol::{Network, SetupResponse};

    const PAGE: Size = Size::new(1920.0, 1080.0);
    /// Long after any stage rose in.
    const LATER: u64 = 10_000;

    fn net(ssid: &str, secured: bool, signal: u8) -> Network {
        Network {
            ssid: ssid.into(),
            secured,
            signal,
        }
    }

    fn name_stage() -> Setup {
        let (mut s, _) = Setup::new();
        s.reply(SetupResponse::Status { online: true }, 0);
        s
    }

    fn wifi_stage() -> Setup {
        let (mut s, _) = Setup::new();
        s.reply(SetupResponse::Status { online: false }, 0);
        s.reply(
            SetupResponse::Networks {
                list: vec![
                    net("Home-5G", true, 90),
                    net("Cafe", false, 60),
                    net("Neighbour", true, 40),
                    net("Library", false, 30),
                    net("Upstairs", true, 20),
                ],
            },
            0,
        );
        s
    }

    fn type_str(s: &mut Setup, text: &str, now: u64) {
        for c in text.chars() {
            s.key(Key::Char(c), now);
        }
    }

    fn drops(v: &[Shape]) -> Vec<(Drop, f32)> {
        v.iter()
            .filter_map(|x| match x {
                Shape::Drop { drop, alpha } => Some((*drop, *alpha)),
                _ => None,
            })
            .collect()
    }

    fn text<'a>(v: &'a [Shape], t: &str) -> Option<&'a Point> {
        v.iter().find_map(|x| match x {
            Shape::Text { text, centre, .. } if text == t => Some(centre),
            _ => None,
        })
    }

    fn words(v: &[Shape]) -> Vec<String> {
        v.iter()
            .filter_map(|x| match x {
                Shape::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Threads drawn within `r` of `p` (any end or the middle).
    fn threads_near(v: &[Shape], p: Point, r: f64) -> usize {
        v.iter()
            .filter(|x| match x {
                Shape::Thread { curve, .. } => [curve.from, curve.at(0.5), curve.to]
                    .iter()
                    .any(|q| (q.x - p.x).hypot(q.y - p.y) <= r),
                _ => false,
            })
            .count()
    }

    /// Beads in the row at height `y` (in the middle of the page, or the
    /// power row's at its height).
    fn beads_at(v: &[Shape], y: f64) -> Vec<Point> {
        v.iter()
            .filter_map(|x| match x {
                Shape::Bead { at, .. }
                    if (at.y - y).abs() < 1.0 && (y > 1000.0 || (at.x - 960.0).abs() < 100.0) =>
                {
                    Some(*at)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_name_drop_is_the_login_drop_with_two_faint_fields() {
        let s = name_stage();
        let v = scene(&s, PAGE, LATER);
        let d = drops(&v);
        assert_eq!(d.len(), 1);
        assert!(d[0].0.round);
        assert_eq!(d[0].0.centre, Point::new(960.0, 580.0));
        assert_eq!(d[0].0.content, Size::new(300.0, 300.0));
        let name = text(&v, "your name").unwrap();
        let password = text(&v, "password").unwrap();
        assert!(name.y < password.y);
        assert_eq!(name.x, 960.0);
        // The only words: the two fields (no clock, no title, no help).
        assert_eq!(words(&v), ["your name", "password"]);
        // Three power beads, bottom right, as on the login screen.
        assert_eq!(beads_at(&v, 1044.0).len(), 3);
    }

    #[test]
    fn typed_name_is_text_and_password_is_beads_until_the_eye_opens() {
        let mut s = name_stage();
        type_str(&mut s, "Ada", 1);
        s.key(Key::Enter, 1);
        type_str(&mut s, "hunter2", 1);
        let v = scene(&s, PAGE, LATER);
        assert!(text(&v, "your name").is_none());
        assert!(text(&v, "Ada").is_some());
        assert!(text(&v, "password").is_none());
        assert!(text(&v, "hunter2").is_none());
        let at = target_point(&s, SetupTarget::Field(Field::Password), PAGE).unwrap();
        let typed = beads_at(&v, at.y);
        assert_eq!(typed.len(), 7);
        s.click(SetupTarget::Eye, 2);
        let v = scene(&s, PAGE, LATER);
        assert_eq!(text(&v, "hunter2").map(|p| p.y), Some(at.y));
        assert!(beads_at(&v, at.y).is_empty());
    }

    #[test]
    fn hit_finds_each_name_target_where_it_is_drawn() {
        let s = name_stage();
        let v = scene(&s, PAGE, LATER);
        let name = *text(&v, "your name").unwrap();
        let password = *text(&v, "password").unwrap();
        assert_eq!(hit(&s, name, PAGE), Some(SetupTarget::Field(Field::Name)));
        assert_eq!(
            hit(&s, password, PAGE),
            Some(SetupTarget::Field(Field::Password))
        );
        for t in [SetupTarget::Eye, SetupTarget::Finish] {
            let p = target_point(&s, t, PAGE).unwrap();
            assert!(threads_near(&v, p, 14.0) >= 2, "{t:?} is drawn at {p:?}");
            assert_eq!(hit(&s, p, PAGE), Some(t));
        }
        assert_eq!(hit(&s, Point::new(300.0, 300.0), PAGE), None);
        assert_eq!(hit(&s, Point::new(960.0, 580.0 + 150.0), PAGE), None);
        // Power beads have their own hit, as on the login screen.
        let sd = Point::new(1884.0, 1044.0);
        assert_eq!(hit(&s, sd, PAGE), None);
        assert_eq!(power_hit(sd, PAGE), Some(PowerAction::ShutDown));
        assert_eq!(power_hit(Point::new(960.0, 580.0), PAGE), None);
    }

    #[test]
    fn networks_are_small_drops_strongest_first_with_not_now_under_them() {
        let s = wifi_stage();
        let v = scene(&s, PAGE, LATER);
        let d = drops(&v);
        assert_eq!(d.len(), 5);
        assert!(d.iter().all(|(d, _)| d.round && d.content.w < 80.0));
        // Strongest is biggest, and first (top left).
        assert!(d[0].0.content.w > d[4].0.content.w);
        assert!(d[0].0.centre.x < d[1].0.centre.x);
        // Even rows: three, then two.
        assert_eq!(
            d.iter()
                .filter(|(x, _)| x.centre.y == d[0].0.centre.y)
                .count(),
            3
        );
        for name in ["Home-5G", "Cafe", "Neighbour", "Library", "Upstairs"] {
            assert!(text(&v, name).is_some(), "{name}");
        }
        let not_now = *text(&v, "not now").unwrap();
        assert!(d.iter().all(|(d, _)| d.centre.y < not_now.y));
        assert_eq!(hit(&s, not_now, PAGE), Some(SetupTarget::NotNow));
        for (i, (d, _)) in d.iter().enumerate() {
            assert_eq!(hit(&s, d.centre, PAGE), Some(SetupTarget::Network(i)));
            assert_eq!(
                target_point(&s, SetupTarget::Network(i), PAGE),
                Some(d.centre)
            );
        }
        // Secured networks carry the lock mark, open ones don't.
        assert!(threads_near(&v, d[0].0.centre, 10.0) >= 2);
        assert_eq!(threads_near(&v, d[1].0.centre, 10.0), 0);
        // No eye or arrow on the network row.
        assert_eq!(target_point(&s, SetupTarget::Eye, PAGE), None);
        assert_eq!(hit(&s, Point::new(300.0, 300.0), PAGE), None);
    }

    #[test]
    fn a_chosen_secured_network_grows_into_the_password_drop() {
        let mut s = wifi_stage();
        s.click(SetupTarget::Network(0), 1);
        let v = scene(&s, PAGE, LATER);
        let d = drops(&v);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0.centre, Point::new(960.0, 580.0));
        assert_eq!(d[0].0.content, Size::new(300.0, 300.0));
        assert!(text(&v, "Home-5G").is_some());
        assert!(text(&v, "password").is_some());
        let not_now = *text(&v, "not now").unwrap();
        assert_eq!(hit(&s, not_now, PAGE), Some(SetupTarget::NotNow));
        type_str(&mut s, "pw", 2);
        let v = scene(&s, PAGE, LATER);
        assert!(text(&v, "password").is_none());
        assert_eq!(beads_at(&v, 588.0).len(), 2);
    }

    #[test]
    fn a_field_shake_moves_only_that_field() {
        let mut s = name_stage();
        type_str(&mut s, "Ada", 1);
        s.key(Key::Enter, 1);
        let at = 5000;
        s.key(Key::Enter, at); // empty password: shake it
        assert_eq!(s.shake, Some((ShakeWhat::Field(Field::Password), at)));
        let rest = scene(&s, PAGE, at + 2000);
        let mid = scene(&s, PAGE, at + 40);
        assert_eq!(drops(&mid)[0].0.centre, drops(&rest)[0].0.centre);
        assert_eq!(text(&mid, "Ada"), text(&rest, "Ada"));
        assert_ne!(text(&mid, "password"), text(&rest, "password"));
        assert_eq!(
            text(&mid, "password").unwrap().y,
            text(&rest, "password").unwrap().y
        );
        // The name field's line stays; something near the password line moved.
        let name = *text(&rest, "Ada").unwrap();
        assert_eq!(
            threads_near(&mid, Point::new(name.x, name.y + LINE_BELOW), 4.0),
            threads_near(&rest, Point::new(name.x, name.y + LINE_BELOW), 4.0)
        );
        assert!(!mid.iter().any(|x| matches!(x, Shape::Ring(_))));
    }

    #[test]
    fn a_network_shake_moves_its_drop_and_ripples_like_a_wrong_login() {
        let mut s = wifi_stage();
        s.click(SetupTarget::Network(0), 1);
        let at = 5000;
        s.key(Key::Enter, at); // no password typed: shake
        assert_eq!(s.shake, Some((ShakeWhat::Network, at)));
        let mid = scene(&s, PAGE, at + 40);
        let rest = scene(&s, PAGE, at + 2000);
        assert_ne!(drops(&mid)[0].0.centre.x, 960.0);
        assert_eq!(drops(&rest)[0].0.centre.x, 960.0);
        assert!(mid.iter().any(|x| matches!(x, Shape::Ring(_))));
        assert_eq!(text(&mid, "not now"), text(&rest, "not now"));
    }

    #[test]
    fn the_stage_rises_in_then_rests() {
        let s = name_stage();
        let rising = scene(&s, PAGE, RISE_MS / 3);
        let rest = scene(&s, PAGE, RISE_MS);
        assert!(drops(&rising)[0].0.centre.y > drops(&rest)[0].0.centre.y);
        assert!(drops(&rising)[0].1 < 1.0);
        assert_eq!(drops(&rest)[0].1, 1.0);
    }

    #[test]
    fn created_swells_then_fades_to_nothing() {
        let mut s = name_stage();
        type_str(&mut s, "Ada", 1);
        s.key(Key::Enter, 1);
        type_str(&mut s, "pw", 1);
        s.key(Key::Enter, 2);
        assert_eq!(s.stage, Stage::Creating);
        let v = scene(&s, PAGE, LATER);
        assert_eq!(
            drops(&v).len(),
            1,
            "the drop stays while the account is made"
        );
        s.reply(
            SetupResponse::Created {
                account: "ada".into(),
            },
            7000,
        );
        let v = scene(&s, PAGE, 7000 + SWELL_MS / 2);
        assert!(drops(&v)[0].0.content.w > 300.0);
        assert!(
            words(&v).is_empty()
                || v.iter().all(|x| match x {
                    Shape::Text { alpha, .. } => *alpha == 0.0,
                    _ => true,
                })
        );
        assert!(scene(&s, PAGE, 7000 + SWELL_MS + FADE_MS).is_empty());
        assert!(s.animating(7000 + SWELL_MS));
        assert!(!s.animating(7000 + SWELL_MS + FADE_MS));
    }

    #[test]
    fn waiting_shows_only_the_power_beads() {
        let (s, _) = Setup::new();
        let v = scene(&s, PAGE, LATER);
        assert!(drops(&v).is_empty());
        assert_eq!(beads_at(&v, 1044.0).len(), 3);
        assert_eq!(hit(&s, Point::new(960.0, 580.0), PAGE), None);
    }

    #[test]
    fn power_hover_and_armed_names_as_on_the_login_screen() {
        let mut s = name_stage();
        s.power_hover = Some(PowerAction::Restart);
        assert!(text(&scene(&s, PAGE, LATER), "Restart").is_some());
        s.power_armed = Some((PowerAction::ShutDown, LATER));
        let v = scene(&s, PAGE, LATER + 10);
        assert!(text(&v, "Shut down?").is_some());
        assert!(s.animating(LATER + 10));
    }
}
