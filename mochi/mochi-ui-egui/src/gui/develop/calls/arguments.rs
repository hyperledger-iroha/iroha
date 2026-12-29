//! Verified parameter widgets and an optional raw JSON editor.

use super::super::argument_template;
use super::{CallForm, EntrypointDescriptor, UiResult, widgets};
use eframe::egui::{self, Ui};
use iroha_data_model::smart_contract::entrypoint::{
    EntrypointValueKindV1 as Kind, EntrypointValueTypeNodeV1 as Node,
};
use mochi_core::developer::parse_contract_arguments;
use norito::json::Value;

/// Parameter widgets preserve the JSON boundary types declared by the artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Text(String),
    Bool(bool),
    DataSpace(String),
    Json(String),
}

impl Field {
    pub(super) fn from_value(node: Option<&Node>, value: &Value) -> Option<Self> {
        Some(match node {
            Some(Node::Leaf(Kind::Bool)) => Self::Bool(value.as_bool()?),
            Some(Node::Leaf(Kind::DataSpaceId)) => Self::DataSpace(value.as_u64()?.to_string()),
            Some(Node::Leaf(Kind::Json)) => Self::Json(norito::json::to_string(value).ok()?),
            Some(Node::Leaf(_)) => Self::Text(value.as_str()?.to_owned()),
            Some(_) => Self::Json(norito::json::to_string(value).ok()?),
            None => return None,
        })
    }

    pub(super) fn value(&self) -> UiResult<Value> {
        match self {
            Self::Text(text) => Ok(Value::String(text.clone())),
            Self::Bool(enabled) => Ok(Value::Bool(*enabled)),
            Self::DataSpace(text) => text
                .parse::<u64>()
                .map(Value::from)
                .map_err(|_| "Enter an unsigned data space ID.".to_owned()),
            Self::Json(json) => parse_contract_arguments(json).map_err(|error| error.to_string()),
        }
    }

    fn show(&mut self, ui: &mut Ui, name: &str, ty: &str) -> bool {
        let label = format!("{name} · {ty}");
        match self {
            Self::Bool(enabled) => ui.checkbox(enabled, label).changed(),
            Self::Json(text) => {
                ui.label(format!("{label} · JSON"));
                ui.add(
                    egui::TextEdit::multiline(text)
                        .code_editor()
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .changed()
            }
            Self::Text(text) | Self::DataSpace(text) => {
                ui.label(label);
                ui.add(
                    egui::TextEdit::singleline(text)
                        .hint_text(match ty {
                            "int" => "Whole number",
                            "quantity" => "Non-negative amount",
                            "decimal" => "Exact decimal",
                            "bytes" => "Lowercase hex with 0x prefix",
                            "AccountId" => "Canonical account ID",
                            "DataSpaceId" => "Unsigned integer",
                            _ => ty,
                        })
                        .desired_width(f32::INFINITY),
                )
                .changed()
            }
        }
    }
}

pub(super) fn fields(entry: &EntrypointDescriptor, arguments: &str) -> Option<Vec<Field>> {
    let values = parse_contract_arguments(arguments).ok()?;
    if values.as_object()?.len() != entry.params.len() {
        return None;
    }
    entry
        .params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            let field = entry.argument_schema.as_ref()?.fields.get(index)?;
            if field.name != param.name {
                return None;
            }
            Field::from_value(field.ty.nodes.first(), values.get(param.name.as_str())?)
        })
        .collect()
}

pub(super) fn typed_arguments(entry: &EntrypointDescriptor, fields: &[Field]) -> UiResult<String> {
    if fields.len() != entry.params.len() {
        return Err("Reload the verified parameters.".into());
    }
    let mut values = norito::json::Map::new();
    for (param, field) in entry.params.iter().zip(fields) {
        let value = field
            .value()
            .map_err(|error| format!("{} expects {}. {error}", param.name, param.type_name))?;
        values.insert(param.name.clone(), value);
    }
    let json =
        norito::json::to_string(&Value::Object(values)).map_err(|error| error.to_string())?;
    parse_contract_arguments(&json).map_err(|error| error.to_string())?;
    Ok(json)
}

pub(super) fn default_arguments(entry: &EntrypointDescriptor) -> String {
    argument_template(
        entry
            .params
            .iter()
            .map(|param| (param.name.as_str(), param.type_name.as_str())),
    )
}

impl CallForm {
    pub(super) fn edit_arguments(&mut self, ui: &mut Ui, entry: &EntrypointDescriptor) {
        if entry.params.is_empty() {
            widgets::hint(ui, "No arguments.");
            return;
        }
        let mut raw = self.fields.is_none();
        if ui
            .add_enabled(
                raw || self.field_error.is_none(),
                egui::Checkbox::new(&mut raw, "Edit arguments as JSON"),
            )
            .changed()
        {
            if raw {
                self.fields = None;
                self.field_error = None;
            } else {
                self.fields = fields(entry, &self.arguments);
                if self.fields.is_none() {
                    self.field_error = Some(
                        "Enter all named arguments with their declared types, or reset the form."
                            .into(),
                    );
                }
            }
        }
        if let Some(fields) = self.fields.as_mut() {
            let mut changed = false;
            for (field, param) in fields.iter_mut().zip(&entry.params) {
                changed |= field.show(ui, &param.name, &param.type_name);
            }
            if changed {
                self.output = None;
                match typed_arguments(entry, fields) {
                    Ok(json) => {
                        self.arguments = json;
                        self.field_error = None;
                    }
                    Err(error) => self.field_error = Some(error),
                }
            }
        } else {
            if ui
                .add(
                    egui::TextEdit::multiline(&mut self.arguments)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(3),
                )
                .changed()
            {
                self.output = None;
                self.field_error = parse_contract_arguments(&self.arguments)
                    .err()
                    .map(|error| error.to_string());
                if self.field_error.is_none() && fields(entry, &self.arguments).is_none() {
                    self.field_error = Some("Check parameter names and types. Use strings for integer, decimal and quantity values.".into());
                }
            }
            if ui.button("Reset parameters").clicked() {
                self.select(entry, default_arguments(entry));
            }
        }
        if let Some(error) = &self.field_error {
            ui.colored_label(widgets::palette(ui).aka, error);
        }
    }
}
