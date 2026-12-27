//! `cargo run --release --features selftest`: opens a few sites through the
//! address bar, saves what Servo drew to FERRITE_SHOTS, and quits.

use std::cell::Cell;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use servo::LoadStatus;
use winit::event_loop::EventLoopProxy;

use crate::{Browser, Event};

/// What to do, the address expected afterwards, and a name for the picture.
const STEPS: [(&str, &str, &str); 8] = [
    ("", "data:", "start"),
    ("example.com", "https://example.com/", "example"),
    ("en.wikipedia.org/wiki/Rust_(programming_language)", "https://en.wikipedia.org/", "wikipedia"),
    ("back", "https://example.com/", ""),
    ("forward", "https://en.wikipedia.org/", ""),
    ("input", "data:", ""),
    ("click", "https://example.com/?clicked", ""),
    ("rust browser engine", "https://www.google.com/", "google"),
];
/// Goes somewhere else once it has been clicked and then typed into.
const INPUT_PAGE: &str = "data:text/html,<title>Input</title><body style='height:100vh' \
    onclick='window.hit=1' onkeydown=\"if(window.hit&&event.key=='a')location='https://example.com/?clicked'\">";
const LIMIT: Duration = Duration::from_secs(20);

thread_local! {
    static AT: Cell<usize> = const { Cell::new(0) };
    static DRAWING: Cell<bool> = const { Cell::new(false) };
    static BEGAN: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub fn start(proxy: EventLoopProxy<Event>) {
    std::thread::spawn(move || {
        while proxy.send_event(Event::Tick).is_ok() {
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// Returns true when finished.
pub fn tick(browser: &Browser) -> bool {
    // Servo takes a picture later, so the page has to stay until then.
    if DRAWING.get() {
        return false;
    }
    let Some((action, expected, picture)) = STEPS.get(AT.get()).copied() else { return true };
    let Some(view) = browser.view() else { return false };
    let Some(began) = BEGAN.get() else {
        BEGAN.set(Some(Instant::now()));
        match action {
            "" => {}
            "back" => browser.handle(Event::Back),
            "forward" => browser.handle(Event::Forward),
            "input" => browser.handle(Event::Go(INPUT_PAGE.into())),
            "click" => browser.bar.click_page(),
            address => browser.bar.type_address(address),
        }
        return false;
    };
    let url = view.url().map(|u| u.to_string()).unwrap_or_default();
    let waited = began.elapsed();
    let ready = url.starts_with(expected) && view.load_status() == LoadStatus::Complete;
    if waited < Duration::from_secs(2) || (!ready && waited < LIMIT) {
        return false;
    }
    let bar_agrees = expected == "data:" || browser.bar.shown() == url;
    let short: String = url.chars().take(80).collect();
    println!(
        "{} {action:?} -> {short} ({:?}, {:.1}s, title {:?})",
        if ready && bar_agrees { "ok  " } else { "FAIL" },
        view.load_status(),
        waited.as_secs_f32(),
        view.page_title().unwrap_or_default(),
    );
    if let Some(dir) = std::env::var_os("FERRITE_SHOTS").filter(|_| !picture.is_empty()) {
        browser.bar.picture(&PathBuf::from(&dir).join(format!("{picture}-window.tiff")));
        let path = PathBuf::from(dir).join(format!("{picture}.ppm"));
        DRAWING.set(true);
        view.take_screenshot(None, move |image| {
            DRAWING.set(false);
            match image {
                Ok(image) => {
                    let mut out = format!("P6 {} {} 255\n", image.width(), image.height()).into_bytes();
                    out.extend(image.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]));
                    let _ = std::fs::File::create(path).and_then(|mut f| f.write_all(&out));
                }
                Err(e) => println!("     no picture: {e:?}"),
            }
        });
    }
    BEGAN.set(None);
    AT.set(AT.get() + 1);
    false
}
