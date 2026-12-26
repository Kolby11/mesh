//! Provider-owned interface event contracts used at the backend queue edge.

use crate::event_fields::EventFields;
use mesh_core_service::{InterfaceContract, InterfaceEvent, InterfaceTypeDef};
use serde_json::Value as JsonValue;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendEventSpec {
    pub name: String,
    pub payload: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackendEventRegistry {
    events: HashMap<String, (BackendEventSpec, Result<EventFields, String>)>,
    types: HashMap<String, InterfaceTypeDef>,
}

impl BackendEventRegistry {
    pub fn from_contract(contract: &InterfaceContract) -> Self {
        Self {
            events: contract
                .events
                .iter()
                .map(|event| {
                    let spec = event_spec(event);
                    let fields = EventFields::parse(&spec.payload);
                    (event.name.clone(), (spec, fields))
                })
                .collect(),
            types: contract.types.clone(),
        }
    }

    pub fn event(&self, name: &str) -> Option<&BackendEventSpec> {
        self.events.get(name).map(|(spec, _)| spec)
    }

    pub fn validate_payload(&self, name: &str, payload: &JsonValue) -> Result<(), String> {
        let Some((_, fields)) = self.events.get(name) else {
            return Err(format!("unsupported interface event: {name}"));
        };
        fields.as_ref().map_err(Clone::clone)?.validate(name, payload, &self.types)
    }
}

fn event_spec(event: &InterfaceEvent) -> BackendEventSpec {
    BackendEventSpec {
        name: event.name.clone(),
        payload: event
            .payload
            .iter()
            .map(|field| (field.name.clone(), field.arg_type.clone()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_service::{ContractCapabilities, InterfaceArgument, parse_contract_version};

    #[test]
    fn registry_rejects_unknown_and_malformed_provider_events() {
        let contract = InterfaceContract {
            interface: "mesh.audio".into(),
            version: parse_contract_version("1.0").unwrap(),
            state_fields: Vec::new(),
            methods: Vec::new(),
            events: vec![InterfaceEvent {
                name: "Changed".into(),
                payload: vec![InterfaceArgument {
                    name: "level".into(),
                    arg_type: "int".into(),
                }],
            }],
            types: HashMap::new(),
            capabilities: ContractCapabilities::default(),
        };
        let registry = BackendEventRegistry::from_contract(&contract);
        assert!(
            registry
                .validate_payload("Missing", &serde_json::json!({}))
                .is_err()
        );
        assert!(
            registry
                .validate_payload("Changed", &serde_json::json!({ "level": "loud" }))
                .is_err()
        );
        assert!(
            registry
                .validate_payload("Changed", &serde_json::json!({ "level": 42 }))
                .is_ok()
        );
    }
}
