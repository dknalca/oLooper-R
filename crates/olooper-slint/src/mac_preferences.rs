//! Add the standard preferences command to Slint's macOS application menu.
//! Slint 1.12 rebuilds that menu on changes, so installation is idempotent.
use crate::AppWindow;
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    ffi::{c_char, c_void, CStr},
    ptr,
};

type Obj = *mut c_void;
type Sel = *const c_void;
const TAG: isize = 0x4f4c5052;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Obj;
    fn objc_allocateClassPair(parent: Obj, name: *const c_char, extra: usize) -> Obj;
    fn objc_registerClassPair(class: Obj);
    fn class_addMethod(
        class: Obj,
        name: Sel,
        implementation: extern "C" fn(Obj, Sel, Obj),
        types: *const c_char,
    ) -> bool;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
}

thread_local! {
    static WINDOW: RefCell<slint::Weak<AppWindow>> = RefCell::new(slint::Weak::default());
    // Objective-C menu targets are weak. Keep this singleton alive for the process.
    static TARGET: RefCell<Obj> = const { RefCell::new(ptr::null_mut()) };
}

extern "C" fn open_preferences(_: Obj, _: Sel, _: Obj) {
    WINDOW.with(|window| {
        if let Some(window) = window.borrow().upgrade() {
            window.invoke_show_preferences();
        }
    });
}

unsafe fn selector(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

unsafe fn send0(object: Obj, name: &CStr) -> Obj {
    let send: unsafe extern "C" fn(Obj, Sel) -> Obj =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { send(object, selector(name)) }
}

pub fn register(window: &AppWindow) {
    WINDOW.with(|slot| *slot.borrow_mut() = window.as_weak());
}

/// Called only on Slint's main/UI thread, after the native menu has been created.
pub fn install() {
    unsafe {
        let application = send0(
            objc_getClass(c"NSApplication".as_ptr()),
            c"sharedApplication",
        );
        let menu = send0(application, c"mainMenu");
        if menu.is_null() {
            return;
        }
        let count: unsafe extern "C" fn(Obj, Sel) -> isize =
            std::mem::transmute(objc_msgSend as *const ());
        if count(menu, selector(c"numberOfItems")) < 1 {
            return;
        }
        let item_at: unsafe extern "C" fn(Obj, Sel, isize) -> Obj =
            std::mem::transmute(objc_msgSend as *const ());
        let first = item_at(menu, selector(c"itemAtIndex:"), 0);
        if first.is_null() {
            return;
        }
        let app_menu = send0(first, c"submenu");
        if app_menu.is_null() || !item_at(app_menu, selector(c"itemWithTag:"), TAG).is_null() {
            return;
        }
        let target = TARGET.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_null() {
                let name = c"OLooperSlintPreferencesTarget";
                let mut class = objc_getClass(name.as_ptr());
                if class.is_null() {
                    class = objc_allocateClassPair(
                        objc_getClass(c"NSObject".as_ptr()),
                        name.as_ptr(),
                        0,
                    );
                    if class.is_null() {
                        return ptr::null_mut();
                    }
                    if !class_addMethod(
                        class,
                        selector(c"openPreferences:"),
                        open_preferences,
                        c"v@:@".as_ptr(),
                    ) {
                        return ptr::null_mut();
                    }
                    objc_registerClassPair(class);
                }
                *slot = send0(class, c"new");
            }
            *slot
        });
        if target.is_null() {
            return;
        }
        let string: unsafe extern "C" fn(Obj, Sel, *const c_char) -> Obj =
            std::mem::transmute(objc_msgSend as *const ());
        let nsstring = objc_getClass(c"NSString".as_ptr());
        let title = string(
            nsstring,
            selector(c"stringWithUTF8String:"),
            c"Preferencias…".as_ptr(),
        );
        let key = string(nsstring, selector(c"stringWithUTF8String:"), c",".as_ptr());
        let alloc = send0(objc_getClass(c"NSMenuItem".as_ptr()), c"alloc");
        let init: unsafe extern "C" fn(Obj, Sel, Obj, Sel, Obj) -> Obj =
            std::mem::transmute(objc_msgSend as *const ());
        let item = init(
            alloc,
            selector(c"initWithTitle:action:keyEquivalent:"),
            title,
            selector(c"openPreferences:"),
            key,
        );
        if item.is_null() {
            return;
        }
        let set_target: unsafe extern "C" fn(Obj, Sel, Obj) =
            std::mem::transmute(objc_msgSend as *const ());
        let set_tag: unsafe extern "C" fn(Obj, Sel, isize) =
            std::mem::transmute(objc_msgSend as *const ());
        let insert: unsafe extern "C" fn(Obj, Sel, Obj, isize) =
            std::mem::transmute(objc_msgSend as *const ());
        set_target(item, selector(c"setTarget:"), target);
        set_tag(item, selector(c"setTag:"), TAG);
        insert(
            app_menu,
            selector(c"insertItem:atIndex:"),
            item,
            count(app_menu, selector(c"numberOfItems")).min(1),
        );
        let release: unsafe extern "C" fn(Obj, Sel) =
            std::mem::transmute(objc_msgSend as *const ());
        release(item, selector(c"release"));
    }
}
