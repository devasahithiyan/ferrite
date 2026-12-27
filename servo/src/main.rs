//! Ferrite, drawing pages with Servo. One Servo runs every tab; each tab is a
//! native window, which macOS groups into tabs.

#[path = "../../src/address.rs"]
#[allow(dead_code)]
mod address;
mod bar;
mod browser;
mod dialogs;
mod keys;
mod menus;
#[path = "../../src/pages.rs"]
#[allow(dead_code)]
mod pages;
#[cfg(feature = "selftest")]
mod selftest;
#[path = "../../src/store.rs"]
#[allow(dead_code)]
mod store;
#[path = "../../src/ui.rs"]
#[allow(dead_code)]
mod ui;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::{ns_string, NSString, NSUserDefaults};
use servo::{EventLoopWaker, InputEvent, MouseButtonAction, Opts, Preferences, Servo, ServoBuilder, StorageType};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::platform::macos::EventLoopBuilderExtMacOS;
use winit::window::{Window, WindowId};

use browser::{Browser, Source, HOME};
use menus::Menus;
use store::Store;

/// What the toolbar and menus can ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Go(String),
    NewTab,
    NewWindow,
    /// Opens an address in a tab behind this one.
    Behind(String),
    Close,
    Reopen,
    Back,
    Forward,
    Reload,
    Show(&'static str),
    ToggleBookmark,
    /// 0 is actual size.
    Zoom(i8),
    Dark,
    ClearData,
    DataCleared,
    Edit(menus::Edit),
    FocusAddress,
    /// 9 is the last tab.
    Tab(usize),
    /// Repeats a click where the pointer is.
    Click(MouseButtonAction),
    Quit,
}

#[derive(Debug)]
pub enum Event {
    Wake,
    /// `None` is the window in front.
    Do(Option<WindowId>, Cmd),
    #[cfg(feature = "selftest")]
    Tick,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::open_named(Store::default_dir(), "servo-session.tsv"));
}

/// Don't call into AppKit or Servo from `f`: they may call back and borrow the
/// store again.
pub fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with(|s| f(&mut s.borrow_mut()))
}

fn light_key() -> &'static NSString {
    ns_string!("LightMode")
}

/// Dark unless the user turned it off.
pub fn is_light() -> bool {
    #[cfg(feature = "selftest")]
    if std::env::var_os("FERRITE_LIGHT").is_some() {
        return true;
    }
    NSUserDefaults::standardUserDefaults().boolForKey(light_key())
}

fn apply_theme() {
    let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
    // SAFETY: AppKit always provides these names.
    let name = unsafe { if is_light() { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
    NSApplication::sharedApplication(mtm).setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}

/// Servo leaves its newer features off. Many sites need these to look right.
fn preferences() -> Preferences {
    let mut p = Preferences::default();
    #[cfg(feature = "selftest")]
    if std::env::var_os("FERRITE_PLAIN_SERVO").is_some() {
        return p;
    }
    for feature in [
        &mut p.dom_adoptedstylesheet_enabled,
        &mut p.dom_async_clipboard_enabled,
        &mut p.dom_composition_event_enabled,
        &mut p.dom_cookiestore_enabled,
        &mut p.dom_exec_command_enabled,
        &mut p.dom_fontface_enabled,
        &mut p.dom_indexeddb_enabled,
        &mut p.dom_intersection_observer_enabled,
        &mut p.dom_offscreen_canvas_enabled,
        &mut p.dom_permissions_enabled,
        &mut p.dom_sanitizer_enabled,
        &mut p.dom_storage_manager_api_enabled,
        &mut p.dom_visual_viewport_enabled,
        &mut p.dom_web_animations_enabled,
        &mut p.layout_css_aspect_ratio_enabled,
        &mut p.layout_css_backdrop_filter_enabled,
        &mut p.layout_css_columns_enabled,
        &mut p.layout_css_container_queries_enabled,
        &mut p.layout_css_font_variations_enabled,
        &mut p.layout_css_webkit_text_fill_color_enabled,
        &mut p.layout_css_writing_mode_enabled,
    ] {
        *feature = true;
    }
    p
}

/// Everything the tabs share.
pub struct Shell {
    /// Taken when quitting, because dropping it is what saves cookies.
    pub servo: RefCell<Option<Servo>>,
    pub tabs: RefCell<Vec<Rc<Browser>>>,
    pub closed: RefCell<Vec<String>>,
    pub front: Cell<Option<WindowId>>,
    /// Tabs that pages asked for, made once Servo has finished calling us.
    pub wanted: RefCell<Vec<(Source, WindowId, bool)>>,
    pub proxy: EventLoopProxy<Event>,
    pub menus: Retained<Menus>,
}

impl Shell {
    pub fn tab(&self, id: Option<WindowId>) -> Option<Rc<Browser>> {
        let id = id.or(self.front.get());
        let tabs = self.tabs.borrow();
        tabs.iter().find(|t| Some(t.window.id()) == id).or(tabs.last()).cloned()
    }

    fn spin(self: &Rc<Shell>, event_loop: &ActiveEventLoop) {
        let servo = self.servo.borrow().clone();
        if let Some(servo) = servo {
            servo.spin_event_loop();
        }
        let wanted = self.wanted.take();
        for (source, parent, front) in wanted {
            let parent = self.tab(Some(parent));
            Browser::open(self, event_loop, source, parent.as_deref(), front);
        }
    }

    pub fn save_session(&self) {
        let tabs = self.tabs.borrow();
        let open: Vec<_> = tabs.iter().map(|t| t.url()).filter(|u| !u.is_empty()).map(|u| store::entry(&u, "")).collect();
        drop(tabs);
        with_store(|s| s.save_session(&open));
    }

    fn close(&self, id: WindowId, event_loop: &ActiveEventLoop) {
        let gone = {
            let mut tabs = self.tabs.borrow_mut();
            tabs.iter().position(|t| t.window.id() == id).map(|at| tabs.remove(at))
        };
        let Some(gone) = gone else { return };
        let url = gone.url();
        if !url.is_empty() && url != HOME {
            self.closed.borrow_mut().push(url);
        }
        gone.shut();
        self.save_session();
        if self.tabs.borrow().is_empty() {
            event_loop.exit();
        }
    }

    fn run(self: &Rc<Shell>, event_loop: &ActiveEventLoop, id: Option<WindowId>, cmd: Cmd) {
        let tab = self.tab(id);
        let open = |url: String, beside: Option<&Browser>, front: bool| {
            Browser::open(self, event_loop, Source::Url(url), beside, front);
        };
        match cmd {
            Cmd::NewTab => open(HOME.into(), tab.as_deref(), true),
            Cmd::NewWindow => open(HOME.into(), None, true),
            Cmd::Behind(url) => open(url, tab.as_deref(), false),
            Cmd::Reopen => {
                let url = self.closed.borrow_mut().pop();
                if let Some(url) = url {
                    open(url, tab.as_deref(), true);
                }
            }
            Cmd::Close => {
                if let Some(tab) = tab {
                    self.close(tab.window.id(), event_loop);
                }
            }
            Cmd::Quit => event_loop.exit(),
            Cmd::Dark => {
                NSUserDefaults::standardUserDefaults().setBool_forKey(!is_light(), light_key());
                apply_theme();
                for tab in self.tabs.borrow().iter() {
                    tab.apply_theme();
                }
            }
            Cmd::DataCleared => {
                with_store(|s| s.clear_history());
                self.closed.borrow_mut().clear();
                let servo = self.servo.borrow().clone();
                if let Some(servo) = servo {
                    let sites = servo.site_data_manager();
                    let all = sites.site_data(StorageType::all());
                    let names: Vec<String> = all.iter().map(|s| s.name()).collect();
                    let names: Vec<&str> = names.iter().map(String::as_str).collect();
                    sites.clear_site_data(&names, StorageType::all());
                    sites.clear_cookies(None);
                    servo.network_manager().clear_cache();
                }
            }
            cmd => {
                if let Some(tab) = tab {
                    tab.run(cmd);
                }
            }
        }
    }
}

struct App {
    proxy: EventLoopProxy<Event>,
    shell: Option<Rc<Shell>>,
}

impl App {
    fn start(&self, event_loop: &ActiveEventLoop) -> Rc<Shell> {
        apply_theme();
        let folder = Store::default_dir().join("Servo");
        if let Err(e) = std::fs::create_dir_all(&folder) {
            eprintln!("ferrite: cannot create {}: {e}", folder.display());
        }
        let servo = ServoBuilder::default()
            .preferences(preferences())
            .opts(Opts { config_dir: Some(folder), ..Opts::default() })
            .event_loop_waker(Box::new(Waker(self.proxy.clone())))
            .build();
        servo.setup_logging();
        let shell = Rc::new(Shell {
            servo: RefCell::new(Some(servo)),
            tabs: RefCell::default(),
            closed: RefCell::default(),
            front: Cell::new(None),
            wanted: RefCell::default(),
            proxy: self.proxy.clone(),
            menus: Menus::install(self.proxy.clone()),
        });

        // The last session, then anything named on the command line.
        let mut urls: Vec<String> = with_store(|s| s.session()).into_iter().map(|e| e.url).collect();
        urls.extend(std::env::args().skip(1).filter_map(|a| address::resolve(&a)));
        if urls.is_empty() {
            urls.push(HOME.into());
        }
        let last = urls.len() - 1;
        for (n, url) in urls.into_iter().enumerate() {
            let beside = shell.tabs.borrow().last().cloned();
            Browser::open(&shell, event_loop, Source::Url(url), beside.as_deref(), n == 0 || n == last);
        }
        shell
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_none() {
            self.shell = Some(self.start(event_loop));
            #[cfg(feature = "selftest")]
            selftest::start(self.proxy.clone());
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        let Some(shell) = &self.shell else { return };
        match event {
            Event::Wake => {}
            Event::Do(id, cmd) => shell.run(event_loop, id, cmd),
            #[cfg(feature = "selftest")]
            Event::Tick => {
                if selftest::tick(shell) {
                    event_loop.exit();
                }
            }
        }
        shell.spin(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(shell) = &self.shell else { return };
        if event == WindowEvent::CloseRequested {
            shell.close(id, event_loop);
        } else {
            let tab = shell.tabs.borrow().iter().find(|t| t.window.id() == id).cloned();
            if let Some(tab) = tab {
                tab.window_event(event);
            }
        }
        shell.spin(event_loop);
    }

    // Also called when macOS quits the app, from the Dock or at log out.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        let Some(shell) = self.shell.take() else { return };
        if !shell.tabs.borrow().is_empty() {
            shell.save_session();
        }
        for tab in shell.tabs.take() {
            tab.shut();
        }
        shell.wanted.take();
        drop(shell.servo.take());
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

/// The AppKit view and window behind a winit window.
pub fn native(window: &Window) -> (Retained<NSView>, Retained<NSWindow>) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = window.window_handle().expect("a window handle").as_raw() else {
        unreachable!("this version is for macOS")
    };
    // SAFETY: on macOS the handle is the window's live NSView.
    let view: Retained<NSView> = unsafe { Retained::retain(handle.ns_view.as_ptr().cast()) }.expect("a view");
    let window = view.window().expect("the view to be in a window");
    (view, window)
}

pub fn send(tab: &Browser, event: InputEvent) {
    if let Some(view) = tab.view() {
        view.notify_input_event(event);
    }
}

fn main() {
    rustls::crypto::aws_lc_rs::default_provider().install_default().expect("encryption for HTTPS");
    let event_loop = EventLoop::with_user_event().with_default_menu(false).build().expect("an event loop");
    let mut app = App { proxy: event_loop.create_proxy(), shell: None };
    event_loop.run_app(&mut app).expect("the event loop to finish");
}
