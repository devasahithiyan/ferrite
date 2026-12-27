//! The pieces the browser window is made of, and how they move.

use std::cell::Cell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{class, define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::{kCAMediaTimingFunctionEaseOut, CAMediaTimingFunction};

// Symbol effects live here; the classes are looked up by name.
#[link(name = "Symbols", kind = "framework")]
extern "C" {}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// Runs `changes` as one animation. Instant if the user turned on Reduce Motion.
pub fn animate(seconds: f64, changes: impl FnOnce(), done: impl Fn() + 'static) {
    let still = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    NSAnimationContext::beginGrouping();
    let context = NSAnimationContext::currentContext();
    context.setDuration(if still { 0.0 } else { seconds });
    // SAFETY: the constant is always present in QuartzCore.
    let ease = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseOut });
    context.setTimingFunction(Some(&ease));
    context.setCompletionHandler(Some(&RcBlock::new(done)));
    changes();
    NSAnimationContext::endGrouping();
}

fn symbol(name: &str, description: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    )
}

/// A symbol that can change into another one, optionally clickable.
pub struct Icon {
    pub view: Retained<NSView>,
    pub button: Retained<NSButton>,
    image: Retained<NSImageView>,
    shown: Cell<&'static str>,
}

impl Icon {
    pub fn new(name: &'static str, hint: &str, size: f64, mtm: MainThreadMarker) -> Icon {
        let frame = rect(0.0, 0.0, size, size);
        let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let image = NSImageView::initWithFrame(NSImageView::alloc(mtm), frame);
        image.setImage(symbol(name, hint).as_deref());
        image.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        // On top of the image, so the button gets every click.
        let button = NSButton::initWithFrame(NSButton::alloc(mtm), frame);
        button.setTitle(ns_string!(""));
        button.setBezelStyle(NSBezelStyle::Toolbar);
        button.setShowsBorderOnlyWhileMouseInside(true);
        button.setRefusesFirstResponder(true);
        view.addSubview(&image);
        view.addSubview(&button);
        let icon = Icon { view, button, image, shown: Cell::new(name) };
        icon.describe(hint);
        icon
    }

    fn describe(&self, hint: &str) {
        let hint = NSString::from_str(hint);
        self.button.setToolTip(Some(&hint));
        self.button.setAccessibilityLabel(Some(&hint));
    }

    /// Returns whether the symbol changed.
    pub fn show(&self, name: &'static str, hint: &str) -> bool {
        if self.shown.replace(name) == name {
            return false;
        }
        self.describe(hint);
        if let Some(image) = symbol(name, hint) {
            // SAFETY: both exist since macOS 14, the oldest version supported.
            unsafe {
                let change: Retained<NSObject> =
                    msg_send![class!(NSSymbolReplaceContentTransition), transition];
                let _: () = msg_send![&*self.image, setSymbolImage: &*image, withContentTransition: &*change];
            }
        }
        true
    }

    pub fn tint(&self, color: &NSColor) {
        self.image.setContentTintColor(Some(color));
    }

    pub fn bounce(&self) {
        // SAFETY: both exist since macOS 14, the oldest version supported.
        unsafe {
            let effect: Retained<NSObject> = msg_send![class!(NSSymbolBounceEffect), effect];
            let _: () = msg_send![&*self.image, addSymbolEffect: &*effect];
        }
    }
}

/// A panel floating over the page that fades and slides in and out.
pub struct Floating {
    pub view: Retained<NSView>,
    /// Holds the contents, clipped to the rounded corners.
    pub body: Retained<NSVisualEffectView>,
    open: Rc<Cell<bool>>,
    slide: f64,
}

impl Floating {
    /// `slide` is how far above (or below, if negative) its place it starts.
    pub fn new(slide: f64, mtm: MainThreadMarker) -> Floating {
        let frame = rect(0.0, 0.0, 100.0, 100.0);
        let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
        view.setWantsLayer(true);
        let shadow = NSShadow::new();
        shadow.setShadowBlurRadius(18.0);
        shadow.setShadowOffset(NSSize::new(0.0, -5.0));
        shadow.setShadowColor(Some(&NSColor::colorWithWhite_alpha(0.0, 0.3)));
        view.setShadow(Some(&shadow));
        let body = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
        body.setMaterial(NSVisualEffectMaterial::Popover);
        body.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        body.setState(NSVisualEffectState::Active);
        body.setAutoresizingMask(fill());
        body.setWantsLayer(true);
        if let Some(layer) = body.layer() {
            layer.setCornerRadius(12.0);
            layer.setMasksToBounds(true);
        }
        view.addSubview(&body);
        view.setHidden(true);
        Floating { view, body, open: Rc::new(Cell::new(false)), slide }
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    pub fn show(&self, place: NSRect) {
        let was_open = self.open.replace(true);
        if !was_open {
            let mut start = place;
            start.origin.y += self.slide;
            self.view.setFrame(start);
            self.view.setAlphaValue(0.0);
            self.view.setHidden(false);
        }
        let view = &self.view;
        animate(0.18, || {
            view.animator().setAlphaValue(1.0);
            view.animator().setFrame(place);
        }, || {});
    }

    pub fn hide(&self) {
        if !self.open.replace(false) {
            return;
        }
        let mut end = self.view.frame();
        end.origin.y += self.slide;
        let (view, open, hidden) = (&self.view, self.open.clone(), self.view.clone());
        animate(0.14, || {
            view.animator().setAlphaValue(0.0);
            view.animator().setFrame(end);
        }, move || {
            // It may have been opened again meanwhile.
            if !open.get() {
                hidden.setHidden(true);
            }
        });
    }
}

define_class!(
    // SAFETY: only overrides documented methods, and has no Drop.
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteAddressField"]
    pub struct AddressField;

    impl AddressField {
        // Tells its target, because there's no notification for getting focus.
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if ok {
                if let Some(target) = self.target() {
                    // Later, once the field has its editor.
                    let none: Option<&AnyObject> = None;
                    let _: () = unsafe {
                        msg_send![&*target, performSelector: sel!(addressFocused), withObject: none, afterDelay: 0.0f64]
                    };
                }
            }
            ok
        }

        // The first click selects the whole address, ready to be replaced.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let editing = self.currentEditor().is_some();
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            if let Some(editor) = self.currentEditor().filter(|_| !editing) {
                if editor.selectedRange().length == 0 {
                    unsafe { editor.selectAll(None) };
                }
            }
        }
    }
);

/// The rounded bar holding the address, with the page's state around it.
pub struct Capsule {
    pub view: Retained<NSView>,
    pub field: Retained<AddressField>,
    pub security: Icon,
    pub star: Icon,
    pub reload: Icon,
    outline: Retained<NSBox>,
    progress: Retained<NSBox>,
    loading: Cell<bool>,
}

const CAPSULE_HEIGHT: f64 = 32.0;

impl Capsule {
    pub fn new(mtm: MainThreadMarker) -> Capsule {
        let (w, h) = (600.0, CAPSULE_HEIGHT);
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, w, h));
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            layer.setCornerRadius(h / 2.0);
            layer.setMasksToBounds(true);
        }
        let outline = plain_box(&NSColor::quaternarySystemFillColor(), h / 2.0, mtm);
        outline.setFrame(rect(0.0, 0.0, w, h));
        outline.setAutoresizingMask(fill());

        let progress = plain_box(&NSColor::controlAccentColor(), 0.0, mtm);
        progress.setFrame(rect(0.0, 0.0, 0.0, 2.5));

        let security = Icon::new("magnifyingglass", "", 24.0, mtm);
        security.view.setFrameOrigin(NSPoint::new(7.0, 4.0));
        security.button.setHidden(true);

        // SAFETY: NSTextField's initWithFrame: has this signature.
        let field: Retained<AddressField> = unsafe {
            msg_send![super(AddressField::alloc(mtm).set_ivars(())), initWithFrame: rect(34.0, 7.0, w - 102.0, 18.0)]
        };
        field.setPlaceholderString(Some(ns_string!("Search or enter address")));
        plain_field(&field);
        field.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);

        let star = Icon::new("star", "Add bookmark", 26.0, mtm);
        star.view.setFrameOrigin(NSPoint::new(w - 62.0, 3.0));
        let reload = Icon::new("arrow.clockwise", "Reload", 26.0, mtm);
        reload.view.setFrameOrigin(NSPoint::new(w - 34.0, 3.0));
        for icon in [&star, &reload] {
            icon.view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        }
        for part in [&**outline as &NSView, &progress, &security.view, &field, &star.view, &reload.view] {
            view.addSubview(part);
        }

        view.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.heightAnchor().constraintEqualToConstant(h).setActive(true);
        view.widthAnchor().constraintGreaterThanOrEqualToConstant(220.0).setActive(true);
        // Wider than any window, but willing to shrink: fills what's free.
        let wide = view.widthAnchor().constraintEqualToConstant(6000.0);
        wide.setPriority(200.0);
        wide.setActive(true);

        let capsule = Capsule { view, field, security, star, reload, outline, progress, loading: Cell::new(false) };
        capsule.set_focused(false);
        capsule
    }

    #[cfg(feature = "selftest")]
    pub fn looks_focused(&self) -> bool {
        self.outline.borderWidth() == 2.0
    }

    pub fn set_focused(&self, focused: bool) {
        let color = if focused { NSColor::controlAccentColor() } else { NSColor::separatorColor() };
        self.outline.setBorderColor(&color);
        self.outline.setBorderWidth(if focused { 2.0 } else { 1.0 });
    }

    /// The site's name stands out, since that's the part worth checking.
    pub fn set_url(&self, url: &str) {
        let text = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(url),
        );
        let units = |s: &str| s.encode_utf16().count();
        let start = url.find("://").map_or(0, |at| at + 3);
        let end = url[start..].find('/').map_or(url.len(), |at| start + at);
        let host = NSRange::new(units(&url[..start]), units(&url[start..end]));
        let all = NSRange::new(0, units(url));
        // SAFETY: the values have the types these attributes need.
        unsafe {
            text.addAttribute_value_range(NSFontAttributeName, &NSFont::systemFontOfSize(13.0), all);
            text.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::secondaryLabelColor(), all);
            text.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::labelColor(), host);
        }
        self.field.setAttributedStringValue(&text);
    }

    pub fn set_progress(&self, loading: bool, amount: f64) {
        let bar = &self.progress;
        let width = self.view.frame().size.width;
        let was_loading = self.loading.replace(loading);
        if loading {
            if !was_loading {
                bar.setFrame(rect(0.0, 0.0, 0.0, 2.5));
                bar.setAlphaValue(1.0);
            }
            animate(0.3, || bar.animator().setFrame(rect(0.0, 0.0, width * amount, 2.5)), || {});
        } else if was_loading {
            animate(0.35, || {
                bar.animator().setFrame(rect(0.0, 0.0, width, 2.5));
                bar.animator().setAlphaValue(0.0);
            }, || {});
        }
    }
}

/// One line in the list under the address bar.
pub struct Choice {
    pub symbol: &'static str,
    pub title: String,
    pub detail: String,
    pub url: String,
}

/// The list under the address bar.
pub struct Suggestions {
    pub panel: Floating,
    highlight: Retained<NSBox>,
    rows: Retained<NSView>,
    choices: std::cell::RefCell<Vec<Choice>>,
    selected: Cell<usize>,
}

const ROW: f64 = 38.0;
const EDGE: f64 = 6.0;

impl Suggestions {
    pub fn new(mtm: MainThreadMarker) -> Suggestions {
        let panel = Floating::new(8.0, mtm);
        let highlight = plain_box(&NSColor::controlAccentColor().colorWithAlphaComponent(0.22), 8.0, mtm);
        let rows = NSView::new(mtm);
        panel.body.addSubview(&highlight);
        panel.body.addSubview(&rows);
        Suggestions { panel, highlight, rows, choices: Default::default(), selected: Cell::new(0) }
    }

    /// Shows `choices` hanging from `top`, the lower edge of the toolbar.
    pub fn show(&self, choices: Vec<Choice>, x: f64, top: f64, width: f64, target: &AnyObject) {
        let mtm = self.rows.mtm();
        let height = choices.len() as f64 * ROW + 2.0 * EDGE;
        for old in self.rows.subviews() {
            old.removeFromSuperview();
        }
        self.rows.setFrame(rect(0.0, 0.0, width, height));
        for (n, choice) in choices.iter().enumerate() {
            let row = NSView::initWithFrame(NSView::alloc(mtm), Self::row_frame(n, width, height));
            let inner = width - 2.0 * EDGE;
            let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(10.0, 9.0, 20.0, 20.0));
            icon.setImage(symbol(choice.symbol, "").as_deref());
            icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
            let split = (inner - 52.0) * 0.6;
            let title = label(&choice.title, mtm);
            title.setFrame(rect(40.0, 10.0, split, 18.0));
            let detail = label(&choice.detail, mtm);
            detail.setTextColor(Some(&NSColor::secondaryLabelColor()));
            detail.setAlignment(NSTextAlignment::Right);
            detail.setFrame(rect(40.0 + split, 10.0, inner - 52.0 - split, 18.0));
            let button = NSButton::initWithFrame(NSButton::alloc(mtm), rect(0.0, 0.0, inner, ROW));
            button.setTransparent(true);
            button.setRefusesFirstResponder(true);
            button.setTag(n as isize);
            button.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, {}", choice.title, choice.detail))));
            // SAFETY: the target implements this action.
            unsafe {
                button.setTarget(Some(target));
                button.setAction(Some(sel!(pickSuggestion:)));
            }
            for part in [&**icon as &NSView, &title, &detail, &button] {
                row.addSubview(part);
            }
            self.rows.addSubview(&row);
        }
        self.choices.replace(choices);
        self.selected.set(0);
        self.highlight.setFrame(Self::row_frame(0, width, height));
        let place = rect(x, top - height - 6.0, width, height);
        self.panel.show(place);
    }

    fn row_frame(n: usize, width: f64, height: f64) -> NSRect {
        rect(EDGE, height - EDGE - (n + 1) as f64 * ROW, width - 2.0 * EDGE, ROW)
    }

    /// Moves the highlight, wrapping at either end.
    pub fn step(&self, by: isize) {
        let count = self.choices.borrow().len() as isize;
        if count == 0 {
            return;
        }
        let next = (self.selected.get() as isize + by).rem_euclid(count) as usize;
        self.selected.set(next);
        let size = self.rows.frame().size;
        let highlight = &self.highlight;
        animate(0.12, || highlight.animator().setFrame(Self::row_frame(next, size.width, size.height)), || {});
    }

    /// The address for row `n`, or for the highlighted row.
    pub fn url(&self, n: Option<usize>) -> Option<String> {
        if !self.panel.is_open() {
            return None;
        }
        self.choices.borrow().get(n.unwrap_or(self.selected.get())).map(|c| c.url.clone())
    }
}

pub fn fill() -> NSAutoresizingMaskOptions {
    NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable
}

pub fn label(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l
}

/// A text field without its own frame, for use inside a rounded shape.
pub fn plain_field(f: &NSTextField) {
    f.setBordered(false);
    f.setDrawsBackground(false);
    f.setFocusRingType(NSFocusRingType::None);
    f.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    if let Some(cell) = f.cell() {
        cell.setUsesSingleLineMode(true);
        cell.setScrollable(true);
        cell.setSendsActionOnEndEditing(false);
    }
}

fn plain_box(color: &NSColor, radius: f64, mtm: MainThreadMarker) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setBorderWidth(0.0);
    b.setCornerRadius(radius);
    b.setFillColor(color);
    b
}

pub fn toolbar_item(id: &str, symbol_name: &str, hint: &str, mtm: MainThreadMarker) -> Retained<NSToolbarItem> {
    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), &NSString::from_str(id));
    dress(&item, symbol_name, hint);
    item
}

fn dress(item: &NSToolbarItem, symbol_name: &str, hint: &str) {
    item.setImage(symbol(symbol_name, hint).as_deref());
    item.setLabel(&NSString::from_str(hint));
    item.setToolTip(Some(&NSString::from_str(hint)));
    item.setBordered(true);
}

/// The toolbar's menu for everything that isn't about the current page.
pub fn library_item(mtm: MainThreadMarker) -> Retained<NSToolbarItem> {
    let item = NSMenuToolbarItem::initWithItemIdentifier(NSMenuToolbarItem::alloc(mtm), ns_string!("library"));
    dress(&item, "ellipsis", "Bookmarks, history and more");
    let menu = NSMenu::new(mtm);
    for (name, action) in [
        ("Bookmarks", sel!(showBookmarks:)),
        ("History", sel!(showHistory:)),
        ("Downloads", sel!(openDownloads:)),
        ("Find on Page…", sel!(showFind:)),
        ("New Private Window", sel!(newPrivateWindow:)),
        ("Clear Browsing Data…", sel!(clearBrowsingData:)),
    ] {
        // SAFETY: each action takes one sender argument.
        unsafe { menu.addItemWithTitle_action_keyEquivalent(&NSString::from_str(name), Some(action), ns_string!("")) };
    }
    item.setMenu(&menu);
    item.setShowsIndicator(false);
    item.into_super()
}
