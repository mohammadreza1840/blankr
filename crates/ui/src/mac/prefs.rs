//! Preferences in the editor's defaults domain, which the helper reads and writes too.

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_foundation::NSUserDefaults;

use super::ns;

#[derive(Clone)]
pub struct Prefs(Retained<NSUserDefaults>);

impl Prefs {
    /// The editor's preferences, from either program.
    pub fn shared() -> Prefs {
        let editor = super::editor_id();
        if editor != super::bundle_id()
            && let Some(suite) = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&ns(&editor)))
        {
            return Prefs(suite);
        }
        Prefs(NSUserDefaults::standardUserDefaults())
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        let key = ns(key);
        self.0.objectForKey(&key).map(|_| self.0.boolForKey(&key))
    }

    pub fn set_bool(&self, key: &str, value: bool) {
        self.0.setBool_forKey(value, &ns(key));
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        let key = ns(key);
        self.0.objectForKey(&key).map(|_| self.0.doubleForKey(&key))
    }

    pub fn set_number(&self, key: &str, value: f64) {
        self.0.setDouble_forKey(value, &ns(key));
    }

    pub fn string(&self, key: &str) -> Option<String> {
        self.0.stringForKey(&ns(key)).map(|s| s.to_string())
    }

    pub fn set_string(&self, key: &str, value: &str) {
        // SAFETY: a string is a valid property-list value.
        unsafe { self.0.setObject_forKey(Some(&ns(value)), &ns(key)) };
    }
}
