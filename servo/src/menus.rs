//! The menu bar. Every item sends a command to the tab in front.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use servo::{ClipboardAction, Code, InputEvent, Key, KeyState, KeyboardEvent, Modifiers};
use winit::event_loop::EventLoopProxy;

use crate::{is_light, Cmd, Event};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Edit {
    /// The same action for the text field being edited.
    fn native(self) -> Sel {
        match self {
            Edit::Undo => sel!(undo:),
            Edit::Redo => sel!(redo:),
            Edit::Cut => sel!(cut:),
            Edit::Copy => sel!(copy:),
            Edit::Paste => sel!(paste:),
            Edit::SelectAll => sel!(selectAll:),
        }
    }

    /// The same action for the page.
    pub fn events(self) -> Vec<InputEvent> {
        let press = |key: &str, code, extra| {
            [KeyState::Down, KeyState::Up].map(|state| {
                let key = Key::Character(key.into());
                let modifiers = Modifiers::META | extra;
                InputEvent::Keyboard(KeyboardEvent::new_without_event(
                    state, key, code, Default::default(), modifiers, false, false,
                ))
            })
        };
        match self {
            Edit::Cut => vec![InputEvent::EditingAction(ClipboardAction::Cut)],
            Edit::Copy => vec![InputEvent::EditingAction(ClipboardAction::Copy)],
            Edit::Paste => vec![InputEvent::EditingAction(ClipboardAction::Paste)],
            Edit::SelectAll => press("a", Code::KeyA, Modifiers::empty()).into(),
            Edit::Undo => press("z", Code::KeyZ, Modifiers::empty()).into(),
            Edit::Redo => press("z", Code::KeyZ, Modifiers::SHIFT).into(),
        }
    }
}

type Item = (&'static str, Cmd, &'static str);

/// Every command in a menu, by menu. An item's tag is its place in this list.
fn commands() -> Vec<(&'static str, Vec<Item>)> {
    vec![
        ("Ferrite", vec![("Clear Browsing Data…", Cmd::ClearData, ""), ("Quit Ferrite", Cmd::Quit, "q")]),
        ("File", vec![
            ("New Tab", Cmd::NewTab, "t"),
            ("New Window", Cmd::NewWindow, "n"),
            ("Reopen Closed Tab", Cmd::Reopen, "T"),
            ("Open Address…", Cmd::FocusAddress, "l"),
            ("Close Tab", Cmd::Close, "w"),
        ]),
        ("Edit", vec![
            ("Undo", Cmd::Edit(Edit::Undo), "z"),
            ("Redo", Cmd::Edit(Edit::Redo), "Z"),
            ("Cut", Cmd::Edit(Edit::Cut), "x"),
            ("Copy", Cmd::Edit(Edit::Copy), "c"),
            ("Paste", Cmd::Edit(Edit::Paste), "v"),
            ("Select All", Cmd::Edit(Edit::SelectAll), "a"),
        ]),
        ("View", vec![
            ("Reload", Cmd::Reload, "r"),
            ("Zoom In", Cmd::Zoom(1), "+"),
            ("Zoom Out", Cmd::Zoom(-1), "-"),
            ("Actual Size", Cmd::Zoom(0), "0"),
            ("Dark Mode", Cmd::Dark, ""),
        ]),
        ("History", vec![
            ("Back", Cmd::Back, "["),
            ("Forward", Cmd::Forward, "]"),
            ("Home", Cmd::Show("ferrite://home"), "H"),
            ("Show History", Cmd::Show("ferrite://history"), "y"),
        ]),
        ("Bookmarks", vec![
            ("Bookmark This Page", Cmd::ToggleBookmark, "d"),
            ("Show Bookmarks", Cmd::Show("ferrite://bookmarks"), "B"),
        ]),
        ("Window", (1..=9).map(|n| {
            let names = ["Tab 1", "Tab 2", "Tab 3", "Tab 4", "Tab 5", "Tab 6", "Tab 7", "Tab 8", "Last Tab"];
            (names[n - 1], Cmd::Tab(n), &"123456789"[n - 1..n])
        }).collect()),
    ]
}

fn command(tag: isize) -> Option<Cmd> {
    commands().into_iter().flat_map(|(_, items)| items).nth(tag as usize).map(|(_, cmd, _)| cmd)
}

pub struct Ivars {
    proxy: EventLoopProxy<Event>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Menus has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteServoMenus"]
    #[ivars = Ivars]
    pub struct Menus;

    unsafe impl NSObjectProtocol for Menus {}

    impl Menus {
        #[unsafe(method(run:))]
        fn run(&self, item: &NSMenuItem) {
            let Some(cmd) = command(item.tag()) else { return };
            let app = NSApplication::sharedApplication(self.mtm());
            if let Cmd::Edit(edit) = cmd {
                // Text being edited in the toolbar or a dialog comes first.
                let typing = app
                    .keyWindow()
                    .and_then(|w| w.firstResponder())
                    .map_or(false, |r| r.downcast_ref::<NSText>().is_some());
                if typing {
                    // SAFETY: editing actions take one sender argument.
                    unsafe { app.sendAction_to_from(edit.native(), None, Some(item)) };
                    return;
                }
            }
            // Fails only while quitting.
            let _ = self.ivars().proxy.send_event(Event::Do(None, cmd));
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            if command(item.tag()) == Some(Cmd::Dark) {
                item.setState(if is_light() { NSControlStateValueOff } else { NSControlStateValueOn });
            }
            true
        }
    }
);

impl Menus {
    pub fn install(proxy: EventLoopProxy<Event>) -> Retained<Menus> {
        let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
        let this = Menus::alloc(mtm).set_ivars(Ivars { proxy });
        // SAFETY: NSObject's init has this signature.
        let this: Retained<Menus> = unsafe { msg_send![super(this), init] };
        let bar = NSMenu::new(mtm);
        let mut tag = 0;
        for (title, items) in commands() {
            let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
            for (name, _, key) in &items {
                this.add(&menu, name, tag, key);
                tag += 1;
            }
            if title == "Ferrite" {
                // SAFETY: AppKit's own action, which takes a sender.
                unsafe {
                    menu.insertItemWithTitle_action_keyEquivalent_atIndex(
                        ns_string!("Hide Ferrite"), Some(sel!(hide:)), ns_string!("h"), 1,
                    );
                }
            }
            let holder = NSMenuItem::new(mtm);
            bar.addItem(&holder);
            bar.setSubmenu_forItem(Some(&menu), &holder);
        }
        NSApplication::sharedApplication(mtm).setMainMenu(Some(&bar));
        this
    }

    fn add(&self, menu: &NSMenu, name: &str, tag: isize, key: &str) {
        // SAFETY: the target implements this action, and outlives the menus.
        unsafe {
            let item = menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                Some(sel!(run:)),
                &NSString::from_str(key),
            );
            item.setTarget(Some(self as &AnyObject));
            item.setTag(tag);
        }
    }

    /// The toolbar's menu, for things that aren't about the current page.
    pub fn more(&self) -> Retained<NSMenu> {
        let menu = NSMenu::new(self.mtm());
        let all: Vec<Item> = commands().into_iter().flat_map(|(_, items)| items).collect();
        for wanted in [
            Cmd::Show("ferrite://bookmarks"),
            Cmd::Show("ferrite://history"),
            Cmd::Reopen,
            Cmd::Dark,
            Cmd::ClearData,
        ] {
            if let Some(tag) = all.iter().position(|(_, cmd, _)| *cmd == wanted) {
                self.add(&menu, all[tag].0, tag as isize, "");
            }
        }
        menu
    }
}
