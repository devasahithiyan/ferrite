mod address;
mod app;
mod blocker;
mod browser;
mod downloads;
mod import;
mod keychain;
mod lists;
mod pages;
mod passwords;
mod scheme;
mod settings;
mod store;
mod ui;
mod updates;

fn main() {
    if std::env::args().nth(1).as_deref() == Some(lists::FLAG) {
        std::process::exit(lists::run());
    }
    app::run();
}
