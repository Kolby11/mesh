mod profile_sharing;
mod registry;
mod update;

use mesh_core_module::ModuleType;
use mesh_core_shell::{
    Shell, configure_allocator, configure_worker_pool, default_ipc_socket_path, restrict_egl_vendor,
};
use serde::Deserialize;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

#[cfg(all(feature = "perf-tracy", feature = "allocation-profiling"))]
compile_error!("perf-tracy and allocation-profiling use different global allocators; enable one");

#[cfg(feature = "perf-tracy")]
#[global_allocator]
static GLOBAL: tracy_client::ProfiledAllocator<std::alloc::System> =
    tracy_client::ProfiledAllocator::new(std::alloc::System, 16);

#[cfg(all(feature = "allocation-profiling", not(feature = "perf-tracy")))]
#[global_allocator]
static GLOBAL: mesh_core_debug::allocation::CountingAllocator<std::alloc::System> =
    mesh_core_debug::allocation::CountingAllocator::new(std::alloc::System);

fn main() {
    configure_allocator();
    let args: Vec<String> = std::env::args().collect();
    // Test and doctor runs report through their structured output; a mounted
    // shell's info lines would bury or corrupt them.
    init_tracing(
        if matches!(args.get(1).map(String::as_str), Some("test" | "doctor")) {
            "error"
        } else {
            "info"
        },
    );

    let command = args.get(1).map(|s| s.as_str());

    match command {
        Some("start") | None => {
            // SAFETY: no thread has been started yet.
            unsafe { restrict_egl_vendor() };
            configure_worker_pool();
            cmd_start()
        }
        Some("list") => cmd_list(),
        Some("services") => cmd_services(),
        Some("types") => cmd_types(&args[2..]),
        Some("debug") => cmd_debug(&args[2..]),
        Some("ipc") => cmd_ipc(&args[2..]),
        Some("focus") => cmd_focus(&args[2..]),
        Some("surface") => cmd_surface(&args[2..]),
        Some("action") => cmd_action(&args[2..]),
        Some("automation") => cmd_automation(&args[2..]),
        Some("keys") => cmd_keys(&args[2..]),
        Some("ipc-socket-path") => cmd_ipc_socket_path(),
        Some("config") => cmd_config(&args[2..]),
        Some("profile") => cmd_profile(&args[2..]),
        Some("search") => print!(
            "{}",
            registry::search(&args[2..]).unwrap_or_else(|error| exit_error(error))
        ),
        Some("info") => print!(
            "{}",
            registry::info(&args[2..]).unwrap_or_else(|error| exit_error(error))
        ),
        Some("sign") => {
            let [directory, flag, id, key_flag, key] = &args[2..] else {
                exit_error(
                    "usage: mesh-shell sign <module-or-bundle-dir> --key-id <id> --key <private.der>",
                );
            };
            if flag != "--key-id" || key_flag != "--key" {
                exit_error(
                    "usage: mesh-shell sign <module-or-bundle-dir> --key-id <id> --key <private.der>",
                );
            }
            let public_key = mesh_core_module::package::sign_module(
                std::path::Path::new(directory),
                id,
                std::path::Path::new(key),
            )
            .unwrap_or_else(|error| exit_error(error));
            println!(
                "{}",
                serde_json::json!({(id): {"algorithm":"ed25519", "publicKey":public_key}})
            );
        }
        Some("install") => cmd_install(&args[2..]),
        Some("update") => cmd_update(&args[2..]),
        Some("rollback") => cmd_rollback(&args[2..]),
        Some("gc") => cmd_gc(&args[2..]),
        Some("uninstall") => cmd_uninstall(&args[2..]),
        Some("permissions") => cmd_permissions(&args[2..]),
        Some("module") => cmd_module(&args[2..]),
        Some("lock") => cmd_lock(&args[2..]),
        Some("status") => cmd_status(),
        Some("doctor") => cmd_doctor(&args[2..]),
        Some("locale") => cmd_locale(&args[2..]),
        Some("resources") => cmd_resources(&args[2..]),
        Some("theme") => cmd_theme(&args[2..]),
        Some("test") => cmd_test(&args[2..]),
        Some("version") => cmd_version(&args[2..]),
        Some("help") | Some("--help") | Some("-h") => cmd_help(),
        Some(other) => {
            eprintln!("unknown command: {other}");
            eprintln!("run 'mesh-shell help' for usage");
            std::process::exit(1);
        }
    }
}

fn init_tracing(default_level: &str) {
    use tracing_subscriber::prelude::*;

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level));
    let fmt_layer = tracing_subscriber::fmt::layer().with_filter(env_filter);

    #[cfg(feature = "perf-tracy")]
    tracing_subscriber::registry()
        .with(fmt_layer)
        .with(tracing_tracy::TracyLayer::default())
        .init();

    #[cfg(not(feature = "perf-tracy"))]
    tracing_subscriber::registry().with(fmt_layer).init();
}

fn cmd_start() {
    tracing::info!(
        build_profile = env!("MESH_BUILD_PROFILE"),
        "starting MESH shell"
    );
    let mut shell = Shell::new();
    if let Err(err) = shell.run() {
        tracing::error!("MESH shell exited with error: {err}");
        std::process::exit(1);
    }
    if shell.restart_requested() {
        let executable = shell.installed_binary();
        // Teardown first: the next process binds the same IPC socket.
        drop(shell);
        let Some(executable) = executable else {
            tracing::error!("cannot restart: the path of this binary is unknown");
            std::process::exit(1);
        };
        let error = Shell::exec_installed_binary(&executable);
        tracing::error!("failed to restart into {}: {error}", executable.display());
        std::process::exit(1);
    }
}

fn cmd_list() {
    let graph = load_authoring_snapshot();
    let mut count = 0;
    for module in graph.modules() {
        let manifest = (*module.manifest).clone().into_runtime_manifest();
        let id = &module.id;
        let kind = manifest.package.module_type;
        let origin = graph
            .read_only_source(id)
            .map_or_else(String::new, |source| {
                if source.primary {
                    return " [distribution]".into();
                }
                let root = source.root.display();
                match source.bundle.as_ref() {
                    Some(bundle) => {
                        let version = &graph.read_only_bundles()[bundle].version;
                        format!(" [read-only bundle {bundle} {version} from {root}]")
                    }
                    None => format!(" [read-only from {root}]"),
                }
            });
        match (&kind, manifest.primary_service()) {
            (ModuleType::Backend, Some(svc)) => {
                println!(
                    "{id}  ({kind}, provides: {}, backend: {}, manifest: {}){origin}",
                    svc.provides, svc.backend_name, module.manifest_source
                );
            }
            _ => {
                println!(
                    "{id}  ({kind}, manifest: {}){origin}",
                    module.manifest_source
                );
            }
        }
        count += 1;
    }

    if count == 0 {
        println!("no modules found");
    }
}

fn cmd_services() {
    let graph = load_authoring_snapshot();

    // Group backends by service type.
    let mut by_service: std::collections::HashMap<String, Vec<(String, String, u32)>> =
        std::collections::HashMap::new();

    for module in graph.modules() {
        let manifest = (*module.manifest).clone().into_runtime_manifest();
        if manifest.package.module_type == ModuleType::Backend {
            if let Some(svc) = manifest.primary_service() {
                by_service.entry(svc.provides.clone()).or_default().push((
                    module.id.clone(),
                    svc.backend_name.clone(),
                    svc.priority,
                ));
            }
        }
    }

    if by_service.is_empty() {
        println!("no service backends found");
        return;
    }

    for (service, mut backends) in by_service {
        backends.sort_by(|a, b| b.2.cmp(&a.2));
        println!("{service}:");
        for (id, name, priority) in &backends {
            println!("  {name} ({id}) priority={priority}");
        }
    }
}

/// Write one generated artifact per typed contract in the graph, or for the
/// named interfaces only. Every target is generated from the same compiled
/// contract.
fn cmd_types(args: &[String]) {
    let mut out_dir = std::path::PathBuf::from("mesh-types");
    let mut target = "luau".to_string();
    let mut wanted = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => {
                out_dir = args
                    .next()
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| exit_error("--out needs a directory"));
            }
            "--target" => {
                target = args
                    .next()
                    .cloned()
                    .unwrap_or_else(|| exit_error("--target needs a name"));
            }
            other if other.starts_with('-') => exit_error(format!("unknown types flag: {other}")),
            interface => wanted.push(mesh_core_service::canonical_interface_name(interface)),
        }
    }
    let (extension, generate): (
        &str,
        fn(&mesh_core_service::CompiledContract) -> Result<String, String>,
    ) = match target.as_str() {
        "luau" => ("d.luau", |contract| {
            Ok(mesh_core_service::generate_luau_consumer_types(contract))
        }),
        "luau-provider" => ("provider.luau", |contract| {
            Ok(mesh_core_service::generate_luau_provider_stub(contract))
        }),
        "luau-mock" => ("mock.luau", |contract| {
            Ok(mesh_core_service::generate_luau_mock(contract))
        }),
        "rust" => ("rs", mesh_core_service::generate_rust_bindings),
        "descriptor" => ("json", |contract| {
            serde_json::to_string_pretty(&contract.descriptor())
                .map(|json| json + "\n")
                .map_err(|error| error.to_string())
        }),
        "docs" => ("md", |contract| {
            Ok(mesh_core_service::generate_contract_documentation(contract))
        }),
        "typescript" => ("d.ts", |contract| {
            Ok(mesh_core_service::generate_typescript_types(contract))
        }),
        other => exit_error(format!(
            "unknown types target: {other} (luau, luau-provider, luau-mock, rust, descriptor, docs, typescript)"
        )),
    };

    let graph = load_authoring_snapshot();
    let mut contracts = graph
        .interface_contracts()
        .iter()
        .filter(|(interface, _)| wanted.is_empty() || wanted.contains(interface))
        .collect::<Vec<_>>();
    contracts.sort_by(|a, b| a.0.cmp(b.0));
    for interface in &wanted {
        if !contracts.iter().any(|(name, _)| *name == interface) {
            exit_error(format!("no typed contract for {interface}"));
        }
    }
    if contracts.is_empty() {
        println!("no typed contracts found");
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&out_dir) {
        exit_error(format!("failed to create {}: {error}", out_dir.display()));
    }
    if target == "typescript" {
        let path = out_dir.join("mesh.d.ts");
        if let Err(error) = std::fs::write(&path, mesh_core_service::TYPESCRIPT_PRELUDE) {
            exit_error(format!("failed to write {}: {error}", path.display()));
        }
    }
    for (interface, contract) in contracts {
        let compiled = contract
            .compile(mesh_core_service::DeclarationProvenance::unknown())
            .unwrap_or_else(|error| exit_error(format!("{interface}: {error}")));
        let generated =
            generate(&compiled).unwrap_or_else(|error| exit_error(format!("{interface}: {error}")));
        let path = out_dir.join(format!("{interface}.{extension}"));
        if let Err(error) = std::fs::write(&path, generated) {
            exit_error(format!("failed to write {}: {error}", path.display()));
        }
        println!("{}", path.display());
    }
}

fn cmd_status() {
    let shell = Shell::new();
    println!("MESH v{}", env!("CARGO_PKG_VERSION"));
    println!("theme: {}", shell.theme.active().name);
    println!("locale: {}", shell.locale.current());
}

fn resource_snapshot_for_cli() -> mesh_core_resources::ResourceExplanationSnapshot {
    let mut shell = Shell::new();
    shell.discover_modules();
    if let Err(error) = shell.resolve_modules() {
        exit_error(format!("failed to resolve resources: {error}"));
    }
    shell.resource_explanation_snapshot()
}

fn cmd_resources(args: &[String]) {
    let snapshot = resource_snapshot_for_cli();
    match args.first().map(String::as_str) {
        Some("show") | None => println!(
            "{}",
            serde_json::to_string_pretty(&snapshot).expect("resource snapshot serialization")
        ),
        Some("icons") => println!(
            "{}",
            serde_json::to_string_pretty(&snapshot.icons)
                .expect("icon resource explanation serialization")
        ),
        Some("fonts") => println!(
            "{}",
            serde_json::to_string_pretty(&snapshot.fonts)
                .expect("font resource explanation serialization")
        ),
        Some("coverage") => {
            let mut request =
                mesh_core_resources::ResourceCoverageRequest::from_snapshot(&snapshot);
            let mut index = 1;
            while index < args.len() {
                let required = match args[index].as_str() {
                    "--font-script" => true,
                    "--optional-font-script" => false,
                    other => exit_error(format!(
                        "unknown resources coverage option: {other}\nusage: mesh-shell resources coverage [--font-script <module>:<role>:<script>] [--optional-font-script <module>:<role>:<script>]"
                    )),
                };
                let value = args.get(index + 1).unwrap_or_else(|| {
                    exit_error(format!("{} requires <module>:<role>:<script>", args[index]))
                });
                let mut parts = value.splitn(3, ':');
                let (Some(module_id), Some(role), Some(script)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    exit_error(format!(
                        "invalid font script need '{value}'; expected <module>:<role>:<script>"
                    ));
                };
                if module_id.is_empty() || role.is_empty() || script.is_empty() {
                    exit_error(format!(
                        "invalid font script need '{value}'; module, role, and script must be non-empty"
                    ));
                }
                request.add_font_script(module_id, role, script, required);
                index += 2;
            }
            let advice = snapshot.advise_coverage(&request);
            println!(
                "{}",
                serde_json::to_string_pretty(&advice)
                    .expect("resource coverage advice serialization")
            );
        }
        Some("doctor") => {
            if snapshot.diagnostics.is_empty() {
                println!("resource snapshot: no problems found");
                return;
            }
            for diagnostic in &snapshot.diagnostics {
                let owner = diagnostic
                    .module_id
                    .as_deref()
                    .or(diagnostic.pack_id.as_deref())
                    .unwrap_or("resources");
                println!("{} {}: {}", diagnostic.severity, owner, diagnostic.message);
            }
            if snapshot
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == "error")
            {
                std::process::exit(1);
            }
        }
        Some(other) => exit_error(format!(
            "unknown resources subcommand: {other}\nsubcommands: show, icons, fonts, coverage, doctor"
        )),
    }
}

fn cmd_theme(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("coverage") => {
            let graph = load_authoring_snapshot();
            let theme_id = args.get(1).cloned().unwrap_or_else(|| {
                load_profile_settings()
                    .effective()
                    .shell()
                    .theme
                    .active
                    .clone()
            });
            let Some(coverage) = graph.theme_coverage(&theme_id) else {
                exit_error(format!(
                    "theme '{theme_id}' is not in the installed catalog"
                ));
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&coverage).expect("theme coverage serialization")
            );
        }
        Some("tokens") => {
            let (theme_id, mode) = match &args[1..] {
                [theme] => (theme.as_str(), None),
                [theme, flag, mode] if flag == "--mode" => (theme.as_str(), Some(mode.as_str())),
                _ => exit_error("usage: mesh-shell theme tokens <theme-id> [--mode <mode>]"),
            };
            let graph = load_authoring_snapshot();
            let theme = mesh_core_shell::compose_theme_for_inspection(&graph, theme_id, mode)
                .unwrap_or_else(|error| exit_error(format!("theme '{theme_id}': {error}")));
            print!("{}", format_composed_theme(&theme));
        }
        other => exit_error(format!(
            "unknown theme subcommand: {}\nsubcommands: coverage [<theme-id>], tokens <theme-id> [--mode <mode>]",
            other.unwrap_or("(none)")
        )),
    }
}

/// Every effective value of a composed theme, one per line and sorted:
/// tokens (root and module-scoped) and global element defaults with their
/// `var()` references resolved, module element defaults, style rules and
/// keyframes as authored.
fn format_composed_theme(theme: &mesh_core_theme::Theme) -> String {
    let resolve = |raw: &str| {
        theme
            .resolve_token_references(raw)
            .unwrap_or_else(|error| format!("{raw} !{error}"))
    };
    let mut lines = Vec::new();
    for name in theme.tokens().keys() {
        let value = match theme.resolve_token_value(name) {
            Ok(Some(value)) => value.to_string(),
            Ok(None) => "!missing".into(),
            Err(error) => format!("!{error}"),
        };
        lines.push(format!("token {name} = {value}"));
    }
    for (component, defaults) in &theme.defaults().components {
        for (property, value) in defaults {
            lines.push(format!(
                "default {component} {property} = {}",
                resolve(value)
            ));
        }
    }
    for (module_id, module) in theme.modules().iter() {
        for (component, defaults) in &module.defaults.components {
            for (property, value) in defaults {
                lines.push(format!(
                    "module {module_id} default {component} {property} = {value}"
                ));
            }
        }
        for rule in &module.rules {
            for (property, value) in &rule.declarations {
                lines.push(format!(
                    "module {module_id} rule {:?} {property} = {value}",
                    rule.selector
                ));
            }
        }
    }
    for rule in theme.style_rules() {
        for (property, value) in &rule.declarations {
            lines.push(format!(
                "rule {:?} {property} = {}",
                rule.selector,
                resolve(value)
            ));
        }
    }
    for (name, stops) in &theme.keyframes {
        lines.push(format!("keyframes {name} = {stops:?}"));
    }
    lines.sort();
    lines.dedup();
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn locale_read_model() -> (
    mesh_core_module::package::AuthoringSnapshot,
    mesh_core_locale::LocaleEngine,
    Vec<mesh_core_locale::CatalogSourceDiagnostics>,
    mesh_core_config::LocalePolicy,
) {
    let graph = load_authoring_snapshot();
    let preferences = load_profile_settings();
    let settings = preferences.effective().shell();
    let policy = settings.i18n.policy;
    let settings = mesh_core_config::resolve_shell_locale_settings(settings);
    let mut engine = mesh_core_locale::LocaleEngine::try_with_fallback_locale(
        settings.i18n.locale,
        settings.i18n.fallback_locale,
    )
    .unwrap_or_else(|error| exit_error(format!("invalid locale settings: {error}")));
    let (sources, defaults) = graph
        .locale_catalog_sources()
        .unwrap_or_else(|error| exit_error(error));
    let prepared = engine
        .prepare_catalog_snapshot_off_thread(sources, defaults)
        .unwrap_or_else(|error| exit_error(format!("failed to prepare locale catalogs: {error}")));
    let diagnostics = prepared.diagnostics().to_vec();
    engine.replace_catalog_snapshot(prepared.snapshot());
    (graph, engine, diagnostics, policy)
}

fn is_locale_graph_diagnostic(status: &str) -> bool {
    status.contains("i18n") || status.contains("locale")
}

fn cmd_locale(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let graph = load_authoring_snapshot();
            let (sources, defaults) = graph
                .locale_catalog_sources()
                .unwrap_or_else(|error| exit_error(error));
            let mut locales = sources
                .into_iter()
                .map(|source| source.locale)
                .chain(defaults.into_values())
                .collect::<Vec<_>>();
            locales.sort();
            locales.dedup();
            if locales.is_empty() {
                println!("no locales available");
            } else {
                for locale in locales {
                    println!("{locale}");
                }
            }
        }
        Some("active") => {
            let (_, engine, _, policy) = locale_read_model();
            println!("policy: {}", policy.as_str());
            println!("locale: {}", engine.current());
            println!("chain: {}", engine.fallback_chain().join(", "));
            println!("direction: {}", engine.direction().as_str());
            println!("revision: {}", engine.revision());
            println!("catalog_revision: {}", engine.catalog_snapshot().revision());
        }
        Some("set") => cmd_locale_set(args),
        Some("set-system") => cmd_locale_set_system(),
        Some("which") => {
            let module_id = required_arg(args, 1, "mesh-shell locale which <module> <key>");
            let key = required_arg(args, 2, "mesh-shell locale which <module> <key>");
            let (_, engine, _, _) = locale_read_model();
            match engine.module_translator(module_id).source(key) {
                Some(source) => println!(
                    "{} {} {} {} {}",
                    source.kind_name(),
                    source.owner_module_id,
                    source.target_module_id,
                    source.locale,
                    source.path.display()
                ),
                None => println!("missing {module_id} {key}"),
            }
        }
        Some("missing") => {
            let module_id = required_arg(args, 1, "mesh-shell locale missing <module>");
            let (graph, engine, _, _) = locale_read_model();
            let translator = engine.module_translator(module_id);
            for key in graph.localized_keys(module_id) {
                if translator.translate(&key).is_none() {
                    println!("{key}");
                }
            }
        }
        Some("extract") => {
            let module_id = required_arg(args, 1, "mesh-shell locale extract <module>");
            let graph = load_authoring_snapshot();
            let mut catalog = serde_json::Map::new();
            for key in graph.localized_keys(module_id) {
                catalog.insert(key, serde_json::Value::String(String::new()));
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::Value::Object(catalog))
                    .expect("locale extraction serialization")
            );
        }
        Some("doctor") => {
            let (graph, engine, catalog_diagnostics, _) = locale_read_model();
            let mut issues = 0;
            let mut errors = 0;
            let mut graph_diagnostics = graph.diagnostics().to_vec();
            graph_diagnostics.extend(graph.authoring_diagnostics());
            for diagnostic in graph_diagnostics
                .iter()
                .filter(|diagnostic| is_locale_graph_diagnostic(&diagnostic.status))
            {
                issues += 1;
                let severity = if diagnostic.status.starts_with("redundant_") {
                    "warning"
                } else {
                    errors += 1;
                    "error"
                };
                println!(
                    "{severity} {} [{}]: {}",
                    diagnostic.module_id, diagnostic.status, diagnostic.message
                );
            }
            for source in catalog_diagnostics {
                for diagnostic in source.diagnostics {
                    issues += 1;
                    errors += 1;
                    println!(
                        "error {} {} {}: {}",
                        source.module_id, source.locale, diagnostic.key, diagnostic.message
                    );
                }
            }
            for module in graph.enabled_modules() {
                for (path, error) in graph.component_source_errors(&module.id) {
                    issues += 1;
                    errors += 1;
                    println!("error {} {}: {}", module.id, path.display(), error);
                }
                let translator = engine.module_translator(&module.id);
                for key in graph.localized_keys(&module.id) {
                    if translator.translate(&key).is_none() {
                        issues += 1;
                        println!(
                            "warning {}: static key '{}' has no entry in the active locale chain",
                            module.id, key
                        );
                    }
                }
            }
            if issues == 0 {
                println!("locale catalogs and static keys are healthy");
            }
            if errors > 0 {
                std::process::exit(1);
            }
        }
        Some(other) => exit_error(format!(
            "unknown locale subcommand: {other}\nsubcommands: list, active, set, set-system, which, missing, extract, doctor"
        )),
    }
}

fn cmd_locale_set(args: &[String]) {
    let requested = required_arg(args, 1, "mesh-shell locale set <code>");
    cmd_locale_set_with_policy(
        Some(requested.to_string()),
        mesh_core_config::LocalePolicy::Manual,
    );
}

fn cmd_locale_set_system() {
    cmd_locale_set_with_policy(None, mesh_core_config::LocalePolicy::FollowSystem);
}

fn cmd_locale_set_with_policy(requested: Option<String>, policy: mesh_core_config::LocalePolicy) {
    let mut preferences = load_profile_settings();
    let settings = mesh_core_config::resolve_shell_locale_settings(preferences.effective().shell());
    let requested = requested.unwrap_or_else(|| {
        mesh_core_locale::system_locale().unwrap_or_else(|| settings.i18n.locale.clone())
    });
    let mut candidate = mesh_core_locale::LocaleEngine::try_with_fallback_locale(
        requested,
        settings.i18n.fallback_locale.clone(),
    )
    .unwrap_or_else(|error| exit_error(format!("invalid locale: {error}")));
    let graph = load_authoring_snapshot();
    let (sources, defaults) = graph
        .locale_catalog_sources()
        .unwrap_or_else(|error| exit_error(error));
    let prepared = candidate
        .prepare_catalog_snapshot_off_thread(sources, defaults)
        .unwrap_or_else(|error| exit_error(format!("failed to prepare locale catalogs: {error}")));
    candidate.replace_catalog_snapshot(prepared.snapshot());

    let locale_settings = serde_json::json!({
        "i18n": {
            "policy": policy.as_str(),
            "locale": candidate.current(),
            "fallback_locale": candidate.fallback_locale(),
        }
    });
    preferences.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &locale_settings);
    preferences
        .save()
        .unwrap_or_else(|error| exit_error(format!("failed to persist locale: {error}")));
    println!("active locale: {}", candidate.current());
}

fn cmd_debug(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("profiling") => send_ipc_command("shell:debug_profiling"),
        Some("render-path") => cmd_debug_render_path(&args[1..]),
        Some(other) => {
            eprintln!("unknown debug command: {other}");
            eprintln!("usage: mesh-shell debug [profiling|render-path [--json]]");
            std::process::exit(1);
        }
        None => send_ipc_command("shell:debug_overlay"),
    }
}

/// Prints whether the running shell paints on the GPU and, when it does not,
/// why. Exits 1 on the CPU path so scripts can test it.
fn cmd_debug_render_path(args: &[String]) {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => exit_error("usage: mesh-shell debug render-path [--json]"),
    };
    let response = match try_send_ipc_command("shell:render_path") {
        Ok(response) => response,
        Err(IpcCommandError::Rejected(response)) if response.contains("unknown-command") => {
            exit_error(
                "the running shell predates `shell:render_path`; restart it with this build to query its render path",
            )
        }
        Err(error) => exit_error(error.to_string()),
    };
    let report: serde_json::Value = serde_json::from_str(response.trim())
        .unwrap_or_else(|error| exit_error(format!("invalid render path response: {error}")));
    if json {
        println!("{}", response.trim());
    } else {
        println!(
            "render path: {}",
            report["summary"].as_str().unwrap_or("unknown")
        );
        if let Some(faults) = report["faults"].as_u64().filter(|faults| *faults > 0) {
            println!(
                "GPU faults this session: {faults} (last: {})",
                report["last_fault"].as_str().unwrap_or("unknown")
            );
        }
    }
    if report["path"] != "gpu" {
        std::process::exit(1);
    }
}

fn cmd_focus(args: &[String]) {
    let [surface_id] = args else {
        eprintln!("usage: mesh-shell focus <surface-id>");
        std::process::exit(1);
    };
    send_ipc_command(&format!("shell:focus_surface:{surface_id}"));
}

const SURFACE_USAGE: &str = "usage: mesh-shell surface <show|hide|toggle|focus> <surface>";

fn surface_ipc_command(args: &[String]) -> Result<String, &'static str> {
    let [action, surface] = args else {
        return Err(SURFACE_USAGE);
    };
    let verb = match action.as_str() {
        "show" => "show_surface",
        "hide" => "hide_surface",
        "toggle" => "toggle_surface",
        "focus" => "focus_surface",
        _ => return Err(SURFACE_USAGE),
    };
    if surface.trim().is_empty() {
        return Err(SURFACE_USAGE);
    }
    Ok(format!("shell:{verb}:{surface}"))
}

fn cmd_surface(args: &[String]) {
    match surface_ipc_command(args) {
        Ok(command) => send_ipc_command(&command),
        Err(usage) => exit_error(usage),
    }
}

const ACTION_USAGE: &str = "usage: mesh-shell action <surface> <action>";

fn action_ipc_command(args: &[String]) -> Result<String, &'static str> {
    let [surface, action] = args else {
        return Err(ACTION_USAGE);
    };
    if surface.trim().is_empty() || action.trim().is_empty() || action.contains(':') {
        return Err(ACTION_USAGE);
    }
    Ok(format!("shell:action:{surface}:{action}"))
}

/// Runs an action a module declares in `mesh.contributes.actions`. Exits
/// non-zero with the shell's reason when it did not run.
fn cmd_action(args: &[String]) {
    let command = action_ipc_command(args).unwrap_or_else(|usage| exit_error(usage));
    let response = match try_send_ipc_command(&command) {
        Ok(response) => response,
        Err(IpcCommandError::Rejected(response)) if response.contains("unknown-command") => {
            exit_error("the running shell predates `shell:action`; restart it with this build")
        }
        Err(error) => exit_error(error.to_string()),
    };
    if let Err(reason) = parse_action_ack(&response) {
        exit_error(reason);
    }
}

fn parse_action_ack(response: &str) -> Result<(), String> {
    let ack: serde_json::Value = serde_json::from_str(response.trim())
        .map_err(|error| format!("invalid action response: {error}"))?;
    if ack["ok"] == true {
        return Ok(());
    }
    Err(ack["reason"]
        .as_str()
        .unwrap_or("the shell refused the action")
        .to_string())
}

const AUTOMATION_USAGE: &str = "usage: mesh-shell automation list [--json] | grant <client> [--read-only|--act] | revoke <client>";

/// The control-socket command for `mesh-shell automation` and the client it
/// names. Granting is read-only unless `--act` asks for more.
fn automation_ipc_command(args: &[String]) -> Result<(String, Option<&str>), &'static str> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (command, client) = match args[..] {
        ["list"] | ["list", "--json"] => return Ok(("shell:automation:list".into(), None)),
        ["grant", client] | ["grant", client, "--read-only"] => {
            (format!("shell:automation:grant:{client}:read"), client)
        }
        ["grant", client, "--act"] => (format!("shell:automation:grant:{client}:all"), client),
        ["revoke", client] => (format!("shell:automation:revoke:{client}"), client),
        _ => return Err(AUTOMATION_USAGE),
    };
    if !mesh_mcp::token::valid_client_name(client) {
        return Err(
            "a client name is 1 to 64 letters, digits, '.', '_' or '-', starting with a letter or digit",
        );
    }
    Ok((command, Some(client)))
}

/// Reviews, grants and revokes access to the automation socket
/// (docs/spec/11-automation-ipc.md §2).
fn cmd_automation(args: &[String]) {
    let (command, client) = automation_ipc_command(args).unwrap_or_else(|usage| exit_error(usage));
    let response = match try_send_ipc_command(&command) {
        Ok(response) => response,
        Err(IpcCommandError::Rejected(response)) if response.contains("unknown-command") => {
            exit_error("the running shell predates automation; restart it with this build")
        }
        Err(error) => exit_error(error.to_string()),
    };
    let answer: serde_json::Value = serde_json::from_str(response.trim())
        .unwrap_or_else(|error| exit_error(format!("invalid automation response: {error}")));
    if answer["ok"] != true {
        exit_error(answer["reason"].as_str().unwrap_or("the shell refused"));
    }
    let Some(client) = client else {
        if args.len() == 2 {
            println!("{}", response.trim());
        } else {
            print!("{}", automation_listing(&answer));
        }
        return;
    };
    match answer["status"].as_str() {
        Some("created") => {
            let token = answer["token"].as_str().unwrap_or_default();
            match mesh_mcp::token::save(client, token) {
                Ok(path) => println!(
                    "granted {} to {client}; its token is in {}",
                    scope_names(&answer["scopes"]),
                    path.display()
                ),
                Err(error) => {
                    let _ = try_send_ipc_command(&format!("shell:automation:revoke:{client}"));
                    exit_error(format!(
                        "cannot store the token, so nothing was granted: {error}"
                    ))
                }
            }
        }
        Some("approved") => println!(
            "granted {} to {client}, which was waiting for it",
            scope_names(&answer["scopes"])
        ),
        _ => {
            if let Err(error) = mesh_mcp::token::remove(client) {
                eprintln!("revoked, but its useless token file remains: {error}");
            }
            println!("revoked {client}");
        }
    }
}

fn scope_names(scopes: &serde_json::Value) -> String {
    scopes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn automation_listing(answer: &serde_json::Value) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    let entries = |field: &str| answer[field].as_array().cloned().unwrap_or_default();
    for client in entries("clients") {
        let connected = if client["connected"] == true {
            "  (connected)"
        } else {
            ""
        };
        let _ = writeln!(
            text,
            "{}  {}{connected}",
            client["name"].as_str().unwrap_or_default(),
            scope_names(&client["scopes"]),
        );
    }
    for request in entries("requests") {
        let _ = writeln!(
            text,
            "{}  waiting for {}",
            request["client"].as_str().unwrap_or_default(),
            scope_names(&request["scopes"]),
        );
    }
    if text.is_empty() {
        text.push_str("no program has access\n");
    }
    if answer["available"] != true {
        text.push_str("the automation socket is not running; see `mesh-shell status`\n");
    }
    text
}

fn keys_command(args: &[String]) -> Option<String> {
    let (mode, surface) = match args {
        [cmd] if cmd == "help" => return Some("shell:keys_help".into()),
        [cmd] if cmd == "hints" => return Some("shell:keys_hints".into()),
        [cmd] if cmd == "hints-toggle" => return Some("shell:keys_hints_toggle".into()),
        [cmd, id] if cmd == "hints-toggle" => ("toggle", Some(id)),
        [cmd, mode] if cmd == "hints" => (mode.as_str(), None),
        [cmd, mode, id] if cmd == "hints" => (mode.as_str(), Some(id)),
        _ => return None,
    };
    if !matches!(mode, "show" | "hide" | "toggle") {
        return None;
    }
    let mut command = format!("shell:keys_hints:{mode}");
    if let Some(id) = surface {
        if id.is_empty() || id.contains(char::is_whitespace) || id.contains(char::is_control) {
            return None;
        }
        command.push(':');
        command.push_str(id);
    }
    Some(command)
}

fn cmd_keys(args: &[String]) {
    let Some(command) = keys_command(args) else {
        eprintln!("usage: mesh-shell keys help | hints [show|hide|toggle [surface]] | hints-toggle [surface]");
        std::process::exit(1);
    };
    send_ipc_command(&command);
}

fn send_ipc_command(command: &str) {
    if let Err(error) = try_send_ipc_command(command) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[derive(Debug)]
enum IpcCommandError {
    Connect {
        socket_path: std::path::PathBuf,
        source: io::Error,
    },
    Send(io::Error),
    Receive(io::Error),
    /// The shell accepted the command but did not answer in time; it may
    /// still carry it out.
    TimedOut(std::time::Duration),
    EmptyResponse,
    Rejected(String),
}

impl IpcCommandError {
    fn is_absent_shell(&self) -> bool {
        matches!(
            self,
            Self::Connect { source, .. }
                if matches!(
                    source.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                )
        )
    }
}

impl std::fmt::Display for IpcCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect {
                socket_path,
                source,
            } => write!(
                formatter,
                "failed to connect to shell ipc socket {}: {source}",
                socket_path.display()
            ),
            Self::Send(source) => write!(formatter, "failed to send ipc command: {source}"),
            Self::Receive(source) => write!(formatter, "failed to read ipc response: {source}"),
            Self::TimedOut(timeout) => write!(
                formatter,
                "the shell did not answer within {}s; the request may still complete",
                timeout.as_secs()
            ),
            Self::EmptyResponse => {
                formatter.write_str("shell ipc socket closed without a response")
            }
            Self::Rejected(response) => formatter.write_str(response),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status")]
enum ProfileSwitchAck {
    #[serde(rename = "committed")]
    Committed { profile_id: String, generation: u64 },
    #[serde(rename = "rejected")]
    Rejected {
        profile_id: String,
        generation: u64,
        reason: String,
    },
    /// A later switch request replaced this one before it committed.
    #[serde(rename = "superseded")]
    Superseded {
        profile_id: String,
        superseded_by: String,
    },
}

fn parse_profile_switch_ack(
    response: &str,
    requested_profile_id: &str,
) -> Result<ProfileSwitchAck, String> {
    let ack: ProfileSwitchAck = serde_json::from_str(response.trim())
        .map_err(|error| format!("expected a profile switch result, got invalid JSON: {error}"))?;
    let acknowledged_profile_id = match &ack {
        ProfileSwitchAck::Committed { profile_id, .. }
        | ProfileSwitchAck::Rejected { profile_id, .. }
        | ProfileSwitchAck::Superseded { profile_id, .. } => profile_id,
    };
    if acknowledged_profile_id != requested_profile_id {
        return Err(format!(
            "acknowledged profile '{acknowledged_profile_id}', expected '{requested_profile_id}'"
        ));
    }
    Ok(ack)
}

fn superseded_switch_message(profile_id: &str, superseded_by: &str) -> String {
    format!("the switch to {profile_id} was superseded by a later switch to {superseded_by}")
}

/// How long a command waits for the shell's answer. Profile switches answer
/// only once the candidate shell commits, so this covers preparing one.
const IPC_RESPONSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn try_send_ipc_command(command: &str) -> Result<String, IpcCommandError> {
    exchange_ipc_line(&default_ipc_socket_path(), command, IPC_RESPONSE_TIMEOUT)
}

/// Send one command line and read the one line that answers it. An `error `
/// line is [`IpcCommandError::Rejected`].
fn exchange_ipc_line(
    socket_path: &std::path::Path,
    command: &str,
    timeout: std::time::Duration,
) -> Result<String, IpcCommandError> {
    let mut stream =
        UnixStream::connect(socket_path).map_err(|source| IpcCommandError::Connect {
            socket_path: socket_path.to_path_buf(),
            source,
        })?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(IpcCommandError::Receive)?;
    writeln!(stream, "{command}").map_err(IpcCommandError::Send)?;
    let mut response = String::new();
    let read = BufReader::new(stream)
        .read_line(&mut response)
        .map_err(|source| match source.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                IpcCommandError::TimedOut(timeout)
            }
            _ => IpcCommandError::Receive(source),
        })?;
    if read == 0 {
        return Err(IpcCommandError::EmptyResponse);
    }
    if response.starts_with("error ") {
        return Err(IpcCommandError::Rejected(response.trim().to_string()));
    }
    Ok(response)
}

fn cmd_ipc(args: &[String]) {
    if args.is_empty() {
        eprintln!("usage: mesh-shell ipc <command>");
        eprintln!("example: mesh-shell ipc shell:open_launcher");
        std::process::exit(1);
    }

    match try_send_ipc_command(&args.join(" ")) {
        Ok(response) => print!("{response}"),
        // A rejection is the shell's answer, which scripts read from stdout.
        Err(IpcCommandError::Rejected(response)) => {
            println!("{response}");
            std::process::exit(1);
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

fn cmd_ipc_socket_path() {
    println!("{}", default_ipc_socket_path().display());
}

/// `--json` is the report a running shell reads from the binary on disk to
/// tell whether restarting would load a module that needs a newer runtime.
fn cmd_version(args: &[String]) {
    let revision = mesh_core_module::package::RUNTIME_REVISION;
    match args {
        [] => println!(
            "mesh-shell {} (runtime revision {revision})",
            env!("CARGO_PKG_VERSION")
        ),
        [flag] if flag == "--json" => println!(
            "{}",
            serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "runtime_revision": revision,
            })
        ),
        _ => exit_error("usage: mesh-shell version [--json]"),
    }
}

/// Runtime revision of the running shell: `Ok(None)` when no shell answers,
/// `Ok(Some(0))` for a shell from before runtime revisions.
fn running_shell_runtime_revision() -> Result<Option<u32>, String> {
    match try_send_ipc_command("shell:runtime") {
        Ok(response) => serde_json::from_str::<serde_json::Value>(response.trim())
            .ok()
            .and_then(|report| report["runtime_revision"].as_u64())
            .and_then(|revision| u32::try_from(revision).ok())
            .map(Some)
            .ok_or_else(|| format!("invalid runtime response: {}", response.trim())),
        Err(IpcCommandError::Rejected(response)) if response.contains("unknown-command") => {
            Ok(Some(0))
        }
        Err(IpcCommandError::Connect { .. }) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// After a change on disk: name the modules the running shell is too old to
/// activate. It keeps what it has loaded until it restarts.
fn report_running_shell_holds(modules: impl Iterator<Item = (String, u32)>) {
    let mut modules = modules.peekable();
    if modules.peek().is_none() {
        return;
    }
    let Ok(Some(running)) = running_shell_runtime_revision() else {
        return;
    };
    for (module_id, required) in modules.filter(|(_, required)| running < *required) {
        println!(
            "{module_id} needs MESH runtime revision {required}; the running shell provides revision {running}. Restart MESH to load it (`mesh-shell ipc shell:restart`)."
        );
    }
}

#[derive(serde::Serialize)]
struct RuntimeDoctorReport {
    /// This binary's revision: what a restart would run.
    runtime_revision: u32,
    /// `null` when no shell is running; 0 for one from before revisions.
    running_revision: Option<u32>,
    restart_needed: bool,
    modules: Vec<RuntimeDoctorModule>,
}

#[derive(serde::Serialize)]
struct RuntimeDoctorModule {
    module_id: String,
    required_revision: u32,
    manifest: std::path::PathBuf,
}

fn runtime_doctor_report(
    graph: &mesh_core_module::package::AuthoringSnapshot,
    running_revision: Option<u32>,
) -> RuntimeDoctorReport {
    let runtime_revision = mesh_core_module::package::RUNTIME_REVISION;
    RuntimeDoctorReport {
        runtime_revision,
        running_revision,
        restart_needed: running_revision.is_some_and(|running| running < runtime_revision),
        modules: graph
            .runtime_incompatibilities()
            .iter()
            .map(|incompatibility| RuntimeDoctorModule {
                module_id: incompatibility.module_id.clone(),
                required_revision: incompatibility.required_revision,
                manifest: incompatibility.manifest_path.clone(),
            })
            .collect(),
    }
}

fn format_runtime_doctor_report(report: &RuntimeDoctorReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "MESH runtime revision: {}", report.runtime_revision);
    let _ = match report.running_revision {
        None => writeln!(out, "running shell: none"),
        Some(0) => writeln!(out, "running shell: predates runtime revisions"),
        Some(running) => writeln!(out, "running shell: revision {running}"),
    };
    if report.restart_needed {
        let _ = writeln!(
            out,
            "The running shell is older than this binary. Restart it to load modules that need the newer runtime."
        );
    }
    if report.modules.is_empty() {
        let _ = writeln!(
            out,
            "No installed module needs a newer runtime than this binary."
        );
    }
    for module in &report.modules {
        let _ = writeln!(
            out,
            "{} needs runtime revision {}: update MESH ({})",
            module.module_id,
            module.required_revision,
            module.manifest.display()
        );
    }
    out
}

/// The running shell's health records ([02 §5](../../../docs/spec/02-installation.md)).
/// Health is runtime state, so without a shell there is nothing to report.
fn running_shell_health() -> Result<serde_json::Value, String> {
    match try_send_ipc_command("shell:health") {
        Ok(response) => serde_json::from_str::<serde_json::Value>(response.trim())
            .ok()
            .filter(|report| report["modules"].is_array() && report["interfaces"].is_array())
            .ok_or_else(|| format!("invalid health response: {}", response.trim())),
        Err(IpcCommandError::Rejected(response)) if response.contains("unknown-command") => Err(
            "the running shell predates `doctor --health`; restart it (`mesh-shell ipc shell:restart`)"
                .into(),
        ),
        Err(IpcCommandError::Connect { .. }) => Err(
            "no running shell: module health is the state of a running shell. `mesh-shell doctor --runtime` and `mesh-shell config doctor` check an installation without one."
                .into(),
        ),
        Err(error) => Err(error.to_string()),
    }
}

fn health_report_has_unavailable(report: &serde_json::Value) -> bool {
    ["modules", "interfaces"].iter().any(|list| {
        report[list]
            .as_array()
            .is_some_and(|records| records.iter().any(|record| record["state"] == "unavailable"))
    })
}

fn format_health_doctor_report(report: &serde_json::Value) -> String {
    use std::fmt::Write as _;
    let records = |list: &str| report[list].as_array().cloned().unwrap_or_default();
    let (modules, interfaces) = (records("modules"), records("interfaces"));
    let mut out = String::new();
    let active = report["active_modules"].as_u64().unwrap_or(0);
    if modules.is_empty() {
        let _ = writeln!(out, "All {active} active modules are healthy.");
    } else {
        let _ = writeln!(
            out,
            "{} of {active} active modules are not healthy:",
            modules.len()
        );
    }
    for record in &modules {
        let _ = writeln!(
            out,
            "\n{} — {}{}",
            record["module_id"].as_str().unwrap_or("?"),
            record["state"].as_str().unwrap_or("?"),
            if record["recoverable"] == false {
                " (until MESH restarts or its configuration changes)"
            } else {
                ""
            }
        );
        if let Some(reason) = record["reason"].as_str() {
            let _ = writeln!(out, "  reason: {reason}");
        }
        for missing in record["missing"].as_array().into_iter().flatten() {
            let _ = writeln!(
                out,
                "  missing {}{}: {}",
                if missing["optional"] == true { "optional " } else { "" },
                missing["kind"].as_str().unwrap_or("dependency"),
                missing["name"].as_str().unwrap_or("?")
            );
        }
        let features = record["degraded_features"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>();
        if !features.is_empty() {
            let _ = writeln!(out, "  not working: {}", features.join(", "));
        }
        if let Some(fix) = record["fix_suggestion"].as_str() {
            let _ = writeln!(out, "  fix: {fix}");
        }
    }
    if !interfaces.is_empty() {
        let _ = writeln!(out, "\nInterfaces affected:");
    }
    for record in &interfaces {
        let _ = writeln!(
            out,
            "  {} — {} (provider {}){}",
            record["interface"].as_str().unwrap_or("?"),
            record["state"].as_str().unwrap_or("?"),
            record["provider_id"].as_str().unwrap_or("none"),
            record["reason"]
                .as_str()
                .map(|reason| format!(": {reason}"))
                .unwrap_or_default()
        );
    }
    out
}

fn root_module_graph_path() -> std::path::PathBuf {
    mesh_core_config::default_module_graph_path()
}

fn load_authoring_snapshot_at(
    root_path: &std::path::Path,
) -> Result<
    mesh_core_module::package::AuthoringSnapshot,
    mesh_core_module::package::ModuleManifestError,
> {
    mesh_core_module::package::load_authoring_snapshot(root_path)
}

fn load_authoring_snapshot() -> mesh_core_module::package::AuthoringSnapshot {
    load_authoring_snapshot_at(&root_module_graph_path())
        .unwrap_or_else(|error| exit_error(format!("failed to resolve authoring graph: {error}")))
}

fn profile_paths() -> mesh_core_module::package::ProfilePaths {
    mesh_core_module::package::ProfilePaths::from_root_graph(&root_module_graph_path())
        .unwrap_or_else(|error| exit_error(error.to_string()))
}

fn save_profile_revision(
    paths: &mesh_core_module::package::ProfilePaths,
    profile_id: &str,
    profile: &mesh_core_module::package::ShellProfile,
) -> Result<(), mesh_core_module::package::ModuleManifestError> {
    paths
        .save_if_revision(profile_id, profile, profile.revision)
        .map(|_| ())
}

fn exit_error(message: impl std::fmt::Display) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

fn cmd_profile(args: &[String]) {
    let paths = profile_paths();
    match args.first().map(String::as_str) {
        Some("export" | "import" | "bundle") => {
            profile_sharing::run(&root_module_graph_path(), args)
                .unwrap_or_else(|error| exit_error(error))
        }
        Some("list") | None => {
            let active = paths
                .active_profile_id()
                .unwrap_or_else(|error| exit_error(error));
            let profiles = paths.list().unwrap_or_else(|error| exit_error(error));
            if profiles.is_empty() {
                println!("no profiles; the legacy root graph is active");
            }
            for profile in profiles {
                let marker = if active.as_deref() == Some(profile.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {profile}");
            }
        }
        Some("create") => {
            let profile_id =
                required_arg(args, 1, "mesh-shell profile create <profile> [composition]");
            let path = paths
                .profile_path(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            if path.exists() {
                exit_error(format!("profile {profile_id} already exists"));
            }
            let mut profile = mesh_core_module::package::ShellProfile::new();
            let next = match args.get(2) {
                Some(composition_id) => {
                    let graph = load_authoring_snapshot();
                    let composition = graph
                        .module(composition_id)
                        .filter(|module| {
                            module.manifest.mesh.kind
                                == mesh_core_module::package::ModuleKind::Composition
                        })
                        .unwrap_or_else(|| {
                            exit_error(format!("{composition_id} is not an installed composition"))
                        });
                    let manifests = graph
                        .modules()
                        .into_iter()
                        .map(|module| (*module.manifest).clone())
                        .collect::<Vec<_>>();
                    profile
                        .start_from(&composition.manifest, &manifests)
                        .unwrap_or_else(|error| exit_error(error));
                    "select it with 'profile use'"
                }
                None => "add roots, then select it with 'profile use'",
            };
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
            println!("created profile {profile_id}; {next}");
        }
        Some("next") => match try_send_ipc_command("shell:switch_profile_next") {
            Ok(response) => match serde_json::from_str::<ProfileSwitchAck>(response.trim()) {
                Ok(ProfileSwitchAck::Committed {
                    profile_id,
                    generation,
                }) => println!(
                    "profile switched live: {profile_id} (activation generation {generation})"
                ),
                Ok(ProfileSwitchAck::Rejected { reason, .. }) => {
                    exit_error(format!("live profile switch rejected: {reason}"))
                }
                Ok(ProfileSwitchAck::Superseded {
                    profile_id,
                    superseded_by,
                }) => exit_error(superseded_switch_message(&profile_id, &superseded_by)),
                Err(error) => exit_error(format!(
                    "live profile switch returned an invalid acknowledgement: {error}"
                )),
            },
            Err(error) => exit_error(format!("live profile switch failed: {error}")),
        },
        Some("use") => {
            let profile_id = required_arg(args, 1, "mesh-shell profile use <profile>");
            // Validate before changing the pointer. A malformed profile never
            // replaces the currently active composition.
            paths
                .load(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            let command = format!("shell:switch_profile:{profile_id}");
            match try_send_ipc_command(&command) {
                Ok(response) => match parse_profile_switch_ack(&response, profile_id) {
                    Ok(ProfileSwitchAck::Committed { generation, .. }) => println!(
                        "profile switched live: {profile_id} (activation generation {generation})"
                    ),
                    Ok(ProfileSwitchAck::Rejected {
                        generation, reason, ..
                    }) => exit_error(format!(
                        "live profile switch rejected for {profile_id} at activation generation {generation}: {reason}; active profile unchanged"
                    )),
                    Ok(ProfileSwitchAck::Superseded { superseded_by, .. }) => {
                        exit_error(superseded_switch_message(profile_id, &superseded_by))
                    }
                    Err(error) => exit_error(format!(
                        "live profile switch returned an invalid acknowledgement: {error}; active profile unchanged"
                    )),
                },
                Err(error) if error.is_absent_shell() => {
                    paths
                        .set_active(profile_id)
                        .unwrap_or_else(|error| exit_error(error));
                    println!("active profile: {profile_id} (applies when the shell starts)");
                }
                Err(error @ IpcCommandError::TimedOut(_)) => {
                    exit_error(format!("live profile switch unconfirmed: {error}"))
                }
                Err(error) => exit_error(format!(
                    "live profile switch failed: {error}; active profile unchanged"
                )),
            }
        }
        Some("show") => {
            let profile_id = args
                .get(1)
                .cloned()
                .or_else(|| {
                    paths
                        .active_profile_id()
                        .unwrap_or_else(|error| exit_error(error))
                })
                .unwrap_or_else(|| exit_error("no active profile; specify a profile id"));
            let profile = paths
                .load(&profile_id)
                .unwrap_or_else(|error| exit_error(error));
            println!(
                "{}",
                serde_json::to_string_pretty(&profile).expect("profile serialization")
            );
        }
        Some("add") => {
            let profile_id = required_arg(
                args,
                1,
                "mesh-shell profile add <profile> <frontend-or-component-module>",
            );
            let module_id = required_arg(
                args,
                2,
                "mesh-shell profile add <profile> <frontend-or-component-module>",
            );
            let mut profile = paths
                .load_or_default(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            let graph = load_authoring_snapshot();
            let module = graph
                .module(module_id)
                .unwrap_or_else(|| exit_error(format!("module {module_id} is not installed")));
            let instance_id = profile
                .add_root(&module.manifest)
                .unwrap_or_else(|error| exit_error(error));
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
            println!("added active instance {instance_id} to profile {profile_id}");
            println!("placement and props inherit the module's declared defaults");
        }
        Some("enable") | Some("disable") => {
            let active = args[0] == "enable";
            let usage = format!("mesh-shell profile {} <profile> <module#instance>", args[0]);
            let profile_id = required_arg(args, 1, &usage);
            let instance_id = required_arg(args, 2, &usage);
            let mut profile = paths
                .load(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            let inherited = profile_inherited_roots(&profile);
            profile
                .set_root_active(instance_id, active, &inherited)
                .unwrap_or_else(|error| exit_error(error));
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
            println!(
                "{} {instance_id} in profile {profile_id}",
                if active { "enabled" } else { "disabled" }
            );
        }
        Some("remove") => {
            let profile_id = required_arg(
                args,
                1,
                "mesh-shell profile remove <profile> <module#instance>",
            );
            let instance_id = required_arg(
                args,
                2,
                "mesh-shell profile remove <profile> <module#instance>",
            );
            let mut profile = paths
                .load(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            let inherited = profile_inherited_roots(&profile);
            let message = match profile.remove_root(instance_id, &inherited) {
                mesh_core_module::package::RootRemoval::Removed => {
                    format!("removed {instance_id} from profile {profile_id}")
                }
                mesh_core_module::package::RootRemoval::ResetToInherited => format!(
                    "reset {instance_id} in profile {profile_id} to its composition's settings"
                ),
                mesh_core_module::package::RootRemoval::DeactivatedInherited => format!(
                    "disabled {instance_id} in profile {profile_id}; its composition still declares it"
                ),
                mesh_core_module::package::RootRemoval::Missing => exit_error(format!(
                    "profile {profile_id} has no instance {instance_id}"
                )),
            };
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
            println!("{message}");
        }
        Some("set") => {
            let profile_id = required_arg(
                args,
                1,
                "mesh-shell profile set <profile> <namespace> <json-object>",
            );
            let namespace = required_arg(
                args,
                2,
                "mesh-shell profile set <profile> <namespace> <json-object>",
            );
            let value = required_arg(
                args,
                3,
                "mesh-shell profile set <profile> <namespace> <json-object>",
            );
            let value: serde_json::Value = serde_json::from_str(value)
                .unwrap_or_else(|error| exit_error(format!("invalid settings JSON: {error}")));
            if !value.is_object() {
                exit_error("profile settings value must be a JSON object");
            }
            let mut profile = paths
                .load(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            profile.settings.insert(namespace.to_string(), value);
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
            println!("updated {namespace} settings in profile {profile_id}");
        }
        Some("unset") => {
            let profile_id =
                required_arg(args, 1, "mesh-shell profile unset <profile> <namespace>");
            let namespace = required_arg(args, 2, "mesh-shell profile unset <profile> <namespace>");
            let mut profile = paths
                .load(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            profile.settings.remove(namespace);
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
            println!("removed {namespace} settings from profile {profile_id}");
        }
        Some("prune") => {
            let profile_id = required_arg(args, 1, "mesh-shell profile prune <profile>");
            let root_path = root_module_graph_path();
            let graph =
                load_authoring_snapshot_at(&root_path).unwrap_or_else(|error| exit_error(error));
            let mut profile = paths
                .load(profile_id)
                .unwrap_or_else(|error| exit_error(error));
            let resolved = graph
                .resolve_composition(&profile)
                .unwrap_or_else(|error| exit_error(error));
            if resolved.orphaned_overrides.is_empty() {
                println!("profile {profile_id} has no orphaned overrides");
                return;
            }
            for orphan in &resolved.orphaned_overrides {
                profile.prune_orphaned_override(orphan);
                println!("pruned {orphan}");
            }
            save_profile_revision(&paths, profile_id, &profile)
                .unwrap_or_else(|error| exit_error(error));
        }
        Some(other) => exit_error(format!(
            "unknown profile subcommand: {other}\nsubcommands: list, create, export, import, bundle, use, show, add, enable, disable, remove, set, unset, prune"
        )),
    }
}

/// The roots `profile` inherits from its composition, read from the installed
/// graph; empty for a profile without a composition.
fn profile_inherited_roots(
    profile: &mesh_core_module::package::ShellProfile,
) -> std::collections::BTreeMap<String, mesh_core_module::package::ProfileRootInstance> {
    if profile.from.is_none() {
        return Default::default();
    }
    let graph = load_authoring_snapshot();
    let manifests = graph
        .modules()
        .into_iter()
        .map(|module| (*module.manifest).clone())
        .collect::<Vec<_>>();
    mesh_core_module::package::inherited_roots(profile, manifests.iter())
        .unwrap_or_else(|error| exit_error(error))
}

fn required_arg<'a>(args: &'a [String], index: usize, usage: &str) -> &'a str {
    args.get(index)
        .map(String::as_str)
        .unwrap_or_else(|| exit_error(format!("usage: {usage}")))
}

fn cmd_install(args: &[String]) {
    let source_arg = required_arg(
        args,
        0,
        "mesh-shell install <@scope/name[@range]|path|git-url[#ref]> [--dry-run] [--available-only] [--profile <profile>] [--allow-elevated] [--allow-high]",
    );
    let selected = args.iter().position(|arg| arg == "--profile").map(|index| {
        args.get(index + 1)
            .unwrap_or_else(|| exit_error("--profile requires a profile id"))
            .as_str()
    });
    let root_path = root_module_graph_path();
    // The registry is read before the package lock is taken: it may wait on
    // the network.
    let registry_plan = (source_arg.starts_with('@') && !std::path::Path::new(source_arg).is_dir())
        .then(|| {
            let registry = registry::load().unwrap_or_else(|error| exit_error(error));
            let installed = installed_manifests(&root_path)
                .into_values()
                .collect::<Vec<_>>();
            let plan = registry
                .index
                .plan_install(&registry.location, source_arg, &installed)
                .unwrap_or_else(|error| exit_error(error));
            print!("{}", registry::describe_plan(&registry.index, &plan));
            plan
        });
    // Resolved first because it exits on failure, which must not happen while a
    // transaction is open.
    let profile_paths = profile_paths();
    let mut transaction = mesh_core_module::package::PackageTransaction::begin(
        root_path.parent().expect("root graph parent"),
        mesh_core_module::package::PackageOwner::Cli,
        mesh_core_module::package::PackageOperation::Install,
    )
    .unwrap_or_else(|error| exit_error(error));
    let available_only = args.iter().any(|arg| arg == "--available-only");
    let approval = mesh_core_module::package::InstallApproval {
        allow_elevated: args.iter().any(|arg| arg == "--allow-elevated"),
        allow_high: args.iter().any(|arg| arg == "--allow-high"),
    };
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    let staged = match &registry_plan {
        Some(plan) => transaction.stage_registry_modules(&plan.steps),
        None => transaction.stage_package_source(source_arg),
    };
    let staged = match staged {
        Ok(staged) => staged,
        Err(error) => {
            if let Err(abort) = transaction.abort() {
                exit_error(format!("{error}; rollback failed: {abort}"));
            }
            exit_error(error);
        }
    };
    if dry_run || staged.iter().any(|source| source.bundle().is_some()) {
        let reviewed = transaction.preview_install(&root_path, &staged);
        match reviewed {
            Ok(steps) => print!("{}", registry::describe_review(&staged, &steps)),
            Err(error) => {
                if let Err(abort) = transaction.abort() {
                    exit_error(format!("{error}; rollback failed: {abort}"));
                }
                exit_error(error);
            }
        }
        if dry_run {
            transaction
                .abort()
                .unwrap_or_else(|error| exit_error(error));
            return;
        }
    }
    let installed =
        transaction.install_staged(&root_path, staged, selected, available_only, approval);
    let installed = match installed {
        Ok(installed) => installed,
        Err(error) => {
            if let Err(abort) = transaction.abort() {
                exit_error(format!("{error}; rollback failed: {abort}"));
            }
            match error {
                mesh_core_module::package::PackageInstallError::Review(
                    mesh_core_module::package::InstallReviewError::NeedsApproval { level, .. },
                ) => exit_error(format!(
                    "{error}; review it and repeat with {}",
                    if level == mesh_core_capability::PrivilegeLevel::High {
                        "--allow-high"
                    } else {
                        "--allow-elevated"
                    }
                )),
                error => exit_error(error),
            }
        }
    };
    if let Err(error) = installed
        .plan
        .select_if_missing(&mut transaction, &profile_paths)
    {
        if let Err(abort) = transaction.abort() {
            exit_error(format!("{error}; rollback failed: {abort}"));
        }
        exit_error(error);
    }
    transaction
        .commit()
        .unwrap_or_else(|error| exit_error(format!("failed to commit installation: {error}")));
    if let Some(bundle) = &installed.bundle {
        println!("installed bundle {} {}", bundle.name, bundle.locked.version);
    }
    for dependency in &installed.dependencies {
        println!("installed {} {}", dependency.name, dependency.version);
    }
    println!(
        "installed {} at {}",
        installed.manifest.name,
        installed.destination.display()
    );
    if let Some((id, _)) = &installed.plan.profile {
        println!("activated in profile {id}");
    }
    report_running_shell_holds(
        installed
            .dependencies
            .iter()
            .chain([&installed.manifest])
            .filter_map(|manifest| Some((manifest.name.clone(), manifest.mesh.min_runtime?))),
    );
    print_permissions(installed.graph.capability_catalog(), &installed.manifest);
    let advice = registry::compositor_advice(needed_manifests(&installed));
    if !advice.is_empty() {
        print!("\nyour compositor:\n{advice}");
    }
}

/// The installed module and every installed module it needs.
fn needed_manifests(
    installed: &mesh_core_module::package::InstalledPackage,
) -> Vec<&mesh_core_module::package::ModuleManifest> {
    let mut ids = std::collections::BTreeSet::from([installed.manifest.name.clone()]);
    let mut queue = vec![&installed.manifest];
    let mut needed = Vec::new();
    while let Some(manifest) = queue.pop() {
        needed.push(manifest);
        for id in mesh_core_module::package::required_modules(manifest).into_keys() {
            if let Some(node) = installed.graph.module(&id)
                && ids.insert(id)
            {
                queue.push(&*node.manifest);
            }
        }
    }
    needed
}

fn cmd_module(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("fork") => cmd_module_fork(&args[1..]),
        Some("diff") => cmd_module_diff(&args[1..]),
        Some("rebase") => cmd_module_rebase(&args[1..]),
        Some("forks") => cmd_module_forks(),
        _ => exit_error("usage: mesh-shell module <fork|diff|rebase|forks> ..."),
    }
}

fn installed_graph() -> mesh_core_module::package::InstalledModuleGraph {
    mesh_core_module::package::load_installed_module_graph(&root_module_graph_path())
        .unwrap_or_else(|error| exit_error(error))
}

fn module_dir(node: &mesh_core_module::package::InstalledModuleNode) -> std::path::PathBuf {
    node.manifest_path
        .parent()
        .expect("module manifest has a directory")
        .to_path_buf()
}

/// A fork and its upstream module directory, or an exit when either is missing.
fn tracked_fork(
    graph: &mesh_core_module::package::InstalledModuleGraph,
    fork_id: &str,
) -> (
    std::path::PathBuf,
    mesh_core_module::package::ForkRecord,
    std::path::PathBuf,
    String,
) {
    if let Some(source) = graph.read_only_source(fork_id) {
        exit_error(format!(
            "{fork_id} belongs to the read-only root {}. Create a local fork to edit it",
            source.root.display()
        ));
    }
    let fork = graph
        .module(fork_id)
        .unwrap_or_else(|| exit_error(format!("module {fork_id} is not installed")));
    let fork_dir = module_dir(fork);
    let record = mesh_core_module::package::fork_record(&fork_dir)
        .unwrap_or_else(|error| exit_error(error))
        .unwrap_or_else(|| exit_error(format!("{fork_id} is not a tracked fork")));
    let upstream = graph.module(&record.upstream).unwrap_or_else(|| {
        exit_error(format!(
            "upstream {} is no longer installed",
            record.upstream
        ))
    });
    let version = upstream.manifest.version.clone();
    (fork_dir, record, module_dir(upstream), version)
}

fn cmd_module_fork(args: &[String]) {
    let upstream_id = required_arg(
        args,
        0,
        "mesh-shell module fork <module-id> [--as <new-id>]",
    );
    let fork_id = match args.iter().position(|arg| arg == "--as") {
        Some(index) => args
            .get(index + 1)
            .unwrap_or_else(|| exit_error("--as requires a module id"))
            .clone(),
        None => format!(
            "@local/{}",
            upstream_id.rsplit('/').next().unwrap_or(upstream_id)
        ),
    };
    mesh_core_module::package::check_installable_module_id(&fork_id)
        .unwrap_or_else(|reason| exit_error(reason));
    let graph = installed_graph();
    graph
        .check_fork_source(upstream_id)
        .unwrap_or_else(|error| exit_error(error));
    let upstream = graph
        .module(upstream_id)
        .unwrap_or_else(|| exit_error(format!("module {upstream_id} is not installed")));
    if graph.module(&fork_id).is_some() || graph.read_only_source(&fork_id).is_some() {
        exit_error(format!("module {fork_id} is already installed"));
    }
    let (root_path, config_dir, modules_dir) = lock_paths();
    let mut root = mesh_core_module::package::RootModuleGraphManifest::from_path(&root_path)
        .unwrap_or_else(|error| exit_error(error));
    let destination = root
        .package_destination(&config_dir, &fork_id)
        .unwrap_or_else(|error| exit_error(error));
    mesh_core_module::package::create_fork(
        &module_dir(upstream),
        upstream_id,
        &upstream.manifest.version,
        &fork_id,
        &destination,
    )
    .unwrap_or_else(|error| exit_error(error));

    // The fork requests what upstream requests; carry over the approvals the
    // user already gave so the copy activates the same way.
    let relative_path = destination
        .strip_prefix(&modules_dir)
        .unwrap_or_else(|error| exit_error(error))
        .to_string_lossy()
        .replace('\\', "/");
    root.record_installed_module(
        fork_id.clone(),
        mesh_core_module::package::InstalledModuleEntry {
            kind: upstream.kind,
            path: relative_path,
            enabled: false,
        },
    );
    if let Some(approvals) = root.capability_approvals.get(upstream_id).cloned() {
        root.capability_approvals.insert(fork_id.clone(), approvals);
    }
    root.save(&root_path)
        .unwrap_or_else(|error| exit_error(error));
    println!(
        "forked {upstream_id} {} as {fork_id} at {}",
        upstream.manifest.version,
        destination.display()
    );

    let paths = profile_paths();
    let Some((profile_id, profile)) = paths
        .load_active()
        .unwrap_or_else(|error| exit_error(error))
    else {
        println!("no active profile; reference {fork_id} where {upstream_id} was used");
        return;
    };
    let graph = installed_graph();
    let manifests = graph
        .modules()
        .into_iter()
        .map(|node| &*node.manifest)
        .collect::<Vec<_>>();
    let effective = graph
        .resolve_composition(&profile)
        .unwrap_or_else(|error| exit_error(error))
        .to_profile();
    let slot_defaults = effective
        .roots
        .iter()
        .filter(|(_, root)| root.is_active())
        .filter_map(|(instance, root)| graph.module(&root.module).map(|host| (instance, host)))
        .flat_map(|(instance, host)| {
            host.manifest.mesh.hosts.values().flat_map(move |hosted| {
                hosted.slots.iter().map(move |(slot, declared)| {
                    (instance.clone(), slot.clone(), declared.defaults.clone())
                })
            })
        })
        .collect::<Vec<_>>();
    let inherited = mesh_core_module::package::inherited_roots(&profile, manifests.iter().copied())
        .unwrap_or_else(|error| exit_error(error));
    let (next, changed) = mesh_core_module::package::rewire_profile(
        &profile,
        &effective,
        &inherited,
        &slot_defaults,
        upstream_id,
        &fork_id,
    );
    if changed {
        mesh_core_module::package::load_installed_module_graph_for_profile(&root_path, &next)
            .unwrap_or_else(|error| {
                exit_error(format!("fork created but profile was not changed: {error}"))
            });
        save_profile_revision(&paths, &profile_id, &next).unwrap_or_else(|error| exit_error(error));
        println!(
            "profile {profile_id} now uses {fork_id}; {upstream_id} stays installed as the fallback"
        );
    } else {
        println!("profile {profile_id} does not use {upstream_id} directly");
    }
}

fn print_fork_changes(
    label: &str,
    changes: &[mesh_core_module::package::ForkFileDiff],
    patches: bool,
) {
    if changes.is_empty() {
        println!("{label}: no changes");
        return;
    }
    println!("{label}:");
    for change in changes {
        let marker = match change.change {
            mesh_core_module::package::FileChange::Added => "added",
            mesh_core_module::package::FileChange::Removed => "removed",
            mesh_core_module::package::FileChange::Modified => "modified",
        };
        println!("  {marker:<8} {}", change.path.display());
    }
    if patches {
        for change in changes {
            match &change.patch {
                Some(patch) => print!("{patch}"),
                None => println!("Binary file {} differs", change.path.display()),
            }
        }
    }
}

fn cmd_module_diff(args: &[String]) {
    let fork_id = required_arg(args, 0, "mesh-shell module diff <fork-id> [--stat]");
    let graph = installed_graph();
    let (fork_dir, record, upstream_dir, version) = tracked_fork(&graph, fork_id);
    let diff = mesh_core_module::package::diff_fork(&fork_dir, &upstream_dir)
        .unwrap_or_else(|error| exit_error(error));
    let patches = !args.iter().any(|arg| arg == "--stat");
    println!(
        "{fork_id} forked from {} {} (upstream now {version})",
        record.upstream, record.upstream_version
    );
    print_fork_changes("upstream changes", &diff.upstream, patches);
    print_fork_changes("local changes", &diff.local, patches);
}

fn cmd_module_rebase(args: &[String]) {
    let fork_id = required_arg(args, 0, "mesh-shell module rebase <fork-id>");
    let graph = installed_graph();
    let (fork_dir, record, upstream_dir, version) = tracked_fork(&graph, fork_id);
    graph
        .check_fork_source(&record.upstream)
        .unwrap_or_else(|error| exit_error(error));
    let outcome = mesh_core_module::package::rebase_fork(&fork_dir, &upstream_dir, &version)
        .unwrap_or_else(|error| exit_error(error));
    println!(
        "rebased {fork_id} from {} {} onto {version}",
        record.upstream, record.upstream_version
    );
    for (label, paths) in [
        ("updated", &outcome.updated),
        ("merged", &outcome.merged),
        ("conflict", &outcome.conflicts),
    ] {
        for path in paths {
            println!("  {label:<8} {}", path.display());
        }
    }
    if !outcome.conflicts.is_empty() {
        exit_error(
            "resolve the conflict markers, then reload; the fork now tracks the new upstream",
        );
    }
}

fn cmd_module_forks() {
    let graph = installed_graph();
    let mut count = 0;
    for node in graph.modules() {
        if graph.read_only_source(&node.id).is_some() {
            continue;
        }
        let Ok(Some(record)) = mesh_core_module::package::fork_record(&module_dir(node)) else {
            continue;
        };
        count += 1;
        let upstream = graph
            .module(&record.upstream)
            .map(|upstream| upstream.manifest.version.clone());
        let state = match &upstream {
            Some(version) if *version == record.upstream_version => "up to date".to_string(),
            Some(version) => format!("upstream moved to {version}"),
            None => "upstream not installed".to_string(),
        };
        println!(
            "{}  fork of {} {} ({state})",
            node.id, record.upstream, record.upstream_version
        );
    }
    if count == 0 {
        println!("no tracked forks");
    }
}

fn cmd_permissions(args: &[String]) {
    let module_id = required_arg(args, 0, "mesh-shell permissions <module-id>");
    let graph = mesh_core_module::package::load_installed_module_graph(&root_module_graph_path())
        .unwrap_or_else(|error| exit_error(error));
    let module = graph
        .module(module_id)
        .unwrap_or_else(|| exit_error(format!("module {module_id} is not installed")));
    println!("{module_id}");
    print_permissions(graph.capability_catalog(), &module.manifest);
}

/// Requested grants with their privilege level and a plain description, so
/// the rare high-risk grant stands out.
fn print_permissions(
    catalog: &mesh_core_capability::CapabilityCatalog,
    manifest: &mesh_core_module::package::ModuleManifest,
) {
    let reviewed = match mesh_core_module::package::review_capabilities(catalog, manifest) {
        Ok(reviewed) => reviewed,
        Err(error) => return eprintln!("permissions unavailable: {error}"),
    };
    if reviewed.is_empty() {
        println!("permissions: none");
        return;
    }
    println!("permissions:");
    for capability in reviewed {
        println!(
            "  {:<8} {}{}",
            capability.level.to_string(),
            mesh_core_capability::describe_capability(&capability.id),
            if capability.required {
                ""
            } else {
                " (optional)"
            }
        );
    }
}

/// Resolve `(root graph path, config dir, modules dir)` for lock-aware commands.
fn lock_paths() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let root_path = root_module_graph_path();
    let root = mesh_core_module::package::RootModuleGraphManifest::from_path(&root_path)
        .unwrap_or_else(|error| exit_error(error));
    let config_dir = root_path
        .parent()
        .expect("root graph path has a parent directory")
        .to_path_buf();
    let modules_dir = root.writable_modules_dir(&config_dir);
    (root_path, config_dir, modules_dir)
}

fn installed_manifests(
    root_path: &std::path::Path,
) -> std::collections::BTreeMap<String, mesh_core_module::package::ModuleManifest> {
    load_authoring_snapshot_at(root_path)
        .map(|graph| {
            graph
                .modules()
                .into_iter()
                .map(|module| (module.id.clone(), (*module.manifest).clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Run `body` in a package transaction and commit it when it returns a value.
/// `None` and an error both restore the protected state and close the journal,
/// so the caller may exit the process: a journal left open by `exit` would make
/// the next start restore its backups over whatever the user changed since.
fn in_package_transaction<T>(
    config_dir: &std::path::Path,
    operation: mesh_core_module::package::PackageOperation,
    body: impl FnOnce(&mut mesh_core_module::package::PackageTransaction) -> Result<Option<T>, String>,
) -> Result<Option<T>, String> {
    let mut transaction = mesh_core_module::package::PackageTransaction::begin(
        config_dir,
        mesh_core_module::package::PackageOwner::Cli,
        operation,
    )
    .map_err(|error| error.to_string())?;
    match body(&mut transaction) {
        Ok(Some(value)) => {
            transaction
                .commit()
                .map_err(|error| format!("failed to commit {operation}: {error}"))?;
            Ok(Some(value))
        }
        Ok(None) => {
            transaction
                .abort()
                .map_err(|error| format!("failed to close {operation} transaction: {error}"))?;
            Ok(None)
        }
        Err(error) => match transaction.abort() {
            Ok(()) => Err(error),
            Err(abort) => Err(format!(
                "{error}; restoring the previous state failed: {abort}"
            )),
        },
    }
}

fn cmd_update(args: &[String]) {
    let options = update::UpdateOptions::parse(args).unwrap_or_else(|error| exit_error(error));
    run_update(&root_module_graph_path(), &options).unwrap_or_else(|error| exit_error(error));
}

fn run_update(root_path: &std::path::Path, options: &update::UpdateOptions) -> Result<(), String> {
    let config_dir = root_path
        .parent()
        .expect("root graph path has a parent directory");
    let updated = in_package_transaction(
        config_dir,
        mesh_core_module::package::PackageOperation::Update,
        |transaction| apply_update(root_path, config_dir, options, transaction),
    )?;
    if let Some((updated, generation)) = updated {
        for entry in updated {
            println!("updated {entry}");
        }
        println!("lock generation {generation}");
        if let Ok(graph) = load_authoring_snapshot_at(root_path) {
            report_running_shell_holds(
                graph.modules().into_iter().filter_map(|module| {
                    Some((module.id.clone(), module.manifest.mesh.min_runtime?))
                }),
            );
        }
    }
    Ok(())
}

/// Plan and apply an update. `None` when there is nothing to change or this is
/// a dry run.
fn apply_update(
    root_path: &std::path::Path,
    config_dir: &std::path::Path,
    options: &update::UpdateOptions,
    transaction: &mut mesh_core_module::package::PackageTransaction,
) -> Result<Option<(Vec<String>, u64)>, String> {
    let root = mesh_core_module::package::RootModuleGraphManifest::from_path(root_path)
        .map_err(|error| error.to_string())?;
    let modules_dir = root.writable_modules_dir(config_dir);
    let mut lock =
        mesh_core_module::package::MeshLock::load_or_default(&config_dir.join("mesh.lock"))
            .map_err(|error| error.to_string())?;

    let installed = installed_manifests(root_path);
    let plan = update::plan_update_from_staged_graph(
        root_path,
        &modules_dir,
        &lock,
        options.only.as_deref(),
        options.policy,
        &installed,
        &root.capability_approvals,
        transaction,
    )?;

    let changed = plan.changed().collect::<Vec<_>>();
    for id in &plan.kept {
        println!("kept {id} at its locked version because of local edits");
    }
    if changed.is_empty() && !plan.is_refused() {
        if plan.kept.is_empty() {
            println!("everything is already at its locked revision");
        }
        return Ok(None);
    }
    for (id, step) in &plan.additions {
        println!("dependency: add {id} {}", step.version);
    }
    for candidate in &changed {
        println!(
            "{}: {} → {} ({})",
            candidate.module_id,
            candidate.locked.version,
            candidate.candidate_version,
            candidate
                .candidate_revision
                .as_deref()
                .unwrap_or("local source")
        );
    }

    // Everything that can refuse runs before anything is written.
    for module_id in &plan.edited {
        eprintln!(
            "{module_id} has local edits since it was installed; \
             repeat with --keep to pin it, or --replace to discard and reset the installed tree"
        );
    }
    for module_id in &plan.replaced {
        eprintln!(
            "{module_id} has local edits; --replace will discard them and replace the entire installed tree"
        );
    }
    for breaking in &plan.breaking {
        eprintln!("breaking: {breaking}");
    }
    for breaking in &plan.provider_breaking {
        eprintln!("provider-breaking: {breaking}");
    }
    for (module_id, capability, level) in &plan.capability_additions {
        eprintln!("{module_id} now requests {level:?} capability {capability}");
    }
    for graph_breaking in &plan.graph_breaking {
        eprintln!("breaking: {graph_breaking}");
    }
    print_graph_diff(plan.graph_diff.as_ref());
    if plan.is_refused() {
        return Err("update refused; nothing was changed".into());
    }
    if options.dry_run {
        println!("dry run: no source, lock, or profile was changed");
        return Ok(None);
    }

    let updated = update::commit_update(
        root_path,
        &root,
        &modules_dir,
        &mut lock,
        &plan,
        transaction,
    )?;
    Ok(Some((updated, lock.generation)))
}

fn print_graph_diff(diff: Option<&mesh_core_module::package::ModuleGraphDiff>) {
    let Some(diff) = diff else {
        return;
    };
    print_graph_diff_list("added", &diff.added_modules);
    print_graph_diff_list("removed", &diff.removed_modules);
    print_graph_diff_list("updated", &diff.updated_modules);
    print_graph_diff_list("enabled", &diff.enabled_modules);
    print_graph_diff_list("disabled", &diff.disabled_modules);
    for provider in &diff.provider_changes {
        println!(
            "provider {}: {} → {}",
            provider.interface,
            provider.before.as_deref().unwrap_or("none"),
            provider.after.as_deref().unwrap_or("none")
        );
    }
    for effect in &diff.profile_effects {
        println!("profile effect: {effect}");
    }
}

fn print_graph_diff_list(label: &str, modules: &[String]) {
    for module_id in modules {
        println!("graph {label}: {module_id}");
    }
}

fn cmd_rollback(args: &[String]) {
    let generation = parse_rollback_generation(args).unwrap_or_else(|error| exit_error(error));
    let root_path = root_module_graph_path();
    let config_dir = root_path
        .parent()
        .expect("root graph path has a parent directory");
    let restored = in_package_transaction(
        config_dir,
        mesh_core_module::package::PackageOperation::Rollback,
        |transaction| {
            let root = mesh_core_module::package::RootModuleGraphManifest::from_path(&root_path)
                .map_err(|error| error.to_string())?;
            let modules_dir = root.writable_modules_dir(config_dir);
            update::rollback(
                &root_path,
                &modules_dir,
                config_dir,
                generation,
                transaction,
            )
            .map(Some)
        },
    )
    .unwrap_or_else(|error| exit_error(error));
    for entry in restored.unwrap_or_default() {
        println!("{entry}");
    }
}

fn cmd_gc(args: &[String]) {
    let dry_run = match args {
        [] => false,
        [flag] if flag == "--dry-run" => true,
        _ => exit_error("usage: mesh-shell gc [--dry-run]"),
    };
    let root_path = root_module_graph_path();
    let config_dir = root_path
        .parent()
        .expect("root graph path has a parent directory");
    let report = mesh_core_module::package::collect_package_garbage(config_dir, dry_run)
        .unwrap_or_else(|error| exit_error(format!("package store was left unchanged: {error}")));
    println!("{}", describe_collection(&report));
}

fn describe_collection(report: &mesh_core_module::package::StoreCollection) -> String {
    format!(
        "{} {} generations and {} module objects ({} bytes); kept {} generations and {} objects",
        if report.dry_run {
            "would remove"
        } else {
            "removed"
        },
        report.removed_generations.len(),
        report.removed_objects.len(),
        report.reclaimed_bytes,
        report.retained_generations.len(),
        report.retained_objects,
    )
}

/// The requested lock generation, or `None` for the most recent one.
fn parse_rollback_generation(args: &[String]) -> Result<Option<u64>, String> {
    const USAGE: &str = "usage: mesh-shell rollback [<generation>]";
    match args {
        [] => Ok(None),
        [generation] => generation
            .parse()
            .map(Some)
            .map_err(|_| format!("not a lock generation: {generation}\n{USAGE}")),
        _ => Err(USAGE.to_string()),
    }
}

fn cmd_uninstall(args: &[String]) {
    let module_id = required_arg(args, 0, "mesh-shell uninstall <module-id>");
    mesh_core_module::package::ModuleId::parse(module_id).unwrap_or_else(|error| exit_error(error));
    let root_path = root_module_graph_path();
    let mut transaction = mesh_core_module::package::PackageTransaction::begin(
        root_path.parent().expect("root graph parent"),
        mesh_core_module::package::PackageOwner::Cli,
        mesh_core_module::package::PackageOperation::Uninstall,
    )
    .unwrap_or_else(|error| exit_error(error));
    if let Err(error) = transaction.uninstall_package(
        &root_path,
        module_id,
        args.iter().any(|arg| arg == "--force"),
    ) {
        if let Err(abort) = transaction.abort() {
            exit_error(format!("{error}; rollback failed: {abort}"));
        }
        exit_error(error);
    }
    transaction
        .commit()
        .unwrap_or_else(|error| exit_error(format!("failed to commit uninstall: {error}")));
    println!("uninstalled {module_id}");
}

/// How long `mesh-shell lock` waits for the compositor to confirm the lock.
const LOCK_CONFIRMATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
enum LockAck {
    Locked,
    Refused { reason: String },
}

fn parse_lock_ack(response: &str) -> Result<LockAck, IpcCommandError> {
    serde_json::from_str(response.trim()).map_err(|error| {
        IpcCommandError::Rejected(format!("unexpected lock response {response:?}: {error}"))
    })
}

/// Sends `shell:lock` and waits for the shell's answer, which arrives once
/// the compositor confirmed the lock or the lock was refused (spec 11 §4.2).
fn request_session_lock(timeout: std::time::Duration) -> Result<LockAck, IpcCommandError> {
    let response = exchange_ipc_line(&default_ipc_socket_path(), "shell:lock", timeout)?;
    parse_lock_ack(&response)
}

fn cmd_lock(args: &[String]) {
    match args.first().map(String::as_str) {
        // Locking the session is the bare command because compositor binds
        // and idle daemons call it; module digests live under `verify`.
        None => match request_session_lock(LOCK_CONFIRMATION_TIMEOUT) {
            Ok(LockAck::Locked) => println!("locked"),
            Ok(LockAck::Refused { reason }) => exit_error(format!("lock refused: {reason}")),
            Err(error) if error.is_absent_shell() => {
                exit_error("the MESH shell is not running; nothing locked the session")
            }
            Err(IpcCommandError::TimedOut(timeout)) => exit_error(format!(
                "the compositor did not confirm the lock within {}s; the request stays pending",
                timeout.as_secs()
            )),
            Err(error) => exit_error(error.to_string()),
        },
        Some("verify") => {
            let (root_path, config_dir, modules_dir) = lock_paths();
            let root = mesh_core_module::package::RootModuleGraphManifest::from_path(&root_path)
                .unwrap_or_else(|error| exit_error(error));
            let lock =
                mesh_core_module::package::MeshLock::load_or_default(&config_dir.join("mesh.lock"))
                    .unwrap_or_else(|error| exit_error(error));
            let results = update::verify(&root, &modules_dir, &lock);
            let provenance = update::verify_provenance(&root, &lock);
            let provenance_failures = provenance
                .iter()
                .filter_map(|(module_id, error)| error.as_ref().map(|error| (module_id, error)))
                .collect::<Vec<_>>();
            for (module_id, error) in provenance_failures {
                println!("untrusted {module_id}: {error}");
            }
            if results.is_empty() && provenance.iter().all(|(_, error)| error.is_none()) {
                println!("no locked modules");
                return;
            }
            let mut edited = 0;
            let mut failed = 0;
            for (module_id, outcome) in results {
                match outcome {
                    update::VerificationOutcome::Edited => {
                        edited += 1;
                        println!("edited   {module_id}");
                    }
                    update::VerificationOutcome::Verified => println!("verified {module_id}"),
                    update::VerificationOutcome::Error(error) => {
                        failed += 1;
                        println!("failed   {module_id}: {error}");
                    }
                }
            }
            println!("{edited} module(s) differ from their locked digest");
            if failed > 0 || provenance.iter().any(|(_, error)| error.is_some()) {
                std::process::exit(1);
            }
        }
        Some(other) => exit_error(format!(
            "unknown lock subcommand: {other}\nusage: mesh-shell lock [verify]"
        )),
    }
}

fn cmd_config(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("path") => cmd_config_path(),
        Some("show") => cmd_config_show(args.get(1).map(String::as_str)),
        Some("eject") => match args.get(1) {
            Some(module_id) => cmd_config_eject(module_id),
            None => {
                eprintln!("usage: mesh-shell config eject <module-id>");
                std::process::exit(1);
            }
        },
        Some("doctor") => cmd_config_doctor(),
        Some("reset") => match args.get(1) {
            Some(namespace) => cmd_config_reset(namespace),
            None => {
                eprintln!("usage: mesh-shell config reset <namespace>");
                std::process::exit(1);
            }
        },
        Some(other) => {
            eprintln!("unknown config subcommand: {other}");
            eprintln!("subcommands: path, show, doctor, eject, reset");
            std::process::exit(1);
        }
        None => {
            eprintln!("usage: mesh-shell config <path|show|doctor|eject|reset>");
            std::process::exit(1);
        }
    }
}

fn load_profile_settings() -> mesh_core_module::package::ProfileSettings {
    let shared = mesh_core_config::SettingsStore::load().unwrap_or_else(|error| exit_error(error));
    mesh_core_module::package::ProfileSettings::load(&root_module_graph_path(), shared)
        .unwrap_or_else(|error| exit_error(error))
}

fn cmd_config_path() {
    println!("{}", load_profile_settings().path().display());
}

fn cmd_config_show(namespace: Option<&str>) {
    let preferences = load_profile_settings();
    let store = preferences.effective();
    let value = match namespace {
        Some(namespace) => store.namespace(namespace),
        None => store.to_value(),
    };
    println!("{}", serde_json::to_string_pretty(&value).unwrap());
}

fn diagnose_backend_settings(
    namespace: &str,
    mut raw: serde_json::Value,
    declaration: &serde_json::Value,
    diagnostics: &mut Vec<mesh_core_config::SettingsDiagnostic>,
) {
    let mut schema = if declaration.get("type").and_then(|v| v.as_str()) == Some("object") {
        declaration.clone()
    } else {
        serde_json::json!({ "type": "object", "properties": declaration })
    };
    if schema.get("additionalProperties").is_none() {
        schema["additionalProperties"] = serde_json::json!(false);
    }

    // Platform fields can coexist with provider fields in the same namespace.
    let mut common = serde_json::json!({});
    if let Some(fields) = raw.as_object_mut() {
        for field in mesh_core_surface_config::MODULE_NAMESPACE_FIELDS {
            if schema["properties"].get(field.key).is_none()
                && let Some(value) = fields.remove(field.key)
            {
                common[field.key] = value;
            }
        }
    }
    mesh_core_config::validate_object(
        namespace,
        "",
        mesh_core_surface_config::MODULE_NAMESPACE_FIELDS,
        &common,
        diagnostics,
    );
    mesh_core_config::validate_json_schema(namespace, "", &schema, &raw, diagnostics);
}

/// Report every stored value MESH cannot use, without starting a shell.
///
/// Same validation the shell runs at startup, in one place a user can run
/// before restarting: the `shell` namespace and the file's own top level from
/// the store, each module's `surface` block against that module's manifest.
/// Exits non-zero only for errors — a warning is something to know about, not a
/// reason to fail a script.
fn cmd_config_doctor() {
    let preferences = load_profile_settings();
    let store = preferences.effective();
    let mut diagnostics: Vec<mesh_core_config::SettingsDiagnostic> = store.diagnostics().to_vec();

    // Module namespaces need manifests to validate against, so the module graph
    // is resolved here — no surfaces are created and no Wayland connection is
    // made.
    let authoring_graph = load_authoring_snapshot();
    for message in authoring_graph.user_stylesheet_diagnostics(&store.shell().theme.stylesheet) {
        diagnostics.push(mesh_core_config::SettingsDiagnostic::warning(
            "shell",
            "theme.stylesheet",
            message,
            "target an installed module's declared style parts",
        ));
    }
    let mut shell = Shell::new();
    shell.discover_modules();
    if let Err(err) = shell.resolve_modules() {
        eprintln!("failed to resolve modules: {err}");
        std::process::exit(1);
    }
    let resource_diagnostics = shell.resource_explanation_snapshot().diagnostics;

    for namespace in store.namespace_names() {
        let module_id = namespace.split('#').next().unwrap_or(namespace);
        let Some(module) = authoring_graph.module(module_id) else {
            if !module_id.starts_with('@') {
                // An interface namespace (`mesh.audio`) is owned by a contract,
                // not a module directory; nothing to check it against here.
                continue;
            }
            // Kept, not deleted: reinstalling the module restores the user's
            // configuration (`docs/spec/08-settings.md` §7).
            diagnostics.push(mesh_core_config::SettingsDiagnostic::warning(
                namespace,
                "",
                "no installed module owns this namespace",
                "reinstall the module, or run 'mesh-shell config reset' to drop these overrides",
            ));
            continue;
        };

        if module.manifest.mesh.kind == mesh_core_module::package::ModuleKind::Backend
            && let Some(settings) = &module.manifest.mesh.provides.settings
            && settings.namespace == module_id
        {
            diagnose_backend_settings(
                namespace,
                store.namespace(namespace),
                &settings.schema,
                &mut diagnostics,
            );
            continue;
        }

        let manifest = (*module.manifest).clone().into_runtime_manifest();
        let module_path = module
            .manifest_path
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let compiled = if mesh_core_frontend::is_frontend_module(&manifest) {
            match mesh_core_frontend::compile_frontend_module(&manifest, module_path) {
                Ok(compiled) => Some(compiled),
                Err(error) => {
                    diagnostics.push(mesh_core_config::SettingsDiagnostic::warning(
                        namespace,
                        "props",
                        format!("could not load the component prop declarations: {error}"),
                        "fix the component source before validating its stored props",
                    ));
                    None
                }
            }
        } else {
            None
        };
        diagnostics.extend(
            mesh_core_surface_config::resolve_frontend_module_settings_with_props(
                namespace,
                store.namespace(namespace),
                &manifest,
                compiled
                    .as_ref()
                    .and_then(|compiled| compiled.component.props.as_ref()),
            )
            .diagnostics,
        );
    }

    let authoring_diagnostics = authoring_graph.authoring_diagnostics();

    println!("settings: {}", store.path().display());
    if diagnostics.is_empty() && authoring_diagnostics.is_empty() && resource_diagnostics.is_empty()
    {
        println!("no problems found");
        return;
    }

    let errors = diagnostics.iter().filter(|d| d.is_error()).count();
    let warnings = diagnostics.len() - errors;
    // Errors first: the values that are not doing what the user asked.
    diagnostics.sort_by(|left, right| {
        right
            .severity
            .cmp(&left.severity)
            .then_with(|| left.location().cmp(&right.location()))
    });

    for diagnostic in &diagnostics {
        println!();
        println!(
            "{:<7} {}: {}",
            diagnostic.severity.label(),
            diagnostic.location(),
            diagnostic.message
        );
        println!("        → {}", diagnostic.suggested_action);
    }

    for diagnostic in &authoring_diagnostics {
        println!();
        println!("warning {}: {}", diagnostic.module_id, diagnostic.message);
        println!("        → fix the module source or manifest declaration");
    }

    for diagnostic in &resource_diagnostics {
        println!();
        let owner = diagnostic
            .module_id
            .as_deref()
            .or(diagnostic.pack_id.as_deref())
            .unwrap_or("resources");
        println!("{} {}: {}", diagnostic.severity, owner, diagnostic.message);
        println!("        → inspect 'mesh-shell resources show'");
    }

    println!();
    println!(
        "{}, {}",
        count("error", errors),
        count(
            "warning",
            warnings
                + authoring_diagnostics.len()
                + resource_diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.severity != "error")
                    .count(),
        )
    );
    if errors > 0
        || resource_diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == "error")
    {
        println!("invalid values are ignored; the declared defaults apply until they are fixed");
        std::process::exit(1);
    }
}

fn count(noun: &str, n: usize) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// Materialize a module's effective surface placement and exposed prop values
/// into the settings file.
///
/// The store is sparse by design, so a module the user never touched has no
/// entry to hand-edit. Ejecting writes the block the module is *currently*
/// running with, which is then an ordinary override like any other. Values it
/// writes are pinned: later changes to the module's own defaults no longer
/// reach them.
fn cmd_config_eject(module_id: &str) {
    let graph = load_authoring_snapshot();
    let Some(module) = graph.module(module_id) else {
        eprintln!("no such module: {module_id}");
        eprintln!("run 'mesh-shell list' to see discovered modules");
        std::process::exit(1);
    };

    let mut preferences = load_profile_settings();
    let store = preferences.effective();
    let manifest = (*module.manifest).clone().into_runtime_manifest();
    let module_path = module
        .manifest_path
        .parent()
        .unwrap_or(std::path::Path::new("."));
    let compiled = if mesh_core_frontend::is_frontend_module(&manifest) {
        match mesh_core_frontend::compile_frontend_module(&manifest, module_path) {
            Ok(compiled) => Some(compiled),
            Err(error) => {
                eprintln!("failed to load {module_id} component props: {error}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };
    let props_block = compiled
        .as_ref()
        .and_then(|compiled| compiled.component.props.as_ref());
    let resolved = mesh_core_surface_config::resolve_frontend_module_settings_with_props(
        module_id,
        store.namespace(module_id),
        &manifest,
        props_block,
    );
    let surface =
        mesh_core_surface_config::effective_surface_layout_to_json(module_id, &resolved.layout);
    let props =
        mesh_core_surface_config::effective_global_props_to_json(props_block, &resolved.props);

    let mut ejected = serde_json::json!({ "surface": surface });
    if props.as_object().is_some_and(|props| !props.is_empty()) {
        ejected["props"] = serde_json::json!({ "global": props });
    }
    preferences.merge_namespace(module_id, &ejected);
    let output_path = preferences.path();
    let output = preferences.effective().namespace(module_id);
    if let Err(err) = preferences.save() {
        eprintln!("failed to write settings: {err}");
        std::process::exit(1);
    }

    println!(
        "ejected {module_id} surface placement and exposed props into {}",
        output_path.display()
    );
    println!("{}", serde_json::to_string_pretty(&output).unwrap());
}

fn cmd_config_reset(namespace: &str) {
    let mut preferences = load_profile_settings();
    if !preferences.reset_namespace(namespace) {
        println!("no stored overrides for {namespace} in the active settings layer");
        return;
    }
    preferences
        .save()
        .unwrap_or_else(|error| exit_error(format!("failed to write settings: {error}")));
    println!("cleared overrides for {namespace}; declared defaults apply again");
}

const DOCTOR_USAGE: &str = "usage: mesh-shell doctor <--health|--grain|--contracts|--profiles|--runtime|--accessibility [profile...]> [--json]";

fn cmd_doctor(args: &[String]) {
    let mut grain = false;
    let mut contracts = false;
    let mut profiles = false;
    let mut runtime = false;
    let mut health = false;
    let mut accessibility = false;
    let mut only = Vec::new();
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--accessibility" => accessibility = true,
            "--runtime" => runtime = true,
            "--health" => health = true,
            "--grain" => grain = true,
            "--contracts" => contracts = true,
            "--profiles" => profiles = true,
            "--json" => json = true,
            profile if accessibility && !profile.starts_with('-') => only.push(profile.to_string()),
            other => exit_error(format!("unknown doctor option: {other}\n{DOCTOR_USAGE}")),
        }
    }
    let selected = [grain, contracts, profiles, runtime, health, accessibility]
        .into_iter()
        .filter(|selected| *selected)
        .count();
    if selected != 1 {
        exit_error(DOCTOR_USAGE);
    }
    if accessibility {
        doctor_accessibility(&only, json);
        return;
    }
    if health {
        let report = running_shell_health().unwrap_or_else(|error| exit_error(error));
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).expect("health report serializes")
            );
        } else {
            print!("{}", format_health_doctor_report(&report));
        }
        if health_report_has_unavailable(&report) {
            std::process::exit(1);
        }
        return;
    }
    if runtime {
        let running = running_shell_runtime_revision().unwrap_or_else(|error| exit_error(error));
        let report = runtime_doctor_report(&load_authoring_snapshot(), running);
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).expect("runtime doctor report serializes")
            );
        } else {
            print!("{}", format_runtime_doctor_report(&report));
        }
        if !report.modules.is_empty() {
            std::process::exit(1);
        }
        return;
    }
    if profiles {
        let graph_path = test_graph_path();
        let report = mesh_core_shell::harness::check_profiles(&graph_path)
            .unwrap_or_else(|error| exit_error(format!("doctor --profiles failed: {error}")));
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).expect("profiles doctor report serializes")
            );
        } else {
            print!("{}", format_profiles_doctor_report(&report));
        }
        if report.failed > 0 {
            std::process::exit(1);
        }
        return;
    }
    if contracts {
        let snapshot = load_authoring_snapshot();
        let warnings = contract_default_warnings(snapshot.interface_contracts());
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&warnings).expect("contract warnings serialize")
            );
        } else {
            print!("{}", format_contract_default_warnings(&warnings));
        }
        return;
    }
    let report = load_authoring_snapshot().grain_report();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("grain report serializes")
        );
    } else {
        print!("{}", format_grain_report(&report));
    }
}

/// The source lint of every installed module and the check of every root and
/// popover of every profile. Exits with 1 when either reports an error; hints
/// alone pass.
fn doctor_accessibility(only: &[String], json: bool) {
    use mesh_core_shell::harness::AccessibilitySeverity;
    let source = load_authoring_snapshot().accessibility_diagnostics();
    let report = mesh_core_shell::harness::check_accessibility(&test_graph_path(), only)
        .unwrap_or_else(|error| exit_error(format!("doctor --accessibility failed: {error}")));
    if json {
        let source: Vec<_> = source
            .iter()
            .map(|diagnostic| {
                serde_json::json!({
                    "module": diagnostic.module_id,
                    "rule": diagnostic.status.trim_start_matches("accessibility_"),
                    "message": diagnostic.message,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "source": source,
                "running": report,
            }))
            .expect("accessibility report serializes")
        );
    } else {
        print!(
            "{}",
            format_accessibility_report(
                source.iter().map(|diagnostic| diagnostic.message.as_str()),
                &report
            )
        );
    }
    let errors = report
        .issues
        .iter()
        .any(|issue| issue.finding.severity == AccessibilitySeverity::Error);
    if !source.is_empty() || !report.failed.is_empty() || errors {
        std::process::exit(1);
    }
}

fn format_accessibility_report<'a>(
    source: impl Iterator<Item = &'a str>,
    report: &mesh_core_shell::harness::AccessibilityReport,
) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let mut in_source = 0usize;
    for message in source {
        in_source += 1;
        let _ = writeln!(out, "{message}");
    }
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for issue in &report.issues {
        let finding = &issue.finding;
        *counts.entry(finding.rule).or_default() += 1;
        let _ = writeln!(
            out,
            "{} [{}] {}: {}\n        at {} ({} profiles, e.g. {})",
            issue.module,
            finding.rule,
            finding.element.as_deref().unwrap_or(&finding.tag),
            finding.message,
            finding.key,
            issue.profiles.len(),
            issue.profiles.first().map_or("", String::as_str),
        );
    }
    for (place, error) in &report.failed {
        let _ = writeln!(out, "FAIL {place}: {error}");
    }
    let _ = writeln!(
        out,
        "\n{} profiles, {} surfaces, {} popovers checked; {in_source} in source, {} in the running trees",
        report.profiles,
        report.surfaces,
        report.popovers,
        report.issues.len()
    );
    for (rule, count) in counts {
        let _ = writeln!(out, "  {count:>5}  {rule}");
    }
    out
}

fn format_profiles_doctor_report(
    report: &mesh_core_shell::harness::ProfilesDoctorReport,
) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for entry in &report.profiles {
        let mark = if entry.passed { "ok  " } else { "FAIL" };
        let summary = entry
            .variants
            .iter()
            .map(|variant| {
                format!(
                    "{}: {}/{} roots",
                    variant.hour_cycle, variant.visible_roots, variant.root_count
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "{mark} {:<18} ({summary})", entry.profile);
        for variant in &entry.variants {
            if variant.passed {
                continue;
            }
            if let Some(error) = &variant.error {
                let _ = writeln!(out, "       [{}] error: {error}", variant.hour_cycle);
            }
            if let Some(reason) = &variant.recovery_reason {
                let _ = writeln!(out, "       [{}] recovery: {reason}", variant.hour_cycle);
            }
            if variant.root_count == 0
                && variant.recovery_reason.is_none()
                && variant.error.is_none()
            {
                let _ = writeln!(
                    out,
                    "       [{}] no root components mounted",
                    variant.hour_cycle
                );
            }
            for surface in &variant.error_placeholders {
                let _ = writeln!(
                    out,
                    "       [{}] error placeholder: {surface}",
                    variant.hour_cycle
                );
            }
            for issue in &variant.template_errors {
                let _ = writeln!(
                    out,
                    "       [{}] template error ({} / {}): {}",
                    variant.hour_cycle, issue.module_id, issue.instance_id, issue.message
                );
            }
            for issue in &variant.runtime_errors {
                let _ = writeln!(
                    out,
                    "       [{}] runtime error ({} / {}): {}",
                    variant.hour_cycle, issue.module_id, issue.instance_id, issue.message
                );
            }
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "{} passed, {} failed ({} profiles checked)",
        report.passed,
        report.failed,
        report.profiles.len()
    );
    out
}

#[derive(Debug, PartialEq, serde::Serialize)]
struct ContractDefaultWarning {
    interface: String,
    field: String,
    #[serde(rename = "type")]
    field_type: String,
}

/// Required state fields without a contract `default`, sorted by interface
/// and field. A contract that does not compile is reported by graph
/// diagnostics, not here.
fn contract_default_warnings<'a>(
    contracts: impl IntoIterator<Item = (&'a String, &'a mesh_core_service::InterfaceContract)>,
) -> Vec<ContractDefaultWarning> {
    let mut warnings = contracts
        .into_iter()
        .filter_map(|(interface, contract)| {
            let compiled = contract
                .compile(mesh_core_service::DeclarationProvenance::unknown())
                .ok()?;
            Some(
                compiled
                    .state_fields_without_default()
                    .into_iter()
                    .map(|field| ContractDefaultWarning {
                        interface: interface.clone(),
                        field: field.name.clone(),
                        field_type: field.type_expr.to_string(),
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect::<Vec<_>>();
    warnings.sort_by(|a, b| (&a.interface, &a.field).cmp(&(&b.interface, &b.field)));
    warnings
}

fn format_contract_default_warnings(warnings: &[ContractDefaultWarning]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for warning in warnings {
        let _ = writeln!(
            out,
            "warning: {} state field '{}' ({}) has no default; consumers read nil before the first publication. Declare a \"default\", or type it '{}?' if nil means unknown",
            warning.interface, warning.field, warning.field_type, warning.field_type
        );
    }
    let _ = writeln!(
        out,
        "{} required state field{} without a default",
        warnings.len(),
        if warnings.len() == 1 { "" } else { "s" }
    );
    out
}

fn format_grain_report(report: &mesh_core_module::package::GrainReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let kinds = report
        .kinds
        .iter()
        .map(|(kind, count)| format!("{count} {kind}"))
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(out, "{} modules: {kinds}", report.modules);

    let _ = writeln!(
        out,
        "\nModules with one consumer ({}): candidates to fold into that consumer",
        report.single_consumer.len()
    );
    for entry in &report.single_consumer {
        let _ = writeln!(
            out,
            "  {:<40} {:<10} used only by {}",
            entry.module, entry.kind, entry.consumer
        );
    }

    let ui_lines: usize = report.ui_rooting.iter().map(|module| module.lines).sum();
    let _ = writeln!(
        out,
        "\nUI modules by rooting compositions ({ui_lines} lines in all):"
    );
    for (count, modules, lines) in report.rooting_histogram() {
        let share = if ui_lines == 0 {
            0.0
        } else {
            lines as f64 * 100.0 / ui_lines as f64
        };
        let _ = writeln!(
            out,
            "  rooted by {count:<2} {modules:>4} modules {lines:>7} lines ({share:.0}%)"
        );
    }
    if let Some((median, max)) = report.single_shell_capabilities() {
        let _ = writeln!(
            out,
            "\nCapabilities requested by single-shell UI modules: median {median}, max {max}"
        );
    }
    let mut widest = report
        .ui_rooting
        .iter()
        .filter(|module| module.capabilities > 0)
        .collect::<Vec<_>>();
    widest.sort_by(|left, right| {
        right
            .capabilities
            .cmp(&left.capabilities)
            .then_with(|| left.module.cmp(&right.module))
    });
    for module in widest.iter().take(10) {
        let _ = writeln!(
            out,
            "  {:<40} {:>3} capabilities, rooted by {}",
            module.module,
            module.capabilities,
            module.compositions.len()
        );
    }

    let _ = writeln!(out, "\nDomain interfaces read without the domain model:");
    let mut domains = report.domains.iter().collect::<Vec<_>>();
    domains.sort_by(|left, right| {
        right
            .without_model
            .len()
            .cmp(&left.without_model.len())
            .then_with(|| left.interface.cmp(&right.interface))
    });
    for domain in domains {
        let model = if domain.models.is_empty() {
            "no model".to_string()
        } else {
            format!("model {}", domain.models.join(", "))
        };
        let _ = writeln!(
            out,
            "  {:<28} {:>3} of {:>3} UI readers ({model})",
            domain.interface,
            domain.without_model.len(),
            domain.readers.len()
        );
    }
    out
}

/// `mesh-shell test [<module dir or id>...] [--filter <text>] [--json]
/// [--update-images]`: run
/// each module's `tests/**/*.test.luau` in a private headless shell. With no
/// target outside a module directory, every module in the graph with a
/// `tests/` directory runs.
fn cmd_test(args: &[String]) {
    let mut targets = Vec::new();
    let mut filter = None;
    let mut json = false;
    let mut update_images = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--filter" => {
                filter = Some(
                    args.next()
                        .cloned()
                        .unwrap_or_else(|| exit_error("--filter needs a value")),
                )
            }
            "--json" => json = true,
            "--update-images" => update_images = true,
            other if other.starts_with('-') => exit_error(format!("unknown test flag: {other}")),
            target => targets.push(target.to_string()),
        }
    }
    if let Some(config) = std::env::var_os("MESH_TEST_FONTCONFIG_FILE").filter(|p| !p.is_empty()) {
        // SAFETY: command dispatch is single-threaded and no font manager exists yet.
        unsafe { std::env::set_var("FONTCONFIG_FILE", config) };
    }
    if update_images {
        // SAFETY: set before any test runs and before the harness starts threads.
        unsafe { std::env::set_var(mesh_core_shell::harness::UPDATE_IMAGES_ENV, "1") };
    }
    let graph_path = test_graph_path();
    let modules: Vec<(String, std::path::PathBuf)> =
        if targets.is_empty() && !std::path::Path::new("module.json").is_file() {
            tested_modules(&graph_path)
        } else {
            if targets.is_empty() {
                targets.push(".".into());
            }
            targets
                .iter()
                .map(|target| test_target(&graph_path, target))
                .collect()
        };

    let mut failed = 0usize;
    let mut passed = 0usize;
    let mut results_measured = false;
    let mut results = Vec::new();
    for (module_id, module_dir) in &modules {
        let reports = mesh_core_shell::harness::run_module_tests(
            &graph_path,
            module_dir,
            module_id,
            filter.as_deref(),
        );
        if reports.is_empty() && !json {
            println!("{module_id}: no tests (add tests/*.test.luau)");
        }
        for report in &reports {
            if let Some(error) = &report.error {
                failed += 1;
                if !json {
                    println!("FAIL {module_id} {}: {error}", report.file.display());
                }
            }
            for outcome in &report.outcomes {
                if outcome.passed {
                    passed += 1;
                } else {
                    failed += 1;
                }
                if !json {
                    let mark = if outcome.passed { "ok  " } else { "FAIL" };
                    println!(
                        "{mark} {module_id} {} › {} ({:.0} ms)",
                        report.file.display(),
                        outcome.name,
                        outcome.millis
                    );
                    if let Some(message) = &outcome.message {
                        for line in message.lines() {
                            println!("       {line}");
                        }
                    }
                    results_measured |= !outcome.measurements.is_empty();
                    for measurement in &outcome.measurements {
                        println!("       {}", describe_measurement(measurement));
                    }
                }
            }
        }
        results.push(serde_json::json!({ "module": module_id, "files": reports }));
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "run": test_run_metadata(),
                "passed": passed,
                "failed": failed,
                "modules": results,
            }))
            .unwrap_or_default()
        );
    } else {
        println!();
        println!("{passed} passed, {failed} failed");
        if results_measured {
            println!(
                "measurements: {} build; compare them only against the same build and machine",
                env!("MESH_BUILD_PROFILE")
            );
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
}

/// What a measurement depends on: the build and the machine it ran on.
fn test_run_metadata() -> serde_json::Value {
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("model name"))
                .and_then(|rest| rest.split_once(':'))
                .map(|(_, model)| model.trim().to_string())
        });
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    serde_json::json!({
        "build_profile": env!("MESH_BUILD_PROFILE"),
        "version": env!("CARGO_PKG_VERSION"),
        "cpu": cpu,
        "cores": std::thread::available_parallelism().map(usize::from).ok(),
        "started_unix": started,
    })
}

/// One line for a `ui:measure` result: medians, with the range where the
/// runs differ, and the three costliest stages and passes.
fn describe_measurement(measurement: &mesh_core_shell::harness::Measurement) -> String {
    use mesh_core_shell::harness::Spread;
    fn spread(value: Spread, unit: &str, decimals: usize) -> String {
        if value.min == value.max {
            format!("{:.decimals$}{unit}", value.median)
        } else {
            format!(
                "{:.decimals$}{unit} ({:.decimals$}–{:.decimals$})",
                value.median, value.min, value.max
            )
        }
    }
    fn costliest(entries: &std::collections::BTreeMap<String, Spread>) -> Vec<(&str, f64)> {
        let mut entries: Vec<(&str, f64)> = entries
            .iter()
            .map(|(name, spread)| (name.as_str(), spread.median))
            .collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1));
        entries.truncate(3);
        entries
    }
    let stages = costliest(&measurement.stages_ms)
        .into_iter()
        .map(|(stage, ms)| format!("{stage} {ms:.2}"))
        .collect::<Vec<_>>()
        .join(", ");
    let passes = costliest(&measurement.node_visits)
        .into_iter()
        .map(|(pass, visits)| format!("{pass} {visits:.0}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "measure {:?} ×{}: frames {}, render {} [{stages}], node visits {} [{passes}]",
        measurement.label,
        measurement.runs,
        spread(measurement.frames, "", 0),
        spread(measurement.render_ms, " ms", 2),
        spread(measurement.visits, "", 0),
    )
}

/// The module id and directory a `mesh-shell test` target names: a module
/// directory, or a module id in the root graph.
/// The graph tests run against: `MESH_MODULE_GRAPH_PATH`, else the
/// `config/module.json` of the checkout holding the working directory (so a
/// worktree tests its own modules), else the shell's default graph.
fn test_graph_path() -> std::path::PathBuf {
    if std::env::var_os("MESH_MODULE_GRAPH_PATH").is_some_and(|path| !path.is_empty()) {
        return root_module_graph_path();
    }
    std::env::current_dir()
        .ok()
        .and_then(|cwd| {
            cwd.ancestors()
                .map(|dir| dir.join("config/module.json"))
                .find(|graph| graph.is_file())
        })
        .unwrap_or_else(root_module_graph_path)
}

/// Every module in the graph that has a `tests/` directory, by id.
fn tested_modules(graph_path: &std::path::Path) -> Vec<(String, std::path::PathBuf)> {
    let graph = mesh_core_module::package::load_installed_module_graph(graph_path)
        .unwrap_or_else(|error| exit_error(format!("failed to load the module graph: {error}")));
    let mut modules: Vec<_> = graph
        .modules()
        .into_iter()
        .filter_map(|node| {
            let dir = node.manifest_path.parent()?;
            dir.join("tests")
                .is_dir()
                .then(|| (node.id.clone(), dir.to_path_buf()))
        })
        .collect();
    modules.sort();
    if modules.is_empty() {
        exit_error(format!(
            "no module in {} has a tests/ directory",
            graph_path.display()
        ));
    }
    modules
}

fn test_target(graph_path: &std::path::Path, target: &str) -> (String, std::path::PathBuf) {
    let path = std::path::Path::new(target);
    if path.join("module.json").is_file() {
        let manifest = std::fs::read_to_string(path.join("module.json"))
            .unwrap_or_else(|error| exit_error(format!("{target}/module.json: {error}")));
        let manifest: serde_json::Value = serde_json::from_str(&manifest)
            .unwrap_or_else(|error| exit_error(format!("{target}/module.json: {error}")));
        let id = manifest["name"]
            .as_str()
            .unwrap_or_else(|| exit_error(format!("{target}/module.json has no name")))
            .to_string();
        let dir = path
            .canonicalize()
            .unwrap_or_else(|error| exit_error(format!("{target}: {error}")));
        return (id, dir);
    }
    if path.exists() {
        exit_error(format!(
            "{target} is not a module directory (no module.json)"
        ));
    }
    let graph = mesh_core_module::package::load_installed_module_graph(graph_path)
        .unwrap_or_else(|error| exit_error(format!("failed to load the module graph: {error}")));
    let node = graph.module(target).unwrap_or_else(|| {
        exit_error(format!(
            "{target} is neither a module directory nor a module in {}",
            graph_path.display()
        ))
    });
    let dir = node
        .manifest_path
        .parent()
        .unwrap_or_else(|| exit_error(format!("{target} has no module directory")))
        .to_path_buf();
    (target.to_string(), dir)
}

fn cmd_help() {
    println!("mesh-shell - MESH shell framework");
    println!();
    println!("USAGE:");
    println!("  mesh-shell [COMMAND]");
    println!();
    println!("COMMANDS:");
    println!("  start     Start the shell (default)");
    println!("  list      List discovered modules");
    println!("  services  List available service backends");
    println!("  types     Generate artifacts from each typed service contract");
    println!(
        "            [<interface>...] [--out <dir>] [--target <name>]  (default dir: mesh-types)"
    );
    println!(
        "            targets: luau (default), luau-provider, luau-mock, rust, descriptor, docs, typescript"
    );
    println!("  test      Run module component tests (tests/**/*.test.luau) headless");
    println!(
        "            [<module dir or id>...] [--filter <text>] [--json] [--update-images]  (default: the module in ., else every module with tests/)"
    );
    println!("  debug     Toggle the debug overlay on the running shell");
    println!("            subcommands: profiling, tab");
    println!(
        "            render-path [--json]  print whether the running shell paints on the GPU, and why not"
    );
    println!("  focus <surface-id>  Give a visible surface the keyboard (for compositor keybinds)");
    println!("  surface <show|hide|toggle|focus> <surface>");
    println!("            Drive a surface by instance id, module id or alias");
    println!("            (launcher, control-center, settings, ...; for compositor keybinds)");
    println!("  action <surface> <action>");
    println!("            Run an action a module declares, e.g. @island/dynamic-island launcher");
    println!(
        "  automation list     Programs that may use the automation socket, and who is asking"
    );
    println!("            grant <client> [--read-only|--act]   let a program read (default) or");
    println!("                                 also operate the shell");
    println!("            revoke <client>      take its access away");
    println!("  keys help           Toggle the keybind help window");
    println!("  keys hints [show|hide|toggle [surface]]   Control shortcut hints");
    println!("  keys hints-toggle [surface]               Toggle shortcut hints");
    println!("  ipc       Send an IPC command to the running shell (shell:restart restarts");
    println!("            it into the binary on disk)");
    println!("  ipc-socket-path  Print the shell IPC socket path");
    println!("  config    Inspect and edit the settings file");
    println!("            path                 print the active profile/settings file path");
    println!("            show [namespace]     print effective settings, or one namespace");
    println!("            doctor               check the file for values MESH cannot use");
    println!("            eject <module-id>    write a module's effective surface and");
    println!("                                 exposed props, ready to hand-edit");
    println!("            reset <namespace>    drop a namespace's overrides");
    println!("  profile   Manage shell compositions");
    println!("            list                 list profiles (* is active)");
    println!("            create <profile> [composition]");
    println!("                                 create a profile, empty or from a composition");
    println!("            export <profile> --out <file>   save a portable profile to a new file");
    println!("            import <file> [--as <profile>] [--dry-run]");
    println!(
        "                                 check local requirements and create an inactive profile"
    );
    println!("            bundle <profile> --as <@scope/name> --out <directory>");
    println!(
        "                                 create a local shell bundle without installing or publishing it"
    );
    println!("            use <profile>        select the active profile");
    println!("            next                 switch the running shell to the next profile");
    println!("            show [profile]       print a profile");
    println!("            add <profile> <module>  add/enable a frontend instance");
    println!("            enable|disable <profile> <module#instance>");
    println!("            remove <profile> <module#instance>");
    println!("            set <profile> <namespace> <json>  set scoped preferences");
    println!("            unset <profile> <namespace>      clear scoped preferences");
    println!("            prune <profile>      drop overrides the composition no longer has");
    println!("  search [<words>...] [--kind <kind>]  Find modules in the public library");
    println!("  info <module>  What a library module is, needs and asks for");
    println!("  install   Install a module or composition from the library, a path or a git URL");
    println!("  update    Update locked modules to their source's current revision");
    println!("            [<module-id>|--all] [--dry-run] [--keep|--replace]");
    println!("  sign      Sign <module-dir> --key-id <id> --key <private.der>");
    println!("  rollback  Restore the previous lock generation [<generation>]");
    println!("  gc        Delete stored module generations nothing can roll back to [--dry-run]");
    println!("  uninstall Remove a module [--force]");
    println!("  permissions <module>  List what a module may do, in plain language");
    println!("  module fork <id> [--as <new-id>]  Copy a module into a tracked fork and use it");
    println!("  module diff <fork-id>    Show upstream and local changes since the fork synced");
    println!("  module rebase <fork-id>  Merge upstream changes into the fork");
    println!("  module forks             List tracked forks and whether upstream moved");
    println!("  lock      Lock the session (the running shell shows its lock screen)");
    println!("            verify   recompute module digests and report local edits");
    println!(
        "            flags: --dry-run, --available-only, --profile <id>, --allow-elevated, --allow-high"
    );
    println!("  status    Show shell status");
    println!("  doctor --health [--json]     Health of every active module of the running shell:");
    println!("                               state, reason, missing dependencies and the fix");
    println!("  doctor --grain [--json]  Report how modules are cut: single-consumer modules,");
    println!("            UI modules by rooting compositions, capability counts, and");
    println!("            domain interfaces read without a shared model");
    println!("  doctor --contracts [--json]  Warn about required interface state fields");
    println!("            without a contract default");
    println!(
        "  doctor --accessibility [profile...] [--json]  Check names, roles, focus and contrast of every surface"
    );
    println!("  doctor --profiles [--json]   Boot every shipped profile headless (h23 & h12)");
    println!(
        "  doctor --runtime [--json]    Runtime revision of this binary and the running shell,"
    );
    println!("                               and installed modules that need a newer one");
    println!("            and fail on recovery, error placeholders, or template/runtime errors");
    println!("  resources Inspect the effective host/module resource snapshot");
    println!("            show                 print the complete snapshot (default)");
    println!("            icons|fonts          print one resource chain");
    println!("            coverage             preview semantic and font-script gaps");
    println!("              --font-script <module>:<role>:<script>");
    println!("              --optional-font-script <module>:<role>:<script>");
    println!("            doctor               print structured resource diagnostics");
    println!("  theme     Inspect how themes reach installed modules");
    println!("            coverage [<theme>]   modules the theme tunes, leaves at defaults,");
    println!("                                 or styles through internals (default: active)");
    println!("            tokens <theme> [--mode <mode>]  every composed token, element");
    println!("                                 default, rule and keyframe, resolved");
    println!("  locale    Inspect graph-backed catalogs");
    println!("            list                 list available locales");
    println!("            active               show locale and fallback chain");
    println!("            set <code>           persist a locale selection");
    println!("            set-system           follow the host locale");
    println!("            which <module> <key> show the winning catalog source");
    println!("            missing <module>    list statically used missing keys");
    println!("            extract <module>    print a translator catalog template");
    println!("            doctor              check catalogs and static keys");
    println!("  version [--json]  Print the version and runtime revision");
    println!("  help      Show this help");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keybind_ipc_commands_validate_the_mode_and_target() {
        let command = |input: &str| keys_command(&input.split_whitespace().map(str::to_string).collect::<Vec<_>>());
        assert_eq!(command("help").as_deref(), Some("shell:keys_help"));
        assert_eq!(command("hints").as_deref(), Some("shell:keys_hints"));
        assert_eq!(command("hints-toggle").as_deref(), Some("shell:keys_hints_toggle"));
        assert_eq!(command("hints-toggle @mesh/bar").as_deref(), Some("shell:keys_hints:toggle:@mesh/bar"));
        assert_eq!(command("hints hide @mesh/settings").as_deref(), Some("shell:keys_hints:hide:@mesh/settings"));
        assert!(command("help extra").is_none());
        assert!(command("hints unsupported").is_none());
        assert!(command("hints show @mesh/bar extra").is_none());
        assert!(keys_command(&["hints-toggle".into(), "hide\nshutdown".into()]).is_none());
    }

    #[test]
    fn doctor_checks_backend_fields_in_both_schema_forms() {
        let fields = serde_json::json!({ "wide_spectrum": { "type": "boolean" } });
        for schema in [
            fields.clone(),
            serde_json::json!({ "type": "object", "properties": fields }),
        ] {
            let mut diagnostics = Vec::new();
            diagnose_backend_settings(
                "@test/provider",
                serde_json::json!({ "wide_spectrum": true, "icons": { "use_packs": [] } }),
                &schema,
                &mut diagnostics,
            );
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            diagnose_backend_settings(
                "@test/provider",
                serde_json::json!({ "wide_spectrum": 1, "wide_spectrm": true }),
                &schema,
                &mut diagnostics,
            );
            assert_eq!(diagnostics.len(), 2);
            assert!(diagnostics.iter().all(|d| d.is_error()));
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.suggested_action.contains("wide_spectrum"))
            );
        }
    }

    #[test]
    fn health_report_lists_each_record_with_its_fix_and_fails_on_unavailable() {
        let healthy = serde_json::json!({ "active_modules": 12, "modules": [], "interfaces": [] });
        assert_eq!(
            format_health_doctor_report(&healthy),
            "All 12 active modules are healthy.\n"
        );
        assert!(!health_report_has_unavailable(&healthy));

        let degraded = serde_json::json!({
            "active_modules": 12,
            "modules": [{
                "module_id": "@mesh/mpris-media", "state": "degraded", "recoverable": true,
                "reason": "'playerctl' was not found on PATH",
                "fix_suggestion": "Install 'playerctl' (arch: playerctl)",
                "missing": [{ "kind": "binary", "name": "playerctl", "optional": true }],
                "degraded_features": ["seek"],
            }],
            "interfaces": [],
        });
        let text = format_health_doctor_report(&degraded);
        assert!(text.starts_with("1 of 12 active modules are not healthy:"), "{text}");
        assert!(text.contains("@mesh/mpris-media — degraded\n"), "{text}");
        assert!(text.contains("  missing optional binary: playerctl\n"), "{text}");
        assert!(text.contains("  not working: seek\n"), "{text}");
        assert!(text.contains("  fix: Install 'playerctl' (arch: playerctl)\n"), "{text}");
        assert!(!health_report_has_unavailable(&degraded));

        let unavailable = serde_json::json!({
            "active_modules": 12,
            "modules": [{
                "module_id": "@mesh/pipewire-audio", "state": "unavailable",
                "recoverable": false, "reason": "quarantined", "missing": [],
                "degraded_features": [],
            }],
            "interfaces": [{
                "interface": "mesh.audio", "provider_id": "@mesh/pipewire-audio",
                "state": "unavailable", "reason": "quarantined",
            }],
        });
        let text = format_health_doctor_report(&unavailable);
        assert!(
            text.contains("unavailable (until MESH restarts or its configuration changes)"),
            "{text}"
        );
        assert!(
            text.contains("  mesh.audio — unavailable (provider @mesh/pipewire-audio): quarantined\n"),
            "{text}"
        );
        assert!(health_report_has_unavailable(&unavailable));
    }

    #[test]
    fn grain_report_text_names_each_section() {
        use mesh_core_module::package::{GrainConsumer, GrainDomain, GrainReport, GrainUiModule};
        let report = GrainReport {
            modules: 3,
            kinds: [("ui".to_string(), 2), ("interface".to_string(), 1)].into(),
            single_consumer: vec![GrainConsumer {
                module: "@t/clock-widget".into(),
                kind: "ui".into(),
                consumer: "@t/bar".into(),
            }],
            ui_rooting: vec![GrainUiModule {
                module: "@t/bar".into(),
                compositions: vec!["@t/desk".into()],
                lines: 120,
                capabilities: 4,
            }],
            domains: vec![GrainDomain {
                interface: "t.audio".into(),
                models: Vec::new(),
                readers: vec!["@t/bar".into()],
                without_model: vec!["@t/bar".into()],
            }],
        };
        let text = format_grain_report(&report);
        assert!(text.contains("3 modules: 1 interface, 2 ui"));
        assert!(text.contains("@t/clock-widget") && text.contains("used only by @t/bar"));
        assert!(text.contains("rooted by 1     1 modules     120 lines (100%)"));
        assert!(text.contains("median 4, max 4"));
        assert!(text.contains("t.audio") && text.contains("1 of   1 UI readers (no model)"));
    }

    #[test]
    fn doctor_contracts_warns_about_required_state_without_a_default() {
        let contract = |state: serde_json::Value| {
            mesh_core_service::parse_compiled_contract(
                "t.audio",
                "1.0",
                &serde_json::json!({ "state": state }),
            )
            .unwrap()
            .to_interface_contract()
        };
        let contracts = [
            (
                "t.audio".to_string(),
                contract(serde_json::json!({
                    "percent": "float",
                    "muted": { "type": "boolean", "default": false },
                    "label": "string?",
                    "source_module": "string"
                })),
            ),
            (
                "t.clean".to_string(),
                contract(serde_json::json!({ "level": { "type": "int", "default": 0 } })),
            ),
        ];
        let warnings = contract_default_warnings(contracts.iter().map(|(name, c)| (name, c)));
        assert_eq!(
            warnings,
            [ContractDefaultWarning {
                interface: "t.audio".into(),
                field: "percent".into(),
                field_type: "float".into(),
            }]
        );
        let text = format_contract_default_warnings(&warnings);
        assert!(text.contains("warning: t.audio state field 'percent' (float) has no default"));
        assert!(text.ends_with("1 required state field without a default\n"));
    }

    #[test]
    fn surface_subcommands_map_to_surface_ipc_commands() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert_eq!(
            surface_ipc_command(&args(&["toggle", "launcher"])).unwrap(),
            "shell:toggle_surface:launcher"
        );
        assert_eq!(
            surface_ipc_command(&args(&["show", "@mesh/settings#default"])).unwrap(),
            "shell:show_surface:@mesh/settings#default"
        );
        assert_eq!(
            surface_ipc_command(&args(&["hide", "bar"])).unwrap(),
            "shell:hide_surface:bar"
        );
        assert_eq!(
            surface_ipc_command(&args(&["focus", "settings"])).unwrap(),
            "shell:focus_surface:settings"
        );
        assert!(surface_ipc_command(&args(&["toggle"])).is_err());
        assert!(surface_ipc_command(&args(&["open", "launcher"])).is_err());
        assert!(surface_ipc_command(&args(&["toggle", " "])).is_err());
    }

    #[test]
    fn action_subcommand_sends_the_action_and_reports_a_refusal() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert_eq!(
            action_ipc_command(&args(&["@island/dynamic-island", "launcher"])).unwrap(),
            "shell:action:@island/dynamic-island:launcher"
        );
        for invalid in [
            &["launcher"][..],
            &["bar", ""],
            &[" ", "launcher"],
            &["bar", "a:b"],
            &["bar", "launcher", "extra"],
        ] {
            assert!(action_ipc_command(&args(invalid)).is_err(), "{invalid:?}");
        }
        assert_eq!(
            parse_action_ack("{\"ok\":true,\"status\":\"invoked\"}\n"),
            Ok(())
        );
        assert_eq!(
            parse_action_ack("{\"ok\":false,\"status\":\"refused\",\"reason\":\"locked\"}"),
            Err("locked".to_string())
        );
        assert!(parse_action_ack("ok\n").is_err());
    }

    #[test]
    fn git_source_splits_an_optional_ref() {
        assert_eq!(
            mesh_core_module::package::parse_git_source(
                "https://example.invalid/widgets.git#v1.2.3",
            )
            .unwrap(),
            (
                "https://example.invalid/widgets.git".to_string(),
                Some("v1.2.3".to_string())
            )
        );
        assert_eq!(
            mesh_core_module::package::parse_git_source("git@host:group/widgets.git").unwrap(),
            ("git@host:group/widgets.git".to_string(), None)
        );
        assert!(
            mesh_core_module::package::parse_git_source("https://example.invalid/widgets.git#")
                .is_err()
        );
    }

    #[test]
    fn profile_switch_ack_requires_matching_committed_profile() {
        let ack = parse_profile_switch_ack(
            r#"{"ok":true,"status":"committed","profile_id":"work","generation":7}"#,
            "work",
        )
        .unwrap();
        assert!(matches!(
            ack,
            ProfileSwitchAck::Committed { generation: 7, .. }
        ));
    }

    #[test]
    fn profile_switch_rejection_is_not_a_restart_fallback() {
        let ack = parse_profile_switch_ack(
            r#"{"ok":false,"status":"rejected","profile_id":"work","generation":3,"reason":"invalid profile"}"#,
            "work",
        )
        .unwrap();
        assert!(matches!(
            ack,
            ProfileSwitchAck::Rejected { reason, .. } if reason == "invalid profile"
        ));
    }

    #[test]
    fn profile_switch_ack_rejects_a_different_profile_generation() {
        let error = parse_profile_switch_ack(
            r#"{"status":"committed","profile_id":"other","generation":9}"#,
            "work",
        )
        .unwrap_err();
        assert!(error.contains("acknowledged profile 'other'"));
    }

    #[test]
    fn a_superseded_profile_switch_names_the_switch_that_replaced_it() {
        let ack = parse_profile_switch_ack(
            r#"{"ok":false,"status":"superseded","profile_id":"work","generation":4,"superseded_by":"home","reason":"superseded by a later switch to 'home'"}"#,
            "work",
        )
        .unwrap();
        assert!(matches!(
            ack,
            ProfileSwitchAck::Superseded { superseded_by, .. } if superseded_by == "home"
        ));
    }

    #[test]
    fn an_ipc_command_stops_waiting_for_a_shell_that_does_not_answer() {
        let socket_path =
            std::env::temp_dir().join(format!("mesh-cli-silent-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let _listener = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        let timeout = std::time::Duration::from_millis(20);
        let result = exchange_ipc_line(&socket_path, "shell:render_path", timeout);
        std::fs::remove_file(&socket_path).unwrap();
        assert!(matches!(
            result,
            Err(IpcCommandError::TimedOut(waited)) if waited == timeout
        ));
    }

    #[test]
    fn ipc_transport_only_classifies_missing_listener_as_absent_shell() {
        assert!(
            IpcCommandError::Connect {
                socket_path: "/tmp/mesh.sock".into(),
                source: io::Error::from(io::ErrorKind::NotFound),
            }
            .is_absent_shell()
        );
        assert!(!IpcCommandError::EmptyResponse.is_absent_shell());
        assert!(
            !IpcCommandError::Receive(io::Error::from(io::ErrorKind::BrokenPipe)).is_absent_shell()
        );
    }

    #[test]
    fn lock_responses_parse_into_the_outcome() {
        assert_eq!(
            parse_lock_ack("{\"ok\":true,\"status\":\"locked\"}\n").unwrap(),
            LockAck::Locked
        );
        assert_eq!(
            parse_lock_ack("{\"ok\":false,\"status\":\"refused\",\"reason\":\"no PAM\"}").unwrap(),
            LockAck::Refused {
                reason: "no PAM".into()
            }
        );
        assert!(parse_lock_ack("ok\n").is_err());
    }

    #[test]
    fn rollback_rejects_an_argument_that_is_not_a_generation() {
        let parse = |args: &[&str]| {
            parse_rollback_generation(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&["3"]), Ok(Some(3)));
        for args in [&["abc"][..], &["v3"], &["--help"], &["-1"], &["3", "4"]] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn a_failed_package_command_leaves_nothing_that_reverts_later_edits() {
        use mesh_core_module::package::{PackageOperation, PackageTransaction};

        let directory = std::env::temp_dir().join(format!(
            "mesh-cli-journal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root_path = directory.join("module.json");
        let profile = directory.join("profiles/desk.json");
        std::fs::create_dir_all(directory.join("modules")).unwrap();
        std::fs::create_dir_all(directory.join("profiles")).unwrap();
        std::fs::write(
            &root_path,
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();
        std::fs::write(&profile, "before").unwrap();
        let journal = directory.join(".mesh-package-transaction.json");
        let edit_and_recover = |edited: &str| {
            assert!(!journal.exists(), "the command must close its journal");
            std::fs::write(&profile, edited).unwrap();
            PackageTransaction::recover(&directory).unwrap();
            assert_eq!(std::fs::read_to_string(&profile).unwrap(), edited);
        };

        std::fs::write(directory.join("mesh.lock"), "not a lock").unwrap();
        let options = update::UpdateOptions::parse(&["--all".to_string()]).unwrap();
        run_update(&root_path, &options).expect_err("a broken lock fails the update");
        edit_and_recover("after update");

        in_package_transaction::<()>(&directory, PackageOperation::Rollback, |transaction| {
            transaction
                .protect_package_state(&root_path, &directory.join("modules"))
                .unwrap();
            Err("rollback failed".into())
        })
        .expect_err("the body's error is returned");
        edit_and_recover("after rollback");

        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// A library module moves to the latest version the index names, and stays
    /// where it is when that one is older.
    #[test]
    fn a_library_module_updates_but_never_downgrades() {
        use mesh_core_module::package::{
            InstallApproval, MeshLock, PackageOperation, PackageOwner, PackageTransaction,
            Registry, module_tree_digest,
        };

        let directory =
            std::env::temp_dir().join(format!("mesh-cli-registry-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let repository = directory.join("repository");
        let config = directory.join("config");
        std::fs::create_dir_all(repository.join("kit")).unwrap();
        std::fs::create_dir_all(config.join("modules")).unwrap();
        let git = |arguments: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.org"])
                .args(arguments)
                .output()
                .unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        git(&["init", "--quiet"]);
        let publish = |version: &str| {
            std::fs::write(
                repository.join("kit/module.json"),
                format!(
                    r#"{{"name":"@me/kit","version":"{version}","mesh":{{"apiVersion":"0.1","kind":"library"}}}}"#
                ),
            )
            .unwrap();
            git(&["add", "-A"]);
            git(&["commit", "--quiet", "-m", version]);
            serde_json::json!({
                "revision": git(&["rev-parse", "HEAD"]),
                "path": "kit",
                "digest": module_tree_digest(&repository.join("kit")).unwrap(),
            })
        };
        let index = config.join("index.json");
        let write_index = |latest: &str, versions: serde_json::Value| {
            std::fs::write(
                &index,
                serde_json::json!({"schemaVersion": 1, "packages": {"@me/kit": {
                    "kind": "library", "repository": repository, "latest": latest,
                    "versions": versions,
                }}})
                .to_string(),
            )
            .unwrap();
        };
        let first = publish("1.0.0");
        write_index("1.0.0", serde_json::json!({"1.0.0": first}));
        let root_path = config.join("module.json");
        std::fs::write(
            &root_path,
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();

        let registry = Registry::load(index.to_str().unwrap(), None).unwrap();
        let plan = registry
            .index
            .plan_install(&registry.location, "@me/kit", &[])
            .unwrap();
        let mut transaction =
            PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        transaction
            .install_registry_plan(&root_path, &plan, None, true, InstallApproval::default())
            .unwrap();
        transaction.commit().unwrap();
        let locked = || {
            MeshLock::from_path(&config.join("mesh.lock"))
                .unwrap()
                .modules["@me/kit"]
                .version
                .clone()
        };
        assert_eq!(locked(), "1.0.0");

        let second = publish("1.1.0");
        write_index(
            "1.1.0",
            serde_json::json!({"1.0.0": first, "1.1.0": second}),
        );
        let options = crate::update::UpdateOptions::parse(&["--all".to_string()]).unwrap();
        run_update(&root_path, &options).unwrap();
        assert_eq!(locked(), "1.1.0");
        assert_eq!(installed_manifests(&root_path)["@me/kit"].version, "1.1.0");

        // An index whose latest release is older than what is installed.
        write_index(
            "1.0.0",
            serde_json::json!({"1.0.0": first, "1.1.0": second}),
        );
        run_update(&root_path, &options).unwrap();
        assert_eq!(locked(), "1.1.0");

        std::fs::create_dir(repository.join("lib")).unwrap();
        std::fs::write(
            repository.join("lib/module.json"),
            r#"{"name":"@me/lib","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        )
        .unwrap();
        std::fs::write(repository.join("kit/module.json"),
            r#"{"name":"@me/kit","version":"2.0.0","mesh":{"apiVersion":"0.1","kind":"library","uses":{"modules":{"@me/lib":"^1"}}}}"#).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "requires lib"]);
        let revision = git(&["rev-parse", "HEAD"]);
        std::fs::write(&index, serde_json::json!({"schemaVersion":1, "packages":{
            "@me/kit":{"kind":"library","repository":repository,"latest":"2.0.0","versions":{
                "2.0.0":{"revision":revision,"path":"kit","digest":module_tree_digest(&repository.join("kit")).unwrap(),"dependencies":{"@me/lib":"^1"}}
            }},
            "@me/lib":{"kind":"library","repository":repository,"latest":"1.0.0","versions":{
                "1.0.0":{"revision":revision,"path":"lib","digest":module_tree_digest(&repository.join("lib")).unwrap()}
            }}
        }}).to_string()).unwrap();
        let dry =
            crate::update::UpdateOptions::parse(&["--all".into(), "--dry-run".into()]).unwrap();
        run_update(&root_path, &dry).unwrap();
        assert_eq!(locked(), "1.1.0");
        assert!(!installed_manifests(&root_path).contains_key("@me/lib"));
        run_update(&root_path, &options).unwrap();
        assert_eq!(locked(), "2.0.0");
        assert_eq!(installed_manifests(&root_path)["@me/lib"].version, "1.0.0");
        let mut transaction =
            PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Rollback)
                .unwrap();
        transaction
            .protect_package_state(&root_path, &config.join("modules"))
            .unwrap();
        crate::update::rollback(
            &root_path,
            &config.join("modules"),
            &config,
            None,
            &mut transaction,
        )
        .unwrap();
        transaction.commit().unwrap();
        assert_eq!(locked(), "1.1.0");
        assert!(!installed_manifests(&root_path).contains_key("@me/lib"));

        crate::update::tests::remove_test_workspace(&directory);
    }

    #[test]
    fn an_automation_grant_only_reads_unless_asked_to_act() {
        let command = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            automation_ipc_command(&args).map(|(command, _)| command)
        };
        assert_eq!(
            command(&["grant", "a"]).unwrap(),
            "shell:automation:grant:a:read"
        );
        assert_eq!(
            command(&["grant", "a", "--act"]).unwrap(),
            "shell:automation:grant:a:all"
        );
        assert_eq!(
            command(&["revoke", "a"]).unwrap(),
            "shell:automation:revoke:a"
        );
        assert!(command(&["grant", "a:all"]).is_err());
        assert!(command(&["grant"]).is_err());
    }

    #[test]
    fn installing_records_version_source_and_digest_in_the_lock() {
        use crate::update::tests::git;
        use mesh_core_module::package::{
            MeshLock, ModuleManifest, ModuleSource, PackageOperation, PackageOwner,
            PackageTransaction,
        };

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let config_dir = std::env::temp_dir().join(format!("mesh-cli-lock-{nonce}"));
        let installed = config_dir.join("modules/example/widget");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(
            installed.join("module.json"),
            r#"{"name":"@example/widget","version":"1.2.3","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        )
        .unwrap();
        std::fs::write(installed.join("main.mesh"), "<template><box/></template>").unwrap();

        let manifest = ModuleManifest::from_path(&installed.join("module.json")).unwrap();
        git(&installed, &["init", "--quiet", "--initial-branch=main"]);
        git(&installed, &["add", "."]);
        git(
            &installed,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--quiet",
                "-m",
                "widget",
            ],
        );
        let url = installed.display().to_string();
        let source = ModuleSource::Git {
            url: url.clone(),
            reference: Some("main".to_string()),
        };
        let mut transaction =
            PackageTransaction::begin(&config_dir, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let root = mesh_core_module::package::RootModuleGraphManifest::from_json_str(
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();
        let revision = transaction
            .stage_git_revision(
                &url,
                Some("main"),
                &transaction.staging_dir().join("checkout"),
            )
            .unwrap();
        let mut lock = MeshLock::new();
        lock.upsert_module(&manifest, &installed, &source, Some(&revision), &[], false)
            .unwrap();
        transaction
            .save_lock(&mut lock, &root, &config_dir.join("modules"))
            .unwrap();
        transaction.commit().unwrap();

        let lock = MeshLock::from_path(&config_dir.join("mesh.lock")).unwrap();
        let entry = &lock.modules["@example/widget"];
        assert_eq!(entry.version, "1.2.3");
        assert_eq!(entry.revision.as_ref(), Some(&revision));
        let snapshot = mesh_core_module::package::ModuleStore::new(config_dir.join(".mesh-store"))
            .unwrap()
            .active_snapshot()
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot.verified_revision("@example/widget"),
            Some(revision.as_str())
        );
        assert!(entry.digest.starts_with("sha256:"));
        assert_eq!(
            entry.source,
            ModuleSource::Git {
                url,
                reference: Some("main".into()),
            }
        );
        assert_eq!(lock.generation, 1);

        crate::update::tests::remove_test_workspace(&config_dir);
    }
}
