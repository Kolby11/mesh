use std::collections::HashMap;

fn builtin_state_contract(
    interface: &str,
    fields: &[(&str, &str)],
) -> mesh_core_service::InterfaceContract {
    builtin_contract(interface, fields, &[])
}

/// A core-provided contract: state fields the shell emits, plus the methods it
/// answers itself.
///
/// The shell is the provider for these interfaces, so the methods here are the
/// public, capability-gated way for any module to change composition and
/// configuration. Declaring them as a contract rather than a reserved channel
/// is what makes the settings frontend replaceable: the caller needs
/// `service.<name>.control`, not a particular module id.
/// Register a contract the shell itself owns.
///
/// `register_contract` discards compilation failures, which is survivable for a
/// module-supplied contract but not for one compiled into the shell: a single
/// bad field type silently removes the whole interface from the catalog, and
/// every method on it then rejects as an unknown channel. A malformed built-in
/// contract is a bug in this file, so say so loudly.
fn register_builtin_contract(
    catalog: &mut mesh_core_service::InterfaceCatalog,
    contract: mesh_core_service::InterfaceContract,
) {
    let interface = contract.interface.clone();
    if let Err(error) = catalog.try_register_contract(contract) {
        tracing::error!(
            "built-in interface '{interface}' was rejected and is unavailable: {error}"
        );
        debug_assert!(
            false,
            "built-in contract '{interface}' must compile: {error}"
        );
    }
}

fn builtin_contract(
    interface: &str,
    fields: &[(&str, &str)],
    methods: &[(&str, &[(&str, &str)])],
) -> mesh_core_service::InterfaceContract {
    mesh_core_service::InterfaceContract {
        interface: interface.to_string(),
        version: mesh_core_service::parse_contract_version("1.0")
            .expect("built-in interface version must be valid"),
        state_fields: fields
            .iter()
            .map(|(name, field_type)| mesh_core_service::ContractStateField {
                name: (*name).to_string(),
                field_type: (*field_type).to_string(),
                description: None,
                ..Default::default()
            })
            .collect(),
        methods: methods
            .iter()
            .map(|(name, args)| mesh_core_service::InterfaceMethod {
                name: (*name).to_string(),
                args: args
                    .iter()
                    .map(|(arg, arg_type)| mesh_core_service::InterfaceArgument {
                        name: (*arg).to_string(),
                        arg_type: (*arg_type).to_string(),
                    })
                    .collect(),
                returns: Some("Result".to_string()),
                // These land in the shell synchronously; there is no backend
                // queue to coalesce against and no optimistic state to bind.
                coalesce: false.into(),
                state_binding: None,
            })
            .collect(),
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: mesh_core_service::ContractCapabilities::default(),
    }
}

/// Core-owned service contracts shared by the shell and component hosts.
pub fn builtin_interface_catalog() -> mesh_core_service::InterfaceCatalog {
    let mut builtin_interface_catalog = mesh_core_service::InterfaceCatalog::default();
    let mut theme_contract = builtin_contract(
        "mesh.theme",
        &[
            ("current", "string?"),
            ("theme_id", "string?"),
            ("mode", "string?"),
            ("mode_policy", "object?"),
            ("modes", "object[]?"),
            ("color_scheme", "string?"),
            ("contrast", "string?"),
            ("details", "object"),
            ("tokens", "object?"),
            ("provenance", "object?"),
            ("revision", "string?"),
            ("durable_revision", "string?"),
            ("fingerprint", "int?"),
            ("is_dark", "boolean?"),
            ("themes", "object[]?"),
            ("available", "string[]?"),
            ("scope", "string?"),
            ("can_pin", "boolean?"),
            ("binding", "string?"),
            ("system_resources", "object?"),
            ("backdrop_image", "string?"),
            ("backdrop_ready", "boolean?"),
            ("compositor_glass", "boolean?"),
        ],
        &[
            ("set_theme", &[("theme_id", "string"), ("scope", "string?")]),
            ("set_mode", &[("mode", "string")]),
            ("set_icon_theme", &[("theme_id", "string")]),
            ("set_sound_theme", &[("theme_id", "string")]),
            ("set_font_family", &[("family", "string")]),
            ("set_font_size", &[("size", "int")]),
            ("set_shell_scale", &[("scale", "int")]),
            ("set_tokens", &[("tokens", "object"), ("layer", "string?")]),
            ("set_backdrop_image", &[("path", "string")]),
            (
                "list_font_families",
                &[("offset", "int?"), ("limit", "int?")],
            ),
            (
                "read_details",
                &[
                    ("revision", "string"),
                    ("offset", "int?"),
                    ("limit", "int?"),
                ],
            ),
        ],
    );
    theme_contract
        .capabilities
        .methods
        .insert("list_font_families".into(), vec!["theme.read".into()]);
    theme_contract
        .capabilities
        .methods
        .insert("read_details".into(), vec!["theme.read".into()]);
    theme_contract.version = mesh_core_service::parse_contract_version("1.1")
        .expect("built-in interface version must be valid");
    theme_contract.events = vec![
        mesh_core_service::InterfaceEvent {
            name: "ThemeChanged".into(),
            payload: [
                ("theme_id", "string?"),
                ("mode", "string?"),
                ("mode_policy", "object?"),
                ("modes", "object[]?"),
                ("color_scheme", "string?"),
                ("contrast", "string?"),
                ("revision", "string?"),
                ("durable_revision", "string?"),
                ("tokens", "object?"),
                ("provenance", "object?"),
                ("changed_tokens", "object[]?"),
                ("changed_token_count", "int?"),
                ("details", "object?"),
                ("details_required", "boolean?"),
            ]
            .into_iter()
            .map(|(name, arg_type)| mesh_core_service::InterfaceArgument {
                name: name.into(),
                arg_type: arg_type.into(),
            })
            .collect(),
        },
        mesh_core_service::InterfaceEvent {
            name: "TokenChanged".into(),
            payload: [
                ("theme_id", "string?"),
                ("mode", "string?"),
                ("name", "string?"),
                ("details", "object?"),
                ("details_required", "boolean?"),
                ("value", "any?"),
                ("provenance", "any?"),
                ("revision", "string?"),
                ("durable_revision", "string?"),
            ]
            .into_iter()
            .map(|(name, arg_type)| mesh_core_service::InterfaceArgument {
                name: name.into(),
                arg_type: arg_type.into(),
            })
            .collect(),
        },
    ];
    register_builtin_contract(&mut builtin_interface_catalog, theme_contract);
    // Locale writes stay on the `mesh.locale.set` host API, which already
    // enforces `locale.write`. A second, service-shaped way in would mean
    // two capability names for one operation.
    register_builtin_contract(
        &mut builtin_interface_catalog,
        builtin_state_contract(
            "mesh.locale",
            &[
                ("current", "string"),
                ("locale", "string"),
                ("chain", "string[]"),
                ("direction", "string"),
                ("hour_cycle", "string"),
                ("first_day", "string"),
                ("policy", "string"),
                ("revision", "string"),
                ("durable_revision", "string"),
            ],
        ),
    );
    register_builtin_contract(
        &mut builtin_interface_catalog,
        builtin_contract(
            mesh_core_debug::DEBUG_INTERFACE,
            &[],
            &[
                ("toggle_overlay", &[]),
                ("toggle_layout_bounds", &[]),
                ("toggle_element_picker", &[]),
                ("open_source", &[("path", "string"), ("line", "int?")]),
                ("toggle_profiling", &[]),
                ("run_benchmark", &[("scenario_id", "string")]),
            ],
        ),
    );
    let mut keybinds_contract = builtin_contract(
        "mesh.keybinds",
        &[("entries", "any"), ("revision", "string")],
        &[
            (
                "remap",
                &[
                    ("surface", "string"),
                    ("action", "string"),
                    ("key", "string"),
                ],
            ),
            ("set_option", &[("name", "string"), ("value", "string")]),
            ("clear", &[("surface", "string"), ("action", "string")]),
            ("reassign", &[]),
        ],
    );
    keybinds_contract.version = mesh_core_service::parse_contract_version("1.1")
        .expect("built-in interface version must be valid");
    register_builtin_contract(&mut builtin_interface_catalog, keybinds_contract);
    register_builtin_contract(
        &mut builtin_interface_catalog,
        builtin_contract(
            "mesh.settings",
            &[
                ("revision", "string"),
                ("durable_revision", "string"),
                ("namespaces", "object"),
                ("layout", "object"),
                ("outputs", "object"),
                ("auth_agent", "object"),
            ],
            &[
                (
                    "set_provider_setting",
                    &[
                        ("module_id", "string"),
                        ("field", "string"),
                        ("value", "any"),
                    ],
                ),
                (
                    "set_prop",
                    &[
                        ("module_id", "string"),
                        ("instance_id", "string?"),
                        ("prop", "string"),
                        ("value", "any"),
                    ],
                ),
                (
                    "unset_prop",
                    &[
                        ("module_id", "string"),
                        ("instance_id", "string?"),
                        ("prop", "string"),
                    ],
                ),
                (
                    "set_layout_preference",
                    &[("key", "string"), ("value", "string?"), ("scope", "string")],
                ),
                (
                    "set_output_preference",
                    &[("key", "string"), ("value", "string?"), ("scope", "string?")],
                ),
                (
                    "set_reduced_motion",
                    &[("enabled", "boolean?"), ("scope", "string?")],
                ),
                ("set_auth_agent_enabled", &[("enabled", "boolean")]),
            ],
        ),
    );
    // Issues are recorded and resolved by core. `dismiss` hides one active
    // issue from consumers until it resolves; `reveal` publishes a request for
    // diagnostics UIs to show one issue's details. `modules` and `interfaces`
    // hold the health records that are not `healthy` (02 §5); the two events
    // carry every change of one, including the return to `healthy`.
    let mut diagnostics_contract = builtin_contract(
            mesh_core_diagnostics::DIAGNOSTICS_INTERFACE,
            &[
                ("issues", "object[]"),
                ("modules", "object[]"),
                ("interfaces", "object[]"),
                ("unhealthy_count", "int"),
                ("error_count", "int"),
                ("warning_count", "int"),
                ("total", "int"),
                ("revision", "string"),
                ("reveal_request", "object?"),
            ],
            &[
                ("dismiss", &[("id", "string")]),
                ("reveal", &[("id", "string")]),
            ],
        );
    diagnostics_contract.version = mesh_core_service::parse_contract_version("1.1")
        .expect("built-in interface version must be valid");
    let health_fields = [
        ("state", "string"),
        ("reason", "string?"),
        ("fix_suggestion", "string?"),
        ("missing", "object[]"),
        ("degraded_features", "string[]"),
        ("since", "int"),
        ("recoverable", "boolean"),
    ];
    diagnostics_contract.events = [
        ("ModuleHealth", &[("module_id", "string"), ("module_name", "string")][..]),
        ("InterfaceHealth", &[("interface", "string"), ("provider_id", "string")][..]),
    ]
    .into_iter()
    .map(|(name, identity)| mesh_core_service::InterfaceEvent {
        name: name.to_string(),
        payload: identity
            .iter()
            .chain(&health_fields)
            .map(|(field, field_type)| mesh_core_service::InterfaceArgument {
                name: (*field).to_string(),
                arg_type: (*field_type).to_string(),
            })
            .collect(),
    })
    .collect();
    register_builtin_contract(&mut builtin_interface_catalog, diagnostics_contract);
    let mut packages_contract = builtin_contract(
        PACKAGES_INTERFACE,
        &[
            ("modules", "object[]"),
            ("providers", "object"),
            ("profiles", "string[]"),
            ("profile_details", "object"),
            ("active_profile", "string"),
            ("runtime", "object"),
            ("operations", "object[]"),
        ],
        &[
            ("search", &[("query", "string"), ("offset", "int?"), ("limit", "int?")]),
            ("info", &[("module_id", "string")]),
            ("plan_install", &[("source", "string")]),
            (
                "set_module_enabled",
                &[("module_id", "string"), ("enabled", "boolean")],
            ),
            (
                "set_provider",
                &[("interface", "string"), ("provider_id", "string")],
            ),
            ("switch_profile", &[("profile_id", "string")]),
            (
                "install",
                &[
                    ("source", "string"),
                    ("profile_id", "string?"),
                    ("available_only", "boolean?"),
                    ("allow_elevated", "boolean?"),
                    ("allow_high", "boolean?"),
                    ("review_id", "string?"),
                ],
            ),
            (
                "uninstall",
                &[("module_id", "string"), ("force", "boolean?")],
            ),
            ("restart_shell", &[]),
        ],
    );
    packages_contract.version =
        mesh_core_service::parse_contract_version(PACKAGES_INTERFACE_VERSION)
            .expect("built-in interface version must be valid");
    register_builtin_contract(&mut builtin_interface_catalog, packages_contract);
    let mut composition = builtin_contract(
            "mesh.composition",
            &[
                ("mode", "string"),
                ("recovery_reason", "string?"),
                ("profile_id", "string"),
                ("generation", "string"),
                ("roots", "object[]"),
                ("slots", "object[]"),
                ("palette", "object[]"),
                ("previewing", "boolean"),
                ("can_undo", "boolean"),
                ("can_redo", "boolean"),
            ],
            &[
                (
                    "apply_node_slot",
                    &[
                        ("profile_id", "string"),
                        ("root_instance", "string"),
                        ("slot", "string"),
                        ("nodes", "object[]"),
                        ("expected_generation", "string"),
                    ],
                ),
                (
                    "edit",
                    &[
                        ("profile_id", "string"),
                        ("action", "string"),
                        ("expected_generation", "string"),
                        ("edits", "object[]?"),
                    ],
                ),
                (
                    "apply_roots",
                    &[
                        ("profile_id", "string"),
                        ("roots", "object[]"),
                        ("expected_generation", "string"),
                    ],
                ),
                (
                    "apply_node_slots",
                    &[
                        ("profile_id", "string"),
                        ("slots", "object[]"),
                        ("expected_generation", "string"),
                    ],
                ),
                (
                    "reset_node_slot",
                    &[
                        ("profile_id", "string"),
                        ("root_instance", "string"),
                        ("slot", "string"),
                        ("expected_generation", "string"),
                    ],
                ),
            ],
        );
    composition.capabilities.methods.insert("edit".into(), vec![
        "service.composition.control".into(),
        "service.settings.control".into(),
        "service.theme.control".into(),
    ]);
    register_builtin_contract(&mut builtin_interface_catalog, composition);
    let mut session_lock_contract = builtin_contract(
        SESSION_LOCK_INTERFACE,
        &[
            ("available", "boolean"),
            ("unavailable_reason", "string?"),
            ("phase", "string"),
            ("failures", "int"),
            ("retry_after_ms", "int"),
            ("last_error", "string?"),
            ("caps_lock", "boolean"),
            ("keyboard_layout", "string"),
            ("fallback", "boolean"),
            ("user", "object"),
        ],
        &[("lock", &[]), ("authenticate", &[])],
    );
    session_lock_contract.capabilities.methods.insert(
        "authenticate".into(),
        vec![SESSION_LOCK_AUTHENTICATE_CAPABILITY.into()],
    );
    register_builtin_contract(&mut builtin_interface_catalog, session_lock_contract);

    let mut automation_contract = builtin_contract(
        AUTOMATION_INTERFACE,
        &[
            ("available", "boolean"),
            ("clients", "object[]"),
            ("requests", "object[]"),
            ("prompt", "boolean"),
            ("revision", "string"),
        ],
        &[
            ("approve", &[("id", "string"), ("scope", "string")]),
            ("deny", &[("id", "string")]),
            ("revoke", &[("client", "string")]),
            ("make_read_only", &[("client", "string")]),
        ],
    );
    for method in ["approve", "deny"] {
        automation_contract
            .capabilities
            .methods
            .insert(method.into(), vec![AUTOMATION_CONSENT_CAPABILITY.into()]);
    }
    register_builtin_contract(&mut builtin_interface_catalog, automation_contract);

    let mut capture = builtin_contract(
        "mesh.capture",
        &[
            ("phase", "string"),
            ("active", "boolean"),
            ("owner", "string?"),
            ("frame", "frame?"),
            ("error", "string?"),
        ],
        &[("start", &[]), ("stop", &[])],
    );
    for (method, grant) in [
        ("start", "service.capture.control"),
        ("stop", "service.capture.stop"),
    ] {
        capture
            .capabilities
            .methods
            .insert(method.into(), vec![grant.into()]);
    }
    register_builtin_contract(&mut builtin_interface_catalog, capture);

    let mut auth_agent_contract = builtin_contract(
        AUTH_AGENT_INTERFACE,
        &[
            ("available", "boolean"),
            ("status", "string"),
            ("reason", "string?"),
            ("active", "boolean"),
            ("request", "object"),
            ("phase", "string"),
            ("ready", "boolean"),
            ("prompt", "string"),
            ("echo", "boolean"),
            ("info", "string"),
            ("error", "string?"),
            ("error_message", "string"),
            ("failures", "int"),
            ("attempts_left", "int"),
            ("retry_after_ms", "int"),
            ("queued", "int"),
            ("caps_lock", "boolean"),
            ("keyboard_layout", "string"),
        ],
        &[
            ("submit", &[]),
            ("respond", &[("text", "string")]),
            ("choose_identity", &[("uid", "int")]),
            ("cancel", &[]),
        ],
    );
    for method in ["submit", "respond", "choose_identity", "cancel"] {
        auth_agent_contract
            .capabilities
            .methods
            .insert(method.into(), vec![AUTH_AGENT_RESPOND_CAPABILITY.into()]);
    }
    register_builtin_contract(&mut builtin_interface_catalog, auth_agent_contract);
    builtin_interface_catalog
}

/// The core package and module-graph service. See
/// `docs/spec/01-module-system.md` §5.4.
pub const PACKAGES_INTERFACE: &str = "mesh.packages";
/// 1.1 added each module's dependencies, contributions, prop schema,
/// diagnostics and health to `modules`. 1.3 added `runtime` and
/// `restart_shell`. 1.4 adds placed roots to each resolved profile summary.
/// 1.5 adds registry queries, staged install reviews and operation progress.
pub const PACKAGES_INTERFACE_VERSION: &str = "1.5";

/// Who may use the automation socket, and who is asking. See
/// `docs/spec/11-automation-ipc.md` §2.
pub const AUTOMATION_INTERFACE: &str = "mesh.automation";
/// Required to decide an automation request. Every surface of a module that
/// holds it is out of automation's reach.
pub const AUTOMATION_CONSENT_CAPABILITY: &str = "service.automation.consent";

/// The core session-lock service: lock state, authentication and backoff.
/// See `docs/spec/01-module-system.md` §5.4.
pub const SESSION_LOCK_INTERFACE: &str = "mesh.session-lock";
/// Required to submit the typed password; `lock` needs `service.session-lock.control`.
pub const SESSION_LOCK_AUTHENTICATE_CAPABILITY: &str = "service.session-lock.authenticate";

/// The core authentication agent: what a program asks polkit for, and the
/// dialog's answers. See `docs/spec/01-module-system.md` §5.4.
pub const AUTH_AGENT_INTERFACE: &str = "mesh.auth-agent";
/// Required to draw the dialog and to call any `mesh.auth-agent` method.
pub const AUTH_AGENT_RESPOND_CAPABILITY: &str = "service.auth-agent.respond";
