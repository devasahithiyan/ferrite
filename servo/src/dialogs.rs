//! Dialogs, shown as sheets so that other tabs keep working.

use std::cell::RefCell;
use std::path::PathBuf;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::*;
use servo::{FilePicker, SimpleDialog};
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

use crate::{native, ui, Cmd, Event};

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("UI runs on the main thread")
}

/// Shows a sheet, then calls `done` with whether the first button was chosen.
fn sheet(window: &Window, title: &str, text: &str, buttons: &[&str], input: Option<&NSTextField>, done: impl FnOnce(bool) + 'static) {
    let alert = NSAlert::new(mtm());
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    for name in buttons {
        alert.addButtonWithTitle(&NSString::from_str(name));
    }
    if let Some(field) = input {
        alert.setAccessoryView(Some(field));
        alert.window().setInitialFirstResponder(Some(field));
    }
    let done = RefCell::new(Some(done));
    let block = RcBlock::new(move |answer: NSModalResponse| {
        if let Some(done) = done.take() {
            done(answer == NSAlertFirstButtonReturn);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&native(window).1, Some(&block));
}

/// alert(), confirm() and prompt(). The title names the site, so a page can't
/// pass its message off as Ferrite's.
pub fn page_dialog(window: &Window, dialog: SimpleDialog, host: Option<String>) {
    let title = format!("{} says", host.as_deref().unwrap_or("This page"));
    let text = dialog.message().to_string();
    match dialog {
        SimpleDialog::Alert(dialog) => sheet(window, &title, &text, &["OK"], None, move |_| dialog.confirm()),
        SimpleDialog::Confirm(dialog) => sheet(window, &title, &text, &["OK", "Cancel"], None, move |ok| {
            if ok { dialog.confirm() } else { dialog.dismiss() }
        }),
        SimpleDialog::Prompt(mut dialog) => {
            let field = NSTextField::initWithFrame(mtm().alloc(), ui::rect(0.0, 0.0, 260.0, 24.0));
            field.setStringValue(&NSString::from_str(dialog.current_value()));
            let typed = field.clone();
            sheet(window, &title, &text, &["OK", "Cancel"], Some(&field), move |ok| {
                if ok {
                    dialog.set_current_value(&typed.stringValue().to_string());
                    dialog.confirm();
                } else {
                    dialog.dismiss();
                }
            });
        }
    }
}

pub fn pick_files(window: &Window, picker: FilePicker) {
    let panel = NSOpenPanel::openPanel(mtm());
    panel.setAllowsMultipleSelection(picker.allow_select_multiple());
    panel.setCanChooseDirectories(picker.select_directory());
    panel.setCanChooseFiles(!picker.select_directory());
    let (picker, chosen) = (RefCell::new(Some(picker)), panel.clone());
    let block = RcBlock::new(move |answer: NSModalResponse| {
        let Some(mut picker) = picker.take() else { return };
        if answer != NSModalResponseOK {
            return picker.dismiss();
        }
        let paths: Vec<PathBuf> =
            chosen.URLs().iter().filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect();
        picker.select(&paths);
        picker.submit();
    });
    panel.beginSheetModalForWindow_completionHandler(&native(window).1, &block);
}

pub fn confirm_clearing(window: &Window, proxy: EventLoopProxy<Event>) {
    sheet(
        window,
        "Clear history and website data?",
        "This deletes your history, cookies and cached files, and signs you out of websites. Bookmarks are kept. You can't undo this.",
        &["Clear", "Cancel"],
        None,
        move |ok| {
            if ok {
                let _ = proxy.send_event(Event::Do(None, Cmd::DataCleared));
            }
        },
    );
}
