use mesh_core_service::{InterfaceTypeDef, TypeExpr, json_type_name};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EventFields(pub BTreeMap<String, TypeExpr>);

impl EventFields {
    pub fn parse(fields: &[(String, String)]) -> Result<Self, String> {
        let mut result = BTreeMap::new();
        for (name, expression) in fields {
            let field = TypeExpr::parse(expression)
                .map_err(|error| format!("invalid event field type for '{name}': {error}"))?;
            if result.insert(name.clone(), field).is_some() {
                return Err(format!("duplicate event field '{name}'"));
            }
        }
        Ok(Self(result))
    }

    pub fn validate(
        &self,
        name: &str,
        payload: &Value,
        types: &HashMap<String, InterfaceTypeDef>,
    ) -> Result<(), String> {
        let Some(object) = payload.as_object() else {
            return Err(format!("event '{name}' payload must be a JSON object"));
        };
        for (field_name, field) in &self.0 {
            let value = match object.get(field_name) {
                Some(value) => value,
                None if field.optional => continue,
                None => return Err(format!("missing required event field '{field_name}'")),
            };
            if !field.matches_with_types(value, types) {
                return Err(format!(
                    "event field '{field_name}' expected {field}, got {}",
                    json_type_name(value)
                ));
            }
        }
        if let Some(unknown) = object.keys().find(|key| !self.0.contains_key(*key)) {
            return Err(format!("unknown event field '{unknown}'"));
        }
        Ok(())
    }
}
