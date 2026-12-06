//! What is drawn matches what the model hit-tests (milestone 2, review
//! focus 4). Needs a GPU; skipped (passes with a note) where there is none,
//! such as in CI.

use meniscus::{
    backend::offscreen::{FakeWindow, gpu_renderer, render_windows, scene},
    model::{Point, Region, Size},
};

const PAGE: Size = Size::new(1920.0, 1080.0);
const APP_GREY: f32 = 0.25;

fn pixel(pixels: &[u8], w: u32, p: Point) -> [u8; 4] {
    let i = ((p.y as u32 * w + p.x as u32) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

fn gpu_available() -> bool {
    match gpu_renderer() {
        Ok(_) => true,
        Err(err) => {
            eprintln!("skipping: no GPU ({err})");
            false
        }
    }
}

/// Sample points along a ray from each drop's centre and check that the
/// colour agrees with the model: app grey in the content, water (neither
/// page nor app) on the water band, page colour well outside.
fn check_scene(name: &str) {
    // Fake apps get a dark grey the water never reaches, so the two can't
    // be confused.
    let windows: Vec<FakeWindow> = scene(name, PAGE)
        .unwrap()
        .into_iter()
        .map(|w| FakeWindow {
            drop: w.drop,
            grey: APP_GREY,
        })
        .collect();
    let (w, _, pixels) = render_windows(&windows, 1.0).expect("render");
    let page_rgb = [0xfb, 0xfb, 0xfa];
    // Only check the topmost drop where drops overlap: use the last one and
    // any that nothing overlaps.
    for (index, win) in windows.iter().enumerate() {
        let d = win.drop;
        let half = d.outline_half(PAGE);
        let grey = (win.grey * 255.0).round() as i32;
        for (dx, dy) in [
            (1.0, 0.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (0.0, -1.0),
            (0.7, -0.7),
        ] {
            for t in [0.2, 0.6, 0.95, 1.08, 1.6] {
                let p = Point::new(d.centre.x + dx * half.w * t, d.centre.y + dy * half.h * t);
                if p.x < 0.0 || p.y < 0.0 || p.x >= PAGE.w || p.y >= PAGE.h {
                    continue;
                }
                // Skip points covered by a later (higher) drop or near
                // another drop's shadow.
                let covered = windows[index + 1..]
                    .iter()
                    .chain(windows[..index].iter())
                    .any(|o| {
                        let oh = o.drop.outline_half(PAGE);
                        (p.x - o.drop.centre.x).abs() < oh.w + 30.0
                            && (p.y - o.drop.centre.y).abs() < oh.h + 30.0
                    });
                if covered {
                    continue;
                }
                let px = pixel(&pixels, w, p);
                let region = d.region(p, PAGE);
                // Stay a few pixels away from edges, where anti-aliasing blends.
                let near_edge = [-3.0, 3.0].iter().any(|e: &f64| {
                    let q = Point::new(p.x + e * dx, p.y + e * dy);
                    d.region(q, PAGE) != region
                });
                if near_edge {
                    continue;
                }
                match region {
                    Region::Content => {
                        // Within a ring's width of the app's edge the water's
                        // sheen may lighten it; deeper in, the app is untouched.
                        let ring = d.ring();
                        let deep = Point::new(p.x + dx * ring, p.y + dy * ring);
                        if d.region(deep, PAGE) == Region::Content {
                            assert!(
                                (px[0] as i32 - grey).abs() <= 1,
                                "{name}: content at {p:?} is {px:?}, want grey {grey}"
                            );
                        } else {
                            assert!(
                                px[0] as i32 >= grey - 1 && px[0] == px[1],
                                "{name}: app edge at {p:?} is {px:?}, want grey {grey} or lighter"
                            );
                        }
                    }
                    Region::Water => {
                        let is_page = px[..3] == page_rgb;
                        let is_app = (px[0] as i32 - grey).abs() <= 1 && px[0] == px[1];
                        assert!(!is_page && !is_app, "{name}: water at {p:?} is {px:?}");
                    }
                    Region::Outside => {
                        // Beyond the shadow the page shows through untouched.
                        let beyond = (t - 1.0) * (half.w * dx.abs() + half.h * dy.abs());
                        if beyond > 30.0 && dy <= 0.0 {
                            assert_eq!(px[..3], page_rgb, "{name}: outside at {p:?} is {px:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn drawn_drops_match_the_model() {
    if !gpu_available() {
        return;
    }
    for name in ["one", "sizes", "spread", "puddle"] {
        check_scene(name);
    }
}
