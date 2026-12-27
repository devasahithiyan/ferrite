//! The native toolbar and menus, using the main browser's address bar.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use winit::event_loop::EventLoopProxy;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::ui::{self, Capsule};
use crate::{address, Event};

pub struct Ivars {
    window: Retained<NSWindow>,
    page: Retained<NSView>,
    capsule: Capsule,
    back: Retained<NSToolbarItem>,
    forward: Retained<NSToolbarItem>,
    proxy: EventLoopProxy<Event>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Bar has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteServoBar"]
    #[ivars = Ivars]
    pub struct Bar;

    unsafe impl NSObjectProtocol for Bar {}

    impl Bar {
        #[unsafe(method(goToAddress:))]
        fn go_to_address(&self, _: Option<&AnyObject>) {
            let typed = self.ivars().capsule.field.stringValue().to_string();
            if let Some(url) = address::resolve(&typed) {
                self.focus_page();
                self.send(Event::Go(url));
            }
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address_action(&self, _: Option<&AnyObject>) {
            self.focus_address();
        }

        #[unsafe(method(pageBack:))]
        fn page_back(&self, _: Option<&AnyObject>) {
            self.send(Event::Back);
        }

        #[unsafe(method(pageForward:))]
        fn page_forward(&self, _: Option<&AnyObject>) {
            self.send(Event::Forward);
        }

        #[unsafe(method(pageReload:))]
        fn page_reload(&self, _: Option<&AnyObject>) {
            self.send(Event::Reload);
        }

        #[unsafe(method(addressFocused))]
        fn address_focused(&self) {
            let capsule = &self.ivars().capsule;
            capsule.set_focused(capsule.field.currentEditor().is_some());
        }
    }

    unsafe impl NSControlTextEditingDelegate for Bar {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, control: &NSControl, _: &NSTextView, command: Sel) -> bool {
            let escape = command == sel!(cancelOperation:);
            if escape {
                control.abortEditing();
                self.focus_page();
            }
            escape
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn text_ended(&self, _: &NSNotification) {
            // Checked once the change of focus has settled.
            unsafe { self.performSelector_withObject_afterDelay(sel!(addressFocused), None, 0.0) };
        }
    }

    unsafe impl NSTextFieldDelegate for Bar {}

    unsafe impl NSToolbarDelegate for Bar {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn item(&self, _: &NSToolbar, id: &NSString, _insert: bool) -> Option<Retained<NSToolbarItem>> {
            let i = self.ivars();
            match id.to_string().as_str() {
                "back" => Some(i.back.clone()),
                "forward" => Some(i.forward.clone()),
                _ => {
                    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), id);
                    item.setView(Some(&i.capsule.view));
                    item.setBordered(false);
                    Some(item)
                }
            }
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _: &NSToolbar) -> Retained<NSArray<NSString>> {
            ids()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _: &NSToolbar) -> Retained<NSArray<NSString>> {
            ids()
        }
    }
);

fn ids() -> Retained<NSArray<NSString>> {
    NSArray::from_retained_slice(&["back", "forward", "address"].map(NSString::from_str))
}

impl Bar {
    pub fn attach(window: &Window, proxy: EventLoopProxy<Event>) -> Retained<Bar> {
        let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
        let RawWindowHandle::AppKit(handle) = window.window_handle().expect("a window handle").as_raw() else {
            unreachable!("this version is for macOS")
        };
        // SAFETY: on macOS the handle is the window's live NSView.
        let page: Retained<NSView> = unsafe { Retained::retain(handle.ns_view.as_ptr().cast()) }.expect("a view");
        let window = page.window().expect("the view to be in a window");

        let this = Bar::alloc(mtm).set_ivars(Ivars {
            window: window.clone(),
            page,
            capsule: Capsule::new(mtm),
            back: ui::toolbar_item("back", "chevron.left", "Back", mtm),
            forward: ui::toolbar_item("forward", "chevron.right", "Forward", mtm),
            proxy,
        });
        // SAFETY: NSObject's init has this signature.
        let this: Retained<Bar> = unsafe { msg_send![super(this), init] };
        let i = this.ivars();
        i.capsule.star.view.setHidden(true);
        // SAFETY: every action is implemented above. Targets and delegates are
        // weak, and the browser keeps this object as long as its window.
        unsafe {
            for (item, action) in [(&i.back, sel!(pageBack:)), (&i.forward, sel!(pageForward:))] {
                item.setAutovalidates(false);
                item.setNavigational(true);
                item.setTarget(Some(&this));
                item.setAction(Some(action));
            }
            i.capsule.field.setDelegate(Some(ProtocolObject::from_ref(&*this)));
            for (control, action) in [
                (&***i.capsule.field as &NSControl, sel!(goToAddress:)),
                (&**i.capsule.reload.button, sel!(pageReload:)),
            ] {
                control.setTarget(Some(&this));
                control.setAction(Some(action));
            }
        }
        let bar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), ns_string!("servo"));
        bar.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        bar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setToolbar(Some(&bar));
        this.build_menus(mtm);
        this
    }

    pub fn update(&self, url: &str, progress: Option<f64>, back: bool, forward: bool) {
        let i = self.ivars();
        if i.capsule.field.currentEditor().is_none() {
            i.capsule.set_url(url);
        }
        i.back.setEnabled(back);
        i.forward.setEnabled(forward);
        i.capsule.set_progress(progress.is_some(), progress.unwrap_or(1.0));
        let (symbol, hint) = if url.starts_with("https://") {
            ("lock.fill", "This address uses an encrypted connection")
        } else if url.starts_with("http://") {
            ("exclamationmark.triangle", "Connection is not encrypted")
        } else {
            ("magnifyingglass", "Type an address or a search")
        };
        i.capsule.security.show(symbol, hint);
        i.capsule.security.view.setToolTip(Some(&NSString::from_str(hint)));
    }

    pub fn focus_address(&self) {
        unsafe {
            self.ivars().capsule.field.selectText(None);
            // Selecting this way does not go through becomeFirstResponder.
            self.performSelector_withObject_afterDelay(sel!(addressFocused), None, 0.0);
        }
    }

    fn focus_page(&self) {
        self.ivars().window.makeFirstResponder(Some(&self.ivars().page));
    }

    fn send(&self, event: Event) {
        // Fails only while quitting.
        let _ = self.ivars().proxy.send_event(event);
    }

    #[cfg(feature = "selftest")]
    pub fn type_address(&self, text: &str) {
        self.focus_address();
        self.ivars().capsule.field.setStringValue(&NSString::from_str(text));
        self.go_to_address_now();
    }

    #[cfg(feature = "selftest")]
    fn go_to_address_now(&self) {
        let field = &self.ivars().capsule.field;
        unsafe { field.sendAction_to(field.action(), field.target().as_deref()) };
    }

    #[cfg(feature = "selftest")]
    pub fn shown(&self) -> String {
        self.ivars().capsule.field.stringValue().to_string()
    }

    /// Clicks the middle of the page and presses A, as real window events.
    #[cfg(feature = "selftest")]
    pub fn click_page(&self) {
        let window = &self.ivars().window;
        let size = self.ivars().page.bounds().size;
        let at = NSPoint::new(size.width / 2.0, size.height / 2.0);
        let none = NSEventModifierFlags::empty();
        for kind in [NSEventType::MouseMoved, NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, at, none, 0.0, window.windowNumber(), None, 0, 1, 1.0,
            );
            window.sendEvent(&event.unwrap());
        }
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let a = ns_string!("a");
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind, at, none, 0.0, window.windowNumber(), None, a, a, false, 0,
            );
            window.sendEvent(&event.unwrap());
        }
    }

    /// Saves the whole window, toolbar included.
    #[cfg(feature = "selftest")]
    pub fn picture(&self, path: &std::path::Path) {
        // SAFETY: a window's content view always sits in its frame view.
        let Some(frame) = (unsafe { self.ivars().page.window().and_then(|w| w.contentView()).and_then(|v| v.superview()) }) else { return };
        let Some(rep) = frame.bitmapImageRepForCachingDisplayInRect(frame.bounds()) else { return };
        frame.cacheDisplayInRect_toBitmapImageRep(frame.bounds(), &rep);
        if let Some(data) = rep.TIFFRepresentation() {
            let _ = std::fs::write(path, data.to_vec());
        }
    }

    fn build_menus(&self, mtm: MainThreadMarker) {
        let own = |action| (action, true);
        let any = |action| (action, false);
        let menus = [
            ("Ferrite Servo", vec![("Hide", any(sel!(hide:)), "h"), ("Quit Ferrite Servo", any(sel!(terminate:)), "q")]),
            ("File", vec![("Open Address…", own(sel!(focusAddress:)), "l"), ("Close", any(sel!(performClose:)), "w")]),
            ("Edit", vec![
                ("Undo", any(sel!(undo:)), "z"),
                ("Cut", any(sel!(cut:)), "x"),
                ("Copy", any(sel!(copy:)), "c"),
                ("Paste", any(sel!(paste:)), "v"),
                ("Select All", any(sel!(selectAll:)), "a"),
            ]),
            ("View", vec![
                ("Back", own(sel!(pageBack:)), "["),
                ("Forward", own(sel!(pageForward:)), "]"),
                ("Reload", own(sel!(pageReload:)), "r"),
            ]),
        ];
        let bar = NSMenu::new(mtm);
        for (title, items) in menus {
            let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
            for (name, (action, own), key) in items {
                // SAFETY: each action takes one sender argument.
                unsafe {
                    let item = menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(name),
                        Some(action),
                        &NSString::from_str(key),
                    );
                    if own {
                        item.setTarget(Some(self));
                    }
                }
            }
            let holder = NSMenuItem::new(mtm);
            bar.addItem(&holder);
            bar.setSubmenu_forItem(Some(&menu), &holder);
        }
        NSApplication::sharedApplication(mtm).setMainMenu(Some(&bar));
    }
}
