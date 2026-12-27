//! The pieces the browser window is made of, and how they move.

use std::cell::Cell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{class, define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::{
    kCAFillModeBackwards, kCAFillModeForwards, kCAMediaTimingFunctionEaseOut, CABasicAnimation, CACurrentMediaTime,
    CAGradientLayer, CALayer, CAMediaTiming, CAMediaTimingFunction, CASpringAnimation, CATransaction, CATransform3D,
    NSValueCATransform3DAdditions,
};

// Symbol effects live here; the classes are looked up by name.
#[link(name = "Symbols", kind = "framework")]
extern "C" {}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn still() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Where a view springs from on its way to its normal place.
#[derive(Clone, Copy)]
pub struct From {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub alpha: f64,
    pub delay: f64,
}

pub const PLACE: From = From { x: 0.0, y: 0.0, scale: 1.0, alpha: 1.0, delay: 0.0 };

/// Moves and scales about the middle of the layer.
fn transform(layer: &CALayer, from: From) -> Retained<NSValue> {
    let (size, anchor) = (layer.bounds().size, layer.anchorPoint());
    let mut t = CATransform3D::new_scale(from.scale, from.scale, 1.0);
    t.m41 = from.x + (0.5 - anchor.x) * size.width * (1.0 - from.scale);
    t.m42 = from.y + (0.5 - anchor.y) * size.height * (1.0 - from.scale);
    unsafe { NSValue::valueWithCATransform3D(t) }
}

/// Lets a view spring into place. Only its picture moves: the view is already
/// where it belongs, so clicks and layout are right from the start.
pub fn spring(view: &NSView, from: From) {
    if still() {
        return;
    }
    view.setWantsLayer(true);
    let Some(layer) = view.layer() else { return };
    let animate = |key: &str, start: &AnyObject, end: &AnyObject, damping: f64| {
        let key = NSString::from_str(key);
        let a = CASpringAnimation::animationWithKeyPath(Some(&key));
        a.setStiffness(320.0);
        a.setDamping(damping);
        // SAFETY: the values have the types these properties need.
        unsafe {
            a.setFromValue(Some(start));
            a.setToValue(Some(end));
            a.setFillMode(kCAFillModeBackwards);
        }
        a.setDuration(a.settlingDuration());
        a.setBeginTime(CACurrentMediaTime() + from.delay);
        layer.addAnimation_forKey(&a, Some(&key));
    };
    animate("transform", &transform(&layer, from), &transform(&layer, PLACE), 24.0);
    if from.alpha < 1.0 {
        // No bounce, since opacity can't go past 1.
        animate("opacity", &NSNumber::new_f64(from.alpha), &NSNumber::new_f64(1.0), 36.0);
    }
}

/// Holds a view slightly smaller until `spring` lets it go.
fn press(view: &NSView) {
    view.setWantsLayer(true);
    let Some(layer) = view.layer().filter(|_| !still()) else { return };
    let a = CABasicAnimation::animationWithKeyPath(Some(ns_string!("transform")));
    // SAFETY: a transform is what this property needs.
    unsafe {
        a.setToValue(Some(&transform(&layer, From { scale: 0.78, ..PLACE })));
        a.setFillMode(kCAFillModeForwards);
    }
    a.setDuration(0.08);
    a.setRemovedOnCompletion(false);
    layer.addAnimation_forKey(&a, Some(ns_string!("transform")));
}

define_class!(
    // SAFETY: only overrides documented methods, and has no Drop.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteIconButton"]
    pub struct IconButton;

    impl IconButton {
        // Returns once the mouse button is up again.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let icon = unsafe { self.superview() };
            if let Some(icon) = &icon {
                press(icon);
            }
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            if let Some(icon) = &icon {
                spring(icon, From { scale: 0.78, ..PLACE });
            }
        }
    }
);

/// Runs `changes` as one animation. Instant if the user turned on Reduce Motion.
pub fn animate(seconds: f64, changes: impl FnOnce(), done: impl Fn() + 'static) {
    NSAnimationContext::beginGrouping();
    let context = NSAnimationContext::currentContext();
    context.setDuration(if still() { 0.0 } else { seconds });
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
    pub button: Retained<IconButton>,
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
        // SAFETY: NSButton's initWithFrame: has this signature.
        let button: Retained<IconButton> =
            unsafe { msg_send![super(IconButton::alloc(mtm).set_ivars(())), initWithFrame: frame] };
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
        let view = &self.view;
        view.setHidden(false);
        if !was_open {
            spring(view, From { y: self.slide * 2.0, scale: 0.94, alpha: 0.0, ..PLACE });
        }
        animate(if was_open { 0.18 } else { 0.0 }, || {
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
    progress: Retained<NSView>,
    loading: Cell<bool>,
}

const CAPSULE_HEIGHT: f64 = 32.0;

impl Capsule {
    pub fn new(mtm: MainThreadMarker) -> Capsule {
        let (w, h) = (600.0, CAPSULE_HEIGHT);
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, w, h));
        // Not clipped, so it can glow. Its contents are.
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            layer.setMasksToBounds(false);
            layer.setShadowOffset(NSSize::new(0.0, 0.0));
            layer.setShadowRadius(7.0);
        }
        let clip = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, w, h));
        clip.setAutoresizingMask(fill());
        clip.setWantsLayer(true);
        if let Some(layer) = clip.layer() {
            layer.setCornerRadius(h / 2.0);
            layer.setMasksToBounds(true);
        }
        view.addSubview(&clip);
        let outline = plain_box(&NSColor::textBackgroundColor(), h / 2.0, mtm);
        outline.setFrame(rect(0.0, 0.0, w, h));
        outline.setAutoresizingMask(fill());

        // From a magnet's blue end to its red one.
        let progress = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 0.0, 3.0));
        let gradient = CAGradientLayer::new();
        let (blue, red) = (south().CGColor(), north().CGColor());
        // SAFETY: Core Graphics colours are objects too, and an array of them
        // is what this property needs.
        unsafe {
            let object = |c: &objc2_core_graphics::CGColor| &*(c as *const _ as *const AnyObject);
            gradient.setColors(Some(&NSArray::from_slice(&[object(&blue), object(&red)])));
        }
        gradient.setStartPoint(NSPoint::new(0.0, 0.5));
        gradient.setEndPoint(NSPoint::new(1.0, 0.5));
        progress.setLayer(Some(&gradient));
        progress.setWantsLayer(true);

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
            clip.addSubview(part);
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
        if let Some(layer) = self.view.layer() {
            let glowed = layer.shadowOpacity() > 0.0;
            layer.setShadowColor(Some(&NSColor::controlAccentColor().CGColor()));
            layer.setShadowOpacity(if focused { 0.55 } else { 0.0 });
            if focused && !glowed {
                spring(&self.view, From { scale: 0.985, ..PLACE });
            }
        }
    }

    /// Filings fly off the star when a page is bookmarked.
    pub fn burst(&self) {
        self.star.bounce();
        let Some(layer) = self.view.layer().filter(|_| !still()) else { return };
        let star = self.star.view.frame();
        let (x, y) = (star.origin.x + star.size.width / 2.0, star.origin.y + star.size.height / 2.0);
        let mut filings = Vec::new();
        CATransaction::begin();
        for n in 0..14 {
            let angle = f64::from(n) / 14.0 * std::f64::consts::TAU;
            let filing = CALayer::new();
            filing.setBounds(rect(0.0, 0.0, 7.0, 2.0));
            filing.setCornerRadius(1.0);
            filing.setBackgroundColor(Some(&if angle.cos() < 0.0 { south() } else { north() }.CGColor()));
            filing.setOpacity(0.0);
            layer.addSublayer(&filing);
            let at = |distance: f64| {
                let mut t = CATransform3D::new_rotation(angle, 0.0, 0.0, 1.0);
                t.m41 = x + angle.cos() * distance;
                t.m42 = y + angle.sin() * distance;
                unsafe { NSValue::valueWithCATransform3D(t) }
            };
            let reach = if n % 2 == 0 { 26.0 } else { 19.0 };
            let ends: [(&str, Retained<AnyObject>, Retained<AnyObject>); 2] = [
                ("transform", at(5.0).into(), at(reach).into()),
                ("opacity", NSNumber::new_f64(1.0).into(), NSNumber::new_f64(0.0).into()),
            ];
            for (key, start, end) in ends {
                let key = NSString::from_str(key);
                let a = CABasicAnimation::animationWithKeyPath(Some(&key));
                // SAFETY: the values have the types these properties need.
                unsafe {
                    a.setFromValue(Some(&start));
                    a.setToValue(Some(&end));
                    a.setTimingFunction(Some(&CAMediaTimingFunction::functionWithName(kCAMediaTimingFunctionEaseOut)));
                }
                a.setDuration(0.55);
                filing.addAnimation_forKey(&a, Some(&key));
            }
            filings.push(filing);
        }
        let done = RcBlock::new(move || filings.iter().for_each(|f| f.removeFromSuperlayer()));
        unsafe { CATransaction::setCompletionBlock(Some(&done)) };
        CATransaction::commit();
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
                bar.setFrame(rect(0.0, 0.0, 0.0, 3.0));
                bar.setAlphaValue(1.0);
            }
            animate(0.3, || bar.animator().setFrame(rect(0.0, 0.0, width * amount, 3.0)), || {});
        } else if was_loading {
            animate(0.35, || {
                bar.animator().setFrame(rect(0.0, 0.0, width, 3.0));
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
struct Row {
    view: Retained<NSView>,
    icon: Retained<NSImageView>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    button: Retained<NSButton>,
}

impl Row {
    fn new(n: usize, mtm: MainThreadMarker) -> Row {
        let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(10.0, 9.0, 20.0, 20.0));
        icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        let detail = label("", mtm);
        detail.setTextColor(Some(&NSColor::secondaryLabelColor()));
        detail.setAlignment(NSTextAlignment::Right);
        let button = NSButton::initWithFrame(NSButton::alloc(mtm), rect(0.0, 0.0, 10.0, ROW));
        button.setTransparent(true);
        button.setRefusesFirstResponder(true);
        button.setTag(n as isize);
        // SAFETY: `show` sets a target that implements this action.
        unsafe { button.setAction(Some(sel!(pickSuggestion:))) };
        let row = Row { view: NSView::new(mtm), icon, title: label("", mtm), detail, button };
        for part in [&**row.icon as &NSView, &row.title, &row.detail, &row.button] {
            row.view.addSubview(part);
        }
        row
    }
}

pub struct Suggestions {
    pub panel: Floating,
    highlight: Retained<NSBox>,
    rows: Retained<NSView>,
    /// Made as needed and then reused, because typing refills the list.
    made: std::cell::RefCell<Vec<Row>>,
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
        Suggestions { panel, highlight, rows, made: Default::default(), choices: Default::default(), selected: Cell::new(0) }
    }

    /// Shows `choices` hanging from `top`, the lower edge of the toolbar.
    pub fn show(&self, choices: Vec<Choice>, x: f64, top: f64, width: f64, target: &AnyObject) {
        let mtm = self.rows.mtm();
        let height = choices.len() as f64 * ROW + 2.0 * EDGE;
        let opening = !self.panel.is_open();
        self.rows.setFrame(rect(0.0, 0.0, width, height));
        let mut made = self.made.borrow_mut();
        while made.len() < choices.len() {
            let row = Row::new(made.len(), mtm);
            self.rows.addSubview(&row.view);
            made.push(row);
        }
        for (n, row) in made.iter().enumerate() {
            row.view.setHidden(n >= choices.len());
            let Some(choice) = choices.get(n) else { continue };
            let inner = width - 2.0 * EDGE;
            let split = (inner - 52.0) * 0.6;
            row.view.setFrame(Self::row_frame(n, width, height));
            row.icon.setImage(symbol(choice.symbol, "").as_deref());
            row.title.setStringValue(&NSString::from_str(&choice.title));
            row.title.setFrame(rect(40.0, 10.0, split, 18.0));
            row.detail.setStringValue(&NSString::from_str(&choice.detail));
            row.detail.setFrame(rect(40.0 + split, 10.0, inner - 52.0 - split, 18.0));
            row.button.setFrame(rect(0.0, 0.0, inner, ROW));
            let spoken = format!("{}, {}", choice.title, choice.detail);
            row.button.setAccessibilityLabel(Some(&NSString::from_str(&spoken)));
            // SAFETY: the target implements the button's action.
            unsafe { row.button.setTarget(Some(target)) };
            if opening {
                spring(&row.view, From { y: 14.0, alpha: 0.0, delay: n as f64 * 0.028, ..PLACE });
            }
        }
        drop(made);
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

/// The two ends of the magnet, as on the start page.
fn south() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(0.36, 0.58, 1.0, 1.0)
}

fn north() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.42, 0.40, 1.0)
}

/// The page, raised above the window on a rounded card.
pub fn page_card(page: &NSView, frame: NSRect, mtm: MainThreadMarker) -> Retained<NSView> {
    let card = NSView::initWithFrame(NSView::alloc(mtm), frame);
    card.setAutoresizingMask(fill());
    card.setWantsLayer(true);
    let shadow = NSShadow::new();
    shadow.setShadowBlurRadius(12.0);
    shadow.setShadowOffset(NSSize::new(0.0, -3.0));
    shadow.setShadowColor(Some(&NSColor::colorWithWhite_alpha(0.0, 0.38)));
    card.setShadow(Some(&shadow));
    page.setFrame(card.bounds());
    page.setAutoresizingMask(fill());
    page.setWantsLayer(true);
    if let Some(layer) = page.layer() {
        layer.setCornerRadius(11.0);
        layer.setMasksToBounds(true);
    }
    card.addSubview(page);
    card
}

/// Fades the window's own colour towards `color`.
pub fn tint_window(window: &NSWindow, color: &NSColor, turn: &Rc<Cell<u32>>) {
    let start = window.backgroundColor();
    let steps = if still() { 1 } else { 18 };
    let this = turn.get().wrapping_add(1);
    turn.set(this);
    let (window, color, turn, step) = (window.retain(), color.retain(), turn.clone(), Cell::new(0));
    let tick = RcBlock::new(move |timer: std::ptr::NonNull<NSTimer>| {
        step.set(step.get() + 1);
        let part = f64::from(step.get()) / f64::from(steps);
        // A newer fade replaces this one.
        if turn.get() == this {
            if let Some(mix) = start.blendedColorWithFraction_ofColor(part, &color) {
                window.setBackgroundColor(Some(&mix));
            }
        }
        if turn.get() != this || step.get() >= steps {
            // SAFETY: the timer passes itself, on the thread that made it.
            unsafe { timer.as_ref() }.invalidate();
        }
    });
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0 / 60.0, true, &tick) };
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
        ("Passwords", sel!(openPasswords:)),
        ("Allow Ads on This Site", sel!(toggleAdsHere:)),
        ("Print…", sel!(printPage:)),
        ("Find on Page…", sel!(showFind:)),
        ("New Private Window", sel!(newPrivateWindow:)),
        ("Settings", sel!(openSettings:)),
    ] {
        // SAFETY: each action takes one sender argument.
        unsafe { menu.addItemWithTitle_action_keyEquivalent(&NSString::from_str(name), Some(action), ns_string!("")) };
    }
    item.setMenu(&menu);
    item.setShowsIndicator(false);
    item.into_super()
}
