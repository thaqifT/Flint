//! Native main menu bar and key equivalents, plus dynamic History,
//! Bookmarks and Back/Forward history menus driven by `NSMenuDelegate`.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSMenu, NSMenuDelegate, NSMenuItem, NSEventModifierFlags};
use objc2_foundation::{NSString, NSObject};

use crate::settings::{Appearance, TabLayout};
use crate::util::nsstr;

fn ns(s: &str) -> Retained<NSString> {
    nsstr(s)
}

fn item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<Sel>,
    key: &str,
    mods: NSEventModifierFlags,
    target: Option<&AnyObject>,
) -> Retained<NSMenuItem> {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns(title),
            action,
            &ns(key),
        )
    };
    if !key.is_empty() {
        item.setKeyEquivalentModifierMask(mods);
    }
    if let Some(target) = target {
        unsafe {
            item.setTarget(Some(target));
        }
    }
    item
}

fn sep(mtm: MainThreadMarker, menu: &NSMenu) {
    menu.addItem(&NSMenuItem::separatorItem(mtm));
}

struct Mods;

impl Mods {
    const NONE: NSEventModifierFlags = NSEventModifierFlags(0);
    const CMD: NSEventModifierFlags = NSEventModifierFlags::Command;
    const CTRL: NSEventModifierFlags = NSEventModifierFlags::Control;
    const OPT_CMD: NSEventModifierFlags =
        NSEventModifierFlags::from_bits_truncate(NSEventModifierFlags::Option.0 | NSEventModifierFlags::Command.0);
    const SHIFT_CMD: NSEventModifierFlags = NSEventModifierFlags::from_bits_truncate(
        NSEventModifierFlags::Shift.0 | NSEventModifierFlags::Command.0,
    );
    const CTRL_SHIFT: NSEventModifierFlags = NSEventModifierFlags::from_bits_truncate(
        NSEventModifierFlags::Control.0 | NSEventModifierFlags::Shift.0,
    );
    const CTRL_CMD: NSEventModifierFlags = NSEventModifierFlags::from_bits_truncate(
        NSEventModifierFlags::Control.0 | NSEventModifierFlags::Command.0,
    );
}

/// Add a static submenu to a top-level menu item and return the submenu.
fn submenu(mtm: MainThreadMarker, main: &NSMenu, title: &str) -> Retained<NSMenu> {
    let top = item(mtm, title, None, "", Mods::NONE, None);
    let sub = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(title));
    main.addItem(&top);
    main.setSubmenu_forItem(Some(&sub), &top);
    sub
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicMenuKind {
    Back,
    Forward,
    History,
    Bookmarks,
    TabLayout,
    Appearance,
}

struct DynamicMenuDelegateIvars {
    kind: DynamicMenuKind,
    target: Retained<AnyObject>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DynamicMenuDelegateIvars]
    struct DynamicMenuDelegate;

    unsafe impl NSObjectProtocol for DynamicMenuDelegate {}

    unsafe impl NSMenuDelegate for DynamicMenuDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            rebuild_dynamic_menu(self.ivars().kind, &self.ivars().target, menu);
        }
    }
);

impl DynamicMenuDelegate {
    fn new(mtm: MainThreadMarker, kind: DynamicMenuKind, target: Retained<AnyObject>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DynamicMenuDelegateIvars { kind, target });
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// NSMenu.delegate is weak; keep every dynamic delegate alive for the
    /// lifetime of the application menu bar and toolbar context menus.
    static DELEGATES: RefCell<Vec<Retained<DynamicMenuDelegate>>> = const { RefCell::new(Vec::new()) };
}

fn rebuild_dynamic_menu(kind: DynamicMenuKind, target: &AnyObject, menu: &NSMenu) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    menu.removeAllItems();
    menu.setAutoenablesItems(false);

    match kind {
        DynamicMenuKind::Back | DynamicMenuKind::Forward => {
            let forward = kind == DynamicMenuKind::Forward;
            let entries = if forward {
                crate::app::forward_menu_entries()
            } else {
                crate::app::back_menu_entries()
            };
            if entries.is_empty() {
                let empty = item(
                    mtm,
                    if forward { "No Forward History" } else { "No Back History" },
                    None,
                    "",
                    Mods::NONE,
                    None,
                );
                empty.setEnabled(false);
                menu.addItem(&empty);
                return;
            }
            for (title, step) in entries {
                let entry = item(
                    mtm,
                    &title,
                    Some(sel!(openBackForwardStep:)),
                    "",
                    Mods::NONE,
                    Some(target),
                );
                entry.setTag(step as isize);
                menu.addItem(&entry);
            }
        }
        DynamicMenuKind::History => {
            let back = item(mtm, "Back", Some(sel!(goBack:)), "[", Mods::CMD, Some(target));
            let forward = item(mtm, "Forward", Some(sel!(goForward:)), "]", Mods::CMD, Some(target));
            menu.addItem(&back);
            menu.addItem(&forward);
            sep(mtm, menu);

            let entries = crate::app::history_menu_entries();
            if entries.is_empty() {
                let empty = item(mtm, "No History", None, "", Mods::NONE, None);
                empty.setEnabled(false);
                menu.addItem(&empty);
            } else {
                for (title, url) in entries {
                    let entry = item(
                        mtm,
                        &title,
                        Some(sel!(openHistoryEntry:)),
                        "",
                        Mods::NONE,
                        Some(target),
                    );
                    let obj = ns(&url);
                    unsafe { entry.setRepresentedObject(Some(crate::util::any_ref(&*obj))) };
                    menu.addItem(&entry);
                }
            }
            sep(mtm, menu);
            menu.addItem(&item(
                mtm,
                "Clear History…",
                Some(sel!(clearHistoryMenu:)),
                "",
                Mods::NONE,
                Some(target),
            ));
        }
        DynamicMenuKind::Bookmarks => {
            menu.addItem(&item(
                mtm,
                "Bookmark This Page",
                Some(sel!(toggleBookmark:)),
                "d",
                Mods::CMD,
                Some(target),
            ));
            sep(mtm, menu);

            let entries = crate::app::bookmarks_menu_entries();
            if entries.is_empty() {
                let empty = item(mtm, "No Bookmarks", None, "", Mods::NONE, None);
                empty.setEnabled(false);
                menu.addItem(&empty);
            } else {
                for (title, url) in entries {
                    let entry = item(
                        mtm,
                        &title,
                        Some(sel!(openBookmark:)),
                        "",
                        Mods::NONE,
                        Some(target),
                    );
                    let obj = ns(&url);
                    unsafe { entry.setRepresentedObject(Some(crate::util::any_ref(&*obj))) };
                    menu.addItem(&entry);
                }
            }
        }
        DynamicMenuKind::TabLayout => {
            let current = crate::app::settings_snapshot().tab_layout;
            for layout in TabLayout::ALL {
                let title = match layout {
                    TabLayout::Horizontal => "Horizontal Tabs",
                    TabLayout::Left => "Sidebar on Left",
                    TabLayout::Right => "Sidebar on Right",
                };
                let entry = item(
                    mtm,
                    title,
                    Some(sel!(selectTabLayout:)),
                    "",
                    Mods::NONE,
                    Some(target),
                );
                entry.setTag(layout.index() as isize);
                entry.setState(if layout == current { 1 } else { 0 });
                menu.addItem(&entry);
            }
        }
        DynamicMenuKind::Appearance => {
            let current = crate::app::settings_snapshot().appearance;
            for appearance in Appearance::ALL {
                let entry = item(
                    mtm,
                    appearance.display_name(),
                    Some(sel!(selectAppearance:)),
                    "",
                    Mods::NONE,
                    Some(target),
                );
                entry.setTag(appearance.index() as isize);
                entry.setState(if appearance == current { 1 } else { 0 });
                menu.addItem(&entry);
            }
        }
    }
}

/// Create a menu whose items are rebuilt from live browser state whenever it
/// opens (Back/Forward history, History, Bookmarks).
pub fn make_dynamic_menu(
    mtm: MainThreadMarker,
    title: &str,
    kind: DynamicMenuKind,
    target: &AnyObject,
) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(title));
    menu.setAutoenablesItems(false);
    let retained_target = unsafe {
        Retained::retain(target as *const AnyObject as *mut AnyObject)
            .expect("controller target must be non-null")
    };
    let delegate = DynamicMenuDelegate::new(mtm, kind, retained_target);
    menu.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*delegate)));
    DELEGATES.with(|cell| cell.borrow_mut().push(delegate));
    menu
}

fn make_dynamic_submenu(
    mtm: MainThreadMarker,
    main: &NSMenu,
    title: &str,
    kind: DynamicMenuKind,
    target: &AnyObject,
) -> Retained<NSMenu> {
    let top = item(mtm, title, None, "", Mods::NONE, None);
    let menu = make_dynamic_menu(mtm, title, kind, target);
    main.addItem(&top);
    main.setSubmenu_forItem(Some(&menu), &top);
    menu
}

pub fn build_menu(mtm: MainThreadMarker, target: &AnyObject) -> Retained<NSMenu> {
    let main = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("Main Menu"));
    main.setAutoenablesItems(true);

    // Flint (application) menu ------------------------------------------------
    let app_menu = submenu(mtm, &main, "Flint");
    app_menu.addItem(&item(
        mtm,
        "About Flint",
        Some(sel!(orderFrontStandardAboutPanel:)),
        "",
        Mods::NONE,
        None,
    ));
    app_menu.addItem(&item(
        mtm,
        "Make Flint Default Browser…",
        Some(sel!(makeDefaultBrowser:)),
        "",
        Mods::NONE,
        Some(target),
    ));
    sep(mtm, &app_menu);
    app_menu.addItem(&item(
        mtm,
        "Settings…",
        Some(sel!(openSettings:)),
        ",",
        Mods::CMD,
        Some(target),
    ));
    sep(mtm, &app_menu);
    app_menu.addItem(&item(
        mtm,
        "Hide Flint",
        Some(sel!(hide:)),
        "h",
        Mods::CMD,
        None,
    ));
    app_menu.addItem(&item(
        mtm,
        "Hide Others",
        Some(sel!(hideOtherApplications:)),
        "h",
        Mods::OPT_CMD,
        None,
    ));
    app_menu.addItem(&item(
        mtm,
        "Show All",
        Some(sel!(unhideAllApplications:)),
        "",
        Mods::NONE,
        None,
    ));
    sep(mtm, &app_menu);
    app_menu.addItem(&item(
        mtm,
        "Quit Flint",
        Some(sel!(terminate:)),
        "q",
        Mods::CMD,
        None,
    ));

    // File -------------------------------------------------------------------
    let file = submenu(mtm, &main, "File");
    file.addItem(&item(mtm, "New Tab", Some(sel!(newTab:)), "t", Mods::CMD, Some(target)));
    file.addItem(&item(mtm, "Close Tab", Some(sel!(closeTab:)), "w", Mods::CMD, Some(target)));
    file.addItem(&item(
        mtm,
        "Reopen Closed Tab",
        Some(sel!(reopenClosedTab:)),
        "T",
        Mods::SHIFT_CMD,
        Some(target),
    ));
    sep(mtm, &file);
    file.addItem(&item(
        mtm,
        "Open Location…",
        Some(sel!(focusAddress:)),
        "l",
        Mods::CMD,
        Some(target),
    ));
    file.addItem(&item(
        mtm,
        "Open File…",
        Some(sel!(openFile:)),
        "o",
        Mods::CMD,
        Some(target),
    ));
    sep(mtm, &file);
    file.addItem(&item(
        mtm,
        "Print…",
        Some(sel!(printPage:)),
        "p",
        Mods::CMD,
        Some(target),
    ));

    // Edit -------------------------------------------------------------------
    let edit = submenu(mtm, &main, "Edit");
    edit.addItem(&item(mtm, "Undo", Some(sel!(undo:)), "z", Mods::CMD, None));
    edit.addItem(&item(
        mtm,
        "Redo",
        Some(sel!(redo:)),
        "z",
        Mods::SHIFT_CMD,
        None,
    ));
    sep(mtm, &edit);
    edit.addItem(&item(mtm, "Cut", Some(sel!(cut:)), "x", Mods::CMD, None));
    edit.addItem(&item(mtm, "Copy", Some(sel!(copy:)), "c", Mods::CMD, None));
    edit.addItem(&item(mtm, "Paste", Some(sel!(paste:)), "v", Mods::CMD, None));
    edit.addItem(&item(mtm, "Delete", Some(sel!(delete:)), "", Mods::NONE, None));
    edit.addItem(&item(
        mtm,
        "Select All",
        Some(sel!(selectAll:)),
        "a",
        Mods::CMD,
        None,
    ));
    sep(mtm, &edit);
    let find = submenu(mtm, &edit, "Find");
    find.addItem(&item(
        mtm,
        "Find…",
        Some(sel!(showFind:)),
        "f",
        Mods::CMD,
        Some(target),
    ));
    find.addItem(&item(
        mtm,
        "Find Next",
        Some(sel!(findNextAction:)),
        "g",
        Mods::CMD,
        Some(target),
    ));
    find.addItem(&item(
        mtm,
        "Find Previous",
        Some(sel!(findPreviousAction:)),
        "G",
        Mods::SHIFT_CMD,
        Some(target),
    ));

    // View -------------------------------------------------------------------
    let view = submenu(mtm, &main, "View");
    view.addItem(&item(
        mtm,
        "Reload Page",
        Some(sel!(reloadPage:)),
        "r",
        Mods::CMD,
        Some(target),
    ));
    view.addItem(&item(
        mtm,
        "Force Reload",
        Some(sel!(forceReload:)),
        "r",
        Mods::OPT_CMD,
        Some(target),
    ));
    view.addItem(&item(
        mtm,
        "Stop",
        Some(sel!(stopLoading:)),
        ".",
        Mods::CMD,
        Some(target),
    ));
    sep(mtm, &view);
    view.addItem(&item(
        mtm,
        "Zoom In",
        Some(sel!(zoomIn:)),
        "+",
        Mods::CMD,
        Some(target),
    ));
    view.addItem(&item(
        mtm,
        "Zoom Out",
        Some(sel!(zoomOut:)),
        "-",
        Mods::CMD,
        Some(target),
    ));
    view.addItem(&item(
        mtm,
        "Actual Size",
        Some(sel!(zoomReset:)),
        "0",
        Mods::CMD,
        Some(target),
    ));
    sep(mtm, &view);
    make_dynamic_submenu(mtm, &view, "Tab Layout", DynamicMenuKind::TabLayout, target);
    make_dynamic_submenu(mtm, &view, "Appearance", DynamicMenuKind::Appearance, target);
    sep(mtm, &view);
    view.addItem(&item(
        mtm,
        "Downloads",
        Some(sel!(showDownloads:)),
        "l",
        Mods::OPT_CMD,
        Some(target),
    ));
    sep(mtm, &view);
    view.addItem(&item(
        mtm,
        "Enter Full Screen",
        Some(sel!(toggleFullScreen:)),
        "f",
        Mods::CTRL_CMD,
        None,
    ));

    // History (dynamic) ------------------------------------------------------
    make_dynamic_submenu(mtm, &main, "History", DynamicMenuKind::History, target);

    // Bookmarks (dynamic) ----------------------------------------------------
    make_dynamic_submenu(mtm, &main, "Bookmarks", DynamicMenuKind::Bookmarks, target);

    // Window -----------------------------------------------------------------
    let window = submenu(mtm, &main, "Window");
    window.addItem(&item(
        mtm,
        "Minimize",
        Some(sel!(performMiniaturize:)),
        "m",
        Mods::CMD,
        None,
    ));
    window.addItem(&item(
        mtm,
        "Zoom",
        Some(sel!(performZoom:)),
        "",
        Mods::NONE,
        None,
    ));
    sep(mtm, &window);
    window.addItem(&item(
        mtm,
        "Tab Overview",
        Some(sel!(toggleOverview:)),
        "\\",
        Mods::SHIFT_CMD,
        Some(target),
    ));
    sep(mtm, &window);
    window.addItem(&item(
        mtm,
        "Next Tab",
        Some(sel!(nextTab:)),
        "\t",
        Mods::CTRL,
        Some(target),
    ));
    window.addItem(&item(
        mtm,
        "Previous Tab",
        Some(sel!(previousTab:)),
        "\t",
        Mods::CTRL_SHIFT,
        Some(target),
    ));
    sep(mtm, &window);

    let tab_selectors: [Sel; 8] = [
        sel!(selectTab1:),
        sel!(selectTab2:),
        sel!(selectTab3:),
        sel!(selectTab4:),
        sel!(selectTab5:),
        sel!(selectTab6:),
        sel!(selectTab7:),
        sel!(selectTab8:),
    ];
    for (i, selector) in tab_selectors.into_iter().enumerate() {
        let title = format!("Select Tab {}", i + 1);
        let key = format!("{}", i + 1);
        window.addItem(&item(
            mtm,
            &title,
            Some(selector),
            &key,
            Mods::CMD,
            Some(target),
        ));
    }
    window.addItem(&item(
        mtm,
        "Last Tab",
        Some(sel!(selectLastTab:)),
        "9",
        Mods::CMD,
        Some(target),
    ));
    sep(mtm, &window);
    window.addItem(&item(
        mtm,
        "Bring All to Front",
        Some(sel!(arrangeInFront:)),
        "",
        Mods::NONE,
        None,
    ));

    // Help -------------------------------------------------------------------
    let help = submenu(mtm, &main, "Help");
    help.addItem(&item(
        mtm,
        "Flint Help",
        Some(sel!(openHelp:)),
        "",
        Mods::NONE,
        Some(target),
    ));
    help.addItem(&item(
        mtm,
        "Keyboard Shortcuts",
        Some(sel!(openShortcuts:)),
        "",
        Mods::NONE,
        Some(target),
    ));
    sep(mtm, &help);
    help.addItem(&item(
        mtm,
        "Release Notes",
        Some(sel!(openReleaseNotes:)),
        "",
        Mods::NONE,
        Some(target),
    ));
    help.addItem(&item(
        mtm,
        "Report an Issue…",
        Some(sel!(reportIssue:)),
        "",
        Mods::NONE,
        Some(target),
    ));

    main
}
