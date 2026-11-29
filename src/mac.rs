//! macOS platform fixes for gpui 0.2.2.

use objc::runtime::{
    Class, Sel, class_addMethod, class_getInstanceMethod, method_getImplementation,
};

/// gpui's view class only registers `mouseDragged:`, so dragging with the
/// right or middle button never reaches the app (no mouse moves while panning).
/// gpui already decodes those events; route them to the same handler. Call
/// before opening a window (the class is built in a gpui constructor).
pub fn forward_other_button_drags() {
    let Some(class) = Class::get("GPUIView") else {
        return;
    };
    // SAFETY: `GPUIView` is registered; the added methods take the same
    // arguments (`self`, `_cmd`, `NSEvent*`) as the one whose handler they reuse.
    unsafe {
        let method = class_getInstanceMethod(class, Sel::register("mouseDragged:"));
        if method.is_null() {
            return;
        }
        let imp = method_getImplementation(method);
        let class = class as *const Class as *mut Class;
        for name in ["rightMouseDragged:", "otherMouseDragged:"] {
            // Fails harmlessly (returns NO) if gpui ever adds them itself.
            class_addMethod(class, Sel::register(name), imp, c"v@:@".as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use objc::runtime::{Class, Sel, class_getInstanceMethod, method_getImplementation};

    #[test]
    fn other_button_drags_reach_the_view() {
        super::forward_other_button_drags();
        let class = Class::get("GPUIView").expect("gpui registers its view class");
        let imp = |name| unsafe {
            let m = class_getInstanceMethod(class, Sel::register(name));
            assert!(!m.is_null(), "{name} missing");
            method_getImplementation(m) as usize
        };
        assert_eq!(imp("rightMouseDragged:"), imp("mouseDragged:"));
        assert_eq!(imp("otherMouseDragged:"), imp("mouseDragged:"));
    }
}
