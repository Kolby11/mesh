use semver::{Version, VersionReq};
use serde::Deserialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// A parsed interface contract.
///
/// Contracts are declared inline in `module.json`, or in a module-relative
/// JSON file referenced by an interface declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceContract {
    pub interface: String,
    pub version: Version,
    /// Documented core state fields that providers must emit. These are read
    /// through the service proxy as plain field access (e.g. `audio.percent`)
    /// and are never callable methods.
    pub state_fields: Vec<ContractStateField>,
    /// Mutating command methods callable from frontend scripts. Read-style
    /// accessors are NOT included here — they must use `state_fields` instead.
    pub methods: Vec<InterfaceMethod>,
    pub events: Vec<InterfaceEvent>,
    pub types: HashMap<String, InterfaceTypeDef>,
    pub capabilities: ContractCapabilities,
}

/// Where an interface declaration came from. A missing value is intentional:
/// contracts assembled by tests or older callers have no file-backed source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclarationProvenance {
    pub module: Option<String>,
    pub source: Option<String>,
}

impl DeclarationProvenance {
    pub fn unknown() -> Self {
        Self::default()
    }

    pub fn new(module: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            module: Some(module.into()),
            source: Some(source.into()),
        }
    }
}

/// A normalized field in a compiled schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledField {
    pub name: String,
    pub type_expr: TypeExpr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledStateField {
    pub name: String,
    pub type_expr: TypeExpr,
    pub description: Option<String>,
    pub minimum: Option<serde_json::Number>,
    pub maximum: Option<serde_json::Number>,
    pub default: Option<JsonValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledMethodSchema {
    pub name: String,
    pub args: Arc<[CompiledField]>,
    pub returns: Option<TypeExpr>,
    pub coalesce: CommandCoalescing,
    pub state_binding: Option<StateBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledEventSchema {
    pub name: String,
    pub payload: Arc<[CompiledField]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledTypeSchema {
    pub name: String,
    pub fields: Arc<[CompiledField]>,
}

/// The complete recursive schema after all expressions have been parsed.
/// `BTreeMap` gives the artifact deterministic ordering independent of JSON
/// object insertion order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledSchemas {
    pub state_fields: Arc<[CompiledStateField]>,
    pub methods: Arc<[CompiledMethodSchema]>,
    pub events: Arc<[CompiledEventSchema]>,
    pub types: Arc<BTreeMap<String, CompiledTypeSchema>>,
}

/// Capability policy after legacy fallback and ordering normalization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledOperationPolicy {
    pub read: Option<Arc<[String]>>,
    pub events: Arc<BTreeMap<String, Arc<[String]>>>,
    pub methods: Arc<BTreeMap<String, Arc<[String]>>>,
}

/// One optional contract feature: the members a provider supplies only when
/// it advertises the feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledFeature {
    pub name: String,
    pub members: Arc<[String]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledMethodBehavior {
    pub coalesce: CommandCoalescing,
    pub state_binding: Option<StateBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledBehavioralMetadata {
    pub methods: Arc<BTreeMap<String, CompiledMethodBehavior>>,
}

/// The immutable runtime/tooling artifact for one canonical contract version.
/// Raw declarations remain available through `to_interface_contract()` for
/// compatibility with authoring and migration consumers, while all runtime
/// decisions should use the normalized schema and policy fields here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledContract {
    pub(crate) raw: Arc<InterfaceContract>,
    pub interface: String,
    pub version: Version,
    pub state_fields: Arc<[ContractStateField]>,
    pub methods: Arc<[InterfaceMethod]>,
    pub events: Arc<[InterfaceEvent]>,
    pub types: Arc<HashMap<String, InterfaceTypeDef>>,
    pub capabilities: Arc<ContractCapabilities>,
    pub schemas: CompiledSchemas,
    pub operation_policy: CompiledOperationPolicy,
    pub features: Arc<BTreeMap<String, CompiledFeature>>,
    /// The feature gating each feature member, by member name.
    pub member_features: Arc<HashMap<String, String>>,
    pub behavioral: CompiledBehavioralMetadata,
    pub schema_fingerprint: u64,
    pub policy_fingerprint: u64,
    pub behavior_fingerprint: u64,
    pub provenance: DeclarationProvenance,
}

impl CompiledContract {
    pub fn compile(
        mut contract: InterfaceContract,
        provenance: DeclarationProvenance,
    ) -> Result<Self, ContractError> {
        contract.interface = crate::interface::canonical_interface_name_owned(contract.interface);
        if contract.interface.is_empty() {
            return Err(ContractError::Parse {
                interface: contract.interface,
                message: "interface identity cannot be empty".to_string(),
            });
        }
        if let Some(message) = contract_type_errors(&contract).into_iter().next() {
            return Err(ContractError::InvalidType {
                interface: contract.interface,
                message,
            });
        }
        validate_symbol_names(&contract)?;
        validate_reserved_names(&contract)?;
        validate_unique_symbols(&contract)?;
        validate_coalescing_keys(&contract)?;
        validate_features(&contract)?;

        let schemas = compile_schemas(&contract)?;
        let operation_policy = compile_operation_policy(&contract.capabilities);
        let features = compile_features(&contract.capabilities.features);
        let member_features = Arc::new(
            features
                .values()
                .flat_map(|feature| {
                    feature
                        .members
                        .iter()
                        .map(|member| (member.clone(), feature.name.clone()))
                })
                .collect(),
        );
        let behavioral = CompiledBehavioralMetadata {
            methods: Arc::new(
                contract
                    .methods
                    .iter()
                    .map(|method| {
                        (
                            method.name.clone(),
                            CompiledMethodBehavior {
                                coalesce: method.coalesce.clone(),
                                state_binding: method.state_binding.clone(),
                            },
                        )
                    })
                    .collect(),
            ),
        };
        let schema_fingerprint = fingerprint_schemas(&schemas);
        let policy_fingerprint = fingerprint_policy(&operation_policy, &features);
        let behavior_fingerprint = fingerprint_behavior(&behavioral);
        let raw = Arc::new(contract.clone());

        Ok(Self {
            raw,
            interface: contract.interface.clone(),
            version: contract.version.clone(),
            state_fields: arc_slice(contract.state_fields.clone()),
            methods: arc_slice(contract.methods.clone()),
            events: arc_slice(contract.events.clone()),
            types: Arc::new(contract.types.clone()),
            capabilities: Arc::new(contract.capabilities.clone()),
            schemas,
            operation_policy,
            features,
            member_features,
            behavioral,
            schema_fingerprint,
            policy_fingerprint,
            behavior_fingerprint,
            provenance,
        })
    }

    pub fn to_interface_contract(&self) -> InterfaceContract {
        InterfaceContract {
            interface: self.interface.clone(),
            version: self.version.clone(),
            state_fields: self.state_fields.to_vec(),
            methods: self.methods.to_vec(),
            events: self.events.to_vec(),
            types: (*self.types).clone(),
            capabilities: (*self.capabilities).clone(),
        }
    }

    /// Required state fields that declare no `default`. Consumers read nil for
    /// such a field before the first publication and when no provider is
    /// installed, which the contract type does not allow. Optional (`T?`)
    /// fields, [`RUNTIME_METADATA_STATE_FIELDS`] and `available`, whose value
    /// the runtime derives from provider presence, are never listed.
    pub fn state_fields_without_default(&self) -> Vec<&CompiledStateField> {
        self.schemas
            .state_fields
            .iter()
            .filter(|field| {
                field.default.is_none()
                    && !field.type_expr.optional
                    && !RUNTIME_METADATA_STATE_FIELDS.contains(&field.name.as_str())
                    && field.name != "available"
            })
            .collect()
    }

    pub fn method(&self, name: &str) -> Option<&InterfaceMethod> {
        self.methods.iter().find(|method| method.name == name)
    }

    /// Bring a provider state snapshot to the contract's shape, in place, and
    /// return what could not be repaired. See [`Self::repair_state`] and
    /// [`Self::state_warnings`]; the caller must reject a payload with warnings.
    pub fn normalize_state(&self, payload: &mut JsonValue) -> Vec<String> {
        self.repair_state(payload);
        self.state_warnings(payload)
    }

    /// Fill absent state fields that declare a `default`, and clamp numbers of
    /// the declared type into their `minimum`/`maximum` (an `int` stays
    /// integral). Values of the wrong type are left for
    /// [`Self::state_warnings`] to report.
    pub fn repair_state(&self, payload: &mut JsonValue) {
        let Some(object) = payload.as_object_mut() else {
            return;
        };
        for field in self.schemas.state_fields.iter() {
            match object.get_mut(&field.name) {
                None => {
                    if let Some(default) = &field.default {
                        object.insert(field.name.clone(), default.clone());
                    }
                }
                Some(value) => clamp_into_range(value, field),
            }
        }
    }

    /// Clamp a value about to be written to state field `name` into the
    /// field's `minimum`/`maximum`, as [`Self::repair_state`] does for a
    /// provider's value. A value of another type, and one for an unknown or
    /// unbounded field, is left as it is.
    pub fn clamp_state_value(&self, name: &str, value: &mut JsonValue) {
        if let Some(field) = self
            .schemas
            .state_fields
            .iter()
            .find(|field| field.name == name)
        {
            clamp_into_range(value, field);
        }
    }

    /// Every way a state snapshot violates the contract: a non-object payload,
    /// a missing required field, or a value of the wrong type. Fields in
    /// [`RUNTIME_METADATA_STATE_FIELDS`] and undeclared extra fields are not
    /// checked.
    pub fn state_warnings(&self, payload: &JsonValue) -> Vec<String> {
        let interface = &self.interface;
        let Some(object) = payload.as_object() else {
            return vec![format!(
                "state for {interface} must be a JSON object, got {}",
                json_type_name(payload)
            )];
        };
        let mut warnings = Vec::new();
        for field in self.schemas.state_fields.iter() {
            if RUNTIME_METADATA_STATE_FIELDS.contains(&field.name.as_str()) {
                continue;
            }
            match object.get(&field.name) {
                None if !field.type_expr.optional => warnings.push(format!(
                    "missing required state field '{}' for {interface}",
                    field.name
                )),
                Some(value) if !field.type_expr.matches_compiled(value, &self.schemas.types) => warnings
                    .push(format!(
                        "state field '{}' for {interface} expected {}, got {}",
                        field.name,
                        field.type_expr,
                        json_type_name(value)
                    )),
                _ => {}
            }
        }
        warnings
    }

    /// Every way an emitted event payload violates the contract.
    pub fn event_warnings(&self, event: &str, payload: &JsonValue) -> Vec<String> {
        let interface = &self.interface;
        let Some(schema) = self
            .schemas
            .events
            .iter()
            .find(|schema| schema.name == event)
        else {
            return vec![format!("event '{event}' is not declared for {interface}")];
        };
        let Some(object) = payload.as_object() else {
            return vec![format!(
                "event '{event}' for {interface} must be a JSON object, got {}",
                json_type_name(payload)
            )];
        };
        if schema.payload.is_empty() {
            return if object.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "event '{event}' for {interface} expected an empty object payload"
                )]
            };
        }
        self.field_warnings(&schema.payload, object, |field, problem| match problem {
            None => format!(
                "event '{event}' for {interface} missing required payload field '{}'",
                field.name
            ),
            Some(got) => format!(
                "event '{event}' for {interface} payload field '{}' expected {}, got {got}",
                field.name, field.type_expr
            ),
        })
    }

    /// Every way a method call's argument object violates the contract.
    pub fn method_input_warnings(&self, method: &str, payload: &JsonValue) -> Vec<String> {
        let interface = &self.interface;
        let Some(schema) = self.method_schema(method) else {
            return vec![format!("method '{method}' is not declared for {interface}")];
        };
        let Some(object) = payload.as_object() else {
            return vec![format!(
                "method '{method}' for {interface} must receive a JSON object, got {}",
                json_type_name(payload)
            )];
        };
        self.field_warnings(&schema.args, object, |field, problem| match problem {
            None => format!(
                "method '{method}' for {interface} missing required argument '{}'",
                field.name
            ),
            Some(got) => format!(
                "method '{method}' for {interface} argument '{}' expected {}, got {got}",
                field.name, field.type_expr
            ),
        })
    }

    /// Every way a provider's method result violates the declared return type.
    pub fn method_result_warnings(&self, method: &str, result: &JsonValue) -> Vec<String> {
        let interface = &self.interface;
        let Some(schema) = self.method_schema(method) else {
            return vec![format!("method '{method}' is not declared for {interface}")];
        };
        match &schema.returns {
            Some(returns) if !returns.matches_compiled(result, &self.schemas.types) => vec![format!(
                "method '{method}' for {interface} returned {returns}, got {}",
                json_type_name(result)
            )],
            _ => Vec::new(),
        }
    }

    /// Every way the answer to a failed call violates the contract. A failed
    /// call may answer with the builtin `Result` failure, `{ ok = false,
    /// error? }`, whatever the method returns on success: the host reports a
    /// handler that raised, and arguments or a result it refused, in that form.
    pub fn method_failure_warnings(&self, method: &str, result: &JsonValue) -> Vec<String> {
        let host_failure = result.get("ok") == Some(&JsonValue::Bool(false))
            && result
                .get("error")
                .is_none_or(|error| error.is_string() || error.is_null());
        if host_failure && self.method_schema(method).is_some() {
            return Vec::new();
        }
        self.method_result_warnings(method, result)
    }

    pub fn method_schema(&self, name: &str) -> Option<&CompiledMethodSchema> {
        self.schemas
            .methods
            .iter()
            .find(|method| method.name == name)
    }

    fn field_warnings(
        &self,
        fields: &[CompiledField],
        object: &serde_json::Map<String, JsonValue>,
        message: impl Fn(&CompiledField, Option<&str>) -> String,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        for field in fields {
            match object.get(&field.name) {
                None if !field.type_expr.optional => warnings.push(message(field, None)),
                Some(value) if !field.type_expr.matches_compiled(value, &self.schemas.types) => {
                    warnings.push(message(field, Some(json_type_name(value))))
                }
                _ => {}
            }
        }
        warnings
    }

    pub fn event(&self, name: &str) -> Option<&InterfaceEvent> {
        self.events.iter().find(|event| event.name == name)
    }

    pub fn type_definition(&self, name: &str) -> Option<&InterfaceTypeDef> {
        self.types.get(name)
    }
}

impl InterfaceContract {
    pub fn compile(
        &self,
        provenance: DeclarationProvenance,
    ) -> Result<CompiledContract, ContractError> {
        CompiledContract::compile(self.clone(), provenance)
    }
}

/// A documented core state field that providers must include in emitted payloads.
///
/// `minimum`/`maximum` bound an `int` or `float` field; providers' values are
/// clamped into the range. A field with a `default` may be omitted by the
/// provider and is filled with that value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContractStateField {
    pub name: String,
    pub field_type: String,
    pub description: Option<String>,
    pub minimum: Option<serde_json::Number>,
    pub maximum: Option<serde_json::Number>,
    pub default: Option<JsonValue>,
}

/// State fields the shell writes itself; providers never have to emit them.
pub const RUNTIME_METADATA_STATE_FIELDS: &[&str] = &["source_module"];

/// Queue replacement policy. Keys name top-level method arguments; an empty
/// key coalesces all invocations of a method within one backend identity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "CommandCoalescingJson")]
pub enum CommandCoalescing {
    #[default]
    Disabled,
    Latest {
        key: Vec<String>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum CommandCoalescingJson {
    Enabled(bool),
    Key(CoalescingKeyJson),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CoalescingKeyJson {
    key: Vec<String>,
}

impl From<CommandCoalescingJson> for CommandCoalescing {
    fn from(value: CommandCoalescingJson) -> Self {
        match value {
            CommandCoalescingJson::Enabled(enabled) => enabled.into(),
            CommandCoalescingJson::Key(value) => Self::Latest { key: value.key },
        }
    }
}

impl From<bool> for CommandCoalescing {
    fn from(enabled: bool) -> Self {
        if enabled {
            Self::Latest { key: Vec::new() }
        } else {
            Self::Disabled
        }
    }
}

impl CommandCoalescing {
    pub fn enabled(&self) -> bool {
        matches!(self, Self::Latest { .. })
    }

    /// Returns a collision-free identity for valid declared arguments.
    /// Missing key arguments disable replacement for this invocation.
    pub fn payload_key(&self, payload: &JsonValue) -> Option<String> {
        let Self::Latest { key } = self else {
            return None;
        };
        let object = payload.as_object()?;
        let values = key
            .iter()
            .map(|name| object.get(name))
            .collect::<Option<Vec<_>>>()?;
        serde_json::to_string(&values).ok()
    }
}

impl std::fmt::Display for CommandCoalescing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled => f.write_str("false"),
            Self::Latest { key } => write!(f, "{}", serde_json::json!({ "key": key })),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceMethod {
    pub name: String,
    pub args: Vec<InterfaceArgument>,
    pub returns: Option<String>,
    /// Only the newest queued invocation with the same declared argument key
    /// executes. Use for idempotent setters, never accumulating commands.
    pub coalesce: CommandCoalescing,
    /// Optional reactive state binding. When the command is accepted, the
    /// shell writes the command value into the service's shared state and
    /// publishes it to every observer before the provider confirms it.
    pub state_binding: Option<StateBinding>,
}

/// Contract-declared binding between a command and shared service state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateBinding {
    /// Public service-state field controlled by the command.
    pub field: String,
    /// Command argument whose value is written into the shared state field.
    pub from_arg: Option<String>,
    /// Negate the current boolean state instead of copying an argument.
    pub toggle: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceArgument {
    pub name: String,
    pub arg_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceEvent {
    pub name: String,
    /// Typed payload fields. Empty means the event carries no declared payload.
    pub payload: Vec<InterfaceArgument>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceTypeDef {
    pub name: String,
    pub fields: Vec<InterfaceArgument>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContractCapabilities {
    pub required: Vec<String>,
    pub optional: Vec<String>,
    /// Capability requirements for reading the state projection. When absent
    /// on a legacy contract, callers may use the compatibility policy.
    pub read: Vec<String>,
    /// Capability requirements keyed by declared event name.
    pub events: HashMap<String, Vec<String>>,
    /// Capability requirements keyed by declared method name.
    pub methods: HashMap<String, Vec<String>>,
    /// Optional features, by name. A provider supplies a feature's members only
    /// when it advertises the feature; see [`negotiate_features`].
    pub features: BTreeMap<String, ContractFeature>,
    /// Service-operation permissions this interface declares for its
    /// consumers, by name → privilege level (`standard` | `elevated` |
    /// `high`). The graph validates ownership and level before any module
    /// may request them; see `mesh_core_capability::CapabilityCatalog`.
    pub permissions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContractFeature {
    pub description: Option<String>,
    /// Declared state fields, methods and events this feature gates.
    pub members: Vec<String>,
}

impl ContractCapabilities {
    fn has_legacy_declaration(&self) -> bool {
        !self.required.is_empty() || !self.optional.is_empty()
    }

    /// Return the explicit read policy, or the legacy read subset when the
    /// contract predates operation policies. `None` means use compatibility
    /// behavior for an entirely undeclared test/legacy contract.
    pub fn read_policy(&self) -> Option<Vec<String>> {
        if !self.read.is_empty() {
            Some(self.read.clone())
        } else if self.has_legacy_declaration() {
            Some(
                self.required
                    .iter()
                    .filter(|capability| capability.ends_with(".read"))
                    .cloned()
                    .collect(),
            )
        } else {
            None
        }
    }

    pub fn event_policy(&self, event: &str) -> Option<Vec<String>> {
        self.events
            .get(event)
            .cloned()
            .or_else(|| self.read_policy())
    }

    /// Method policies fall back to declared control capabilities for legacy
    /// contracts. An explicit empty list remains a deliberate deny-all policy.
    pub fn method_policy(&self, method: &str) -> Option<Vec<String>> {
        if let Some(policy) = self.methods.get(method) {
            return Some(policy.clone());
        }
        if self.has_legacy_declaration() {
            Some(
                self.required
                    .iter()
                    .chain(self.optional.iter())
                    .filter(|capability| capability.ends_with(".control"))
                    .cloned()
                    .collect(),
            )
        } else {
            None
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContractError {
    #[error("failed to parse interface contract for {interface}: {message}")]
    Parse { interface: String, message: String },

    #[error("invalid interface version '{value}' for {interface}")]
    InvalidVersion { interface: String, value: String },

    #[error("invalid type in contract for {interface}: {message}")]
    InvalidType { interface: String, message: String },

    #[error("invalid declaration in contract for {interface}: {message}")]
    InvalidDeclaration { interface: String, message: String },
}

/// A parsed type expression from the contract type grammar.
///
/// Grammar: `base`, `base[]`, `base?`, `base[]?` where `base` is a primitive
/// (`string`, `int`, `float`, `boolean`, `blob`, `frame`, `object`, `any`) or a named type
/// declared in the contract's `types` map (plus the builtin `Result`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeExpr {
    pub base: BaseType,
    pub array: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseType {
    String,
    Int,
    Float,
    Boolean,
    /// A `mesh-blob:sha256-…` handle to bytes the provider registered.
    Blob,
    /// A stable handle to the current image of a provider-owned frame channel.
    Frame,
    Object,
    Any,
    Named(String),
}

impl std::fmt::Display for TypeExpr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.base {
            BaseType::String => f.write_str("string")?,
            BaseType::Int => f.write_str("int")?,
            BaseType::Float => f.write_str("float")?,
            BaseType::Boolean => f.write_str("boolean")?,
            BaseType::Blob => f.write_str("blob")?,
            BaseType::Frame => f.write_str("frame")?,
            BaseType::Object => f.write_str("object")?,
            BaseType::Any => f.write_str("any")?,
            BaseType::Named(name) => f.write_str(name)?,
        }
        if self.array {
            f.write_str("[]")?;
        }
        if self.optional {
            f.write_str("?")?;
        }
        Ok(())
    }
}

/// Builtin named type for command results (`{ ok: boolean, error: string? }`).
pub const BUILTIN_RESULT_TYPE: &str = "Result";

impl TypeExpr {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let mut rest = expr.trim();
        if rest.is_empty() {
            return Err("type expression cannot be empty".to_string());
        }
        let mut optional = false;
        if let Some(stripped) = rest.strip_suffix('?') {
            optional = true;
            rest = stripped.trim_end();
        }
        let mut array = false;
        if let Some(stripped) = rest.strip_suffix("[]") {
            array = true;
            rest = stripped.trim_end();
        }
        if rest.is_empty() {
            return Err(format!("type expression '{expr}' has no base type"));
        }
        let base = match rest {
            "string" => BaseType::String,
            "int" => BaseType::Int,
            "float" => BaseType::Float,
            "boolean" => BaseType::Boolean,
            "blob" => BaseType::Blob,
            "frame" => BaseType::Frame,
            "object" => BaseType::Object,
            "any" => BaseType::Any,
            named => {
                if !named
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_uppercase())
                    || !named.chars().all(|ch| ch.is_ascii_alphanumeric())
                {
                    return Err(format!(
                        "invalid type '{expr}': expected a primitive (string, int, float, boolean, blob, frame, object, any) or a PascalCase named type"
                    ));
                }
                BaseType::Named(named.to_string())
            }
        };
        Ok(Self {
            base,
            array,
            optional,
        })
    }

    /// Check a JSON value against this type expression. Named types match
    /// objects (structural field checks are the caller's concern).
    pub fn matches(&self, value: &JsonValue) -> bool {
        if value.is_null() {
            return self.optional;
        }
        if self.array {
            return value.is_array();
        }
        match &self.base {
            BaseType::String => value.is_string(),
            BaseType::Int => value.as_i64().is_some() || value.as_u64().is_some(),
            BaseType::Float => value.is_number(),
            BaseType::Boolean => value.is_boolean(),
            BaseType::Blob => value
                .as_str()
                .is_some_and(mesh_core_resources::blob::is_blob_handle),
            BaseType::Frame => value
                .as_str()
                .is_some_and(mesh_core_resources::frame::is_frame_handle),
            BaseType::Object => value.is_object(),
            BaseType::Any => true,
            BaseType::Named(_) => value.is_object(),
        }
    }

    /// Check a value against this expression and the contract's complete named
    /// type graph. Arrays validate every member and named objects validate
    /// every declared field recursively, including optional presence/null
    /// semantics. Recursive types are bounded by value depth and traversal work.
    pub fn matches_with_types(
        &self,
        value: &JsonValue,
        types: &HashMap<String, InterfaceTypeDef>,
    ) -> bool {
        self.matches_inner(value, types, 0, &mut 65_536)
    }

    fn matches_inner(
        &self,
        value: &JsonValue,
        types: &HashMap<String, InterfaceTypeDef>,
        depth: usize,
        remaining: &mut usize,
    ) -> bool {
        value_matches(
            &self.base,
            self.array,
            self.optional,
            value,
            &|name, object, depth, remaining| {
                types.get(name).is_some_and(|definition| {
                    definition.fields.iter().all(|field| {
                        let Ok(field_type) = TypeExpr::parse(&field.arg_type) else {
                            return false;
                        };
                        match object.get(&field.name) {
                            Some(value) => {
                                field_type.matches_inner(value, types, depth + 1, remaining)
                            }
                            None => field_type.optional,
                        }
                    })
                })
            },
            depth,
            remaining,
        )
    }

    /// [`Self::matches_with_types`] against a compiled type graph, whose field
    /// expressions are already parsed. Validation of every published state,
    /// event and method payload goes through here.
    pub fn matches_compiled(
        &self,
        value: &JsonValue,
        types: &BTreeMap<String, CompiledTypeSchema>,
    ) -> bool {
        self.matches_compiled_inner(value, types, 0, &mut 65_536)
    }

    fn matches_compiled_inner(
        &self,
        value: &JsonValue,
        types: &BTreeMap<String, CompiledTypeSchema>,
        depth: usize,
        remaining: &mut usize,
    ) -> bool {
        value_matches(
            &self.base,
            self.array,
            self.optional,
            value,
            &|name, object, depth, remaining| {
                types.get(name).is_some_and(|schema| {
                    schema
                        .fields
                        .iter()
                        .all(|field| match object.get(&field.name) {
                            Some(value) => field.type_expr.matches_compiled_inner(
                                value,
                                types,
                                depth + 1,
                                remaining,
                            ),
                            None => field.type_expr.optional,
                        })
                })
            },
            depth,
            remaining,
        )
    }
}

type NamedObjectMatcher<'a> =
    dyn Fn(&str, &serde_json::Map<String, JsonValue>, usize, &mut usize) -> bool + 'a;

/// Structural match shared by the declared and compiled type graphs;
/// `named` checks an object against a user-declared type.
fn value_matches(
    base: &BaseType,
    array: bool,
    optional: bool,
    value: &JsonValue,
    named: &NamedObjectMatcher<'_>,
    depth: usize,
    remaining: &mut usize,
) -> bool {
    if depth > 64 || *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    if value.is_null() {
        return optional;
    }
    if array {
        // Luau has one table type, so a provider cannot spell `[]`: its
        // empty table serializes as `{}`. Treat that as the empty array.
        if value.as_object().is_some_and(|object| object.is_empty()) {
            return true;
        }
        return value.as_array().is_some_and(|items| {
            items
                .iter()
                .all(|item| value_matches(base, false, false, item, named, depth + 1, remaining))
        });
    }
    match base {
        BaseType::String => value.is_string(),
        BaseType::Int => value.as_i64().is_some() || value.as_u64().is_some(),
        BaseType::Float => value.is_number(),
        BaseType::Boolean => value.is_boolean(),
        BaseType::Blob => value
            .as_str()
            .is_some_and(mesh_core_resources::blob::is_blob_handle),
        BaseType::Frame => value
            .as_str()
            .is_some_and(mesh_core_resources::frame::is_frame_handle),
        BaseType::Object => value.is_object(),
        BaseType::Any => true,
        BaseType::Named(name) if name == BUILTIN_RESULT_TYPE => {
            let Some(object) = value.as_object() else {
                return false;
            };
            object.get("ok").is_some_and(|ok| ok.is_boolean())
                && object
                    .get("error")
                    .is_none_or(|error| error.is_string() || error.is_null())
        }
        BaseType::Named(name) => value
            .as_object()
            .is_some_and(|object| named(name, object, depth, remaining)),
    }
}

// JSON integers span i64::MIN through u64::MAX. Only fractional bounds
// need floating point rounding, which must be inward for integer fields.
pub(crate) fn integer_bound(bound: &serde_json::Number, lower: bool) -> i128 {
    bound.as_i128().unwrap_or_else(|| {
        let value = bound.as_f64().expect("finite JSON number");
        if lower {
            value.ceil() as i128
        } else {
            value.floor() as i128
        }
    })
}

fn integer_range(
    minimum: Option<&serde_json::Number>,
    maximum: Option<&serde_json::Number>,
) -> std::ops::RangeInclusive<i128> {
    let low = i128::from(i64::MIN);
    let high = i128::from(u64::MAX);
    minimum.map_or(low, |n| integer_bound(n, true).max(low))
        ..=maximum.map_or(high, |n| integer_bound(n, false).min(high))
}

fn clamp_into_range(value: &mut JsonValue, field: &CompiledStateField) {
    if (field.minimum.is_some() || field.maximum.is_some()) && field.type_expr.matches(value) {
        clamp_number(value, field);
    }
}

fn clamp_number(value: &mut JsonValue, field: &CompiledStateField) {
    if field.type_expr.base == BaseType::Int {
        let Some(number) = value.as_number().and_then(serde_json::Number::as_i128) else {
            return;
        };
        let range = integer_range(field.minimum.as_ref(), field.maximum.as_ref());
        if !range.contains(&number) && !range.is_empty() {
            let clamped = number.clamp(*range.start(), *range.end());
            *value =
                JsonValue::Number(serde_json::Number::from_i128(clamped).expect("JSON integer"));
        }
        return;
    }
    let Some(number) = value.as_f64() else {
        return;
    };
    let minimum = field.minimum.as_ref().and_then(serde_json::Number::as_f64);
    let maximum = field.maximum.as_ref().and_then(serde_json::Number::as_f64);
    let clamped = match (minimum, maximum) {
        (Some(minimum), _) if number < minimum => minimum,
        (_, Some(maximum)) if number > maximum => maximum,
        _ => return,
    };
    *value = serde_json::Number::from_f64(clamped).map_or(JsonValue::Null, JsonValue::Number);
}

/// The JSON type name used in contract diagnostics.
pub fn json_type_name(value: &JsonValue) -> &'static str {
    match value {
        JsonValue::Null => "null",
        JsonValue::Bool(_) => "boolean",
        JsonValue::Number(_) => "number",
        JsonValue::String(_) => "string",
        JsonValue::Array(_) => "array",
        JsonValue::Object(_) => "object",
    }
}

fn arc_slice<T>(values: Vec<T>) -> Arc<[T]> {
    values.into()
}

fn validate_coalescing_keys(contract: &InterfaceContract) -> Result<(), ContractError> {
    for method in &contract.methods {
        if let CommandCoalescing::Latest { key } = &method.coalesce {
            let mut seen = HashSet::new();
            for name in key {
                if !seen.insert(name) || !method.args.iter().any(|arg| arg.name == *name) {
                    return Err(ContractError::InvalidDeclaration {
                        interface: contract.interface.clone(),
                        message: format!(
                            "method '{}' coalesce key '{}' must name a unique declared argument",
                            method.name, name
                        ),
                    });
                }
            }
        }
    }
    Ok(())
}

const LUAU_KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// Whether `name` can be written as a bare Luau identifier, which generated
/// declarations, mocks and `service.member` access all require.
pub fn is_luau_identifier(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
        && !LUAU_KEYWORDS.contains(&name)
}

fn validate_symbol_names(contract: &InterfaceContract) -> Result<(), ContractError> {
    let check = |kind: &str, name: &str| {
        if is_luau_identifier(name) {
            Ok(())
        } else {
            Err(ContractError::InvalidDeclaration {
                interface: contract.interface.clone(),
                message: format!(
                    "{kind} name '{name}' is not a Luau identifier (letters, digits and '_', not starting with a digit, not a keyword)"
                ),
            })
        }
    };
    for field in &contract.state_fields {
        check("state field", &field.name)?;
    }
    for method in &contract.methods {
        check("method", &method.name)?;
        for argument in &method.args {
            check("method argument", &argument.name)?;
        }
    }
    for event in &contract.events {
        check("event", &event.name)?;
        for field in &event.payload {
            check("event payload field", &field.name)?;
        }
    }
    for (name, definition) in &contract.types {
        check("named type", name)?;
        for field in &definition.fields {
            check("type field", &field.name)?;
        }
    }
    Ok(())
}

fn validate_unique_symbols(contract: &InterfaceContract) -> Result<(), ContractError> {
    let duplicate = |kind: &str, name: &str| ContractError::InvalidDeclaration {
        interface: contract.interface.clone(),
        message: format!("duplicate {kind} declaration '{name}'"),
    };

    let mut symbols = HashSet::new();
    for (kind, names) in [
        (
            "state field",
            contract
                .state_fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
        ),
        (
            "method",
            contract
                .methods
                .iter()
                .map(|method| method.name.as_str())
                .collect::<Vec<_>>(),
        ),
        (
            "event",
            contract
                .events
                .iter()
                .map(|event| event.name.as_str())
                .collect::<Vec<_>>(),
        ),
    ] {
        let mut local = HashSet::new();
        for name in names {
            if !local.insert(name) {
                return Err(duplicate(kind, name));
            }
            if !symbols.insert(name) {
                return Err(ContractError::InvalidDeclaration {
                    interface: contract.interface.clone(),
                    message: format!("symbol '{name}' overlaps another declaration"),
                });
            }
        }
    }

    let mut type_names = HashSet::new();
    for (name, definition) in &contract.types {
        if !type_names.insert(name.as_str()) {
            return Err(duplicate("named type", name));
        }
        let mut fields = HashSet::new();
        for field in &definition.fields {
            if !fields.insert(field.name.as_str()) {
                return Err(duplicate("type field", &format!("{}.{}", name, field.name)));
            }
        }
    }

    for method in &contract.methods {
        let mut args = HashSet::new();
        for arg in &method.args {
            if !args.insert(arg.name.as_str()) {
                return Err(duplicate(
                    "method argument",
                    &format!("{}.{}", method.name, arg.name),
                ));
            }
        }
    }
    for event in &contract.events {
        let mut fields = HashSet::new();
        for field in &event.payload {
            if !fields.insert(field.name.as_str()) {
                return Err(duplicate(
                    "event payload field",
                    &format!("{}.{}", event.name, field.name),
                ));
            }
        }
    }

    Ok(())
}

fn parse_compiled_type(
    interface: &str,
    context: String,
    value: &str,
) -> Result<TypeExpr, ContractError> {
    TypeExpr::parse(value).map_err(|message| ContractError::InvalidType {
        interface: interface.to_string(),
        message: format!("{context}: {message}"),
    })
}

fn compile_schemas(contract: &InterfaceContract) -> Result<CompiledSchemas, ContractError> {
    let state_fields = contract
        .state_fields
        .iter()
        .map(|field| {
            Ok(CompiledStateField {
                name: field.name.clone(),
                type_expr: parse_compiled_type(
                    &contract.interface,
                    format!("state field '{}'", field.name),
                    &field.field_type,
                )?,
                description: field.description.clone(),
                minimum: field.minimum.clone(),
                maximum: field.maximum.clone(),
                default: field.default.clone(),
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let methods = contract
        .methods
        .iter()
        .map(|method| {
            let args = method
                .args
                .iter()
                .map(|arg| {
                    Ok(CompiledField {
                        name: arg.name.clone(),
                        type_expr: parse_compiled_type(
                            &contract.interface,
                            format!("method '{}' arg '{}'", method.name, arg.name),
                            &arg.arg_type,
                        )?,
                    })
                })
                .collect::<Result<Vec<_>, ContractError>>()?;
            let returns = method
                .returns
                .as_deref()
                .map(|value| {
                    parse_compiled_type(
                        &contract.interface,
                        format!("method '{}' returns", method.name),
                        value,
                    )
                })
                .transpose()?;
            Ok(CompiledMethodSchema {
                name: method.name.clone(),
                args: arc_slice(args),
                returns,
                coalesce: method.coalesce.clone(),
                state_binding: method.state_binding.clone(),
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let events = contract
        .events
        .iter()
        .map(|event| {
            let payload = event
                .payload
                .iter()
                .map(|field| {
                    Ok(CompiledField {
                        name: field.name.clone(),
                        type_expr: parse_compiled_type(
                            &contract.interface,
                            format!("event '{}' payload field '{}'", event.name, field.name),
                            &field.arg_type,
                        )?,
                    })
                })
                .collect::<Result<Vec<_>, ContractError>>()?;
            Ok(CompiledEventSchema {
                name: event.name.clone(),
                payload: arc_slice(payload),
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let mut types = BTreeMap::new();
    for (name, definition) in &contract.types {
        let fields = definition
            .fields
            .iter()
            .map(|field| {
                Ok(CompiledField {
                    name: field.name.clone(),
                    type_expr: parse_compiled_type(
                        &contract.interface,
                        format!("type '{}' field '{}'", name, field.name),
                        &field.arg_type,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, ContractError>>()?;
        types.insert(
            name.clone(),
            CompiledTypeSchema {
                name: name.clone(),
                fields: arc_slice(fields),
            },
        );
    }

    Ok(CompiledSchemas {
        state_fields: arc_slice(state_fields),
        methods: arc_slice(methods),
        events: arc_slice(events),
        types: Arc::new(types),
    })
}

fn normalize_capabilities(values: &[String]) -> Arc<[String]> {
    let mut values = values.to_vec();
    values.sort();
    values.dedup();
    arc_slice(values)
}

fn compile_operation_policy(capabilities: &ContractCapabilities) -> CompiledOperationPolicy {
    let read = capabilities
        .read_policy()
        .map(|values| normalize_capabilities(&values));
    let events = capabilities
        .events
        .iter()
        .map(|(name, values)| (name.clone(), normalize_capabilities(values)))
        .collect();
    let methods = capabilities
        .methods
        .iter()
        .map(|(name, values)| (name.clone(), normalize_capabilities(values)))
        .collect();
    CompiledOperationPolicy {
        read,
        events: Arc::new(events),
        methods: Arc::new(methods),
    }
}

fn compile_features(
    features: &BTreeMap<String, ContractFeature>,
) -> Arc<BTreeMap<String, CompiledFeature>> {
    Arc::new(
        features
            .iter()
            .map(|(name, feature)| {
                (
                    name.clone(),
                    CompiledFeature {
                        name: name.clone(),
                        members: arc_slice(feature.members.clone()),
                    },
                )
            })
            .collect(),
    )
}

/// Member name a contract reserves for `service:supports(feature)`.
pub const SUPPORTS_MEMBER: &str = "supports";

/// Proxy members that hold a service's state fields and event channels.
pub const PROXY_NAMESPACE_MEMBERS: [&str; 2] = ["state", "events"];

/// Prefix of the members the service proxy keeps for its own bookkeeping.
const PROXY_PRIVATE_PREFIX: &str = "__mesh_";

/// State fields, methods and events all resolve through one `service.member`
/// lookup, where the proxy's own members win; a declaration with one of
/// those names would be unreachable or would hide the proxy member.
fn validate_reserved_names(contract: &InterfaceContract) -> Result<(), ContractError> {
    let members = contract
        .state_fields
        .iter()
        .map(|field| ("state field", field.name.as_str()))
        .chain(contract.methods.iter().map(|method| ("method", method.name.as_str())))
        .chain(contract.events.iter().map(|event| ("event", event.name.as_str())));
    for (kind, name) in members {
        if name == SUPPORTS_MEMBER
            || PROXY_NAMESPACE_MEMBERS.contains(&name)
            || name.starts_with(PROXY_PRIVATE_PREFIX)
        {
            let [state, events] = PROXY_NAMESPACE_MEMBERS;
            return Err(ContractError::InvalidDeclaration {
                interface: contract.interface.clone(),
                message: format!(
                    "{kind} '{name}' uses a name reserved by the service proxy; \
                     '{state}', '{events}', '{SUPPORTS_MEMBER}' and names starting with \
                     '{PROXY_PRIVATE_PREFIX}' cannot name a state field, method or event"
                ),
            });
        }
    }
    Ok(())
}

/// Feature names are lowercase words joined by `-`, such as `per-app-volume`.
fn valid_feature_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn validate_features(contract: &InterfaceContract) -> Result<(), ContractError> {
    let invalid = |message: String| ContractError::InvalidDeclaration {
        interface: contract.interface.clone(),
        message,
    };
    let mut owners = HashMap::<&str, &str>::new();
    for (name, feature) in &contract.capabilities.features {
        if !valid_feature_name(name) {
            return Err(invalid(format!(
                "feature '{name}' must be lowercase words joined by '-'"
            )));
        }
        if feature.members.is_empty() {
            return Err(invalid(format!("feature '{name}' gates no members")));
        }
        for member in &feature.members {
            if let Some(previous) = owners.insert(member, name) {
                return Err(invalid(format!(
                    "member '{member}' belongs to both feature '{previous}' and '{name}'"
                )));
            }
            if let Some(field) = contract.state_fields.iter().find(|field| &field.name == member) {
                let optional = TypeExpr::parse(&field.field_type).is_ok_and(|ty| ty.optional);
                if !optional {
                    return Err(invalid(format!(
                        "state field '{member}' belongs to feature '{name}' and must have an optional type"
                    )));
                }
            } else if !contract.methods.iter().any(|method| &method.name == member)
                && !contract.events.iter().any(|event| &event.name == member)
            {
                return Err(invalid(format!(
                    "feature '{name}' names undeclared member '{member}'"
                )));
            }
        }
    }
    Ok(())
}

/// The features one provider supplies, after checking its advertised names
/// against the contract. Unknown advertised names are dropped; the graph
/// reports them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureNegotiation {
    pub enabled: Arc<[String]>,
    pub unavailable: Arc<[String]>,
}

impl FeatureNegotiation {
    pub fn supports(&self, feature: &str) -> bool {
        self.enabled.iter().any(|enabled| enabled == feature)
    }
}

pub fn negotiate_features(
    contract: &CompiledContract,
    provider_features: impl IntoIterator<Item = impl AsRef<str>>,
) -> FeatureNegotiation {
    let advertised = provider_features
        .into_iter()
        .map(|feature| feature.as_ref().to_string())
        .collect::<HashSet<_>>();
    let (enabled, unavailable): (Vec<_>, Vec<_>) = contract
        .features
        .keys()
        .cloned()
        .partition(|name| advertised.contains(name));
    FeatureNegotiation {
        enabled: arc_slice(enabled),
        unavailable: arc_slice(unavailable),
    }
}

#[derive(Default)]
struct FingerprintBuilder {
    bytes: Vec<u8>,
}

impl FingerprintBuilder {
    fn string(&mut self, value: &str) {
        self.bytes
            .extend_from_slice(&(value.len() as u64).to_le_bytes());
        self.bytes.extend_from_slice(value.as_bytes());
    }

    fn bool(&mut self, value: bool) {
        self.bytes.push(u8::from(value));
    }

    fn type_expr(&mut self, value: &TypeExpr) {
        match &value.base {
            BaseType::String => self.bytes.push(1),
            BaseType::Int => self.bytes.push(2),
            BaseType::Float => self.bytes.push(3),
            BaseType::Boolean => self.bytes.push(4),
            BaseType::Object => self.bytes.push(5),
            BaseType::Any => self.bytes.push(6),
            BaseType::Named(name) => {
                self.bytes.push(7);
                self.string(name);
            }
            BaseType::Blob => self.bytes.push(8),
            BaseType::Frame => self.bytes.push(9),
        }
        self.bool(value.array);
        self.bool(value.optional);
    }

    fn finish(self) -> u64 {
        let mut hash = 0xcbf29ce484222325u64;
        for byte in self.bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }
}

fn fingerprint_schemas(schemas: &CompiledSchemas) -> u64 {
    let mut builder = FingerprintBuilder::default();
    for field in schemas.state_fields.iter() {
        builder.string(&field.name);
        builder.type_expr(&field.type_expr);
        for bound in [&field.minimum, &field.maximum] {
            builder.string(&bound.as_ref().map(ToString::to_string).unwrap_or_default());
        }
        builder.string(
            &field
                .default
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
        );
    }
    for method in schemas.methods.iter() {
        builder.string(&method.name);
        for arg in method.args.iter() {
            builder.string(&arg.name);
            builder.type_expr(&arg.type_expr);
        }
        if let Some(returns) = &method.returns {
            builder.bool(true);
            builder.type_expr(returns);
        } else {
            builder.bool(false);
        }
    }
    for event in schemas.events.iter() {
        builder.string(&event.name);
        for field in event.payload.iter() {
            builder.string(&field.name);
            builder.type_expr(&field.type_expr);
        }
    }
    for (name, definition) in schemas.types.iter() {
        builder.string(name);
        for field in definition.fields.iter() {
            builder.string(&field.name);
            builder.type_expr(&field.type_expr);
        }
    }
    builder.finish()
}

fn fingerprint_behavior(behavioral: &CompiledBehavioralMetadata) -> u64 {
    let mut builder = FingerprintBuilder::default();
    for (name, behavior) in behavioral.methods.iter() {
        builder.string(name);
        builder.string(&behavior.coalesce.to_string());
        if let Some(binding) = &behavior.state_binding {
            builder.bool(true);
            builder.string(&binding.field);
            if let Some(from_arg) = &binding.from_arg {
                builder.bool(true);
                builder.string(from_arg);
            } else {
                builder.bool(false);
            }
            builder.bool(binding.toggle);
        } else {
            builder.bool(false);
        }
    }
    builder.finish()
}

fn fingerprint_policy(
    policy: &CompiledOperationPolicy,
    features: &BTreeMap<String, CompiledFeature>,
) -> u64 {
    let mut builder = FingerprintBuilder::default();
    if let Some(read) = &policy.read {
        builder.bool(true);
        for capability in read.iter() {
            builder.string(capability);
        }
    } else {
        builder.bool(false);
    }
    for (name, capabilities) in policy.events.iter() {
        builder.string(name);
        for capability in capabilities.iter() {
            builder.string(capability);
        }
    }
    for (name, capabilities) in policy.methods.iter() {
        builder.string(name);
        for capability in capabilities.iter() {
            builder.string(capability);
        }
    }
    for (name, feature) in features {
        builder.string(name);
        for member in feature.members.iter() {
            builder.string(member);
        }
    }
    builder.finish()
}

/// Parse and validate an inline or external contract JSON object into an
/// [`InterfaceContract`].
///
/// Every type expression in the contract is validated against the type
/// grammar, and named types must be declared in `types` (or be the builtin
/// `Result`).
pub fn parse_interface_contract(
    interface_name: &str,
    interface_version: &str,
    contract: &JsonValue,
) -> Result<InterfaceContract, ContractError> {
    let interface_name = crate::interface::canonical_interface_name(interface_name);
    if interface_name.is_empty() {
        return Err(ContractError::Parse {
            interface: interface_name,
            message: "interface identity cannot be empty".to_string(),
        });
    }
    let parse_error = |message: String| ContractError::Parse {
        interface: interface_name.clone(),
        message,
    };
    let parsed: ContractJson = serde_json::from_value(contract.clone())
        .map_err(|source| parse_error(source.to_string()))?;

    let version =
        parse_contract_version(interface_version).ok_or_else(|| ContractError::InvalidVersion {
            interface: interface_name.clone(),
            value: interface_version.to_string(),
        })?;

    let contract = InterfaceContract {
        interface: interface_name.clone(),
        version,
        state_fields: parsed
            .state
            .into_iter()
            .map(|(name, declaration)| state_field(name, declaration))
            .collect::<Result<_, _>>()
            .map_err(parse_error)?,
        methods: parsed
            .methods
            .into_iter()
            .map(|(name, declaration)| method_declaration(name, declaration))
            .collect::<Result<_, _>>()
            .map_err(parse_error)?,
        events: parsed
            .events
            .into_iter()
            .map(|(name, payload)| {
                Ok(InterfaceEvent {
                    payload: field_map(&format!("events.{name}"), payload)?,
                    name,
                })
            })
            .collect::<Result<_, String>>()
            .map_err(parse_error)?,
        types: parsed
            .types
            .into_iter()
            .map(|(name, fields)| {
                let fields = field_map(&format!("types.{name}"), fields)?;
                Ok((name.clone(), InterfaceTypeDef { name, fields }))
            })
            .collect::<Result<_, String>>()
            .map_err(parse_error)?,
        capabilities: ContractCapabilities {
            required: parsed.capabilities.required,
            optional: parsed.capabilities.optional,
            read: parsed.capabilities.read,
            events: parsed.capabilities.events,
            methods: parsed.capabilities.methods,
            features: parsed
                .features
                .into_iter()
                .map(|(name, feature)| {
                    (
                        name,
                        ContractFeature {
                            description: feature.description,
                            members: feature.members,
                        },
                    )
                })
                .collect(),
            permissions: parsed.capabilities.permissions,
        },
    };

    validate_coalescing_keys(&contract)?;

    if let Some(message) = contract_type_errors(&contract).into_iter().next() {
        return Err(ContractError::InvalidType {
            interface: interface_name,
            message,
        });
    }

    Ok(contract)
}

/// Parse and compile a contract into the immutable artifact consumed by the
/// service catalog.
pub fn parse_compiled_contract(
    interface_name: &str,
    interface_version: &str,
    contract: &JsonValue,
) -> Result<CompiledContract, ContractError> {
    parse_compiled_contract_with_provenance(
        interface_name,
        interface_version,
        contract,
        DeclarationProvenance::unknown(),
    )
}

pub fn parse_compiled_contract_with_provenance(
    interface_name: &str,
    interface_version: &str,
    contract: &JsonValue,
    provenance: DeclarationProvenance,
) -> Result<CompiledContract, ContractError> {
    parse_interface_contract(interface_name, interface_version, contract)?.compile(provenance)
}

pub fn compile_interface_contract(
    contract: InterfaceContract,
    provenance: DeclarationProvenance,
) -> Result<CompiledContract, ContractError> {
    CompiledContract::compile(contract, provenance)
}

/// The compact external `contract.json` format keys state, methods, and
/// events by their public names. Normalize it to the established array form so
/// both authoring shapes compile through exactly the same validation path.
/// One `state` entry: a type string, or an object with `type` and optional
/// `description`, `minimum`, `maximum` and `default`.
fn state_field(name: String, declaration: JsonValue) -> Result<ContractStateField, String> {
    match declaration {
        JsonValue::String(field_type) => Ok(ContractStateField {
            name,
            field_type,
            description: None,
            minimum: None,
            maximum: None,
            default: None,
        }),
        JsonValue::Object(_) => {
            let detail: ContractStateFieldJson = serde_json::from_value(declaration)
                .map_err(|error| format!("state.{name}: {error}"))?;
            Ok(ContractStateField {
                name,
                field_type: detail.field_type,
                description: detail.description,
                minimum: detail.minimum,
                maximum: detail.maximum,
                default: detail.default,
            })
        }
        _ => Err(format!(
            "state.{name} must be a type string such as \"int\", or an object with a \"type\""
        )),
    }
}

/// A `{ "field": "type", … }` map: event payloads and named type fields.
fn field_map(context: &str, declaration: JsonValue) -> Result<Vec<InterfaceArgument>, String> {
    let JsonValue::Object(fields) = declaration else {
        return Err(format!(
            "{context} must be an object mapping field names to type strings"
        ));
    };
    fields
        .into_iter()
        .map(|(name, field_type)| match field_type {
            JsonValue::String(arg_type) => Ok(InterfaceArgument { name, arg_type }),
            _ => Err(format!(
                "{context}.{name} must be a type string such as \"string\" or \"Item[]\""
            )),
        })
        .collect()
}

/// One `methods` entry: a signature string, or an object with `signature`
/// and optional `coalesce` and `stateBinding`.
fn method_declaration(name: String, declaration: JsonValue) -> Result<InterfaceMethod, String> {
    let detail = match declaration {
        JsonValue::String(signature) => ContractMethodJson {
            signature,
            coalesce: CommandCoalescing::default(),
            state_binding: None,
        },
        JsonValue::Object(_) => serde_json::from_value(declaration)
            .map_err(|error| format!("methods.{name}: {error}"))?,
        _ => {
            return Err(format!(
                "methods.{name} must be a signature string such as \"(id: int) -> Result\", \
                 or an object with a \"signature\""
            ));
        }
    };
    let (args, returns) = parse_method_signature(&detail.signature)
        .map_err(|problem| format!("methods.{name}: {problem}"))?;
    Ok(InterfaceMethod {
        name,
        args,
        returns,
        coalesce: detail.coalesce,
        state_binding: detail.state_binding.map(|value| StateBinding {
            field: value.field,
            from_arg: value.from_arg,
            toggle: value.toggle,
        }),
    })
}

/// Parse `(name: type, …)` with an optional `-> Type`. Argument order is the
/// call order. Type expressions are checked later against the contract.
pub fn parse_method_signature(
    signature: &str,
) -> Result<(Vec<InterfaceArgument>, Option<String>), String> {
    let invalid = |problem: &str| {
        format!("signature \"{signature}\" {problem}; expected \"(name: type, …) -> Type\"")
    };
    let rest = signature
        .trim()
        .strip_prefix('(')
        .ok_or_else(|| invalid("must start with '('"))?;
    let (params, tail) = rest
        .split_once(')')
        .ok_or_else(|| invalid("is missing ')'"))?;
    let tail = tail.trim();
    let returns = if tail.is_empty() {
        None
    } else {
        let returns = tail
            .strip_prefix("->")
            .map(str::trim)
            .filter(|returns| !returns.is_empty())
            .ok_or_else(|| invalid("has text after ')' that is not '-> Type'"))?;
        Some(returns.to_string())
    };
    if params.trim().is_empty() {
        return Ok((Vec::new(), returns));
    }
    let args = params
        .split(',')
        .map(|param| {
            let (name, arg_type) = param
                .split_once(':')
                .ok_or_else(|| invalid(&format!("has argument '{}' without ': type'", param.trim())))?;
            let (name, arg_type) = (name.trim(), arg_type.trim());
            let identifier = name
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
                && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
            if !identifier {
                return Err(invalid(&format!("has invalid argument name '{name}'")));
            }
            if arg_type.is_empty() {
                return Err(invalid(&format!("has no type for argument '{name}'")));
            }
            Ok(InterfaceArgument {
                name: name.to_string(),
                arg_type: arg_type.to_string(),
            })
        })
        .collect::<Result<_, _>>()?;
    Ok((args, returns))
}

fn check_type_expr(
    errors: &mut Vec<String>,
    types: &HashMap<String, InterfaceTypeDef>,
    context: String,
    expr: &str,
) {
    match TypeExpr::parse(expr) {
        Ok(parsed) => {
            if let BaseType::Named(name) = &parsed.base
                && name != BUILTIN_RESULT_TYPE
                && !types.contains_key(name)
            {
                errors.push(format!(
                    "{context}: named type '{name}' is not declared in types"
                ));
            }
        }
        Err(message) => errors.push(format!("{context}: {message}")),
    }
}

fn named_type_cycle(
    name: &str,
    types: &HashMap<String, InterfaceTypeDef>,
    visiting: &mut HashSet<String>,
    visited: &mut HashSet<String>,
) -> bool {
    if !visiting.insert(name.to_string()) {
        return true;
    }
    let cycle = types.get(name).is_some_and(|definition| {
        definition.fields.iter().any(|field| {
            let Ok(expr) = TypeExpr::parse(&field.arg_type) else {
                return false;
            };
            if expr.optional || expr.array {
                return false;
            }
            let BaseType::Named(next) = expr.base else {
                return false;
            };
            next != BUILTIN_RESULT_TYPE
                && types.contains_key(&next)
                && !visited.contains(&next)
                && named_type_cycle(&next, types, visiting, visited)
        })
    });
    visiting.remove(name);
    visited.insert(name.to_string());
    cycle
}

fn state_constraint_errors(
    errors: &mut Vec<String>,
    contract: &InterfaceContract,
    field: &ContractStateField,
) {
    let Ok(type_expr) = TypeExpr::parse(&field.field_type) else {
        return;
    };
    let numeric = !type_expr.array && matches!(type_expr.base, BaseType::Int | BaseType::Float);
    let minimum = field.minimum.as_ref().and_then(serde_json::Number::as_f64);
    let maximum = field.maximum.as_ref().and_then(serde_json::Number::as_f64);
    if (minimum.is_some() || maximum.is_some()) && !numeric {
        errors.push(format!(
            "state field '{}' declares minimum/maximum but its type '{}' is not int or float",
            field.name, field.field_type
        ));
    }
    if let (Some(minimum), Some(maximum)) = (minimum, maximum)
        && minimum > maximum
    {
        errors.push(format!(
            "state field '{}' minimum {minimum} is greater than maximum {maximum}",
            field.name
        ));
    }
    let integers = (type_expr.base == BaseType::Int && !type_expr.array)
        .then(|| integer_range(field.minimum.as_ref(), field.maximum.as_ref()));
    if integers.as_ref().is_some_and(|range| range.is_empty()) {
        errors.push(format!(
            "state field '{}' range contains no JSON integer",
            field.name
        ));
    }
    let Some(default) = &field.default else {
        return;
    };
    if default.is_null() || !type_expr.matches_with_types(default, &contract.types) {
        errors.push(format!(
            "state field '{}' default {default} does not match its type '{}'",
            field.name, field.field_type
        ));
    } else if default.as_number().is_some_and(|number| {
        if let Some(range) = &integers {
            return number.as_i128().is_none_or(|value| !range.contains(&value));
        }
        number.as_f64().is_some_and(|value| {
            minimum.is_some_and(|minimum| value < minimum)
                || maximum.is_some_and(|maximum| value > maximum)
        })
    }) {
        errors.push(format!(
            "state field '{}' default {default} is outside its declared range",
            field.name
        ));
    }
}

/// Collect every type-grammar violation in the contract. Empty means valid.
pub fn contract_type_errors(contract: &InterfaceContract) -> Vec<String> {
    let mut errors = Vec::new();
    let check = |errors: &mut Vec<String>, context: String, expr: &str| {
        check_type_expr(errors, &contract.types, context, expr)
    };

    for field in &contract.state_fields {
        check(
            &mut errors,
            format!("state field '{}'", field.name),
            &field.field_type,
        );
        state_constraint_errors(&mut errors, contract, field);
    }
    for method in &contract.methods {
        for arg in &method.args {
            check(
                &mut errors,
                format!("method '{}' arg '{}'", method.name, arg.name),
                &arg.arg_type,
            );
        }
        if let Some(returns) = &method.returns {
            check(
                &mut errors,
                format!("method '{}' returns", method.name),
                returns,
            );
        }
        if let Some(binding) = &method.state_binding {
            let bound_field = contract
                .state_fields
                .iter()
                .find(|field| field.name == binding.field);
            if bound_field.is_none() {
                errors.push(format!(
                    "method '{}' stateBinding field '{}' is not a declared state field",
                    method.name, binding.field
                ));
            }
            if binding.from_arg.is_some() == binding.toggle {
                errors.push(format!(
                    "method '{}' stateBinding must declare exactly one of fromArg or toggle=true",
                    method.name
                ));
            } else if let Some(from_arg) = &binding.from_arg {
                let source_arg = method.args.iter().find(|arg| &arg.name == from_arg);
                if source_arg.is_none() {
                    errors.push(format!(
                        "method '{}' stateBinding fromArg '{}' is not a declared argument",
                        method.name, from_arg
                    ));
                } else if let (Some(field), Some(arg)) = (bound_field, source_arg)
                    && field.field_type != arg.arg_type
                {
                    errors.push(format!(
                        "method '{}' stateBinding type mismatch: state field '{}' is '{}' but argument '{}' is '{}'",
                        method.name,
                        field.name,
                        field.field_type,
                        arg.name,
                        arg.arg_type
                    ));
                }
            } else if let Some(field) = bound_field
                && field.field_type != "boolean"
            {
                errors.push(format!(
                    "method '{}' toggle stateBinding field '{}' must be boolean",
                    method.name, field.name
                ));
            }
        }
    }
    for event in &contract.events {
        for field in &event.payload {
            check(
                &mut errors,
                format!("event '{}' payload field '{}'", event.name, field.name),
                &field.arg_type,
            );
        }
    }
    for event in contract.capabilities.events.keys() {
        if !contract
            .events
            .iter()
            .any(|declared| declared.name == *event)
        {
            errors.push(format!(
                "capabilities.events references undeclared event '{event}'"
            ));
        }
    }
    for method in contract.capabilities.methods.keys() {
        if !contract
            .methods
            .iter()
            .any(|declared| declared.name == *method)
        {
            errors.push(format!(
                "capabilities.methods references undeclared method '{method}'"
            ));
        }
    }
    if contract.types.contains_key(BUILTIN_RESULT_TYPE) {
        errors.push(format!(
            "named type '{BUILTIN_RESULT_TYPE}' is built in as {{ ok: boolean, error: string? }} and cannot be declared in types"
        ));
    }
    for def in contract.types.values() {
        for field in &def.fields {
            check(
                &mut errors,
                format!("type '{}' field '{}'", def.name, field.name),
                &field.arg_type,
            );
        }
    }
    let mut visited = HashSet::new();
    for name in contract.types.keys() {
        if !visited.contains(name)
            && named_type_cycle(name, &contract.types, &mut HashSet::new(), &mut visited)
        {
            errors.push(format!("named type '{name}' contains a recursive cycle"));
        }
    }
    errors
}

pub fn parse_contract_version(value: &str) -> Option<Version> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    Version::parse(trimmed).ok().or_else(|| {
        let component_count = trimmed.split('.').count();
        let normalized = match component_count {
            1 => format!("{trimmed}.0.0"),
            2 => format!("{trimmed}.0"),
            _ => return None,
        };
        Version::parse(&normalized).ok()
    })
}

pub fn parse_version_req(value: &str) -> Option<VersionReq> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed
        .chars()
        .any(|ch| matches!(ch, '<' | '>' | '=' | '^' | '~' | ',' | '*'))
    {
        return VersionReq::parse(trimmed).ok();
    }

    parse_contract_version(trimmed)
        .and_then(|version| VersionReq::parse(&format!("={version}")).ok())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractJson {
    #[serde(default)]
    state: serde_json::Map<String, JsonValue>,
    #[serde(default)]
    methods: serde_json::Map<String, JsonValue>,
    #[serde(default)]
    events: serde_json::Map<String, JsonValue>,
    #[serde(default)]
    types: serde_json::Map<String, JsonValue>,
    #[serde(default)]
    capabilities: ContractCapabilitiesJson,
    #[serde(default)]
    features: BTreeMap<String, ContractFeatureJson>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractFeatureJson {
    #[serde(default)]
    description: Option<String>,
    members: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractStateFieldJson {
    #[serde(rename = "type")]
    field_type: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    minimum: Option<serde_json::Number>,
    #[serde(default)]
    maximum: Option<serde_json::Number>,
    #[serde(default)]
    default: Option<JsonValue>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractMethodJson {
    signature: String,
    #[serde(default)]
    coalesce: CommandCoalescing,
    #[serde(default, rename = "stateBinding")]
    state_binding: Option<ContractStateBindingJson>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractStateBindingJson {
    field: String,
    #[serde(default, rename = "fromArg")]
    from_arg: Option<String>,
    #[serde(default)]
    toggle: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractCapabilitiesJson {
    #[serde(default)]
    required: Vec<String>,
    #[serde(default)]
    optional: Vec<String>,
    #[serde(default)]
    read: Vec<String>,
    #[serde(default)]
    events: HashMap<String, Vec<String>>,
    #[serde(default)]
    methods: HashMap<String, Vec<String>>,
    #[serde(default)]
    permissions: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn empty_luau_table_matches_an_array_type() {
        let types = HashMap::new();
        let expr = TypeExpr::parse("int[]").unwrap();
        assert!(expr.matches_with_types(&serde_json::json!({}), &types));
        assert!(expr.matches_with_types(&serde_json::json!([]), &types));
        assert!(!expr.matches_with_types(&serde_json::json!({ "a": 1 }), &types));
    }

    use super::*;

    #[test]
    fn coalescing_keys_are_validated_and_preserved_in_compiled_metadata() {
        let declaration = serde_json::json!({
            "methods": {
                "set": {
                    "signature": "(channel: string)",
                    "coalesce": { "key": ["channel"] }
                }
            }
        });
        let compiled = parse_compiled_contract("test.channels", "1.0", &declaration).unwrap();
        let policy = &compiled.methods[0].coalesce;
        assert_eq!(policy, &compiled.schemas.methods[0].coalesce);
        assert_eq!(policy, &compiled.behavioral.methods["set"].coalesce);
        assert_eq!(
            policy,
            &compiled.to_interface_contract().methods[0].coalesce
        );
        for key in [
            serde_json::json!(["missing"]),
            serde_json::json!(["channel", "channel"]),
        ] {
            let mut invalid = declaration.clone();
            invalid["methods"]["set"]["coalesce"]["key"] = key;
            assert!(parse_interface_contract("test.channels", "1.0", &invalid).is_err());
            assert!(parse_compiled_contract("test.channels", "1.0", &invalid).is_err());
        }
        let mut unkeyed = declaration;
        unkeyed["methods"]["set"]["coalesce"] = serde_json::json!(true);
        let unkeyed = parse_compiled_contract("test.channels", "1.0", &unkeyed).unwrap();
        assert_eq!(compiled.schema_fingerprint, unkeyed.schema_fingerprint);
        assert_ne!(compiled.behavior_fingerprint, unkeyed.behavior_fingerprint);
        let diff = crate::diff_contracts(
            &unkeyed.to_interface_contract(),
            &compiled.to_interface_contract(),
        );
        assert!(
            diff.changes
                .iter()
                .any(|change| change.path == "methods.set.coalesce")
        );
    }

    #[test]
    fn coalescing_payload_keys_use_only_declared_arguments() {
        let policy = CommandCoalescing::Latest {
            key: vec!["channel".into(), "scope".into()],
        };
        let first = serde_json::json!({"channel":"a:b", "scope":"c", "device_id":"old"});
        let changed_value = serde_json::json!({"channel":"a:b", "scope":"c", "device_id":"new"});
        let other_target = serde_json::json!({"channel":"a", "scope":"b:c", "device_id":"old"});
        assert_eq!(
            policy.payload_key(&first),
            policy.payload_key(&changed_value)
        );
        assert_ne!(
            policy.payload_key(&first),
            policy.payload_key(&other_target)
        );
        assert!(
            policy
                .payload_key(&serde_json::json!({"channel":"a"}))
                .is_none()
        );
        assert_ne!(
            policy.payload_key(&serde_json::json!({"channel":null,"scope":"c"})),
            None
        );
        assert_eq!(
            CommandCoalescing::from(true).payload_key(&first),
            CommandCoalescing::from(true).payload_key(&other_target)
        );
        assert!(CommandCoalescing::Disabled.payload_key(&first).is_none());
    }

    #[test]
    fn parses_short_semver_contract_version() {
        let version = parse_contract_version("1.0").unwrap();
        assert_eq!(version.to_string(), "1.0.0");
    }

    #[test]
    fn canonicalizes_short_interface_identity_when_compiling() {
        let contract = parse_interface_contract("audio", "1.0", &serde_json::json!({})).unwrap();
        assert_eq!(contract.interface, "mesh.audio");
    }

    #[test]
    fn compiles_immutable_schema_policy_and_provenance_artifact() {
        let contract = serde_json::json!({
            "state": { "percent": "float" },
            "methods": {
                "set_percent": {
                    "signature": "(value: float) -> Result",
                    "coalesce": true,
                    "stateBinding": { "field": "percent", "fromArg": "value" }
                }
            },
            "types": { "Reading": { "value": "float" } },
            "capabilities": {
                "read": ["service.audio.read"],
                "methods": { "set_percent": ["service.audio.control"] }
            }
        });
        let compiled = parse_compiled_contract_with_provenance(
            "audio",
            "1.0",
            &contract,
            DeclarationProvenance::new("@mesh/audio", "contract.json"),
        )
        .unwrap();

        assert_eq!(compiled.interface, "mesh.audio");
        assert_eq!(
            compiled.schemas.state_fields[0].type_expr,
            TypeExpr::parse("float").unwrap()
        );
        assert_eq!(compiled.schemas.types["Reading"].fields[0].name, "value");
        assert_eq!(
            compiled.operation_policy.read.as_ref().unwrap().as_ref(),
            &["service.audio.read".to_string()][..]
        );
        assert!(
            compiled.behavioral.methods["set_percent"]
                .coalesce
                .enabled()
        );
        assert_eq!(compiled.provenance.module.as_deref(), Some("@mesh/audio"));
        assert_ne!(compiled.schema_fingerprint, 0);
        assert_ne!(compiled.policy_fingerprint, 0);
        assert_ne!(compiled.behavior_fingerprint, 0);
    }

    #[test]
    fn compiled_fingerprints_ignore_capability_order_but_track_schema_changes() {
        let first = parse_compiled_contract(
            "mesh.audio",
            "1.0",
            &serde_json::json!({ "state": { "percent": "float" }, "capabilities": { "read": ["b", "a"] } }),
        )
        .unwrap();
        let reordered = parse_compiled_contract(
            "mesh.audio",
            "1.0",
            &serde_json::json!({ "state": { "percent": "float" }, "capabilities": { "read": ["a", "b"] } }),
        )
        .unwrap();
        let changed = parse_compiled_contract(
            "mesh.audio",
            "1.0",
            &serde_json::json!({ "state": { "percent": "int" }, "capabilities": { "read": ["a", "b"] } }),
        )
        .unwrap();

        assert_eq!(first.policy_fingerprint, reordered.policy_fingerprint);
        assert_eq!(first.schema_fingerprint, reordered.schema_fingerprint);
        assert_ne!(first.schema_fingerprint, changed.schema_fingerprint);
    }

    #[test]
    fn compiled_contract_rejects_duplicate_and_overlapping_symbols() {
        let parsed = parse_interface_contract(
            "mesh.audio",
            "1.0",
            &serde_json::json!({
                "state": { "percent": "float" },
                "methods": { "percent": "()" }
            }),
        )
        .unwrap();
        let error = parsed
            .compile(DeclarationProvenance::unknown())
            .unwrap_err();
        assert!(matches!(error, ContractError::InvalidDeclaration { .. }));
    }

    #[test]
    fn compiled_contract_rejects_symbols_that_are_not_luau_identifiers() {
        for declaration in [
            serde_json::json!({ "state": { "end": "float" } }),
            serde_json::json!({ "state": { "is-muted": "boolean" } }),
            serde_json::json!({ "methods": { "function": "()" } }),
            serde_json::json!({ "methods": { "set": "(local: float)" } }),
            serde_json::json!({ "events": { "Volume.Changed": { "level": "float" } } }),
            serde_json::json!({ "events": { "Changed": { "1st": "float" } } }),
        ] {
            let outcome = parse_interface_contract("mesh.audio", "1.0", &declaration)
                .and_then(|parsed| parsed.compile(DeclarationProvenance::unknown()).map(|_| ()));
            assert!(
                matches!(outcome, Err(ContractError::InvalidDeclaration { .. })),
                "{declaration}"
            );
        }
        assert!(is_luau_identifier("_volume2"));
    }

    #[test]
    fn parses_exact_request_from_short_version() {
        let req = parse_version_req("1.0").unwrap();
        assert!(req.matches(&Version::parse("1.0.0").unwrap()));
        assert!(!req.matches(&Version::parse("1.1.0").unwrap()));
    }

    #[test]
    fn parses_contract_json_shape() {
        let contract = serde_json::json!({
            "methods": {
                "sensors": "() -> Sensor[]",
                "read": "(sensor_id: string) -> float"
            },
            "events": {
                "TemperatureChanged": { "sensor_id": "string", "celsius": "float" }
            },
            "types": { "Sensor": { "id": "string", "name": "string" } },
            "capabilities": { "required": ["service.thermal.read"] }
        });

        let contract = parse_interface_contract("alice.thermal", "1.0", &contract).unwrap();

        assert_eq!(contract.interface, "alice.thermal");
        assert_eq!(contract.version.to_string(), "1.0.0");
        assert_eq!(contract.methods.len(), 2);
        let method = |name: &str| contract.methods.iter().find(|m| m.name == name).unwrap();
        let sensors = method("sensors");
        assert_eq!(sensors.returns.as_deref(), Some("Sensor[]"));
        let read = method("read");
        assert_eq!(read.args[0].name, "sensor_id");
        assert_eq!(read.returns.as_deref(), Some("float"));
        assert_eq!(contract.events[0].name, "TemperatureChanged");
        assert_eq!(contract.events[0].payload.len(), 2);
        assert_eq!(
            contract.capabilities.required,
            vec!["service.thermal.read".to_string()]
        );
        assert!(contract.types.contains_key("Sensor"));
    }

    #[test]
    fn method_signatures_keep_argument_order_and_report_malformed_text() {
        let (args, returns) =
            parse_method_signature(" ( device_id : string,percent: float ) -> Result ").unwrap();
        let names: Vec<_> = args.iter().map(|arg| arg.name.as_str()).collect();
        assert_eq!(names, ["device_id", "percent"]);
        assert_eq!(args[1].arg_type, "float");
        assert_eq!(returns.as_deref(), Some("Result"));
        assert_eq!(parse_method_signature("()").unwrap(), (Vec::new(), None));
        for (signature, problem) in [
            ("id: int", "must start with '('"),
            ("(id: int", "is missing ')'"),
            ("(id) -> Result", "without ': type'"),
            ("(1id: int)", "invalid argument name '1id'"),
            ("(id: )", "no type for argument 'id'"),
            ("(id: int) Result", "is not '-> Type'"),
            ("(id: int) ->", "is not '-> Type'"),
        ] {
            let error = parse_method_signature(signature).unwrap_err();
            assert!(error.contains(problem), "{signature}: {error}");
        }
        let error = parse_interface_contract(
            "mesh.test",
            "1.0",
            &serde_json::json!({ "methods": { "go": ["id: int"] } }),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("methods.go must be a signature string"), "{error}");
        let error = parse_interface_contract(
            "mesh.test",
            "1.0",
            &serde_json::json!({ "types": { "Item": { "id": { "type": "int" } } } }),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("types.Item.id must be a type string"), "{error}");
    }

    #[test]
    fn parses_keyed_contract_json_shape() {
        let contract = serde_json::json!({
            "state": { "percent": "float" },
            "methods": {
                "set_percent": {
                    "signature": "(value: float)",
                    "stateBinding": { "field": "percent", "fromArg": "value" }
                }
            },
            "events": { "Changed": {} },
            "types": { "Device": {} }
        });
        let parsed = parse_interface_contract("mesh.audio", "1.0", &contract).unwrap();
        assert_eq!(parsed.state_fields[0].name, "percent");
        assert_eq!(parsed.methods[0].name, "set_percent");
        assert_eq!(parsed.events[0].name, "Changed");
        assert!(parsed.types.contains_key("Device"));
    }

    #[test]
    fn compiles_explicit_operation_capability_policy() {
        let contract = serde_json::json!({
            "state": { "temperature": "float" },
            "methods": { "calibrate": "() -> Result" },
            "events": { "Changed": {} },
            "capabilities": {
                "read": ["alice.thermal.observe"],
                "events": { "Changed": ["alice.thermal.subscribe"] },
                "methods": { "calibrate": ["alice.thermal.calibrate"] }
            }
        });
        let parsed = parse_interface_contract("alice.thermal", "1.0", &contract).unwrap();
        assert_eq!(
            parsed.capabilities.read_policy(),
            Some(vec!["alice.thermal.observe".to_string()])
        );
        assert_eq!(
            parsed.capabilities.event_policy("Changed"),
            Some(vec!["alice.thermal.subscribe".to_string()])
        );
        assert_eq!(
            parsed.capabilities.method_policy("calibrate"),
            Some(vec!["alice.thermal.calibrate".to_string()])
        );
    }

    #[test]
    fn compiles_features_and_negotiates_provider_support() {
        let contract = serde_json::json!({
            "state": { "percent": "float", "apps": "object[]?" },
            "methods": { "set_app_volume": "(app: string)" },
            "events": { "AppsChanged": {} },
            "features": {
                "per-app-volume": {
                    "description": "Per-application streams",
                    "members": ["apps", "set_app_volume", "AppsChanged"]
                }
            }
        });
        let compiled = parse_compiled_contract("mesh.audio", "1.0", &contract).unwrap();
        assert_eq!(
            compiled.member_features.get("set_app_volume").map(String::as_str),
            Some("per-app-volume")
        );
        assert!(!compiled.member_features.contains_key("percent"));
        assert!(!negotiate_features(&compiled, std::iter::empty::<&str>()).supports("per-app-volume"));
        let supported = negotiate_features(&compiled, ["per-app-volume", "unknown"]);
        assert!(supported.supports("per-app-volume"));
        assert_eq!(supported.enabled.as_ref(), &["per-app-volume".to_string()][..]);
    }

    #[test]
    fn rejects_malformed_features() {
        let reject = |features: serde_json::Value, state_type: &str| {
            let contract = serde_json::json!({
                "state": { "level": { "type": state_type } },
                "methods": { "boost": "()" },
                "features": features
            });
            parse_compiled_contract("mesh.audio", "1.0", &contract)
                .unwrap_err()
                .to_string()
        };
        assert!(reject(serde_json::json!({ "x": { "members": ["level"] } }), "float")
            .contains("must have an optional type"));
        assert!(reject(serde_json::json!({ "x": { "members": ["missing"] } }), "float?")
            .contains("undeclared member"));
        assert!(reject(
            serde_json::json!({ "a": { "members": ["boost"] }, "b": { "members": ["boost"] } }),
            "float?"
        )
        .contains("belongs to both"));
        assert!(reject(serde_json::json!({ "Per App": { "members": ["boost"] } }), "float?")
            .contains("lowercase words"));
    }

    #[test]
    fn rejects_members_named_after_proxy_members() {
        for (kind, name, contract) in [
            ("state field", "state", serde_json::json!({ "state": { "state": "string" } })),
            ("state field", "events", serde_json::json!({ "state": { "events": "object[]" } })),
            ("state field", "supports", serde_json::json!({ "state": { "supports": "boolean" } })),
            (
                "state field",
                "__mesh_snapshot",
                serde_json::json!({ "state": { "__mesh_snapshot": "object" } }),
            ),
            ("method", "state", serde_json::json!({ "methods": { "state": "()" } })),
            ("method", "events", serde_json::json!({ "methods": { "events": "()" } })),
            ("method", "supports", serde_json::json!({ "methods": { "supports": "()" } })),
            ("event", "state", serde_json::json!({ "events": { "state": {} } })),
            ("event", "events", serde_json::json!({ "events": { "events": {} } })),
            ("event", "supports", serde_json::json!({ "events": { "supports": {} } })),
        ] {
            let error = parse_compiled_contract("mesh.media", "1.0", &contract)
                .unwrap_err()
                .to_string();
            assert!(error.contains(&format!("{kind} '{name}'")), "{error}");
            assert!(
                error.contains("'state', 'events', 'supports' and names starting with '__mesh_'"),
                "{error}"
            );
        }

        let nearby = serde_json::json!({
            "state": { "playback_state": "string", "state_count": "int" },
            "methods": { "list_events": "()" },
            "events": { "StateChanged": {} }
        });
        assert!(parse_compiled_contract("mesh.media", "1.0", &nearby).is_ok());
    }

    #[test]
    fn rejects_operation_policy_for_unknown_declaration() {
        let contract = serde_json::json!({
            "capabilities": { "methods": { "calibrate": ["alice.thermal.calibrate"] } }
        });
        let err = parse_interface_contract("alice.thermal", "1.0", &contract).unwrap_err();
        assert!(err.to_string().contains("undeclared method 'calibrate'"));
    }

    #[test]
    fn parses_command_state_binding() {
        let contract = serde_json::json!({
            "state": {
                "available": {
                    "type": "boolean",
                    "description": "Whether the service is reachable"
                },
                "muted": "boolean"
            },
            "methods": {
                "set_muted": {
                    "signature": "(device_id: string, muted: boolean) -> Result",
                    "coalesce": true,
                    "stateBinding": { "field": "muted", "fromArg": "muted" }
                },
                "toggle_mute": {
                    "signature": "()",
                    "stateBinding": { "field": "muted", "toggle": true }
                }
            }
        });

        let contract = parse_interface_contract("mesh.audio", "1.0", &contract).unwrap();

        assert_eq!(contract.state_fields.len(), 2);
        assert_eq!(contract.state_fields[0].name, "available");
        assert_eq!(
            contract.state_fields[0].description.as_deref(),
            Some("Whether the service is reachable")
        );
        let set_muted = &contract.methods[0];
        assert!(set_muted.coalesce.enabled());
        let binding = set_muted.state_binding.as_ref().unwrap();
        assert_eq!(binding.field, "muted");
        assert_eq!(binding.from_arg.as_deref(), Some("muted"));
        assert!(!binding.toggle);
        let toggle = contract.methods[1].state_binding.as_ref().unwrap();
        assert_eq!(toggle.field, "muted");
        assert_eq!(toggle.from_arg, None);
        assert!(toggle.toggle);
    }

    #[test]
    fn rejects_legacy_optimistic_annotation() {
        let contract = serde_json::json!({
            "state": { "level": "float" },
            "methods": {
                "set": {
                    "signature": "(level: float)",
                    "optimistic": { "field": "level", "fromArg": "level" }
                }
            }
        });

        let err = parse_interface_contract("mesh.brightness", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::Parse { .. }));
        assert!(err.to_string().contains("unknown field `optimistic`"));
    }

    #[test]
    fn rejects_state_binding_type_mismatch() {
        let contract = serde_json::json!({
            "state": { "level": "float" },
            "methods": {
                "set": {
                    "signature": "(level: string)",
                    "stateBinding": { "field": "level", "fromArg": "level" }
                }
            }
        });

        let err = parse_interface_contract("mesh.brightness", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::InvalidType { .. }));
        assert!(err.to_string().contains("stateBinding type mismatch"));
    }

    #[test]
    fn rejects_toggle_binding_for_non_boolean_state() {
        let contract = serde_json::json!({
            "state": { "level": "float" },
            "methods": {
                "toggle": {
                    "signature": "()",
                    "stateBinding": { "field": "level", "toggle": true }
                }
            }
        });

        let err = parse_interface_contract("mesh.brightness", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::InvalidType { .. }));
        assert!(err.to_string().contains("must be boolean"));
    }

    #[test]
    fn rejects_undeclared_named_type() {
        let contract = serde_json::json!({ "methods": { "sensors": "() -> Sensor[]" } });
        let err = parse_interface_contract("alice.thermal", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::InvalidType { .. }));
        assert!(err.to_string().contains("Sensor"));
    }

    #[test]
    fn rejects_invalid_type_expression() {
        let contract = serde_json::json!({ "state": { "percent": "[float]" } });
        let err = parse_interface_contract("mesh.audio", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::InvalidType { .. }));
    }

    #[test]
    fn rejects_unknown_contract_keys() {
        let contract = serde_json::json!({ "state_fields": [] });
        let err = parse_interface_contract("mesh.audio", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::Parse { .. }));
    }

    #[test]
    fn type_expr_grammar_and_matching() {
        let expr = TypeExpr::parse("string").unwrap();
        assert!(expr.matches(&serde_json::json!("hi")));
        assert!(!expr.matches(&serde_json::json!(1)));
        assert!(!expr.matches(&serde_json::Value::Null));

        let expr = TypeExpr::parse("float?").unwrap();
        assert!(expr.matches(&serde_json::json!(1.5)));
        assert!(expr.matches(&serde_json::Value::Null));

        let expr = TypeExpr::parse("Sensor[]").unwrap();
        assert!(expr.array);
        assert!(expr.matches(&serde_json::json!([])));
        assert!(!expr.matches(&serde_json::json!({})));

        let expr = TypeExpr::parse("int").unwrap();
        assert!(expr.matches(&serde_json::json!(3)));
        assert!(!expr.matches(&serde_json::json!(3.5)));

        let expr = TypeExpr::parse("blob?").unwrap();
        assert_eq!(expr.base, BaseType::Blob);
        assert_eq!(expr.to_string(), "blob?");
        let handle = format!("mesh-blob:sha256-{}", "ab".repeat(32));
        assert!(expr.matches_with_types(&serde_json::json!(handle), &HashMap::new()));
        assert!(expr.matches_with_types(&serde_json::Value::Null, &HashMap::new()));
        assert!(!expr.matches_with_types(&serde_json::json!("/tmp/icon.png"), &HashMap::new()));
        assert!(!expr.matches(&serde_json::json!("mesh-blob:sha256-00")));

        assert!(TypeExpr::parse("lowercaseNamed").is_err());
        assert!(TypeExpr::parse("").is_err());
        assert!(TypeExpr::parse("[Sensor]").is_err());
    }

    #[test]
    fn recursively_validates_named_arrays_optional_fields_and_results() {
        let contract = serde_json::json!({
            "types": {
                "Reading": { "label": "string", "unit": "string?" },
                "Batch": { "readings": "Reading[]" }
            }
        });
        let parsed = parse_interface_contract("mesh.test", "1.0", &contract).unwrap();
        let batch = TypeExpr::parse("Batch").unwrap();
        let valid = serde_json::json!({
            "readings": [
                { "label": "temperature" },
                { "label": "humidity", "unit": null }
            ]
        });
        assert!(batch.matches_with_types(&valid, &parsed.types));
        assert!(!batch.matches_with_types(
            &serde_json::json!({ "readings": [{ "label": 7 }] }),
            &parsed.types
        ));
        assert!(!batch.matches_with_types(
            &serde_json::json!({ "readings": [{ "label": "temperature", "unit": 7 }] }),
            &parsed.types
        ));

        let result = TypeExpr::parse("Result").unwrap();
        assert!(result.matches_with_types(
            &serde_json::json!({ "ok": true, "value": { "count": 2 } }),
            &parsed.types
        ));
        assert!(!result.matches_with_types(&serde_json::json!({ "ok": "yes" }), &parsed.types));
    }

    #[test]
    fn rejects_required_recursive_named_type_cycles() {
        let contract = serde_json::json!({ "types": { "Node": { "next": "Node" } } });
        let err = parse_interface_contract("mesh.test", "1.0", &contract).unwrap_err();
        assert!(matches!(err, ContractError::InvalidType { .. }));
        assert!(err.to_string().contains("recursive cycle"));
    }

    #[test]
    fn finite_recursive_types_validate_values_and_keep_bounds() {
        let contract = serde_json::json!({
            "types": {
                "MenuItem": {
                    "label": "string",
                    "children": "MenuItem[]",
                    "next": "MenuItem?"
                }
            }
        });
        let parsed = parse_interface_contract("mesh.test", "1.0", &contract).unwrap();
        let item = TypeExpr::parse("MenuItem").unwrap();
        let leaf = serde_json::json!({ "label": "Leaf", "children": [] });
        assert!(item.matches_with_types(&leaf, &parsed.types));
        assert!(item.matches_with_types(
            &serde_json::json!({
                "label": "Root", "children": [leaf.clone()], "next": leaf.clone()
            }),
            &parsed.types
        ));
        assert!(!item.matches_with_types(
            &serde_json::json!({
                "label": "Root", "children": [{ "label": 7, "children": [] }]
            }),
            &parsed.types
        ));
        let mut deep = leaf;
        for _ in 0..70 {
            deep = serde_json::json!({ "label": "Parent", "children": [deep] });
        }
        assert!(!item.matches_with_types(&deep, &parsed.types));
    }

    fn ranged_contract() -> CompiledContract {
        parse_compiled_contract(
            "mesh.test",
            "1.0",
            &serde_json::json!({
                "state": {
                    "percent": { "type": "float", "minimum": 0, "maximum": 100 },
                    "level": { "type": "int", "minimum": 0, "maximum": 10 },
                    "muted": { "type": "boolean", "default": false },
                    "label": "string?",
                    "source_module": "string"
                }
            }),
        )
        .unwrap()
    }

    #[test]
    fn normalize_state_clamps_ranges_and_fills_defaults() {
        let contract = ranged_contract();
        let mut payload = serde_json::json!({ "percent": 140.5, "level": -3, "extra": 1 });
        assert!(contract.normalize_state(&mut payload).is_empty());
        assert_eq!(
            payload,
            serde_json::json!({ "percent": 100.0, "level": 0, "muted": false, "extra": 1 })
        );
    }

    #[test]
    fn a_contract_cannot_redeclare_the_builtin_result_type() {
        let declaration = serde_json::json!({
            "methods": { "apply": "() -> Result" },
            "types": { "Result": { "ok": "boolean", "code": "int" } }
        });
        let error = parse_interface_contract("mesh.test", "1.0", &declaration).unwrap_err();
        assert!(
            matches!(&error, ContractError::InvalidType { message, .. } if message.contains("'Result' is built in")),
            "{error}"
        );
    }

    #[test]
    fn a_written_state_value_is_clamped_like_a_published_one() {
        let contract = ranged_contract();
        let clamped = |field: &str, mut value: JsonValue| {
            contract.clamp_state_value(field, &mut value);
            value
        };
        assert_eq!(clamped("percent", serde_json::json!(250)), serde_json::json!(100.0));
        assert_eq!(clamped("percent", serde_json::json!(-0.5)), serde_json::json!(0.0));
        assert_eq!(clamped("percent", serde_json::json!(42.5)), serde_json::json!(42.5));
        assert_eq!(clamped("level", serde_json::json!(11)), serde_json::json!(10));
        assert_eq!(clamped("level", serde_json::json!("high")), serde_json::json!("high"));
        assert_eq!(clamped("muted", serde_json::json!(7)), serde_json::json!(7));
        assert_eq!(clamped("unknown", serde_json::json!(7)), serde_json::json!(7));
    }

    #[test]
    fn a_failed_call_may_answer_with_a_result_failure_whatever_it_returns() {
        let contract = parse_compiled_contract(
            "mesh.test",
            "1.0",
            &serde_json::json!({
                "methods": { "layout": "(id: string) -> Layout", "count": "() -> int" },
                "types": { "Layout": { "ok": "boolean", "entries": "string[]" } }
            }),
        )
        .unwrap();
        let raised = serde_json::json!({ "ok": false, "status": "failed", "error": "boom" });
        for method in ["layout", "count"] {
            assert_eq!(
                contract.method_failure_warnings(method, &raised),
                Vec::<String>::new()
            );
            assert_eq!(contract.method_result_warnings(method, &raised).len(), 1);
        }
        assert_eq!(
            contract.method_failure_warnings("layout", &serde_json::json!({ "ok": false, "entries": [] })),
            Vec::<String>::new()
        );
        assert_eq!(
            contract.method_failure_warnings("layout", &serde_json::json!({ "ok": true })),
            ["method 'layout' for mesh.test returned Layout, got object"]
        );
        assert_eq!(
            contract.method_failure_warnings("layout", &serde_json::json!({ "ok": false, "error": 7 })),
            ["method 'layout' for mesh.test returned Layout, got object"]
        );
        assert_eq!(
            contract.method_failure_warnings("gone", &raised),
            ["method 'gone' is not declared for mesh.test"]
        );
    }

    #[test]
    fn lists_required_state_fields_without_a_default() {
        let contract = ranged_contract();
        let mut names = contract
            .state_fields_without_default()
            .into_iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(names, ["level", "percent"]);
    }

    #[test]
    fn normalize_state_reports_what_it_cannot_repair() {
        let contract = ranged_contract();
        let mut payload = serde_json::json!({ "percent": "loud" });
        let warnings = contract.normalize_state(&mut payload);
        assert_eq!(
            warnings,
            [
                "missing required state field 'level' for mesh.test",
                "state field 'percent' for mesh.test expected float, got string",
            ]
        );
        assert_eq!(
            contract.normalize_state(&mut serde_json::json!([])),
            ["state for mesh.test must be a JSON object, got array"]
        );
    }

    #[test]
    fn integer_state_bounds_preserve_precision_and_normalize_once() {
        let contract = parse_compiled_contract(
            "mesh.test",
            "1.0",
            &serde_json::json!({ "state": {
                "big": { "type": "int", "minimum": u64::MAX },
                "small": { "type": "int", "maximum": i64::MIN },
                "rounded": { "type": "int", "minimum": -2.4, "maximum": -1.6 }
            }}),
        )
        .unwrap();
        let mut state =
            serde_json::json!({ "big": u64::MAX - 1, "small": i64::MIN + 1, "rounded": 0 });
        for _ in 0..2 {
            assert!(contract.normalize_state(&mut state).is_empty());
            assert_eq!(
                state,
                serde_json::json!({ "big": u64::MAX, "small": i64::MIN, "rounded": -2 })
            );
        }
    }

    #[test]
    fn rejects_invalid_state_constraints() {
        for (field, message) in [
            (
                serde_json::json!({ "type": "int", "minimum": 0.2, "maximum": 0.8 }),
                "contains no JSON integer",
            ),
            (
                serde_json::json!({ "type": "int", "minimum": u64::MAX, "default": u64::MAX - 1 }),
                "outside its declared range",
            ),
            (
                serde_json::json!({ "type": "boolean", "minimum": 0 }),
                "is not int or float",
            ),
            (
                serde_json::json!({ "type": "int", "minimum": 5, "maximum": 1 }),
                "is greater than maximum",
            ),
            (
                serde_json::json!({ "type": "int", "default": "x" }),
                "does not match its type",
            ),
            (
                serde_json::json!({ "type": "float", "maximum": 1, "default": 2 }),
                "outside its declared range",
            ),
        ] {
            let contract = serde_json::json!({ "state": { "n": field } });
            let err = parse_interface_contract("mesh.test", "1.0", &contract).unwrap_err();
            assert!(err.to_string().contains(message), "{err}");
        }
    }

    #[test]
    fn state_constraints_change_the_schema_fingerprint() {
        let unbounded = parse_compiled_contract(
            "mesh.test",
            "1.0",
            &serde_json::json!({ "state": { "percent": "float" } }),
        )
        .unwrap();
        assert_ne!(
            unbounded.schema_fingerprint,
            ranged_contract().schema_fingerprint
        );
    }

    #[test]
    fn event_and_method_warnings_name_each_violation() {
        let contract = parse_compiled_contract(
            "mesh.audio",
            "1.0",
            &serde_json::json!({
                "methods": { "set_volume": "(percent: float) -> Result" },
                "events": {
                    "VolumeChanged": { "device_id": "string", "level": "float" },
                    "Reset": {}
                }
            }),
        )
        .unwrap();
        assert_eq!(
            contract.event_warnings(
                "VolumeChanged",
                &serde_json::json!({ "device_id": 7, "other": true })
            ),
            [
                "event 'VolumeChanged' for mesh.audio payload field 'device_id' expected string, got number",
                "event 'VolumeChanged' for mesh.audio missing required payload field 'level'",
            ]
        );
        assert_eq!(
            contract.event_warnings("VolumeChanged", &serde_json::json!(42)),
            ["event 'VolumeChanged' for mesh.audio must be a JSON object, got number"]
        );
        assert_eq!(
            contract.event_warnings("Reset", &serde_json::json!({ "x": 1 })),
            ["event 'Reset' for mesh.audio expected an empty object payload"]
        );
        assert_eq!(
            contract.event_warnings("Gone", &serde_json::json!({})),
            ["event 'Gone' is not declared for mesh.audio"]
        );
        assert_eq!(
            contract.method_input_warnings("set_volume", &serde_json::json!({ "percent": "x" })),
            ["method 'set_volume' for mesh.audio argument 'percent' expected float, got string"]
        );
        assert!(
            contract
                .method_result_warnings("set_volume", &serde_json::json!({ "ok": true }))
                .is_empty()
        );
        assert_eq!(
            contract.method_result_warnings("set_volume", &serde_json::json!(1)),
            ["method 'set_volume' for mesh.audio returned Result, got number"]
        );
    }

    // cargo test -p mesh-core-service --release -- compiled_type_validation_profile --ignored --nocapture
    #[test]
    #[ignore = "release-only compiled contract validation benchmark"]
    fn compiled_type_validation_profile() {
        assert!(!cfg!(debug_assertions), "run with --release");
        let contract = serde_json::json!({
            "types": {
                "Device": {
                    "id": "int", "name": "string", "description": "string?",
                    "kind": "string", "volume": "float", "muted": "boolean",
                    "active": "boolean", "port": "string?", "channels": "int",
                    "tags": "string[]"
                }
            }
        });
        let parsed = parse_interface_contract("mesh.test", "1.0", &contract).unwrap();
        let compiled = parsed
            .clone()
            .compile(DeclarationProvenance::default())
            .unwrap();
        let rows: Vec<_> = (0..128)
            .map(|index| {
                serde_json::json!({
                    "id": index, "name": format!("device-{index}"), "kind": "sink",
                    "volume": 0.5, "muted": false, "active": index == 3,
                    "port": null, "channels": 2, "tags": ["input", "output"],
                })
            })
            .collect();
        let value = JsonValue::Array(rows);
        let expr = TypeExpr::parse("Device[]").unwrap();
        assert!(expr.matches_with_types(&value, &parsed.types));
        assert!(expr.matches_compiled(&value, &compiled.schemas.types));
        let time = |run: &dyn Fn() -> bool| {
            let started = std::time::Instant::now();
            for _ in 0..2000 {
                assert!(std::hint::black_box(run()));
            }
            started.elapsed()
        };
        for run in 0..3 {
            let declared = time(&|| expr.matches_with_types(&value, &parsed.types));
            let precompiled = time(&|| expr.matches_compiled(&value, &compiled.schemas.types));
            let ratio = declared.as_secs_f64() / precompiled.as_secs_f64();
            eprintln!(
                "contract validation: rows=128 fields=10 iterations=2000 run={run} declared={declared:?} compiled={precompiled:?} ratio={ratio:.2}"
            );
            assert!(ratio > 1.25, "compiled_type_validation_speedup must exceed 1.25x");
        }
    }
}
