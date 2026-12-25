# Obsolete code candidates — 2026-12-25

Scope: the Rust workspace, shipped modules, scripts and local branches at
`fc2162ec9`. Nothing listed here has been removed.

Method: a textual scan. Every `pub` item whose name appears nowhere else in
non-test Rust source is listed, split by whether tests use it. Dependencies are
listed when their crate name appears nowhere in the crate's sources. The scan
does not expand macros or evaluate feature combinations and can be fooled by
trait dispatch, so compile the workspace with all features before and after
each removal.

## Public items nothing references (58)

| File | Items |
| --- | --- |
| `crates/core/extension/module/src/lifecycle.rs` | `should_disable` |
| `crates/core/extension/module/src/manifest/model.rs` | `is_embeddable_component`, `validate_keybinds` |
| `crates/core/extension/module/src/package/content_store.rs` | `active_module_dirs` |
| `crates/core/extension/module/src/package/installed_graph/graph.rs` | `fallback_provider`, `unresolved_backend_requirements`, `declared_extension_points` |
| `crates/core/extension/module/src/package/lock.rs` | `save_exact`, `save_exact_with_store` |
| `crates/core/extension/service/src/contract.rs` | `type_definition` |
| `crates/core/foundation/theme/src/lib.rs` | `tokens_in_group`, `replace_active`, `with_active` |
| `crates/core/frontend/compiler/src/lib.rs` | `build_tree_with_state_selective` |
| `crates/core/frontend/render/src/display_list/mod.rs` | `paint_command_kinds` |
| `crates/core/frontend/render/src/surface/buffer.rs` | `set_pixel` |
| `crates/core/frontend/shell-adapter/src/lib.rs` | `has_reserve`, `lower_batch` |
| `crates/core/presentation/src/lib.rs` | `testing_set_caps_lock`, `coalesce_pointer_moves` |
| `crates/core/runtime/backend/src/lib.rs` | `spawn_backend_service_bounded_with_events_and_queue` |
| `crates/core/runtime/scripting/src/backend/exec_stream.rs` | `drain_lines`, `request_shutdown` |
| `crates/core/runtime/scripting/src/backend/runtime.rs` | `backend_identity_handle` |
| `crates/core/runtime/scripting/src/context/runtime/benchmarks.rs` | `benchmark_template_dependency_gate`, `benchmark_service_payload_marker_probes`, `clear_refs_proxy_cache_for_benchmark`, `apply_element_metrics_eager_for_benchmark`, `clear_cached_self_table_for_benchmark`, `legacy_module_state_mirror_for_benchmark`, `sync_side_channels_for_benchmark`, `old_sync_side_channels_for_benchmark`, `old_sync_state_from_lua_scan_for_benchmark`, `sync_known_globals_with_scalar_gate_for_benchmark`, `old_global_redraw_flag_sync_for_benchmark`, `pending_redraw_for_benchmark`, `old_empty_assigned_globals_drain_for_benchmark`, `pending_assigned_globals_for_benchmark` |
| `crates/core/runtime/scripting/src/context/runtime/context.rs` | `compile_and_execute` |
| `crates/core/runtime/scripting/src/context/state.rs` | `has_proxies`, `unregister_proxy`, `has_proxy` |
| `crates/core/runtime/scripting/src/host_api.rs` | `available_interfaces` |
| `crates/core/runtime/scripting/src/session.rs` | `realm_mut` |
| `crates/core/shell/src/shell/profile.rs` | `presentation_generation`, `ActivationPlan::provider_candidates` (written, never read) |
| `crates/core/ui/animation/src/transform.rs` | `is_paintable` |
| `crates/core/ui/component/src/style.rs` | `LoweredSelector` |
| `crates/core/ui/elements/src/frame.rs` | `semantic_nodes` |
| `crates/core/ui/elements/src/style/resolve/index.rs` | `for_each_candidate_rule` |
| `crates/core/ui/elements/src/style/types.rs` | `style_profile_properties`, `from_token` |
| `crates/core/ui/elements/src/tree.rs` | `clear_mesh_key`, `clear_module_id` |
| `crates/core/ui/icon/src/lib.rs` | `set_default_frontend_bindings`, `remove_default_frontend_bindings`, `set_default_icon_pack`, `remove_default_icon_pack`, `set_default_shell_pack` |

The `benchmark_*` and `*_for_benchmark` helpers may belong to a retired
benchmark; check the gates named in the performance log first.

## Public items only tests reference (196)

Either the tests cover a path production no longer takes, or the item can be
narrowed to `#[cfg(test)]` or the `test-support` feature.

| File | Items |
| --- | --- |
| `crates/core/extension/module/src/manifest/model.rs` | `declared_provides` |
| `crates/core/extension/module/src/package/content_store.rs` | `snapshot_from_lock`, `materialize_snapshot` |
| `crates/core/extension/module/src/package/installed_graph/contributions.rs` | `description_text`, `category_text` |
| `crates/core/extension/module/src/package/installed_graph/graph.rs` | `from_parts`, `visible_theme_tokens`, `backend_modules`, `interface_modules`, `theme_modules`, `icon_modules`, `font_modules`, `language_modules`, `library_modules`, `icon_pack_contributions` |
| `crates/core/extension/module/src/package/lock.rs` | `save_with_store` |
| `crates/core/extension/module/src/package/paths.rs` | `root_module_graph_manifest_path`, `themes_dir` |
| `crates/core/extension/module/src/package/transaction.rs` | `save_profile` |
| `crates/core/extension/service/src/compatibility.rs` | `classification` |
| `crates/core/extension/service/src/contract.rs` | `normalize_state` |
| `crates/core/foundation/capability/src/lib.rs` | `granted_ids` |
| `crates/core/foundation/diagnostics/src/lib.rs` | `record_handler_error` |
| `crates/core/foundation/locale/src/lib.rs` | `resolve_with`, `resolve_with`, `prepare_module_catalog_snapshot`, `load_module_translations` |
| `crates/core/foundation/resources/src/font.rs` | `coverage_for` |
| `crates/core/foundation/resources/src/frozen_font.rs` | `face_id` |
| `crates/core/foundation/resources/src/lib.rs` | `cancel_active`, `validate_font_face`, `from_icon_dirs` |
| `crates/core/foundation/theme/src/lib.rs` | `default_source`, `tokens_mut`, `provenance_for`, `load_theme_from_source` |
| `crates/core/foundation/theme/src/transport.rs` | `prepare_snapshot` |
| `crates/core/frontend/compiler/src/lib.rs` | `build_preview_tree`, `build_preview_tree_with_state` |
| `crates/core/frontend/render/src/display_list/mod.rs` | `update_at_for_retained_generation`, `update_with_dirty_nodes`, `update_for_retained_generation`, `backdrop_filter_regions` |
| `crates/core/frontend/render/src/display_list/types.rs` | `scroll_scopes`, `device_rects`, `device_damage_for_buffer` |
| `crates/core/frontend/render/src/gpu.rs` | `supports_dmabuf_export`, `read_back` |
| `crates/core/frontend/render/src/gpu/upload_probe.rs` | `texels` |
| `crates/core/frontend/render/src/parley_adapter.rs` | `shape_text_evidence` |
| `crates/core/frontend/render/src/prepared_scene.rs` | `preparation_metrics` |
| `crates/core/frontend/render/src/render_object.rs` | `update_for_retained_generation`, `update_for_retained_dirty_nodes`, `update_for_retained_dirty_node_refs` |
| `crates/core/frontend/render/src/scene_thread.rs` | `wait_completed` |
| `crates/core/frontend/render/src/surface/crossfade.rs` | `retained_bytes` |
| `crates/core/frontend/render/src/surface/painter.rs` | `with_paint_backend`, `paint_backend_snapshot`, `clear_painter_diagnostics` |
| `crates/core/frontend/render/src/surface/painter/tree.rs` | `render_tree`, `render_selected_display_list_regions_for_module`, `render_selected_display_list_for_module_with_attribution`, `render_selected_display_list_regions_for_module_with_attribution` |
| `crates/core/frontend/runtime/src/service.rs` | `seed_service_state`, `apply_service_update`, `apply_service_update_with_name_and_fingerprint`, `script_events_to_requests`, `context_shell_requests` |
| `crates/core/frontend/shell-adapter/src/lib.rs` | `from_host_requests`, `from_host_requests_at`, `from_typed_effects`, `extend_host_requests`, `extend_typed_effects`, `lower_frame` |
| `crates/core/platform/wayland/src/lib.rs` | `with_command`, `with_timeout` |
| `crates/core/presentation/src/lib.rs` | `testing_set_async_scenes`, `testing_complete_scene`, `testing_set_window_states`, `testing_report_configured_sizes`, `testing_set_compositor_size`, `testing_set_surface_frame_pending`, `testing_set_surface_buffer_backpressured`, `testing_surface_outputs`, `testing_surface_output_generation`, `testing_set_surface_missing`, `testing_fail_next_configure`, `testing_fail_next_popup_configure`, `testing_fail_next_present_allocation`, `testing_popup_config`, `testing_destroyed_popups`, `testing_destroyed_surfaces`, `testing_presented_surfaces`, `testing_presented_damage`, `testing_surface_state_commits`, `testing_push_close_request`, `testing_push_dismissed_popup`, `testing_push_surface_closed`, `testing_push_connection_lost`, `testing_push_event`, `testing_text_input_enter`, `testing_text_input_leave`, `testing_text_input_preedit`, `testing_text_input_commit`, `testing_text_input_delete`, `testing_text_input_done`, `testing_text_input_state`, `testing_surface_configs`, `testing_set_session_lock_supported`, `testing_answer_session_lock`, `testing_lock_indicator`, `testing_unlock_count`, `testing_completed_frames`, `testing_set_input_output`, `testing_set_outputs`, `testing_set_focus_grab_deadline`, `testing_set_frame_callback_deadline`, `testing_keyboard_focus_requests`, `set_layer_namespace_suffix` |
| `crates/core/runtime/backend/src/lib.rs` | `register_call`, `spawn_backend_service`, `spawn_backend_service_bounded` |
| `crates/core/runtime/scripting/src/backend/runtime.rs` | `new_with_storage_root`, `pending_task_count`, `run_stream_batch`, `public_function_names` |
| `crates/core/runtime/scripting/src/context/runtime/benchmarks.rs` | `environment_for_test`, `service_payload_marker_for_test`, `has_user_global_key_for_test`, `pending_side_channels_for_test`, `call_lua_function_without_sync_for_test` |
| `crates/core/runtime/scripting/src/context/runtime/context.rs` | `budget_counters`, `set_i18n_translations`, `set_i18n_translator`, `compile_and_execute_component` |
| `crates/core/runtime/scripting/src/context/runtime/lifecycle.rs` | `call_render_lifecycle` |
| `crates/core/runtime/scripting/src/context/runtime/state.rs` | `service_context_generation`, `service_payload_generation`, `apply_element_metrics`, `apply_element_metrics_with_fingerprint`, `set_member_state_if_changed_ref`, `tracked_fields_for_service`, `public_field_names`, `public_function_names` |
| `crates/core/runtime/scripting/src/context/runtime/tasks.rs` | `pending_task_count` |
| `crates/core/runtime/scripting/src/context/state.rs` | `set_host_value`, `register_proxy` |
| `crates/core/runtime/scripting/src/session.rs` | `require_capability`, `is_initialized`, `for_generation` |
| `crates/core/shell/src/shell/mod.rs` | `popover_surface_relationships` |
| `crates/core/shell/src/shell/replay_hooks.rs` | `run_replay_driver`, `clamp_to_replay_wake` |
| `crates/core/surface-config/src/lib.rs` | `resolve_frontend_module_settings` |
| `crates/core/surface-policy/src/outputs.rs` | `VALUES` |
| `crates/core/ui/animation/src/box_shadow.rs` | `parse_box_shadow` |
| `crates/core/ui/animation/src/transition.rs` | `step_node_with_policy` |
| `crates/core/ui/component/src/lib.rs` | `json_to_prop_value` |
| `crates/core/ui/elements/src/attributes.rs` | `get_value_by_name`, `contains_name` |
| `crates/core/ui/elements/src/composition.rs` | `dynamic_heap_bytes` |
| `crates/core/ui/elements/src/frame.rs` | `up_to`, `capture_dirty` |
| `crates/core/ui/elements/src/interaction_contract.rs` | `is_inert`, `can_target` |
| `crates/core/ui/elements/src/layout/mod.rs` | `is_clean`, `compute_incremental` |
| `crates/core/ui/elements/src/layout/producer.rs` | `total_node_count`, `unrounded_layout` |
| `crates/core/ui/elements/src/style/resolve/declaration.rs` | `apply_declarations_with_diagnostics` |
| `crates/core/ui/elements/src/style/resolve/index.rs` | `rules_for_state_bit` |
| `crates/core/ui/elements/src/style/resolve/node.rs` | `resolve_node_style`, `resolve_node_style_for_module`, `resolve_node_style_for_module_indexed`, `resolve_node_style_for_module_indexed_with_inline_style`, `resolve_node_style_with_diagnostics`, `resolve_node_style_with_diagnostics_for_module_indexed` |
| `crates/core/ui/elements/src/style/resolve/subtree.rs` | `restyle_subtree_for_ids` |
| `crates/core/ui/elements/src/style/resolve/value.rs` | `resolve_value` |
| `crates/core/ui/elements/src/style/types.rs` | `has_paint_only_animation`, `has_layer_effect_animation`, `has_layout_affecting_animation` |
| `crates/core/ui/elements/src/tree.rs` | `shares_allocation_with`, `set_module_id` |
| `crates/core/ui/icon/src/fallback.rs` | `NAME` |
| `crates/core/ui/icon/src/lib.rs` | `resolve_icon`, `replace_default_bindings` |
| `crates/core/ui/interaction/src/behavior.rs` | `with_ctrl`, `with_shift`, `with_alt`, `with_meta` |
| `crates/core/ui/interaction/src/frame.rs` | `phase_stamp`, `is_publishable` |
| `crates/core/ui/interaction/src/transaction.rs` | `claim_scroll` |
| `crates/tools/lsp/src/diagnostics.rs` | `from_document` |
| `crates/tools/lsp/src/module_registry.rs` | `discover` |

## Dependencies no source file names

| Crate | Dependency |
| --- | --- |
| `mesh-core-module` | `tracing` |
| `mesh-core-service` | `tokio` |
| `mesh-core-theme` | `tracing` |
| `mesh-core-component` | `tracing` |
| `mesh-core-surface-config` | `tracing` |
| `mesh-core-scripting` | `mesh-core-config` |
| `mesh-core-interaction` | `mesh-core-module` |
| `mesh-core-shell` | `mesh-core-frontend-abi`, `mesh-core-expression`, `bitflags`, `slotmap` |
| `mesh-tools-cli` | `mesh-core-diagnostics`, `tokio` |

## Renderer experiments outside the default build

- Features `renderer-parley`, `renderer-anyrender`, `renderer-vello-encoding`,
  `renderer-taffy` and `renderer-libraries` of `mesh-core-render`, with
  `proof.rs`, `parley_adapter.rs`, `anyrender_adapter.rs` and
  `library_adapters.rs`.
- Items kept alive by `allow(dead_code)`: the `PaintBackend` trait,
  `PainterCommand`, `PainterPathElement`, `PainterFilter`,
  `UnsupportedPainterFeature`, `with_paint_backend`, `painter_diagnostics`, and
  the `render_clipped*` functions of `painter/text.rs`.

## Modules nothing else refers to

`catppuccin-mocha`, `glossy-glass` and `tokyo-night` themes. Users can still
select them, and the stylesheet of `tokyo-night` is embedded with
`include_str!`, so these are a product decision rather than dead code.

## Repository leftovers

- About 25 local branches have no commit that `main` lacks. List them with
  `git branch --merged main`.
- Worktrees of finished efforts: `compscan`, `gpu-gates`, `lane-2b`,
  `lane-3-base`, `lane-6a`, `p6-validation`. Check each for uncommitted work.
- The backlog runner scripts in `scripts/` were last changed on 2026-12-03.
