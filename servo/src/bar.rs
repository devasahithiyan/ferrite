//! A tab's toolbar, its suggestions and the page's pop-up menus.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
#[cfg(feature = "selftest")]
use objc2_core_graphics::{CGEvent, CGEventField};
use servo::{ContextMenuItem, EmbedderControl, EmbedderControlId, SelectElementOption, SelectElementOptionOrOptgroup};
use winit::event_loop::EventLoopProxy;
use winit::window::{Window, WindowId};

use crate::menus::Menus;
use crate::ui::{self, Capsule, Choice, Suggestions};
use crate::{address, browser, native, store, with_store, Cmd, Event};

pub struct Ivars {
    id: WindowId,
    window: Retained<NSWindow>,
    page: Retained<NSView>,
    overlay: Retained<Overlay>,
    pub capsule: Capsule,
    suggestions: Suggestions,
    back: Retained<NSToolbarItem>,
    forward: Retained<NSToolbarItem>,
    new_tab: Retained<NSToolbarItem>,
    more: Retained<NSToolbarItem>,
    proxy: EventLoopProxy<Event>,
    /// A menu the page asked for, until it's shown.
    waiting: RefCell<Option<EmbedderControl>>,
    chosen: Cell<Option<usize>>,
}

define_class!(
    // SAFETY: only overrides a documented method, and has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteServoOverlay"]
    /// Lies over the page, and lets clicks through where it's empty.
    pub struct Overlay;

    impl Overlay {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, at: NSPoint) -> *mut NSView {
            let hit: *mut NSView = unsafe { msg_send![super(self), hitTest: at] };
            if std::ptr::eq(hit, &**self) { std::ptr::null_mut() } else { hit }
        }
    }
);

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
            let i = self.ivars();
            let picked = i.suggestions.url(None);
            if let Some(url) = picked.or_else(|| browser::typed(&i.capsule.field.stringValue().to_string())) {
                self.go(url);
            }
        }

        #[unsafe(method(pickSuggestion:))]
        fn pick_suggestion(&self, row: &NSButton) {
            if let Some(url) = self.ivars().suggestions.url(Some(row.tag() as usize)) {
                self.go(url);
            }
        }

        #[unsafe(method(newTab:))]
        fn new_tab(&self, _: Option<&AnyObject>) {
            self.send(Cmd::NewTab);
        }

        #[unsafe(method(pageBack:))]
        fn page_back(&self, _: Option<&AnyObject>) {
            self.send(Cmd::Back);
        }

        #[unsafe(method(pageForward:))]
        fn page_forward(&self, _: Option<&AnyObject>) {
            self.send(Cmd::Forward);
        }

        #[unsafe(method(pageReload:))]
        fn page_reload(&self, _: Option<&AnyObject>) {
            self.send(Cmd::Reload);
        }

        #[unsafe(method(toggleBookmark:))]
        fn toggle_bookmark(&self, _: Option<&AnyObject>) {
            self.send(Cmd::ToggleBookmark);
        }

        #[unsafe(method(addressFocused))]
        fn address_focused(&self) {
            let capsule = &self.ivars().capsule;
            capsule.set_focused(capsule.field.currentEditor().is_some());
        }

        #[unsafe(method(chooseItem:))]
        fn choose_item(&self, item: &NSMenuItem) {
            self.ivars().chosen.set(Some(item.tag() as usize));
        }

        #[unsafe(method(showWaitingMenu))]
        fn show_waiting_menu(&self) {
            let control = self.ivars().waiting.take();
            match control {
                Some(EmbedderControl::SelectElement(mut select)) => {
                    let menu = self.menu();
                    let marked = select.selected_options();
                    let add = |option: &SelectElementOption| {
                        self.item(&menu, &option.label, option.id, !option.is_disabled, marked.contains(&option.id));
                    };
                    for option in select.options() {
                        match option {
                            SelectElementOptionOrOptgroup::Option(option) => add(option),
                            SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                                self.item(&menu, label, 0, false, false);
                                options.iter().for_each(add);
                            }
                        }
                    }
                    let place = select.position();
                    if let Some(id) = self.pop(&menu, place.min.x, place.max.y) {
                        let mut picked = marked;
                        if !select.allow_select_multiple() {
                            picked = vec![id];
                        } else if let Some(at) = picked.iter().position(|p| *p == id) {
                            picked.remove(at);
                        } else {
                            picked.push(id);
                        }
                        select.select(picked);
                    }
                    select.submit();
                }
                Some(EmbedderControl::ContextMenu(context)) => {
                    let menu = self.menu();
                    for (n, item) in context.items().iter().enumerate() {
                        match item {
                            ContextMenuItem::Item { label, enabled, .. } => self.item(&menu, label, n, *enabled, false),
                            ContextMenuItem::Separator => menu.addItem(&NSMenuItem::separatorItem(self.mtm())),
                        }
                    }
                    let place = context.position();
                    let chosen = self.pop(&menu, place.min.x, place.min.y);
                    let action = chosen.and_then(|n| match context.items().get(n) {
                        Some(ContextMenuItem::Item { action, .. }) => Some(*action),
                        _ => None,
                    });
                    match action {
                        Some(action) => context.select(action),
                        None => context.dismiss(),
                    }
                }
                _ => {}
            }
        }
    }

    unsafe impl NSControlTextEditingDelegate for Bar {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, control: &NSControl, _: &NSTextView, command: Sel) -> bool {
            let escape = command == sel!(cancelOperation:);
            let list = &self.ivars().suggestions;
            if list.panel.is_open() {
                let step = [(sel!(moveDown:), 1), (sel!(moveUp:), -1)].into_iter().find(|(s, _)| *s == command);
                if let Some((_, by)) = step {
                    list.step(by);
                } else if escape {
                    list.panel.hide();
                }
                return (escape || step.is_some()).into();
            }
            if escape {
                control.abortEditing();
                self.focus_page();
            }
            escape.into()
        }

        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, _: &NSNotification) {
            self.suggest();
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn text_ended(&self, _: &NSNotification) {
            self.ivars().suggestions.panel.hide();
            // Checked once the change of focus has settled.
            unsafe { self.performSelector_withObject_afterDelay(sel!(addressFocused), None, 0.0) };
        }
    }

    unsafe impl NSTextFieldDelegate for Bar {}

    unsafe impl NSToolbarDelegate for Bar {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn item_for(&self, _: &NSToolbar, id: &NSString, _insert: bool) -> Option<Retained<NSToolbarItem>> {
            let i = self.ivars();
            match id.to_string().as_str() {
                "back" => Some(i.back.clone()),
                "forward" => Some(i.forward.clone()),
                "new" => Some(i.new_tab.clone()),
                "library" => Some(i.more.clone()),
                _ => {
                    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), id);
                    item.setView(Some(&i.capsule.view));
                    item.setBordered(false);
                    item.setVisibilityPriority(NSToolbarItemVisibilityPriorityHigh);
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
    NSArray::from_retained_slice(&["back", "forward", "address", "new", "library"].map(NSString::from_str))
}

impl Bar {
    pub fn attach(window: &Window, proxy: EventLoopProxy<Event>, menus: &Menus) -> Retained<Bar> {
        let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
        let id = window.id();
        let (page, window) = native(window);
        // SAFETY: NSView's initWithFrame: has this signature.
        let overlay: Retained<Overlay> =
            unsafe { msg_send![super(Overlay::alloc(mtm).set_ivars(())), initWithFrame: page.bounds()] };
        overlay.setWantsLayer(true);
        // Beside the page, not in it: Servo turns the page's layers upside down.
        // SAFETY: a window's content view always sits in its frame view.
        if let Some(frame) = unsafe { page.superview() } {
            frame.addSubview_positioned_relativeTo(&overlay, NSWindowOrderingMode::Above, Some(&page));
        }
        let suggestions = Suggestions::new(mtm);
        overlay.addSubview(&suggestions.panel.view);

        let more = ui::library_item(mtm);
        if let Some(item) = more.downcast_ref::<NSMenuToolbarItem>() {
            item.setMenu(&menus.more());
        }
        let this = Bar::alloc(mtm).set_ivars(Ivars {
            id,
            window: window.clone(),
            page,
            overlay,
            capsule: Capsule::new(mtm),
            suggestions,
            back: ui::toolbar_item("back", "chevron.left", "Back", mtm),
            forward: ui::toolbar_item("forward", "chevron.right", "Forward", mtm),
            new_tab: ui::toolbar_item("new", "plus", "New tab", mtm),
            more,
            proxy,
            waiting: RefCell::default(),
            chosen: Cell::new(None),
        });
        // SAFETY: NSObject's init has this signature.
        let this: Retained<Bar> = unsafe { msg_send![super(this), init] };
        let i = this.ivars();
        // SAFETY: every action is implemented above. Targets and delegates are
        // weak, and the tab keeps this object as long as its window.
        unsafe {
            for (item, action) in
                [(&i.back, sel!(pageBack:)), (&i.forward, sel!(pageForward:)), (&i.new_tab, sel!(newTab:))]
            {
                item.setAutovalidates(false);
                item.setTarget(Some(&this));
                item.setAction(Some(action));
            }
            i.back.setNavigational(true);
            i.forward.setNavigational(true);
            i.capsule.field.setDelegate(Some(ProtocolObject::from_ref(&*this)));
            for (control, action) in [
                (&***i.capsule.field as &NSControl, sel!(goToAddress:)),
                (&**i.capsule.reload.button, sel!(pageReload:)),
                (&**i.capsule.star.button, sel!(toggleBookmark:)),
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
        this
    }

    /// Forgets delayed work, so nothing reaches a closed tab.
    pub fn detach(&self) {
        unsafe { NSObject::cancelPreviousPerformRequestsWithTarget(self) };
        self.ivars().waiting.take();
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

    pub fn star(&self, shown: bool, on: bool) {
        let star = &self.ivars().capsule.star;
        if on {
            star.show("star.fill", "Remove bookmark");
            star.tint(&NSColor::systemYellowColor());
        } else {
            star.show("star", "Add bookmark");
            star.tint(&NSColor::secondaryLabelColor());
        }
        star.view.setHidden(!shown);
    }

    pub fn burst(&self) {
        self.ivars().capsule.burst();
    }

    fn suggest(&self) {
        let i = self.ivars();
        let typed = i.capsule.field.stringValue().to_string();
        let Some(url) = address::resolve(&typed) else { return i.suggestions.panel.hide() };
        let search = url == address::search(&typed);
        let mut choices = vec![Choice {
            symbol: if search { "magnifyingglass" } else { "globe" },
            title: typed.trim().to_string(),
            detail: if search { format!("Search {}", address::search_name()) } else { "Open address".into() },
            url: url.clone(),
        }];
        let same = |a: &str| store::bare(a).trim_end_matches('/') == store::bare(&url).trim_end_matches('/');
        let found = with_store(|s| s.suggest(&typed, 6));
        choices.extend(found.into_iter().filter(|s| !same(&s.url)).map(|s| {
            let short = store::bare(&s.url).trim_end_matches('/').to_string();
            Choice {
                symbol: if s.bookmark { "star.fill" } else { "clock" },
                title: if s.title.is_empty() { short.clone() } else { s.title },
                detail: short,
                url: s.url,
            }
        }));
        i.overlay.setFrame(i.page.frame());
        let capsule = &i.capsule.view;
        let at = capsule.convertRect_toView(capsule.bounds(), Some(&i.overlay));
        i.suggestions.show(choices, at.origin.x, i.overlay.frame().size.height, at.size.width, self);
    }

    fn go(&self, url: String) {
        self.ivars().suggestions.panel.hide();
        self.focus_page();
        self.send(Cmd::Go(url));
    }

    pub fn focus_address(&self) {
        unsafe {
            self.ivars().capsule.field.selectText(None);
            // Selecting this way does not go through becomeFirstResponder.
            self.performSelector_withObject_afterDelay(sel!(addressFocused), None, 0.0);
        }
    }

    pub fn focus_page(&self) {
        let i = self.ivars();
        if i.capsule.field.currentEditor().is_some() || i.window.firstResponder().is_none() {
            i.window.makeFirstResponder(Some(&i.page));
        }
    }

    pub fn send(&self, cmd: Cmd) {
        // Fails only while quitting.
        let _ = self.ivars().proxy.send_event(Event::Do(Some(self.ivars().id), cmd));
    }

    /// Shows a menu for the page, a moment later: menus wait for an answer,
    /// and Servo may still change its mind about a dropdown.
    pub fn pop_up(&self, control: EmbedderControl) {
        self.ivars().waiting.replace(Some(control));
        unsafe { self.performSelector_withObject_afterDelay(sel!(showWaitingMenu), None, 0.06) };
    }

    /// Forgets a menu that hasn't been shown yet. True if it was a dropdown.
    pub fn cancel_pop_up(&self, id: EmbedderControlId) -> bool {
        let mut waiting = self.ivars().waiting.borrow_mut();
        if waiting.as_ref().map(|c| c.id()) != Some(id) {
            return false;
        }
        matches!(waiting.take(), Some(EmbedderControl::SelectElement(_)))
    }

    fn menu(&self) -> Retained<NSMenu> {
        let menu = NSMenu::new(self.mtm());
        menu.setAutoenablesItems(false);
        menu
    }

    fn item(&self, menu: &NSMenu, label: &str, tag: usize, enabled: bool, marked: bool) {
        // SAFETY: the action is implemented above, and the menu is gone before
        // this object is.
        unsafe {
            let item = menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(label), Some(sel!(chooseItem:)), ns_string!(""),
            );
            item.setTarget(Some(self));
            item.setTag(tag as isize);
            item.setEnabled(enabled);
            item.setState(if marked { NSControlStateValueOn } else { NSControlStateValueOff });
        }
    }

    /// Shows the menu at a place in the page, in pixels, and returns the choice.
    fn pop(&self, menu: &NSMenu, x: i32, y: i32) -> Option<usize> {
        let i = self.ivars();
        i.chosen.set(None);
        #[cfg(feature = "selftest")]
        if let Some(n) = crate::selftest::menu_choice(menu) {
            return Some(n);
        }
        let scale = i.window.backingScaleFactor();
        let at = NSPoint::new(f64::from(x) / scale, f64::from(y) / scale);
        menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&i.page));
        i.chosen.take()
    }

    #[cfg(feature = "selftest")]
    pub fn type_address(&self, text: &str) {
        self.focus_address();
        self.ivars().capsule.field.setStringValue(&NSString::from_str(text));
        self.suggest();
    }

    #[cfg(feature = "selftest")]
    pub fn press_return(&self) {
        let field = &self.ivars().capsule.field;
        unsafe { field.sendAction_to(field.action(), field.target().as_deref()) };
    }

    #[cfg(feature = "selftest")]
    pub fn shown(&self) -> String {
        self.ivars().capsule.field.stringValue().to_string()
    }

    #[cfg(feature = "selftest")]
    pub fn suggesting(&self) -> bool {
        self.ivars().suggestions.panel.is_open()
    }

    /// Clicks a place in the page, in points from its top left, as real events.
    #[cfg(feature = "selftest")]
    pub fn click(&self, x: f64, y: f64, right: bool) {
        let window = &self.ivars().window;
        let at = NSPoint::new(x, self.ivars().page.bounds().size.height - y);
        let kinds = if right {
            [NSEventType::MouseMoved, NSEventType::RightMouseDown, NSEventType::RightMouseUp]
        } else {
            [NSEventType::MouseMoved, NSEventType::LeftMouseDown, NSEventType::LeftMouseUp]
        };
        for kind in kinds {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, at, NSEventModifierFlags::empty(), 0.0, window.windowNumber(), None, 0, 1, 1.0,
            );
            let mut event = event.unwrap();
            if right {
                // Events made this way always say they are from the left button.
                let raw = event.CGEvent().unwrap();
                CGEvent::set_integer_value_field(Some(&raw), CGEventField::MouseEventButtonNumber, 1);
                event = NSEvent::eventWithCGEvent(&raw).unwrap();
            }
            window.sendEvent(&event);
        }
    }

    #[cfg(feature = "selftest")]
    pub fn press(&self, text: &str) {
        let (window, text) = (&self.ivars().window, NSString::from_str(text));
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind, NSPoint::new(0.0, 0.0), NSEventModifierFlags::empty(), 0.0, window.windowNumber(), None, &text, &text, false, 0,
            );
            window.sendEvent(&event.unwrap());
        }
    }

    #[cfg(feature = "selftest")]
    pub fn is_key(&self) -> bool {
        self.ivars().window.isKeyWindow()
    }

    #[cfg(feature = "selftest")]
    pub fn sheet(&self) -> Option<Retained<NSWindow>> {
        self.ivars().window.attachedSheet()
    }

    /// Saves the whole window, toolbar included.
    #[cfg(feature = "selftest")]
    pub fn picture(&self, path: &std::path::Path) {
        // SAFETY: a window's content view always sits in its frame view.
        let Some(frame) = (unsafe { self.ivars().window.contentView().and_then(|v| v.superview()) }) else { return };
        let Some(rep) = frame.bitmapImageRepForCachingDisplayInRect(frame.bounds()) else { return };
        frame.cacheDisplayInRect_toBitmapImageRep(frame.bounds(), &rep);
        if let Some(data) = rep.TIFFRepresentation() {
            let _ = std::fs::write(path, data.to_vec());
        }
    }
}
