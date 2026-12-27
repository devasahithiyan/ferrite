//! Ferrite drawing pages with Servo instead of WebKit. An experiment: one
//! window, an address bar, and back, forward and reload.

#[path = "../../src/address.rs"]
#[allow(dead_code)]
mod address;
mod bar;
mod keys;
#[cfg(feature = "selftest")]
mod selftest;
#[path = "../../src/ui.rs"]
#[allow(dead_code)]
mod ui;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use euclid::Scale;
use objc2::rc::Retained;
use servo::{
    Cursor, DevicePoint, EventLoopWaker, InputEvent, LoadStatus, Modifiers, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseMoveEvent, RenderingContext, Servo, ServoBuilder,
    Theme, WebView, WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode,
    WindowRenderingContext,
};
use url::Url;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton as Button, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::platform::macos::EventLoopBuilderExtMacOS;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{CursorIcon, Window, WindowId};

use bar::Bar;

/// What the toolbar, the menus and Servo ask the main loop to do.
#[derive(Debug)]
pub enum Event {
    Wake,
    Go(String),
    Back,
    Forward,
    Reload,
    #[cfg(feature = "selftest")]
    Tick,
}

/// The start page shares its look with the main browser.
fn start_page() -> Url {
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>New Tab</title><style>{}</style><body class=home><canvas></canvas><main><h1>Where to?</h1><p>This is the experimental version, which draws pages with Servo. Type an address or a search in the bar above.</p></main><script>{}</script>",
        include_str!("../../src/pages.css"),
        include_str!("../../src/filings.js"),
    );
    let encoded: String = html.bytes().map(|b| format!("%{b:02X}")).collect();
    Url::parse(&format!("data:text/html;charset=utf-8,{encoded}")).expect("a valid address")
}

/// The window and the page in it. Servo reports changes to this.
pub struct Browser {
    window: Window,
    servo: Servo,
    context: Rc<WindowRenderingContext>,
    view: RefCell<Option<WebView>>,
    bar: Retained<Bar>,
    pointer: Cell<DevicePoint>,
    modifiers: Cell<Modifiers>,
}

impl Browser {
    fn new(event_loop: &ActiveEventLoop, proxy: &EventLoopProxy<Event>) -> Rc<Browser> {
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_title("New Tab")
                    .with_theme(Some(winit::window::Theme::Dark))
                    .with_inner_size(LogicalSize::new(1180.0, 760.0))
                    .with_min_inner_size(LogicalSize::new(480.0, 320.0)),
            )
            .expect("a window");
        let bar = Bar::attach(&window, proxy.clone());
        let context = Rc::new(
            WindowRenderingContext::new(
                event_loop.display_handle().expect("a display"),
                window.window_handle().expect("a window handle"),
                window.inner_size(),
            )
            .expect("OpenGL for the page"),
        );
        let _ = context.make_current();
        let servo = ServoBuilder::default().event_loop_waker(Box::new(Waker(proxy.clone()))).build();
        servo.setup_logging();

        let browser = Rc::new(Browser {
            window,
            servo,
            context,
            view: RefCell::new(None),
            bar,
            pointer: Cell::default(),
            modifiers: Cell::new(Modifiers::empty()),
        });
        let first = std::env::args().nth(1).and_then(|a| address::resolve(&a)).and_then(|a| Url::parse(&a).ok());
        let view = WebViewBuilder::new(&browser.servo, browser.context.clone())
            .url(first.unwrap_or_else(start_page))
            .hidpi_scale_factor(Scale::new(browser.window.scale_factor() as f32))
            .delegate(browser.clone())
            .build();
        view.notify_theme_change(theme(browser.window.theme()));
        view.set_focused(true);
        view.show();
        browser.view.replace(Some(view));
        browser.bar.focus_address();
        browser
    }

    /// A copy, so nothing stays borrowed while Servo calls back.
    pub fn view(&self) -> Option<WebView> {
        self.view.borrow().clone()
    }

    fn send(&self, event: InputEvent) {
        if let Some(view) = self.view() {
            view.notify_input_event(event);
        }
    }

    /// Brings the toolbar in line with the page.
    fn sync(&self) {
        let Some(view) = self.view() else { return };
        let title = view.page_title().filter(|t| !t.is_empty()).unwrap_or_else(|| "New Tab".into());
        self.window.set_title(&title);
        let url = view.url().map(|u| u.to_string()).unwrap_or_default();
        let shown = if url.starts_with("data:") { "" } else { &url };
        let progress = match view.load_status() {
            LoadStatus::Started => Some(0.3),
            LoadStatus::HeadParsed => Some(0.7),
            _ => None,
        };
        self.bar.update(shown, progress, view.can_go_back(), view.can_go_forward());
    }

    fn handle(&self, event: Event) {
        let Some(view) = self.view() else { return };
        match event {
            Event::Wake => self.servo.spin_event_loop(),
            Event::Go(address) => match Url::parse(&address) {
                Ok(url) => view.load(url),
                Err(_) => self.window.set_title("That address isn't valid"),
            },
            Event::Back if view.can_go_back() => drop(view.go_back(1)),
            Event::Forward if view.can_go_forward() => drop(view.go_forward(1)),
            Event::Reload => view.reload(),
            _ => {}
        }
        self.sync();
    }
}

impl WebViewDelegate for Browser {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.window.request_redraw();
    }

    fn notify_url_changed(&self, _: WebView, _: Url) {
        self.sync();
    }

    fn notify_page_title_changed(&self, _: WebView, _: Option<String>) {
        self.sync();
    }

    fn notify_load_status_changed(&self, _: WebView, _: LoadStatus) {
        self.sync();
    }

    fn notify_history_changed(&self, _: WebView, _: Vec<Url>, _: usize) {
        self.sync();
    }

    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        eprintln!("ferrite: the page crashed: {reason}");
        self.window.set_title("This page stopped working. Reload it to try again.");
    }

    fn notify_cursor_changed(&self, _: WebView, cursor: Cursor) {
        self.window.set_cursor(match cursor {
            Cursor::Pointer => CursorIcon::Pointer,
            Cursor::Text => CursorIcon::Text,
            Cursor::Wait | Cursor::Progress => CursorIcon::Progress,
            Cursor::Crosshair => CursorIcon::Crosshair,
            Cursor::Grab => CursorIcon::Grab,
            Cursor::Grabbing => CursorIcon::Grabbing,
            Cursor::NotAllowed | Cursor::NoDrop => CursorIcon::NotAllowed,
            Cursor::ColResize | Cursor::EwResize => CursorIcon::ColResize,
            Cursor::RowResize | Cursor::NsResize => CursorIcon::RowResize,
            _ => CursorIcon::Default,
        });
    }
}

fn theme(theme: Option<winit::window::Theme>) -> Theme {
    match theme {
        Some(winit::window::Theme::Dark) => Theme::Dark,
        _ => Theme::Light,
    }
}

struct App {
    proxy: EventLoopProxy<Event>,
    browser: Option<Rc<Browser>>,
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.browser.is_none() {
            self.browser = Some(Browser::new(event_loop, &self.proxy));
            #[cfg(feature = "selftest")]
            selftest::start(self.proxy.clone());
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: Event) {
        let Some(browser) = &self.browser else { return };
        #[cfg(feature = "selftest")]
        if let Event::Tick = event {
            if selftest::tick(browser) {
                _event_loop.exit();
            }
            return;
        }
        browser.handle(event);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(b) = &self.browser else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Some(view) = b.view() {
                    view.paint();
                    b.context.present();
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(view) = b.view() {
                    view.resize(size);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(view) = b.view() {
                    view.set_hidpi_scale_factor(Scale::new(scale_factor as f32));
                }
            }
            WindowEvent::ThemeChanged(new) => {
                if let Some(view) = b.view() {
                    view.notify_theme_change(theme(Some(new)));
                }
            }
            WindowEvent::ModifiersChanged(m) => b.modifiers.set(keys::modifiers(m.state())),
            WindowEvent::KeyboardInput { event, .. } => {
                b.send(InputEvent::Keyboard(keys::event(&event, b.modifiers.get())));
            }
            WindowEvent::CursorMoved { position, .. } => {
                b.pointer.set(DevicePoint::new(position.x as f32, position.y as f32));
                b.send(InputEvent::MouseMove(MouseMoveEvent::new(b.pointer.get().into())));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let action = match state {
                    ElementState::Pressed => MouseButtonAction::Down,
                    ElementState::Released => MouseButtonAction::Up,
                };
                let button = match button {
                    Button::Left => MouseButton::Primary,
                    Button::Right => MouseButton::Secondary,
                    Button::Middle => MouseButton::Auxiliary,
                    Button::Back => MouseButton::Back,
                    Button::Forward => MouseButton::Forward,
                    Button::Other(n) => MouseButton::Other(n),
                };
                b.send(InputEvent::MouseButton(MouseButtonEvent::new(action, button, b.pointer.get().into())));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x as f64 * 76.0, y as f64 * 76.0, WheelMode::DeltaLine),
                    MouseScrollDelta::PixelDelta(d) => (d.x, d.y, WheelMode::DeltaPixel),
                };
                b.send(InputEvent::Wheel(WheelEvent::new(
                    WheelDelta { x, y, z: 0.0, mode },
                    b.pointer.get().into(),
                    b.modifiers.get(),
                )));
            }
            _ => {}
        }
        b.servo.spin_event_loop();
    }
}

struct Waker(EventLoopProxy<Event>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Waker(self.0.clone()))
    }

    fn wake(&self) {
        // Fails only while quitting, when there's nothing left to wake.
        let _ = self.0.send_event(Event::Wake);
    }
}

fn main() {
    rustls::crypto::aws_lc_rs::default_provider().install_default().expect("encryption for HTTPS");
    let event_loop = EventLoop::with_user_event()
        .with_default_menu(false)
        .build()
        .expect("an event loop");
    let mut app = App { proxy: event_loop.create_proxy(), browser: None };
    event_loop.run_app(&mut app).expect("the event loop to finish");
}
