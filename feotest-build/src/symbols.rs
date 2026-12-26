//! Link references by namespace. A registration in one namespace cannot satisfy another.
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Symbols<'a>(BTreeSet<(&'a str, &'a str)>);

impl<'a> Symbols<'a> {
    pub fn register(&mut self, kind: &'a str, name: &'a str) -> bool {
        self.0.insert((kind, name))
    }
    pub fn resolve(&self, kind: &str, name: &str) -> Result<(), String> {
        if self.0.contains(&(kind, name)) {
            Ok(())
        } else {
            Err(format!("{kind}-unresolved: {name}"))
        }
    }
    pub fn check(&self, form: &Value) -> Result<(), String> {
        if let Some(name) = form["satisfies"].as_str() {
            self.resolve("check", name)?;
        }
        Ok(())
    }
}
