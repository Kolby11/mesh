/// Host API injection — exposes MESH subsystems to Luau scripts.
///
/// This module injects a `mesh` global table into the Luau VM with sub-tables
/// for each subsystem the module has capability to access.
///
/// The injected API:
///
/// ```text
/// require("mesh.<service>") → interface proxy
/// require("mesh.<service>").state → active provider latest state table
/// mesh.theme.token(name)      → value          (requires theme.read)
/// mesh.theme.tokens(group)    → table          (requires theme.read)
/// mesh.theme.on_change(cb)    → subscription   (requires theme.read)
/// import("mesh.i18n", "t")    → string         (requires locale.read)
/// mesh.locale.current()       → string         (requires locale.read)
/// mesh.locale.is(tag)         → boolean        (requires locale.read)
/// mesh.locale.format_number(value) → string   (requires locale.read)
/// mesh.locale.format_date(timestamp, style?)  (requires locale.read)
/// mesh.locale.format_time(timestamp, style?)  (requires locale.read)
/// mesh.locale.first_day()     → "monday" | "sunday" | "saturday" (requires locale.read)
/// mesh.locale.set_first_day("monday" | "sunday" | "saturday" | nil) (requires locale.write)
/// mesh.locale.hour_cycle()    → "h12" | "h23" (requires locale.read)
/// mesh.locale.format_weekday(timestamp, style?) (requires locale.read)
/// mesh.locale.format_month(timestamp, style?) (requires locale.read)
/// mesh.locale.upper(text) / lower(text)      (requires locale.read)
/// mesh.locale.format_percent(value)           (requires locale.read)
/// mesh.locale.format_duration(seconds)        (requires locale.read)
/// mesh.locale.set(locale)     → publishes locale change request (requires locale.write)
/// mesh.locale.set_hour_cycle("h12" | "h23" | nil) (requires locale.write)
/// mesh.json.decode(source)    → value          (JSON null is mesh.json.null; 1 MiB input limit)
/// mesh.config()               → table          (backend helper; full module settings)
/// mesh.exec(program, args)    → table          (backend helper)
/// mesh.service.set_poll_interval(ms)           (backend helper)
/// mesh.events.publish(ch, payload)
/// mesh.ui.request_redraw()
/// mesh.log(level, msg)
/// mesh.log.debug(msg)
/// mesh.log.info(msg)
/// mesh.log.warn(msg)
/// mesh.log.error(msg)
/// ```
use mesh_core_capability::{Capability, CapabilitySet};
use mesh_core_service::{CompiledContract, InterfaceContract};
use std::collections::HashSet;

/// Describes what host APIs should be injected based on capabilities.
#[derive(Debug)]
pub struct HostApiManifest {
    pub has_theme_read: bool,
    pub has_locale_read: bool,
    pub has_locale_write: bool,
    pub interface_capabilities: Vec<String>,
    pub service_capabilities: Vec<String>,
    pub has_events: bool,
}

impl HostApiManifest {
    /// Build the manifest from a capability set.
    pub fn from_capabilities(caps: &CapabilitySet) -> Self {
        let has_theme_read = caps.is_granted(&Capability::new("theme.read"));
        let has_locale_read = caps.is_granted(&Capability::new("locale.read"));
        let has_locale_write = caps.is_granted(&Capability::new("locale.write"));

        let mut service_capabilities = Vec::new();
        let mut interface_capabilities = Vec::new();
        let mut seen_interfaces = HashSet::new();
        for cap in caps.granted() {
            let id = cap.id();
            let Some(service_name) = service_name_from_capability(id) else {
                continue;
            };
            service_capabilities.push(id.to_string());
            if seen_interfaces.insert(service_name.to_string()) {
                interface_capabilities.push(format!("mesh.{service_name}"));
            }
        }

        Self {
            has_theme_read,
            has_locale_read,
            has_locale_write,
            interface_capabilities,
            service_capabilities,
            has_events: true, // Events are always available.
        }
    }
}

/// Creates interface proxy tables for Luau scripts: async service methods
/// become callable functions, capability-checked before each call.
#[derive(Debug)]
pub struct InterfaceProxy;

impl InterfaceProxy {
    /// Interfaces the module's capabilities reach — either
    /// `service.audio.read` or `service.audio.control` yields
    /// `["mesh.audio"]`.
    pub fn available_interfaces(caps: &CapabilitySet) -> Vec<String> {
        let mut interfaces = Vec::new();
        let mut seen = HashSet::new();
        for cap in caps.granted() {
            if let Some(service_name) = service_name_from_capability(cap.id())
                && seen.insert(service_name.to_string())
            {
                interfaces.push(format!("mesh.{service_name}"));
            }
        }
        interfaces
    }

    /// Normalize a short service name or fully-qualified interface name.
    pub fn canonical_name(name: &str) -> String {
        if name.contains('.') {
            name.to_string()
        } else {
            format!("mesh.{name}")
        }
    }

    /// Whether the capability set can read an interface.
    pub fn can_read(caps: &CapabilitySet, interface: &str) -> bool {
        if let Some(service_name) = interface.strip_prefix("mesh.") {
            return Self::can_read_service(caps, service_name);
        }
        true
    }

    /// Whether a context may receive the Rust-owned snapshot for a service.
    /// Control access is intentionally not a read grant: command-only modules
    /// must not receive provider state through the proxy or shell fan-out.
    pub fn can_read_service(caps: &CapabilitySet, service_name: &str) -> bool {
        match service_name {
            "theme" => caps.is_granted(&Capability::new("theme.read")),
            "locale" => caps.is_granted(&Capability::new("locale.read")),
            _ => has_service_capability(caps, service_name, "read"),
        }
    }

    /// Whether the capability set can control an interface. Control grants
    /// authorize mutations but never make the service state readable.
    ///
    /// `theme` takes the generic `service.<name>.control` path: reads use the
    /// short `theme.read` grant, but theme writes are declared as
    /// `service.theme.control` by manifests, the capability registry, and the
    /// spec alike.
    pub fn can_control(caps: &CapabilitySet, interface: &str) -> bool {
        if let Some(service_name) = interface.strip_prefix("mesh.") {
            return match service_name {
                "locale" => caps.is_granted(&Capability::new("locale.write")),
                _ => has_service_capability(caps, service_name, "control"),
            };
        }
        true
    }

    /// Evaluate the contract-resolved read policy. A declared policy is
    /// authoritative even for third-party interface names; only contracts
    /// without any policy use the legacy service-name compatibility rule.
    pub fn can_read_contract(caps: &CapabilitySet, contract: &InterfaceContract) -> bool {
        capability_policy_granted(caps, contract.capabilities.read_policy().as_deref())
            .unwrap_or_else(|| Self::can_read(caps, &contract.interface))
    }

    /// [`Self::can_read_contract`] from the compiled read policy, for the
    /// check delivery makes on every publication.
    pub fn can_read_compiled(caps: &CapabilitySet, contract: &CompiledContract) -> bool {
        capability_policy_granted(caps, contract.operation_policy.read.as_deref())
            .unwrap_or_else(|| Self::can_read(caps, &contract.interface))
    }

    pub fn can_subscribe_contract_event(
        caps: &CapabilitySet,
        contract: &InterfaceContract,
        event: &str,
    ) -> bool {
        capability_policy_granted(caps, contract.capabilities.event_policy(event).as_deref())
            .unwrap_or_else(|| Self::can_read(caps, &contract.interface))
    }

    /// Whether a consumer may create a proxy for a contract. State reads and
    /// event subscriptions are separate grants, so a consumer with only an
    /// explicit event grant may resolve the proxy without receiving state.
    pub fn can_access_contract(caps: &CapabilitySet, contract: &InterfaceContract) -> bool {
        Self::can_read_contract(caps, contract)
            || contract
                .events
                .iter()
                .any(|event| Self::can_subscribe_contract_event(caps, contract, &event.name))
            || Self::can_control_contract(caps, contract)
    }

    /// Whether a module has at least one effective control grant in a
    /// contract. A contract method policy is authoritative when present;
    /// otherwise the service control capability is the compatibility fallback.
    pub fn can_control_contract(caps: &CapabilitySet, contract: &InterfaceContract) -> bool {
        if contract.methods.is_empty() {
            return Self::can_control(caps, &contract.interface);
        }
        contract
            .methods
            .iter()
            .any(|method| Self::can_call_contract_method(caps, contract, &method.name))
    }

    pub fn can_call_contract_method(
        caps: &CapabilitySet,
        contract: &InterfaceContract,
        method: &str,
    ) -> bool {
        capability_policy_granted(caps, contract.capabilities.method_policy(method).as_deref())
            .unwrap_or_else(|| Self::can_control(caps, &contract.interface))
    }
}

fn capability_policy_granted(caps: &CapabilitySet, policy: Option<&[String]>) -> Option<bool> {
    policy.map(|requirements| {
        !requirements.is_empty()
            && requirements
                .iter()
                .all(|required| caps.is_granted(&Capability::new(required)))
    })
}

fn service_name_from_capability(capability: &str) -> Option<&str> {
    let rest = capability.strip_prefix("service.")?;
    let (service_name, action) = rest.rsplit_once('.')?;
    matches!(action, "read" | "control").then_some(service_name)
}

fn has_service_capability(caps: &CapabilitySet, service_name: &str, action: &str) -> bool {
    caps.granted()
        .iter()
        .any(|cap| service_capability_matches(cap.id(), service_name, action))
}

fn service_capability_matches(capability: &str, service_name: &str, action: &str) -> bool {
    let Some(rest) = capability.strip_prefix("service.") else {
        return false;
    };
    let Some((candidate_service, candidate_action)) = rest.rsplit_once('.') else {
        return false;
    };
    candidate_service == service_name && candidate_action == action
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_service::parse_interface_contract;

    fn thermal_contract() -> InterfaceContract {
        parse_interface_contract(
            "alice.thermal",
            "1.0",
            &serde_json::json!({
                "state": { "temperature": "float" },
                "methods": { "calibrate": "()" },
                "events": { "Changed": {} },
                "capabilities": {
                    "read": ["alice.thermal.observe"],
                    "events": { "Changed": ["alice.thermal.subscribe"] },
                    "methods": { "calibrate": ["alice.thermal.calibrate"] }
                }
            }),
        )
        .unwrap()
    }

    #[test]
    fn custom_contract_policy_is_used_for_all_operations() {
        let contract = thermal_contract();
        let observe = CapabilitySet::from_ids(["alice.thermal.observe"]);
        assert!(InterfaceProxy::can_read_contract(&observe, &contract));
        assert!(!InterfaceProxy::can_subscribe_contract_event(
            &observe, &contract, "Changed"
        ));
        assert!(!InterfaceProxy::can_call_contract_method(
            &observe,
            &contract,
            "calibrate"
        ));

        let control = CapabilitySet::from_ids(["alice.thermal.calibrate"]);
        assert!(InterfaceProxy::can_call_contract_method(
            &control,
            &contract,
            "calibrate"
        ));
        assert!(!InterfaceProxy::can_read_contract(&control, &contract));
        assert!(InterfaceProxy::can_control_contract(&control, &contract));
        assert!(InterfaceProxy::can_access_contract(&control, &contract));

        let subscribe = CapabilitySet::from_ids(["alice.thermal.subscribe"]);
        assert!(InterfaceProxy::can_access_contract(&subscribe, &contract));
        assert!(!InterfaceProxy::can_read_contract(&subscribe, &contract));
    }

    #[test]
    fn the_compiled_read_policy_decides_like_the_declared_one() {
        let agree = |contract: &InterfaceContract, grants: Vec<String>| {
            let compiled = contract.compile(Default::default()).unwrap();
            let caps = CapabilitySet::from_ids(grants.clone());
            assert_eq!(
                InterfaceProxy::can_read_compiled(&caps, &compiled),
                InterfaceProxy::can_read_contract(&caps, contract),
                "{} with {grants:?}",
                contract.interface
            );
        };
        let thermal = thermal_contract();
        agree(&thermal, vec!["alice.thermal.observe".into()]);
        agree(&thermal, vec!["alice.thermal.calibrate".into()]);

        let interfaces = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/interfaces");
        let mut shipped = 0;
        for entry in std::fs::read_dir(interfaces).unwrap() {
            let manifest = entry.unwrap().path().join("module.json");
            let manifest: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(manifest).unwrap()).unwrap();
            let interface = &manifest["mesh"]["interface"];
            let (Some(name), Some(declaration)) =
                (interface["name"].as_str(), interface.get("contract"))
            else {
                continue;
            };
            let version = interface["version"].as_str().unwrap_or("1.0");
            let contract = parse_interface_contract(name, version, declaration).unwrap();
            let service = name.strip_prefix("mesh.").unwrap_or(name);
            for grants in [
                Vec::new(),
                vec![format!("service.{service}.read")],
                vec![format!("service.{service}.control")],
                vec!["theme.read".to_string(), "locale.read".to_string()],
                contract.capabilities.read.clone(),
                contract.capabilities.required.clone(),
            ] {
                agree(&contract, grants);
            }
            shipped += 1;
        }
        assert!(shipped >= 20, "only {shipped} shipped contracts were read");
    }

    /// A built-in contract declares no method policy, so authorization falls
    /// through to `can_control`. Theme writes are granted as
    /// `service.theme.control` everywhere else in the tree, and that grant
    /// must reach `mesh.theme.set_theme`.
    #[test]
    fn theme_control_uses_the_service_capability_name() {
        let control = CapabilitySet::from_ids(["service.theme.control"]);
        assert!(InterfaceProxy::can_control(&control, "mesh.theme"));

        let contract = parse_interface_contract(
            "mesh.theme",
            "1.0",
            &serde_json::json!({
                "state": { "theme_id": "string" },
                "methods": { "set_theme": "(theme_id: string)" }
            }),
        )
        .unwrap();
        assert!(InterfaceProxy::can_call_contract_method(
            &control,
            &contract,
            "set_theme"
        ));

        let read_only = CapabilitySet::from_ids(["theme.read"]);
        assert!(!InterfaceProxy::can_control(&read_only, "mesh.theme"));
        assert!(!InterfaceProxy::can_call_contract_method(
            &read_only,
            &contract,
            "set_theme"
        ));
    }

    #[test]
    fn service_control_grant_does_not_imply_state_read() {
        let control = CapabilitySet::from_ids(["service.audio.control"]);

        assert!(!InterfaceProxy::can_read(&control, "mesh.audio"));
        assert!(!InterfaceProxy::can_read_service(&control, "audio"));
        assert!(InterfaceProxy::can_control(&control, "mesh.audio"));
    }
}
