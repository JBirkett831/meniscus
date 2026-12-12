//! How the login screen looks: the scene as shapes, bottom to top.

use super::flow::Phase;
use super::{FADE_MS, Greeter, PowerAction, SWELL_MS, Target, WRONG_MS};
use crate::model::drop::Drop;
use crate::model::motion::{Ring, ease_in, ease_out};
use crate::model::{BEAD_SIZE, Curve, Point, Size};

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Drop {
        drop: Drop,
        alpha: f32,
    },
    Bead {
        at: Point,
        size: f64,
        alpha: f32,
    },
    Ring(Ring),
    /// A thin thread (the wires' black line), faded by `alpha`: field
    /// lines and small drawn marks such as the setup screen's eye.
    Thread {
        curve: Curve,
        alpha: f32,
    },
    Text {
        text: String,
        size: f64,
        grey: f32,
        centre: Point,
        outlined: bool,
        alpha: f32,
    },
}

pub(crate) const DROP_SIDE: f64 = 300.0;
const SHAKE_MS: f64 = 450.0;
const SHAKE_PX: f64 = 14.0;
pub(crate) const RIPPLE_PX: f64 = 120.0;
pub(crate) const MAX_BEADS: usize = 16;
/// Typed beads' size and spacing.
pub(crate) const TYPED_BEAD: f64 = 0.8;
pub(crate) const TYPED_GAP: f64 = 14.0;
/// Beads of a password being checked are dimmer than ones being typed.
pub(crate) const SENT_ALPHA: f32 = 0.35;
const POWER: [PowerAction; 3] = [
    PowerAction::Sleep,
    PowerAction::Restart,
    PowerAction::ShutDown,
];

pub(crate) fn drop_centre(page: Size) -> Point {
    Point::new(page.w / 2.0, page.h / 2.0 + 40.0)
}

/// How far a wrong answer has pushed what shakes, `ms` into the shake.
pub(crate) fn shake_offset(ms: f64) -> f64 {
    let t = clamp01(ms / SHAKE_MS);
    SHAKE_PX * (6.0 * std::f64::consts::PI * t).sin() * (1.0 - t)
}

/// The power bead for `a`, bottom right.
pub(crate) fn power_point(a: PowerAction, page: Size) -> Point {
    let i = POWER.iter().position(|p| *p == a).unwrap_or(0);
    Point::new(page.w - 36.0 - 28.0 * (2 - i) as f64, page.h - 36.0)
}

/// The power bead under `p`, if any.
pub(crate) fn power_hit(p: Point, page: Size) -> Option<PowerAction> {
    POWER.into_iter().find(|a| {
        let c = power_point(*a, page);
        (c.x - p.x).hypot(c.y - p.y) <= BEAD_SIZE
    })
}

/// The power row: three beads, the armed one bigger, with the hovered or
/// armed one's name above it.
pub(crate) fn power_shapes(
    hover: Option<PowerAction>,
    armed: Option<PowerAction>,
    page: Size,
    alpha: f32,
) -> Vec<Shape> {
    let mut out = Vec::new();
    for a in POWER {
        let p = power_point(a, page);
        out.push(Shape::Bead {
            at: p,
            size: if armed == Some(a) { 1.6 } else { 1.0 },
            alpha,
        });
        let label = if armed == Some(a) {
            Some(armed_name(a))
        } else if hover == Some(a) {
            Some(power_name(a))
        } else {
            None
        };
        if let Some(l) = label {
            out.push(Shape::Text {
                text: l.to_string(),
                size: 14.0,
                grey: 0.35,
                centre: Point::new(p.x, p.y - 26.0),
                outlined: true,
                alpha,
            });
        }
    }
    out
}

fn power_name(a: PowerAction) -> &'static str {
    match a {
        PowerAction::Sleep => "Sleep",
        PowerAction::Restart => "Restart",
        PowerAction::ShutDown => "Shut down",
    }
}

fn armed_name(a: PowerAction) -> &'static str {
    match a {
        PowerAction::Sleep => "Sleep?",
        PowerAction::Restart => "Restart?",
        PowerAction::ShutDown => "Shut down?",
    }
}

pub fn target_point(g: &Greeter, t: Target, page: Size) -> Point {
    match t {
        Target::User(i) => {
            let n = g.users.len() as f64;
            Point::new(
                page.w / 2.0 + (i as f64 - (n - 1.0) / 2.0) * 40.0,
                page.h - 48.0,
            )
        }
        Target::Session(i) => Point::new(36.0 + 28.0 * i as f64, page.h - 36.0),
        Target::Power(a) => power_point(a, page),
    }
}

/// Every bead you can point at, in the order they are drawn.
fn targets(g: &Greeter) -> Vec<Target> {
    let mut v = Vec::new();
    if g.users.len() >= 2 {
        v.extend((0..g.users.len()).map(Target::User));
    }
    if !g.locking {
        v.extend((0..g.sessions.len()).map(Target::Session));
    }
    v.extend(POWER.iter().map(|a| Target::Power(*a)));
    v
}

pub fn hit(g: &Greeter, p: Point, page: Size) -> Option<Target> {
    targets(g).into_iter().find(|t| {
        let c = target_point(g, *t, page);
        (c.x - p.x).hypot(c.y - p.y) <= BEAD_SIZE
    })
}

fn clamp01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

pub fn scene(g: &Greeter, page: Size, now: u64) -> Vec<Shape> {
    let ms = |t: Option<u64>| t.map(|t| now.saturating_sub(t) as f64);
    let mut out = Vec::new();
    let mut centre = drop_centre(page);
    let mut side = DROP_SIDE;
    let mut drop_alpha = 1.0f32;
    let mut rest_alpha = 1.0f32;
    if let Some(m) = ms(g.started_at) {
        let (swell, fade) = (SWELL_MS as f64, FADE_MS as f64);
        if m >= swell + fade {
            return out;
        }
        let diameter = page.w.hypot(page.h) + 40.0;
        side += (diameter - DROP_SIDE) * ease_in(clamp01(m / swell));
        rest_alpha = (1.0 - clamp01(m / 200.0)) as f32;
        drop_alpha = (1.0 - clamp01((m - swell) / fade)) as f32;
    }
    let mut ring = None;
    if let Some(m) = ms(g.wrong_at)
        && m < WRONG_MS as f64
    {
        centre.x += shake_offset(m);
        ring = Some(clamp01(m / WRONG_MS as f64));
    }
    let mut drop = Drop::new(centre, Size::new(side, side));
    drop.round = true;
    out.push(Shape::Drop {
        drop,
        alpha: drop_alpha,
    });
    if let Some(t) = ring {
        let rim = drop.outline_half(page).w;
        out.push(Shape::Ring(Ring {
            centre,
            radius: rim + RIPPLE_PX * ease_out(t),
            strength: 1.0 - t,
        }));
    }

    let mut text = |t: &str, size: f64, grey: f32, at: Point, outlined: bool| {
        out.push(Shape::Text {
            text: t.to_string(),
            size,
            grey,
            centre: at,
            outlined,
            alpha: rest_alpha,
        });
    };
    // Clock above the drop.
    let top = DROP_SIDE / 2.0 + Drop::new(centre, Size::new(DROP_SIDE, DROP_SIDE)).ring();
    let top = drop_centre(page).y - top;
    text(
        &g.clock.time,
        64.0,
        0.0,
        Point::new(page.w / 2.0, top - 96.0),
        false,
    );
    text(
        &g.clock.date,
        20.0,
        0.35,
        Point::new(page.w / 2.0, top - 44.0),
        false,
    );
    // Inside the drop.
    let c = centre;
    text(
        &g.users[g.user].display,
        22.0,
        0.1,
        Point::new(c.x, c.y - 48.0),
        false,
    );
    if let Phase::Prompt { text: p, .. } = &g.flow.phase {
        text(p, 15.0, 0.4, Point::new(c.x, c.y - 18.0), false);
    }
    if let Some(note) = &g.flow.note {
        text(note, 15.0, 0.4, Point::new(c.x, c.y + 56.0), false);
    }
    let field = Point::new(c.x, c.y + 8.0);
    if let Some(shown) = g.flow.shown_text()
        && !shown.is_empty()
    {
        text(shown, 18.0, 0.1, field, false);
    }
    // While greetd checks, what was sent stays as dimmed beads.
    let (n, alpha) = match g.flow.sent_len() {
        0 => (g.flow.typed_len(), rest_alpha),
        sent => (sent, rest_alpha * SENT_ALPHA),
    };
    let n = n.min(MAX_BEADS);
    if g.flow.shown_text().is_none() {
        for i in 0..n {
            out.push(Shape::Bead {
                at: Point::new(
                    c.x + (i as f64 - (n as f64 - 1.0) / 2.0) * TYPED_GAP,
                    field.y,
                ),
                size: TYPED_BEAD,
                alpha,
            });
        }
    }

    // Bottom rows.
    let name = |out: &mut Vec<Shape>, t: &str, size: f64, grey: f32, at: Point, o: bool| {
        out.push(Shape::Text {
            text: t.to_string(),
            size,
            grey,
            centre: at,
            outlined: o,
            alpha: rest_alpha,
        });
    };
    let bead = |out: &mut Vec<Shape>, t: Target, size: f64| {
        out.push(Shape::Bead {
            at: target_point(g, t, page),
            size,
            alpha: rest_alpha,
        });
    };
    if g.users.len() >= 2 {
        for i in 0..g.users.len() {
            bead(
                &mut out,
                Target::User(i),
                if i == g.user { 1.6 } else { 1.0 },
            );
        }
        if let Some(Target::User(i)) = g.hover
            && let Some(u) = g.users.get(i)
        {
            let p = target_point(g, Target::User(i), page);
            name(
                &mut out,
                &u.display,
                15.0,
                0.35,
                Point::new(p.x, p.y - 26.0),
                true,
            );
        }
    }
    // The lock screen has nothing to choose but the power beads.
    if !g.locking {
        for i in 0..g.sessions.len() {
            bead(
                &mut out,
                Target::Session(i),
                if i == g.session { 1.4 } else { 1.0 },
            );
        }
        let row_end = target_point(g, Target::Session(g.sessions.len() - 1), page);
        let chosen = &g.sessions[g.session].name;
        name(
            &mut out,
            chosen,
            14.0,
            0.35,
            Point::new(
                row_end.x + 20.0 + chosen.chars().count() as f64 * 7.0 / 2.0,
                row_end.y,
            ),
            false,
        );
        if let Some(Target::Session(i)) = g.hover
            && i != g.session
            && let Some(s) = g.sessions.get(i)
        {
            let p = target_point(g, Target::Session(i), page);
            name(
                &mut out,
                &s.name,
                14.0,
                0.35,
                Point::new(p.x, p.y - 24.0),
                true,
            );
        }
    }
    let armed = g
        .armed
        .filter(|(_, t)| now.saturating_sub(*t) < super::ARM_MS)
        .map(|(a, _)| a);
    let hover = match g.hover {
        Some(Target::Power(a)) => Some(a),
        _ => None,
    };
    out.extend(power_shapes(hover, armed, page, rest_alpha));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::greeter::flow::Key;
    use crate::model::greeter::memory::Remembered;
    use crate::model::greeter::protocol::{ErrorType, Response};
    use crate::model::greeter::sessions::Session;
    use crate::model::greeter::users::User;

    const PAGE: Size = Size::new(1920.0, 1080.0);

    fn user(n: &str, d: &str) -> User {
        User {
            name: n.into(),
            display: d.into(),
            uid: 1000,
        }
    }
    fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            name: id.into(),
            argv: vec![],
            desktop_names: String::new(),
        }
    }
    fn greeter(users: usize) -> Greeter {
        let us = (0..users)
            .map(|i| {
                if i == 0 {
                    user("safyre", "Safyre")
                } else {
                    user(&format!("u{i}"), &format!("User {i}"))
                }
            })
            .collect();
        Greeter::new(
            us,
            vec![session("safyre"), session("niri")],
            &Remembered::default(),
        )
        .unwrap()
    }
    fn drops(s: &[Shape]) -> Vec<(Drop, f32)> {
        s.iter()
            .filter_map(|x| match x {
                Shape::Drop { drop, alpha } => Some((*drop, *alpha)),
                _ => None,
            })
            .collect()
    }
    fn text<'a>(s: &'a [Shape], t: &str) -> Option<(&'a Point, f32)> {
        s.iter().find_map(|x| match x {
            Shape::Text {
                text,
                centre,
                alpha,
                ..
            } if text == t => Some((centre, *alpha)),
            _ => None,
        })
    }
    fn beads(s: &[Shape]) -> Vec<(Point, f64)> {
        s.iter()
            .filter_map(|x| match x {
                Shape::Bead { at, size, .. } => Some((*at, *size)),
                _ => None,
            })
            .collect()
    }
    fn rings(s: &[Shape]) -> usize {
        s.iter().filter(|x| matches!(x, Shape::Ring(_))).count()
    }

    #[test]
    fn one_drop_in_the_middle_with_the_name_and_clock_above() {
        let mut g = greeter(1);
        g.clock.time = "3:42 PM".into();
        g.clock.date = "Wednesday 9 December".into();
        let s = scene(&g, PAGE, 0);
        let d = drops(&s);
        assert_eq!(d.len(), 1);
        assert!(d[0].0.round);
        assert_eq!(d[0].0.centre, Point::new(960.0, 580.0));
        assert_eq!(d[0].0.content, Size::new(300.0, 300.0));
        let (name, _) = text(&s, "Safyre").unwrap();
        assert!(name.y > 430.0 && name.y < 730.0);
        let top = 580.0 - d[0].0.outline_half(PAGE).h;
        assert!(text(&s, "3:42 PM").unwrap().0.y < top);
        assert!(text(&s, "Wednesday 9 December").unwrap().0.y < top);
        assert_eq!(beads(&s).len(), 5, "only the session row and power row");
        assert!(beads(&s).iter().all(|(p, _)| p.y == 1044.0));
    }

    #[test]
    fn the_lock_screen_shows_no_session_row() {
        let u = user("safyre", "Safyre");
        let g = Greeter::for_lock(u);
        let s = scene(&g, PAGE, 0);
        assert_eq!(beads(&s).len(), 3, "only the power row");
        assert!(text(&s, "Unlock").is_none());
        assert!(text(&s, "Safyre").is_some(), "the name above the drop");
    }

    #[test]
    fn typed_characters_are_beads_not_letters() {
        let mut g = greeter(1);
        for c in "hunte".chars() {
            g.key(Key::Char(c), 0);
        }
        let s = scene(&g, PAGE, 0);
        let field: Vec<_> = beads(&s)
            .into_iter()
            .filter(|(p, _)| (p.y - 588.0).abs() < 1.0)
            .collect();
        assert_eq!(field.len(), 5);
        assert!(field.iter().all(|(_, size)| *size == 0.8));
        assert!((field[1].0.x - field[0].0.x - 14.0).abs() < 1e-9);
        assert!((field[0].0.x + field[4].0.x - 1920.0).abs() < 1e-9);
        for x in &s {
            if let Shape::Text { text, .. } = x {
                assert!(!"hunte".contains(text.as_str()) || text.is_empty());
            }
        }
        for c in "abcdefghijklmnopqrstuvwxyz".chars() {
            g.key(Key::Char(c), 0);
        }
        let n = beads(&scene(&g, PAGE, 0))
            .iter()
            .filter(|(p, _)| (p.y - 588.0).abs() < 1.0)
            .count();
        assert_eq!(n, 16);
    }

    #[test]
    fn beads_stay_dimmed_while_the_password_is_checked() {
        let field = |s: &[Shape]| -> Vec<(Point, f32)> {
            s.iter()
                .filter_map(|x| match x {
                    Shape::Bead { at, alpha, .. } if (at.y - 588.0).abs() < 1.0 => {
                        Some((*at, *alpha))
                    }
                    _ => None,
                })
                .collect()
        };
        let mut g = greeter(1);
        for c in "hunter2".chars() {
            g.key(Key::Char(c), 0);
        }
        let typed = field(&scene(&g, PAGE, 0));
        assert!(typed.iter().all(|(_, a)| *a == 1.0));
        g.key(Key::Enter, 0);
        assert_eq!(g.flow.phase, Phase::Checking);
        let checking = field(&scene(&g, PAGE, 0));
        assert_eq!(checking.len(), 7);
        assert!(checking.iter().all(|(_, a)| *a == SENT_ALPHA));
        let at = |v: &[(Point, f32)]| v.iter().map(|(p, _)| *p).collect::<Vec<_>>();
        assert_eq!(at(&checking), at(&typed));
        // a wrong password takes them away
        g.reply(
            Response::Error {
                error_type: ErrorType::AuthError,
                description: String::new(),
            },
            0,
        );
        assert!(field(&scene(&g, PAGE, 0)).is_empty());
    }

    #[test]
    fn many_users_get_beads_along_the_bottom() {
        let g = greeter(3);
        let s = scene(&g, PAGE, 0);
        let row: Vec<_> = beads(&s)
            .into_iter()
            .filter(|(p, _)| p.y == 1032.0)
            .collect();
        assert_eq!(row.len(), 3);
        assert_eq!(row.iter().filter(|(_, s)| *s == 1.6).count(), 1);
        assert_eq!(row.iter().filter(|(_, s)| *s == 1.0).count(), 2);
        assert_eq!(row[1].0.x - row[0].0.x, 40.0);
        assert_eq!(row[0].0.x + row[2].0.x, 1920.0);
        assert_eq!(
            hit(&g, target_point(&g, Target::User(2), PAGE), PAGE),
            Some(Target::User(2))
        );
    }

    #[test]
    fn sessions_sit_bottom_left_and_power_bottom_right() {
        let g = greeter(1);
        assert_eq!(
            target_point(&g, Target::Session(0), PAGE),
            Point::new(36.0, 1044.0)
        );
        let p = target_point(&g, Target::Session(1), PAGE);
        assert_eq!(p, Point::new(64.0, 1044.0));
        assert_eq!(hit(&g, p, PAGE), Some(Target::Session(1)));
        let sd = target_point(&g, Target::Power(PowerAction::ShutDown), PAGE);
        assert_eq!(sd.x, 1884.0);
        assert_eq!(
            target_point(&g, Target::Power(PowerAction::Sleep), PAGE).x,
            1828.0
        );
        assert_eq!(
            hit(&g, sd, PAGE),
            Some(Target::Power(PowerAction::ShutDown))
        );
        assert_eq!(hit(&g, Point::new(900.0, 300.0), PAGE), None);
    }

    #[test]
    fn hover_and_armed_names() {
        let mut g = greeter(1);
        g.hover = Some(Target::Power(PowerAction::Restart));
        assert!(text(&scene(&g, PAGE, 0), "Restart").is_some());
        g.choose(Target::Power(PowerAction::ShutDown), 0);
        let s = scene(&g, PAGE, 10);
        assert!(text(&s, "Shut down?").is_some());
        assert!(beads(&s).iter().any(|(_, z)| *z == 1.6));
        g.hover = Some(Target::Session(1));
        let s = scene(&g, PAGE, 10);
        assert!(
            s.iter()
                .any(|x| matches!(x, Shape::Text { text, outlined: true, .. } if text == "niri"))
        );
        assert!(
            s.iter().any(
                |x| matches!(x, Shape::Text { text, outlined: false, .. } if text == "safyre")
            )
        );
    }

    #[test]
    fn prompts_notes_and_visible_echo() {
        let mut g = greeter(1);
        g.key(Key::Char('a'), 0);
        g.key(Key::Enter, 0);
        g.reply(
            Response::AuthMessage {
                auth_message_type: crate::model::greeter::protocol::AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            0,
        );
        g.reply(
            Response::AuthMessage {
                auth_message_type: crate::model::greeter::protocol::AuthMessageType::Visible,
                auth_message: "Code:".into(),
            },
            0,
        );
        assert!(matches!(g.flow.phase, Phase::Prompt { echo: true, .. }));
        g.key(Key::Char('7'), 0);
        let s = scene(&g, PAGE, 0);
        assert!(text(&s, "Code:").is_some());
        assert_eq!(text(&s, "7").unwrap().0.y, 588.0);
        assert!(
            beads(&s).iter().all(|(p, _)| p.y > 1000.0),
            "no beads for echo"
        );
    }

    #[test]
    fn wrong_password_shakes_and_ripples_then_rests() {
        let mut g = greeter(1);
        g.key(Key::Char('a'), 0);
        g.key(Key::Enter, 0);
        g.reply(
            Response::Error {
                error_type: ErrorType::AuthError,
                description: String::new(),
            },
            1000,
        );
        let s = scene(&g, PAGE, 1100);
        assert_ne!(drops(&s)[0].0.centre.x, 960.0);
        assert_eq!(text(&s, "Safyre").unwrap().0.x, drops(&s)[0].0.centre.x);
        assert_eq!(rings(&s), 1);
        let s = scene(&g, PAGE, 1000 + 700);
        assert_eq!(drops(&s)[0].0.centre.x, 960.0);
        assert_eq!(rings(&s), 0);
        let s = scene(&g, PAGE, 1000 + 500);
        assert_eq!(drops(&s)[0].0.centre.x, 960.0);
        assert_eq!(rings(&s), 1);
    }

    #[test]
    fn right_password_swells_then_fades_to_nothing() {
        let mut g = greeter(1);
        g.clock.time = "3:42 PM".into();
        g.started_at = Some(5000);
        let s = scene(&g, PAGE, 5250);
        assert!(drops(&s)[0].0.content.w > 300.0);
        assert_eq!(text(&s, "3:42 PM").unwrap().1, 0.0);
        let s = scene(&g, PAGE, 5000 + SWELL_MS);
        let diag = (1920f64.hypot(1080.0)) + 40.0;
        assert!((drops(&s)[0].0.content.w - diag).abs() < 1.0);
        assert_eq!(drops(&s)[0].1, 1.0);
        let s = scene(&g, PAGE, 5000 + SWELL_MS + FADE_MS / 2);
        let a = drops(&s)[0].1;
        assert!(a > 0.0 && a < 1.0);
        let s = scene(&g, PAGE, 5800);
        assert!(drops(&s).iter().all(|(_, a)| *a == 0.0));
        assert!(!s.iter().any(|x| matches!(x, Shape::Bead { .. })));
    }

    #[test]
    fn animating_until_the_motion_ends() {
        let mut g = greeter(1);
        g.wrong_at = Some(1000);
        assert!(g.animating(1300));
        assert!(!g.animating(1000 + WRONG_MS + 100));
    }
}
