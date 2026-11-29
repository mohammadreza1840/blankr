//! The preferences both programs share: `settings.json` in the data folder. It is read
//! afresh each time, so each sees what the other wrote.

use std::path::PathBuf;

use serde_json::{Map, Value};

pub struct Prefs {
    path: PathBuf,
}

impl Prefs {
    pub fn shared() -> Prefs {
        Prefs { path: super::data_directory().join("settings.json") }
    }

    fn load(&self) -> Map<String, Value> {
        std::fs::read(&self.path).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    fn value(&self, key: &str) -> Option<Value> {
        self.load().remove(key)
    }

    fn set(&self, key: &str, value: Value) {
        let mut all = self.load();
        if all.get(key) == Some(&value) {
            return;
        }
        all.insert(key.to_owned(), value);
        let Some(folder) = self.path.parent() else { return };
        // Written beside the file and moved into place, so it is never half written.
        let partial = self.path.with_extension(format!("json.{}", std::process::id()));
        let saved = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&partial, serde_json::to_vec_pretty(&all)?))
            .and_then(|()| std::fs::rename(&partial, &self.path));
        if let Err(error) = saved {
            eprintln!("{}: saving preferences failed: {error}", crate::product().name);
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.value(key)?.as_bool()
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        self.value(key)?.as_f64()
    }

    pub fn string(&self, key: &str) -> Option<String> {
        Some(self.value(key)?.as_str()?.to_owned())
    }

    pub fn set_bool(&self, key: &str, value: bool) {
        self.set(key, Value::from(value));
    }

    pub fn set_number(&self, key: &str, value: f64) {
        self.set(key, Value::from(value));
    }

    pub fn set_string(&self, key: &str, value: &str) {
        self.set(key, Value::from(value));
    }
}
