//! Shared summary loading and diagnostics for the Sumeragi report tools.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use norito::json::{self, Map, Value};

/// Error produced while loading or rendering a workspace report.
#[derive(Debug)]
pub enum ReportError {
    /// Filesystem input or output failed.
    Io(std::io::Error),
    /// Formatting into the report buffer failed.
    Fmt(fmt::Error),
    /// A JSON summary could not be decoded.
    Json {
        /// Path of the invalid summary.
        path: PathBuf,
        /// Decoder diagnostic.
        message: String,
    },
    /// A required JSON field was absent.
    MissingField {
        /// Path of the invalid summary.
        path: PathBuf,
        /// Missing field name.
        field: String,
    },
    /// A JSON field had the wrong type.
    InvalidType {
        /// Path of the invalid summary.
        path: PathBuf,
        /// Invalid field name.
        field: String,
        /// Required JSON type.
        expected: &'static str,
        /// Observed JSON type.
        actual: &'static str,
    },
    /// The summary declares a schema this report does not accept.
    UnsupportedSchema {
        /// Path of the invalid summary.
        path: PathBuf,
        /// Schema required by the report.
        expected: &'static str,
        /// Schema supplied by the summary.
        actual: String,
    },
    /// The artifact directory contained no summary inputs.
    EmptyDataset(PathBuf),
    /// Runs for one scenario disagreed on invariant metadata.
    Inconsistent {
        /// Scenario label.
        scenario: String,
        /// Description of the mismatch.
        detail: String,
    },
    /// Aggregating otherwise valid samples failed.
    Aggregate(String),
    /// Command-line or artifact-root input was invalid.
    Input(String),
}

impl fmt::Display for ReportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Fmt(error) => write!(formatter, "formatting error: {error}"),
            Self::Json { path, message } => write!(
                formatter,
                "failed to parse JSON summary {}: {message}",
                path.display()
            ),
            Self::MissingField { path, field } => {
                write!(
                    formatter,
                    "summary {} missing field `{field}`",
                    path.display()
                )
            }
            Self::InvalidType {
                path,
                field,
                expected,
                actual,
            } => write!(
                formatter,
                "field `{field}` in {} expected {expected} but found {actual}",
                path.display()
            ),
            Self::UnsupportedSchema {
                path,
                expected,
                actual,
            } => write!(
                formatter,
                "summary {} declares unsupported schema `{actual}`, expected `{expected}`",
                path.display()
            ),
            Self::EmptyDataset(root) => write!(
                formatter,
                "no *.summary.json files found in {}",
                root.display()
            ),
            Self::Inconsistent { scenario, detail } => write!(
                formatter,
                "scenario `{scenario}` has inconsistent data: {detail}"
            ),
            Self::Aggregate(detail) | Self::Input(detail) => formatter.write_str(detail),
        }
    }
}

impl std::error::Error for ReportError {}

impl From<std::io::Error> for ReportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<fmt::Error> for ReportError {
    fn from(error: fmt::Error) -> Self {
        Self::Fmt(error)
    }
}

/// Result type shared by report binaries.
pub type Result<T> = std::result::Result<T, ReportError>;

/// Return sorted `*.summary.json` files from a validated artifact directory.
pub fn summary_paths(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.exists() {
        return Err(ReportError::Input(format!(
            "artifact directory {} does not exist",
            root.display()
        )));
    }
    if !root.is_dir() {
        return Err(ReportError::Input(format!(
            "artifact path {} is not a directory",
            root.display()
        )));
    }

    let mut paths = Vec::new();
    for entry in root.read_dir()? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".summary.json"))
        {
            paths.push(path);
        }
    }
    paths.sort();
    if paths.is_empty() {
        Err(ReportError::EmptyDataset(root.to_path_buf()))
    } else {
        Ok(paths)
    }
}

/// Load a summary and require the top-level value to be an object.
pub fn read_summary(path: &Path) -> Result<Map> {
    let contents = std::fs::read_to_string(path)?;
    let value: Value = json::from_str(&contents).map_err(|err| ReportError::Json {
        path: path.to_owned(),
        message: err.to_string(),
    })?;
    match value {
        Value::Object(map) => Ok(map),
        other => Err(invalid_type(path, "<root>", "object", &other)),
    }
}

/// Read a required JSON object field.
pub fn require_object<'a>(map: &'a Map, key: &str, path: &Path) -> Result<&'a Map> {
    required_value(map, key, path).and_then(|value| match value {
        Value::Object(object) => Ok(object),
        other => Err(invalid_type(path, key, "object", other)),
    })
}

/// Read a required unsigned integer JSON field.
pub fn require_u64(map: &Map, key: &str, path: &Path) -> Result<u64> {
    let value = required_value(map, key, path)?;
    value
        .as_u64()
        .ok_or_else(|| invalid_type(path, key, "u64", value))
}

/// Read a required floating-point JSON field.
pub fn require_f64(map: &Map, key: &str, path: &Path) -> Result<f64> {
    let value = required_value(map, key, path)?;
    value
        .as_f64()
        .ok_or_else(|| invalid_type(path, key, "f64", value))
}

/// Read a required owned string JSON field.
pub fn require_string(map: &Map, key: &str, path: &Path) -> Result<String> {
    let value = required_value(map, key, path)?;
    match value {
        Value::String(string) => Ok(string.clone()),
        other => Err(invalid_type(path, key, "string", other)),
    }
}

fn required_value<'a>(map: &'a Map, key: &str, path: &Path) -> Result<&'a Value> {
    map.get(key).ok_or_else(|| ReportError::MissingField {
        path: path.to_path_buf(),
        field: key.into(),
    })
}

fn invalid_type(path: &Path, field: &str, expected: &'static str, value: &Value) -> ReportError {
    ReportError::InvalidType {
        path: path.to_path_buf(),
        field: field.into(),
        expected,
        actual: value_type(value),
    }
}

/// Return the canonical diagnostic name of a JSON value's type.
pub fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_are_ordered_and_fields_retain_path_diagnostics() {
        let root = std::env::temp_dir().join(format!(
            "iroha-report-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let a = root.join("a.summary.json");
        let b = root.join("b.summary.json");
        std::fs::write(root.join("unrelated.json"), "{}").unwrap();
        assert!(matches!(
            summary_paths(&root),
            Err(ReportError::EmptyDataset(_))
        ));
        std::fs::write(&b, "[]").unwrap();
        std::fs::write(&a, r#"{"scenario":"one","sample":{"count":2,"time":1.25}}"#).unwrap();
        assert_eq!(summary_paths(&root).unwrap(), [a.clone(), b.clone()]);
        let root_map = read_summary(&a).unwrap();
        assert_eq!(require_string(&root_map, "scenario", &a).unwrap(), "one");
        let sample = require_object(&root_map, "sample", &a).unwrap();
        assert_eq!(require_u64(sample, "count", &a).unwrap(), 2);
        assert_eq!(
            require_f64(sample, "time", &a).unwrap().to_bits(),
            1.25_f64.to_bits()
        );
        assert!(
            matches!(require_object(sample, "absent", &a), Err(ReportError::MissingField{path,field}) if path == a && field == "absent")
        );
        assert!(
            matches!(read_summary(&b), Err(ReportError::InvalidType{path, actual:"array", ..}) if path == b)
        );
        std::fs::write(&b, "{").unwrap();
        assert!(matches!(read_summary(&b), Err(ReportError::Json{path, ..}) if path == b));
        std::fs::remove_dir_all(root).unwrap();
    }
}
