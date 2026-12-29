use super::common::{graph_from_json, isolated_settings_file};
use super::*;

/// `drain_requests` must always terminate, even given a batch larger than any
/// single legitimate frame could produce (whether from one huge initial
/// queue or a component/backend that keeps re-emitting the same request). A
/// no-op request (`PositionSurface` for a surface id with no live component)
/// is enough to exercise the ceiling without depending on component/service
/// wiring.
#[test]
fn drain_requests_terminates_and_diagnoses_a_batch_over_the_drain_budget() {
    let mut shell = Shell::new();
    let mut requests: VecDeque<CoreRequest> = (0..10_000)
        .map(|_| CoreRequest::PositionSurface {
            surface_id: "@mesh/does-not-exist".to_string(),
            margin_top: 0,
            margin_left: 0,
        })
        .collect();

    shell
        .drain_requests(&mut requests)
        .expect("an over-budget batch must be dropped, not returned as an error");

    assert!(
        requests.is_empty(),
        "the dropped remainder must not be left for a later drain pass"
    );
    assert!(
        shell
            .diagnostics
            .snapshot()
            .iter()
            .flat_map(|module| module.instances.iter())
            .flat_map(|instance| instance.issues.iter())
            .any(|issue| issue.issue_code.contains("request_drain_budget_exceeded")),
        "exceeding the drain budget must record a diagnosable lifecycle error"
    );
}

/// A batch at or under the budget still drains completely and records no
/// budget diagnostic.
#[test]
fn drain_requests_processes_a_normal_batch_without_dropping_anything() {
    let mut shell = Shell::new();
    let mut requests: VecDeque<CoreRequest> = (0..8)
        .map(|_| CoreRequest::PositionSurface {
            surface_id: "@mesh/does-not-exist".to_string(),
            margin_top: 0,
            margin_left: 0,
        })
        .collect();

    shell.drain_requests(&mut requests).unwrap();

    assert!(requests.is_empty());
    assert!(
        !shell
            .diagnostics
            .snapshot()
            .iter()
            .flat_map(|module| module.instances.iter())
            .flat_map(|instance| instance.issues.iter())
            .any(|issue| issue.issue_code.contains("request_drain_budget_exceeded"))
    );
}

#[test]
fn provider_setting_is_validated_persisted_and_published_in_its_namespace() {
    check_provider_setting(true);
}

#[test]
fn provider_setting_uses_disabled_providers_own_schema() {
    check_provider_setting(false);
}

fn check_provider_setting(enabled: bool) {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    let provider = "@mesh/open-meteo-weather";
    shell.installed_module_graph = Some(graph_from_json(
        &r#"{"modulesDir":"modules","modules":{
            "@mesh/open-meteo-weather":{"kind":"backend","path":"weather","enabled":ENABLED},
            "@mesh/weather-interface":{"kind":"interface","path":"interface","enabled":true}
        }}"#.replace("ENABLED", &enabled.to_string()),
        vec![
            include_str!("../../../../../../modules/backend/open-meteo-weather/module.json"),
            include_str!("../../../../../../modules/interfaces/weather/module.json"),
        ],
    ));
    shell
        .apply_provider_setting(provider, "location", "Oslo".into())
        .unwrap();
    let mut requests = VecDeque::from([CoreRequest::ServiceCall {
        interface: "mesh.settings".into(),
        command: "set_provider_setting".into(),
        payload: serde_json::json!({"module_id":provider,"field":"unit","value":"F"}),
        call_id: 17,
        source_instance_id: "@mesh/settings#default".into(),
        source_module_id: "@mesh/settings".into(),
        source_capabilities: mesh_core_capability::CapabilitySet::from_ids([
            "service.settings.control",
        ]),
    }]);
    shell.drain_requests(&mut requests).unwrap();
    let expected = serde_json::json!({"unit":"F","location":"Oslo"});
    assert_eq!(
        shell.latest_service_state["mesh.settings"].state["namespaces"][provider],
        expected
    );
    for (field, invalid) in [("unit", "kelvin"), ("__shell", "injected")] {
        assert!(
            shell
                .apply_provider_setting(provider, field, invalid.into())
                .is_err()
        );
    }
    let stored =
        mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_eq!(stored.namespace(provider), expected);
}

#[test]
fn output_preference_writes_and_clears_the_shared_primary_output() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    let primary = |dir: &std::path::Path| {
        mesh_core_config::SettingsStore::load_from(&dir.join("settings.json"))
            .unwrap()
            .namespace(mesh_core_config::SHELL_NAMESPACE)
            .get("outputs")
            .and_then(|outputs| outputs.get("primary"))
            .cloned()
    };
    shell.apply_output_preference("primary", Some("DP-2"), None).unwrap();
    assert_eq!(primary(dir.path()), Some(serde_json::json!("DP-2")));
    shell.apply_output_preference("primary", Some("eDP-2"), None).unwrap();
    assert_eq!(primary(dir.path()), Some(serde_json::json!("eDP-2")));
    shell.apply_output_preference("primary", None, None).unwrap();
    assert_eq!(primary(dir.path()), None);
    assert!(shell.apply_output_preference("scale", Some("2"), None).is_err());
}

#[test]
fn object_provider_setting_replaces_the_stored_object() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    let provider = "@mesh/hyprland-config";
    shell.installed_module_graph = Some(graph_from_json(
        r#"{"modulesDir":"modules","modules":{
            "@mesh/hyprland-config":{"kind":"backend","path":"config","enabled":true},
            "@mesh/compositor-interface":{"kind":"interface","path":"interface","enabled":true}
        }}"#,
        vec![
            include_str!("../../../../../../modules/backend/hyprland-config/module.json"),
            include_str!("../../../../../../modules/interfaces/compositor/module.json"),
        ],
    ));
    let theme = "@mesh/liquid-glass:liquid-glass";
    shell
        .apply_provider_setting(
            provider,
            "themes",
            serde_json::json!({ (theme): { "glass": true, "rounding": 22 }, "@mesh/material:material": { "glass": false } }),
        )
        .unwrap();
    shell
        .apply_provider_setting(provider, "themes", serde_json::json!({ (theme): { "glass": true } }))
        .unwrap();
    let stored =
        mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_eq!(
        stored.namespace(provider),
        serde_json::json!({ "themes": { (theme): { "glass": true } } }),
        "keys the new object lacks are removed, not merged back"
    );
    assert!(
        shell
            .apply_provider_setting(provider, "themes", serde_json::json!({ (theme): 3 }))
            .is_err(),
        "the object is validated against the field's schema"
    );
}

fn set_prop_call(call_id: u64, value: i64) -> CoreRequest {
    CoreRequest::ServiceCall {
        interface: "mesh.settings".to_string(),
        command: "set_prop".to_string(),
        payload: serde_json::json!({ "module_id": "@test/none", "prop": "size", "value": value }),
        call_id,
        source_instance_id: "@test/caller".to_string(),
        source_module_id: "@test/caller".to_string(),
        source_capabilities: mesh_core_capability::CapabilitySet::from_ids([
            "service.settings.control",
        ]),
    }
}

/// A core service call runs as a follow-up effect. When that effect fails,
/// the failure is answered to the call and recorded against its source; it
/// must not leave the effect loop with an error that stops the shell.
#[test]
fn a_failing_core_service_effect_answers_its_call_without_stopping_the_shell() {
    let mut shell = Shell::new();
    let mut requests = VecDeque::from([set_prop_call(7, 1)]);

    shell
        .drain_requests(&mut requests)
        .expect("a failed effect is contained, not returned");

    assert!(!shell.pending_service_call_routes.contains_key(&7));
    assert!(shell.diagnostics.snapshot().iter().any(|entry| {
        entry.module_id == "@test/caller"
            && entry.health.to_string().contains("shell_effect_failed")
    }));
}

/// A durable write that arrives while another is pending waits for it
/// instead of failing, and only the latest write to one setting survives.
#[test]
fn durable_writes_wait_for_the_pending_write_and_the_latest_wins() {
    let mut shell = Shell::new();
    shell.pending_profile_write = Some(crate::shell::runtime::PendingProfileWrite {
        worker: std::thread::spawn(|| {}),
        call_ids: Vec::new(),
        restore_pointer: None,
    });
    let mut requests = VecDeque::from([set_prop_call(1, 1), set_prop_call(2, 2)]);

    shell.drain_requests(&mut requests).unwrap();

    assert_eq!(shell.parked_durable_writes.len(), 1);
    assert!(
        !shell.pending_service_call_routes.contains_key(&1),
        "the superseded call is answered"
    );
    assert!(shell.pending_service_call_routes.contains_key(&2));

    shell
        .pending_profile_write
        .take()
        .unwrap()
        .worker
        .join()
        .unwrap();
    shell.release_parked_durable_writes();
    shell
        .drain_requests(&mut VecDeque::<CoreRequest>::new())
        .unwrap();

    assert!(shell.parked_durable_writes.is_empty());
    assert!(!shell.pending_service_call_routes.contains_key(&2));
}

#[test]
fn first_day_hour_cycle_and_language_writes_do_not_supersede_each_other() {
    let mut shell = Shell::new();
    shell.pending_profile_write = Some(crate::shell::runtime::PendingProfileWrite {
        worker: std::thread::spawn(|| {}),
        call_ids: Vec::new(),
        restore_pointer: None,
    });
    let mut requests = VecDeque::from([
        CoreRequest::SetFirstDay {
            first_day: Some("saturday".into()),
        },
        CoreRequest::SetLocale {
            locale: "sk".into(),
        },
        CoreRequest::SetHourCycle {
            hour_cycle: Some("h23".into()),
        },
        CoreRequest::SetFirstDay {
            first_day: Some("sunday".into()),
        },
    ]);
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.parked_durable_writes.len(), 3);
    shell
        .pending_profile_write
        .take()
        .unwrap()
        .worker
        .join()
        .unwrap();
}

fn switch_profile_call(call_id: u64, profile_id: &str) -> CoreRequest {
    CoreRequest::ServiceCall {
        interface: "mesh.packages".to_string(),
        command: "switch_profile".to_string(),
        payload: serde_json::json!({ "profile_id": profile_id }),
        call_id,
        source_instance_id: "@test/caller".to_string(),
        source_module_id: "@test/caller".to_string(),
        source_capabilities: mesh_core_capability::CapabilitySet::from_ids([
            "service.packages.control",
        ]),
    }
}

fn answered_failed_calls(shell: &Shell) -> usize {
    shell
        .diagnostics
        .snapshot()
        .iter()
        .filter(|entry| {
            entry.module_id == "@test/caller" && entry.health.to_string().contains("dropped failed")
        })
        .count()
}

#[test]
fn applied_profile_switch_can_retire_its_caller_without_a_lifecycle_error() {
    let mut shell = Shell::new();
    for (call_id, module_id, instance_id) in [
        (1, "@mesh/profile-menu", "@mesh/atlas-bar#default/import:ProfileMenu"),
        (2, "@mesh/settings", "@mesh/settings#default"),
    ] {
        shell.pending_service_call_routes.insert(
            call_id,
            crate::shell::types::ServiceCallRoute {
                interface: "mesh.packages".to_string(),
                module_id: module_id.to_string(),
                instance_id: instance_id.to_string(),
                generation: 0,
            },
        );
        shell.settle_core_service_call(call_id, Ok(()));
        assert!(!shell.pending_service_call_routes.contains_key(&call_id));
        assert!(!shell.diagnostics.snapshot().iter().any(|entry| entry.module_id == module_id));
    }
}

/// A `switch_profile` call is answered with the transaction's outcome, so a
/// rejected switch reaches the caller at once instead of reading as applied.
#[test]
fn a_rejected_profile_switch_call_is_answered_as_failed() {
    let mut shell = Shell::new();
    let mut requests = VecDeque::from([switch_profile_call(9, "no-such-profile")]);

    shell.drain_requests(&mut requests).unwrap();

    assert!(!shell.pending_service_call_routes.contains_key(&9));
    assert!(shell.pending_profile_switch_calls.is_empty());
    assert!(
        answered_failed_calls(&shell) > 0,
        "the call is answered failed: {:?}",
        shell.diagnostics.snapshot()
    );
}

/// A switch requested while a provider switch is being prepared waits for it;
/// a later request replaces it and the replaced call is answered at once.
#[test]
fn a_switch_call_during_provider_preparation_waits_until_superseded() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = super::common::backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), slot);

    let mut requests = VecDeque::from([switch_profile_call(9, "glass")]);
    shell.drain_requests(&mut requests).unwrap();
    assert!(shell.pending_service_call_routes.contains_key(&9));
    assert_eq!(shell.pending_profile_switch_calls.len(), 1);
    assert_eq!(answered_failed_calls(&shell), 0);

    let mut requests = VecDeque::from([switch_profile_call(10, "desk")]);
    shell.drain_requests(&mut requests).unwrap();
    assert!(!shell.pending_service_call_routes.contains_key(&9));
    assert!(shell.pending_service_call_routes.contains_key(&10));
    assert_eq!(shell.pending_profile_switch_calls.len(), 1);
    assert_eq!(answered_failed_calls(&shell), 1);
    assert!(shell.start_queued_profile_switch().is_empty());
}
