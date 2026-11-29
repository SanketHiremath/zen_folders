//! Native NSMenu context menus.
//!
//! The menu is popped up from the main dispatch queue — i.e. *after* the current UI event has
//! been fully handled — because `popUpMenuPositioningItem:` runs a nested modal tracking loop
//! that must not run while the UI framework holds its own state borrowed.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSString};
use std::cell::Cell;

#[derive(Clone, Debug, Default)]
pub struct NativeMenuItem {
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    /// Display shortcut such as "⌘X", "⇧⌘N", "F2", "Del", "↩".
    pub shortcut: Option<String>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; this type does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZenMenuTarget"]
    #[ivars = Cell<isize>]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(zenPick:))]
        fn pick(&self, sender: &NSMenuItem) {
            self.ivars().set(sender.tag());
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(-1));
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Translates a display shortcut into (keyEquivalent, modifier mask).
pub fn key_equivalent(shortcut: &str) -> Option<(String, NSEventModifierFlags)> {
    let mut mask = NSEventModifierFlags::empty();
    let mut rest = shortcut;
    loop {
        let mut chars = rest.chars();
        let flag = match chars.next() {
            Some('⌘') => NSEventModifierFlags::Command,
            Some('⇧') => NSEventModifierFlags::Shift,
            Some('⌥') => NSEventModifierFlags::Option,
            Some('⌃') => NSEventModifierFlags::Control,
            _ => break,
        };
        mask |= flag;
        rest = chars.as_str();
    }
    let key = match rest {
        "" => return None,
        "Del" => "\u{F728}".to_string(),
        "↩" => "\r".to_string(),
        "⌫" => "\u{8}".to_string(),
        f if f.len() >= 2 && f.starts_with('F') && f[1..].chars().all(|c| c.is_ascii_digit()) => {
            let n: u32 = f[1..].parse().ok()?;
            char::from_u32(0xF703 + n)?.to_string()
        }
        k if k.chars().count() == 1 => k.to_lowercase(),
        _ => return None,
    };
    Some((key, mask))
}

/// Shows `items` as a native context menu at `(x, y)` in the key window's content coordinates
/// (top-left origin, points). `done` receives the chosen index, or `None` if dismissed.
pub fn popup(items: Vec<NativeMenuItem>, x: f64, y: f64, done: impl FnOnce(Option<usize>) + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            done(None);
            return;
        };
        done(show(mtm, &items, x, y));
    });
}

fn show(mtm: MainThreadMarker, items: &[NativeMenuItem], x: f64, y: f64) -> Option<usize> {
    let app = NSApplication::sharedApplication(mtm);
    let window = app.keyWindow().or_else(|| app.mainWindow())?;
    let view = window.contentView()?;
    let target = MenuTarget::new(mtm);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let action: Sel = sel!(zenPick:);
    for (i, it) in items.iter().enumerate() {
        if it.separator {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        }
        let (key, mask) = it.shortcut.as_deref().and_then(key_equivalent).unwrap_or_else(|| (String::new(), NSEventModifierFlags::empty()));
        // SAFETY: valid title/key strings and a selector implemented by `MenuTarget`.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&it.label),
                Some(action),
                &NSString::from_str(&key),
            )
        };
        item.setKeyEquivalentModifierMask(mask);
        // SAFETY: `target` outlives the (synchronous) menu tracking below.
        unsafe { item.setTarget(Some(&*target as &AnyObject)) };
        item.setTag(i as isize);
        item.setEnabled(it.enabled);
        item.setState(if it.checked { NSControlStateValueOn } else { NSControlStateValueOff });
        menu.addItem(&item);
    }
    let h = view.bounds().size.height;
    let p = if view.isFlipped() { NSPoint::new(x, y) } else { NSPoint::new(x, h - y) };
    menu.popUpMenuPositioningItem_atLocation_inView(None, p, Some(&view));
    let tag = target.ivars().get();
    (tag >= 0).then_some(tag as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts() {
        let (k, m) = key_equivalent("⇧⌘N").unwrap();
        assert_eq!(k, "n");
        assert!(m.contains(NSEventModifierFlags::Shift | NSEventModifierFlags::Command));
        assert_eq!(key_equivalent("F2").unwrap().0, "\u{F705}");
        assert_eq!(key_equivalent("⇧Del").unwrap().0, "\u{F728}");
        assert_eq!(key_equivalent("↩").unwrap().0, "\r");
        assert!(key_equivalent("weird").is_none());
    }
}
