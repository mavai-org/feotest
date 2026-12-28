//! Resolve resource references within the document that declares their roots.
use serde_yaml::{Mapping, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

pub fn watch(path: &Path) -> Result<(), String> {
    let path = path
        .to_str()
        .ok_or("Cargo cannot track a non-UTF-8 build input")?;
    if path.contains(['\r', '\n']) {
        return Err("Cargo cannot track multiline paths".into());
    }
    println!("cargo:rerun-if-changed={path}");
    Ok(())
}

struct Root {
    path: PathBuf,
    used: bool,
}

struct Resources<'a> {
    directory: &'a Path,
    roots: BTreeMap<String, Root>,
}

impl Resources<'_> {
    fn resolve(&mut self, reference: &str) -> Result<PathBuf, String> {
        let Some(reference) = reference.strip_prefix('@') else {
            return Ok(self.directory.join(reference));
        };
        let (name, file) = reference
            .split_once('/')
            .filter(|(_, f)| !f.is_empty())
            .ok_or("root reference requires @name/file")?;
        let root = self
            .roots
            .get_mut(name)
            .ok_or_else(|| format!("roots-reference-undeclared: {name}"))?;
        root.used = true;
        let path = root.path.join(file);
        // Track the spelled path as well as the resolved target so retargeting a link rebuilds.
        watch(&path)?;
        let canonical = path
            .canonicalize()
            .map_err(|e| format!("input-file-unreadable: {reference}: {e}"))?;
        if !canonical.starts_with(&root.path) {
            return Err(format!("reference escapes root {name}"));
        }
        Ok(canonical)
    }

    fn text(&mut self, value: &mut Value) -> Result<(), String> {
        if let Some(file) = value.get("file").and_then(Value::as_str) {
            let path = self.resolve(file)?;
            watch(&path)?;
            *value = Value::String(
                fs::read_to_string(&path)
                    .map_err(|e| format!("input-file-unreadable: {file}: {e}"))?,
            );
        }
        Ok(())
    }

    fn part(&mut self, part: &mut Value) -> Result<(), String> {
        if let Some(text) = part.get_mut("text") {
            return self.text(text);
        }
        for kind in ["image", "audio", "document", "file"] {
            if let Some(reference) = part.get(kind).and_then(Value::as_str) {
                let path = self.resolve(reference)?;
                watch(&path)?;
                let bytes = fs::read(&path)
                    .map_err(|e| format!("input-file-unreadable: {reference}: {e}"))?;
                let filename = Path::new(reference)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("invalid media filename")?;
                part[kind] =
                    serde_yaml::to_value(serde_json::json!({"filename":filename,"bytes":bytes}))
                        .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn contract(&mut self, data: &mut Value) -> Result<(), String> {
        for entry in data["inputs"]
            .as_sequence_mut()
            .expect("contract schema checked")
        {
            let input = if entry.get("input").is_some() {
                &mut entry["input"]
            } else {
                &mut *entry
            };
            if let Some(parts) = input.as_sequence_mut() {
                for part in &mut *parts {
                    self.part(part)?;
                }
                if let [part] = parts.as_slice() {
                    if let Some(text) = part.get("text").and_then(Value::as_str) {
                        *input = Value::String(text.into());
                    }
                }
            } else if input.is_mapping() {
                self.part(input)?;
                if let Some(text) = input.get("text").and_then(Value::as_str) {
                    *input = Value::String(text.into());
                }
            }
            if let Some(rubric) = entry.get_mut("rubric") {
                self.text(rubric)?;
            }
            if let Some(expected) = entry.get_mut("expected") {
                if let Some(items) = expected.as_sequence_mut() {
                    for item in items {
                        if let Some(rubric) = item.get_mut("rubric") {
                            self.text(rubric)?;
                        }
                    }
                } else if let Some(rubric) = expected.get_mut("rubric") {
                    self.text(rubric)?;
                }
            }
        }
        Ok(())
    }

    fn configuration(&mut self, point: &mut Value) -> Result<(), String> {
        for field in ["system-prompt", "request-template"] {
            if let Some(text) = point.get_mut(field) {
                self.text(text)?;
            }
        }
        Ok(())
    }
}

pub fn resolve(
    path: &Path,
    data: &mut Value,
    contract: bool,
) -> Result<crate::operands::Tables, String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let mut resources = Resources {
        directory,
        roots: BTreeMap::new(),
    };
    let declarations = data
        .as_mapping_mut()
        .expect("document schema checked")
        .remove("roots")
        .unwrap_or_else(|| Value::Mapping(Mapping::new()));
    for (key, value) in declarations.as_mapping().expect("roots schema checked") {
        let name = key.as_str().expect("root key is text");
        let declared = value.as_str().expect("root value is text");
        let windows = declared.as_bytes();
        if Path::new(declared).is_absolute()
            || declared.starts_with("\\\\")
            || (windows.get(1) == Some(&b':') && matches!(windows.get(2), Some(b'/' | b'\\')))
        {
            return Err(format!("roots-value-malformed: {name}"));
        }
        let variable = format!("MAVAI_ROOT_{}", name.to_ascii_uppercase().replace('-', "_"));
        println!("cargo:rerun-if-env-changed={variable}");
        let effective =
            env::var_os(&variable).map_or_else(|| PathBuf::from(declared), PathBuf::from);
        let root = directory.join(effective);
        let path = root
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| format!("roots-directory-missing: {name}"))?;
        resources
            .roots
            .insert(name.to_owned(), Root { path, used: false });
    }
    let mut operands = crate::operands::Tables::new();
    if contract {
        operands = crate::operands::resolve(data, |rubric| resources.text(rubric))?;
        resources.contract(data)?;
    } else {
        for (_, service) in data["services"]
            .as_mapping_mut()
            .expect("services schema checked")
        {
            if !matches!(
                service["type"].as_str(),
                Some("language-model" | "language-model-judge")
            ) {
                continue;
            }
            resources
                .configuration(&mut service["configuration"])
                .map_err(|error| {
                    if error.starts_with("roots-reference-undeclared:") {
                        format!("services-{error}")
                    } else {
                        error
                    }
                })?;
            if let Some(points) = service
                .get_mut("explorations")
                .and_then(Value::as_sequence_mut)
            {
                for point in points {
                    resources.configuration(point)?;
                }
            }
            if let Some(points) = service
                .get_mut("optimizations")
                .and_then(Value::as_sequence_mut)
            {
                for point in points {
                    if let Some(initial) = point.get_mut("initial") {
                        resources.configuration(initial)?;
                    }
                }
            }
        }
    }
    if let Some((name, _)) = resources.roots.iter().find(|(_, root)| !root.used) {
        return Err(format!("roots-dead-declaration: {name}"));
    }
    Ok(operands)
}
