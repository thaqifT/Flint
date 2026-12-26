mod address;
mod app;
mod blocker;
mod bookmarks;
mod chrome;
mod config;
mod downloads;
mod favicon;
mod fx;
mod history;
mod menu;
mod pages;
mod pagetint;
mod session;
mod settings;
mod settings_window;
mod util;
mod webview;

use objc2::runtime::ProtocolObject;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate};

fn main() {
    let mtm = MainThreadMarker::new().expect("Rusti must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

    let controller = app::AppController::new(mtm);
    let delegate: &ProtocolObject<dyn NSApplicationDelegate> = ProtocolObject::from_ref(&*controller);
    app.setDelegate(Some(delegate));

    let menu = menu::build_menu(mtm, util::any_ref(&*controller));
    app.setMainMenu(Some(&menu));

    app::launch(mtm, controller);
    app.run();
}
