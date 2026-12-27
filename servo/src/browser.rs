//! One tab: a window, its toolbar and the page in it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use euclid::Scale;
use http::{header::CONTENT_TYPE, HeaderMap, HeaderValue};
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;
use servo::{
    CompositionEvent, CompositionState, CreateNewWebViewRequest, Cursor, DevicePoint, EmbedderControl,
    EmbedderControlId, ImeEvent, InputEvent, LoadStatus, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent,
    MouseMoveEvent, NavigationRequest, RenderingContext, Theme, UserContentManager, UserScript, WebResourceLoad, WebResourceResponse, WebView,
    WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use url::Url;
use winit::dpi::{LogicalSize, Size};
use winit::event::{ElementState, Ime, MouseButton as Button, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::platform::macos::WindowAttributesExtMacOS;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{CursorIcon, Fullscreen, Window};

use crate::bar::Bar;
use crate::{address, dialogs, is_light, keys, native, pages, send, with_store, Cmd, Shell};

pub const HOME: &str = "ferrite://home";

pub enum Source {
    Url(String),
    /// A page asked for this tab, and Servo decides what it loads.
    Page(CreateNewWebViewRequest),
}

pub struct Browser {
    pub window: Window,
    pub bar: Retained<Bar>,
    shell: Rc<Shell>,
    context: Rc<WindowRenderingContext>,
    view: RefCell<Option<WebView>>,
    pointer: Cell<DevicePoint>,
    modifiers: Cell<Modifiers>,
    animating: Cell<bool>,
    /// When the user last clicked or pressed a key in the page.
    touched: Cell<Option<Instant>>,
    /// The address Ferrite itself asked for. Pages can't open every address.
    own: RefCell<String>,
    /// The visit already in history, so a page is recorded once per load.
    noted: RefCell<String>,
}

impl Browser {
    pub fn open(shell: &Rc<Shell>, event_loop: &ActiveEventLoop, source: Source, beside: Option<&Browser>, front: bool) {
        let size = beside.map_or(Size::from(LogicalSize::new(1180.0, 760.0)), |b| b.window.inner_size().into());
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_title("New Tab")
                    .with_visible(false)
                    .with_tabbing_identifier("ferrite")
                    .with_inner_size(size)
                    .with_min_inner_size(LogicalSize::new(480.0, 320.0)),
            )
            .expect("a window");
        let bar = Bar::attach(&window, shell.proxy.clone(), &shell.menus);
        let context = Rc::new(
            WindowRenderingContext::new(
                event_loop.display_handle().expect("a display"),
                window.window_handle().expect("a window handle"),
                window.inner_size(),
            )
            .expect("OpenGL for the page"),
        );
        let _ = context.make_current();

        let tab = Rc::new(Browser {
            window,
            bar,
            shell: shell.clone(),
            context,
            view: RefCell::default(),
            pointer: Cell::default(),
            modifiers: Cell::new(Modifiers::empty()),
            animating: Cell::new(false),
            touched: Cell::new(None),
            own: RefCell::default(),
            noted: RefCell::default(),
        });
        let home = matches!(&source, Source::Url(u) if u == HOME);
        let builder = match source {
            Source::Url(url) => {
                let servo = shell.servo.borrow().clone().expect("Servo to be running");
                tab.own.replace(url.clone());
                let url = Url::parse(&url).unwrap_or_else(|_| Url::parse(HOME).expect("a valid address"));
                WebViewBuilder::new(&servo, tab.context.clone()).url(url)
            }
            Source::Page(request) => request.builder(tab.context.clone()),
        };
        let content = Rc::new(UserContentManager::new(&shell.servo.borrow().clone().expect("Servo to be running")));
        content.add_script(Rc::new(UserScript::from(include_str!("sitefixes.js"))));
        let about = Url::parse("about:blank").expect("a valid address");
        content.add_stylesheet(Rc::new(embedder_traits::user_contents::UserStyleSheet::new(include_str!("sitefixes.css").into(), about)));
        let view = builder
            .user_content_manager(content)
            .hidpi_scale_factor(Scale::new(tab.window.scale_factor() as f32))
            .delegate(tab.clone())
            .build();
        view.notify_theme_change(theme());
        tab.view.replace(Some(view.clone()));
        shell.tabs.borrow_mut().push(tab.clone());

        let own = native(&tab.window).1;
        match beside {
            Some(b) => {
                native(&b.window).1.addTabbedWindow_ordered(&own, NSWindowOrderingMode::Above);
                if front {
                    own.makeKeyAndOrderFront(None);
                }
            }
            None => {
                own.setFrameAutosaveName(ns_string!("servo"));
                // Otherwise macOS would add it to an existing window as a tab.
                own.setTabbingMode(NSWindowTabbingMode::Disallowed);
                tab.window.set_visible(true);
                own.setTabbingMode(NSWindowTabbingMode::Preferred);
            }
        }
        if front {
            shell.front.set(Some(tab.window.id()));
            view.set_focused(true);
            view.show();
            tab.bar.focus_page();
        }
        if front && home {
            tab.bar.focus_address();
        }
        tab.sync();
    }

    /// Lets go of the page. The page holds on to the tab, so neither would
    /// ever be freed otherwise.
    pub fn shut(&self) {
        self.bar.detach();
        drop(self.view.take());
    }

    /// A copy, so nothing stays borrowed while Servo calls back.
    pub fn view(&self) -> Option<WebView> {
        self.view.borrow().clone()
    }

    pub fn url(&self) -> String {
        self.view().and_then(|v| v.url()).map(|u| u.to_string()).filter(|u| u != "about:blank").unwrap_or_default()
    }

    pub fn title(&self) -> String {
        self.view().and_then(|v| v.page_title()).unwrap_or_default()
    }

    pub fn load(&self, url: &str) {
        let (Some(view), Ok(parsed)) = (self.view(), Url::parse(url)) else { return };
        self.own.replace(parsed.to_string());
        self.noted.take();
        view.load(parsed);
        self.bar.focus_page();
    }

    pub fn apply_theme(&self) {
        if let Some(view) = self.view() {
            view.notify_theme_change(theme());
        }
    }

    /// Whether the user did something in the page just now, which is when a
    /// page may open tabs or other apps.
    fn just_touched(&self) -> bool {
        self.touched.get().map_or(false, |t| t.elapsed() < Duration::from_secs(5))
    }

    pub fn touch(&self) {
        self.touched.set(Some(Instant::now()));
    }

    /// Brings the toolbar and history in line with the page.
    pub fn sync(&self) {
        let Some(view) = self.view() else { return };
        let (url, title) = (self.url(), self.title());
        self.window.set_title(match title.is_empty() {
            false => &title,
            true if url.is_empty() || url == HOME => "New Tab",
            true => &url,
        });
        let progress = match view.load_status() {
            LoadStatus::Started => Some(0.3),
            LoadStatus::HeadParsed => Some(0.7),
            _ => None,
        };
        let web = is_web(&url);
        if web && progress.is_none() && *self.noted.borrow() != url {
            self.noted.replace(url.clone());
            with_store(|s| s.visit(&url, &title));
            self.shell.save_session();
        }
        let starred = with_store(|s| s.is_bookmarked(&url));
        self.bar.update(if url == HOME { "" } else { &url }, progress, view.can_go_back(), view.can_go_forward());
        self.bar.star(web, starred);
    }

    pub fn run(&self, cmd: Cmd) {
        let Some(view) = self.view() else { return };
        match cmd {
            Cmd::Go(url) => self.load(&url),
            Cmd::Show(page) => self.load(page),
            Cmd::Back if view.can_go_back() => drop(view.go_back(1)),
            Cmd::Forward if view.can_go_forward() => drop(view.go_forward(1)),
            Cmd::Reload => view.reload(),
            Cmd::ToggleBookmark => {
                let (url, title) = (self.url(), self.title());
                if is_web(&url) && with_store(|s| s.toggle_bookmark(&url, &title)) {
                    self.bar.burst();
                }
            }
            Cmd::Zoom(0) => view.set_page_zoom(1.0),
            Cmd::Zoom(step) => view.set_page_zoom((view.page_zoom() + f32::from(step) * 0.1).clamp(0.3, 3.0)),
            Cmd::FocusAddress => self.bar.focus_address(),
            Cmd::Edit(edit) => {
                for event in edit.events() {
                    send(self, event);
                }
            }
            Cmd::Tab(n) => {
                let tabs = native(&self.window).1.tabbedWindows();
                if let Some(tabs) = tabs {
                    let at = if n == 9 { tabs.count().saturating_sub(1) } else { n - 1 };
                    if at < tabs.count() {
                        tabs.objectAtIndex(at).makeKeyAndOrderFront(None);
                    }
                }
            }
            Cmd::Click(action) => {
                let event = MouseButtonEvent::new(action, MouseButton::Primary, self.pointer.get().into());
                send(self, InputEvent::MouseButton(event));
            }
            Cmd::ClearData => dialogs::confirm_clearing(&self.window, self.shell.proxy.clone()),
            _ => {}
        }
        self.sync();
    }

    pub fn window_event(&self, event: WindowEvent) {
        let Some(view) = self.view() else { return };
        match event {
            WindowEvent::RedrawRequested => {
                let _ = self.context.make_current();
                view.paint();
                self.context.present();
                if self.animating.get() {
                    self.window.request_redraw();
                }
            }
            WindowEvent::Resized(size) => view.resize(size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                view.set_hidpi_scale_factor(Scale::new(scale_factor as f32));
            }
            WindowEvent::Focused(true) => {
                self.shell.front.set(Some(self.window.id()));
                view.set_focused(true);
                view.show();
                self.sync();
            }
            // Hidden pages rest. The self-test's window may be covered.
            WindowEvent::Occluded(hidden) if !cfg!(feature = "selftest") => {
                if hidden {
                    view.hide();
                } else {
                    view.show();
                    self.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers.set(keys::modifiers(m.state())),
            WindowEvent::KeyboardInput { event, .. } => {
                self.touch();
                send(self, InputEvent::Keyboard(keys::event(&event, self.modifiers.get())));
            }
            WindowEvent::Ime(ime) => {
                let compose = |state, data| ImeEvent::Composition(CompositionEvent { state, data });
                send(self, InputEvent::Ime(match ime {
                    Ime::Enabled => compose(CompositionState::Start, String::new()),
                    Ime::Preedit(text, _) => compose(CompositionState::Update, text),
                    Ime::Commit(text) => compose(CompositionState::End, text),
                    Ime::Disabled => ImeEvent::Dismissed,
                }));
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer.set(DevicePoint::new(position.x as f32, position.y as f32));
                send(self, InputEvent::MouseMove(MouseMoveEvent::new(self.pointer.get().into())));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.touch();
                self.bar.focus_page();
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
                send(self, InputEvent::MouseButton(MouseButtonEvent::new(action, button, self.pointer.get().into())));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x as f64 * 76.0, y as f64 * 76.0, WheelMode::DeltaLine),
                    MouseScrollDelta::PixelDelta(d) => (d.x, d.y, WheelMode::DeltaPixel),
                };
                send(self, InputEvent::Wheel(WheelEvent::new(
                    WheelDelta { x, y, z: 0.0, mode },
                    self.pointer.get().into(),
                    self.modifiers.get(),
                )));
            }
            WindowEvent::PinchGesture { delta, .. } => view.adjust_pinch_zoom(1.0 + delta as f32, self.pointer.get()),
            _ => {}
        }
    }
}

impl WebViewDelegate for Browser {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.window.request_redraw();
    }

    fn notify_animating_changed(&self, _: WebView, animating: bool) {
        self.animating.set(animating);
        self.window.request_redraw();
    }

    fn notify_url_changed(&self, _: WebView, _: Url) {
        self.sync();
    }

    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        let url = self.url();
        with_store(|s| {
            s.retitle(&url, &title.unwrap_or_default());
            s.flush();
        });
        self.sync();
    }

    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        if status == LoadStatus::Started {
            self.noted.take();
        }
        self.sync();
    }

    fn notify_history_changed(&self, _: WebView, _: Vec<Url>, _: usize) {
        self.sync();
    }

    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        eprintln!("ferrite: a page crashed: {reason}");
        self.window.set_title("This page stopped working. Reload it to try again.");
    }

    fn notify_closed(&self, _: WebView) {
        self.bar.send(Cmd::Close);
    }

    fn notify_fullscreen_state_changed(&self, _: WebView, on: bool) {
        self.window.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
    }

    /// Serves the built-in pages, as pages of their own and never inside a
    /// website, because they show your history.
    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        let url = load.request().url.clone();
        if url.scheme() != "ferrite" {
            return;
        }
        let name = url.host_str().unwrap_or_default();
        let html = if load.request().is_for_main_frame { with_store(|s| pages::internal(name, s, false)) } else { None };
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        let mut answer = load.intercept(WebResourceResponse::new(url.into_url()).headers(headers));
        match html {
            Some(html) => {
                answer.send_body_data(html.into_bytes());
                answer.finish();
            }
            None => answer.cancel(),
        }
    }

    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        let url = request.url.to_string();
        let ours = *self.own.borrow() == url;
        match request.url.scheme() {
            _ if ours => request.allow(),
            "http" | "https" if self.modifiers.get().contains(Modifiers::META) && self.just_touched() => {
                request.deny();
                self.bar.send(Cmd::Behind(url));
            }
            "http" | "https" | "data" | "blob" | "about" | "javascript" => request.allow(),
            "file" if self.url().starts_with("file:") => request.allow(),
            "mailto" | "tel" | "facetime" | "sms" if self.just_touched() => {
                request.deny();
                if let Some(url) = NSURL::URLWithString(&NSString::from_str(&url)) {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                }
            }
            _ => request.deny(),
        }
    }

    fn request_create_new(&self, _: WebView, request: CreateNewWebViewRequest) {
        // Pop-ups nobody asked for are dropped, which refuses them.
        if self.just_touched() {
            let front = !self.modifiers.get().contains(Modifiers::META);
            self.shell.wanted.borrow_mut().push((Source::Page(request), self.window.id(), front));
        }
    }

    #[cfg(feature = "selftest")]
    fn show_console_message(&self, _: WebView, level: servo::ConsoleLogLevel, message: String) {
        if std::env::var_os("FERRITE_PROBE").is_some() {
            println!("page {level:?}: {message}");
        }
    }

    fn show_embedder_control(&self, _: WebView, control: EmbedderControl) {
        match control {
            EmbedderControl::SimpleDialog(dialog) => {
                let host = Url::parse(&self.url()).ok().and_then(|u| u.host_str().map(String::from));
                dialogs::page_dialog(&self.window, dialog, host);
            }
            EmbedderControl::FilePicker(picker) => dialogs::pick_files(&self.window, picker),
            EmbedderControl::SelectElement(_) | EmbedderControl::ContextMenu(_) => self.bar.pop_up(control),
            EmbedderControl::InputMethod(_) => self.window.set_ime_allowed(true),
            _ => {}
        }
    }

    fn hide_embedder_control(&self, _: WebView, id: EmbedderControlId) {
        if self.bar.cancel_pop_up(id) {
            // Servo closes a dropdown again when the click that opened it also
            // moved the focus there. Now that it has the focus, click again.
            for action in [MouseButtonAction::Up, MouseButtonAction::Down, MouseButtonAction::Up] {
                self.bar.send(Cmd::Click(action));
            }
            return;
        }
        self.window.set_ime_allowed(false);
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

fn theme() -> Theme {
    if is_light() { Theme::Light } else { Theme::Dark }
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// What typing `text` would open.
pub fn typed(text: &str) -> Option<String> {
    address::resolve(text)
}
