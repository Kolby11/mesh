use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::Write,
    os::unix::net::UnixStream,
    rc::Rc,
    sync::Arc,
};

use pipewire::{
    self as pw,
    proxy::{Listener, ProxyT},
    spa::support::system::IoFlags,
    types::ObjectType,
};

use super::{
    exec_stream::{StreamEvent, StreamEventKind, StreamHandle, StreamState},
    host_sources::{finish, spawn_source},
};

type Objects = HashMap<u32, (Box<dyn ProxyT>, Box<dyn Listener>)>;
const MAX_OBJECTS: usize = 512;

pub(super) fn spawn(
    state: &Arc<StreamState>,
    state_changes: bool,
) -> std::io::Result<StreamHandle> {
    let (reader, writer) = UnixStream::pair()?;
    spawn_source(
        state,
        "pipewire".into(),
        "default",
        move |state, stream, stop| async move {
            // Dropping this future closes the socket and wakes the native loop too.
            let mut writer = writer;
            let worker_state = state.clone();
            let worker_stream = stream.clone();
            let mut worker = tokio::task::spawn_blocking(move || {
                run(worker_state, worker_stream, reader, state_changes)
            });
            let result = tokio::select! {
                result = &mut worker => result,
                _ = stop => {
                    let _ = writer.write_all(&[1]);
                    worker.await
                }
            };
            let failure = match result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(error) => Some(error.to_string()),
            };
            finish(&state, stream, failure);
        },
    )
}

fn emit(state: &StreamState, stream: &StreamHandle, event: &str, id: u32) {
    state.push_event(StreamEvent {
        stream: stream.clone(),
        kind: StreamEventKind::Line(serde_json::json!({ "event": event, "id": id }).to_string()),
    });
}

fn activity_changed(
    previous: &Cell<Option<bool>>,
    mask: pw::node::NodeChangeMask,
    running: bool,
) -> bool {
    // The initial info is covered by "added". A param or volume update can
    // repeat the current state without changing the node's activity.
    mask.contains(pw::node::NodeChangeMask::STATE)
        && previous
            .replace(Some(running))
            .is_some_and(|was| was != running)
}

fn run(
    state: Arc<StreamState>,
    stream: StreamHandle,
    stop: UnixStream,
    state_changes: bool,
) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|error| error.to_string())?;
    let weak = mainloop.downgrade();
    let _stop =
        mainloop
            .loop_()
            .add_io(stop, IoFlags::IN | IoFlags::HUP | IoFlags::ERR, move |_| {
                if let Some(mainloop) = weak.upgrade() {
                    mainloop.quit();
                }
            });
    let context =
        pw::context::ContextRc::new(&mainloop, None).map_err(|error| error.to_string())?;
    let core = context
        .connect_rc(None)
        .map_err(|error| error.to_string())?;
    let failure = Rc::new(RefCell::new(None));
    let failed = failure.clone();
    let weak = mainloop.downgrade();
    let started_state = state.clone();
    let started_stream = stream.clone();
    let _core = core
        .add_listener_local()
        .info(move |_| {
            started_state.push_event(StreamEvent {
                stream: started_stream.clone(),
                kind: StreamEventKind::Started,
            })
        })
        .error(move |id, _, _, message| {
            if id == 0 {
                *failed.borrow_mut() = Some(message.to_string());
                if let Some(mainloop) = weak.upgrade() {
                    mainloop.quit();
                }
            }
        })
        .register();
    let registry = core.get_registry_rc().map_err(|error| error.to_string())?;
    let weak_registry = registry.downgrade();
    let objects: Rc<RefCell<Objects>> = Rc::default();
    let added = objects.clone();
    let removed = objects.clone();
    let remove_state = state.clone();
    let remove_stream = stream.clone();
    let failed = failure.clone();
    let weak = mainloop.downgrade();
    let _registry = registry
        .add_listener_local()
        .global(move |global| {
            if !matches!(global.type_, ObjectType::Node | ObjectType::Metadata) {
                return;
            }
            if added.borrow().len() >= MAX_OBJECTS {
                *failed.borrow_mut() = Some("PipeWire object limit reached".into());
                if let Some(mainloop) = weak.upgrade() {
                    mainloop.quit();
                }
                return;
            }
            let Some(registry) = weak_registry.upgrade() else {
                return;
            };
            let id = global.id;
            let event_state = state.clone();
            let event_stream = stream.clone();
            let object: Result<(Box<dyn ProxyT>, Box<dyn Listener>), pw::Error> = match global.type_
            {
                ObjectType::Node => registry.bind::<pw::node::Node, _>(global).map(|node| {
                    let mut builder = node.add_listener_local();
                    if state_changes {
                        let state = event_state.clone();
                        let stream = event_stream.clone();
                        let previous = Cell::new(None);
                        builder = builder.info(move |info| {
                            let running = matches!(info.state(), pw::node::NodeState::Running);
                            if activity_changed(&previous, info.change_mask(), running) {
                                emit(&state, &stream, "node-state", id);
                            }
                        });
                    }
                    let listener = builder
                        .param(move |_, _, _, _, _| {
                            emit(&event_state, &event_stream, "node-params", id)
                        })
                        .register();
                    node.subscribe_params(&[pw::spa::param::ParamType::Props]);
                    (
                        Box::new(node) as Box<dyn ProxyT>,
                        Box::new(listener) as Box<dyn Listener>,
                    )
                }),
                ObjectType::Metadata => {
                    registry
                        .bind::<pw::metadata::Metadata, _>(global)
                        .map(|metadata| {
                            let listener = metadata
                                .add_listener_local()
                                .property(move |_, _, _, _| {
                                    emit(&event_state, &event_stream, "metadata", id);
                                    0
                                })
                                .register();
                            (
                                Box::new(metadata) as Box<dyn ProxyT>,
                                Box::new(listener) as Box<dyn Listener>,
                            )
                        })
                }
                _ => unreachable!(),
            };
            match object {
                Ok(object) => {
                    added.borrow_mut().insert(id, object);
                    emit(&state, &stream, "added", id);
                }
                Err(error) => {
                    *failed.borrow_mut() = Some(error.to_string());
                    if let Some(mainloop) = weak.upgrade() {
                        mainloop.quit();
                    }
                }
            }
        })
        .global_remove(move |id| {
            if removed.borrow_mut().remove(&id).is_some() {
                emit(&remove_state, &remove_stream, "removed", id);
            }
        })
        .register();
    mainloop.run();
    let result = failure.borrow_mut().take().map_or(Ok(()), Err);
    result
}

#[derive(Default, Clone)]
struct NodeSnapshot {
    id: u32,
    name: String,
    description: String,
    nick: String,
    media_class: String,
    app_name: String,
    media_name: String,
    mute: Option<bool>,
    volume: Option<f64>,
    channel_volumes: Vec<f64>,
}

fn parse_props_pod(pod: &pw::spa::pod::Pod) -> (Option<bool>, Option<f64>, Vec<f64>) {
    use pw::spa::pod::{Value, ValueArray, deserialize::PodDeserializer};
    let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_any_from(pod.as_bytes()) else {
        return (None, None, Vec::new());
    };
    let mut mute = None;
    let mut scalar_volume = None;
    let mut channel_volumes = Vec::new();
    for prop in obj.properties {
        match prop.key {
            pw::spa::sys::SPA_PROP_mute => {
                if let Value::Bool(b) = prop.value {
                    mute = Some(b);
                }
            }
            pw::spa::sys::SPA_PROP_volume => {
                if let Value::Float(v) = prop.value {
                    scalar_volume = Some(f64::from(v.max(0.0)).cbrt());
                }
            }
            pw::spa::sys::SPA_PROP_channelVolumes => {
                if let Value::ValueArray(ValueArray::Float(vols)) = prop.value {
                    channel_volumes = vols
                        .into_iter()
                        .map(|v| f64::from(v.max(0.0)).cbrt())
                        .collect();
                }
            }
            _ => {}
        }
    }
    let volume = if !channel_volumes.is_empty() {
        Some(channel_volumes.iter().sum::<f64>() / channel_volumes.len() as f64)
    } else {
        scalar_volume
    };
    (mute, volume, channel_volumes)
}

fn serialize_props_pod(properties: Vec<pw::spa::pod::Property>) -> Result<Vec<u8>, String> {
    use pw::spa::pod::{Object, Value, serialize::PodSerializer};
    let obj = Value::Object(Object {
        type_: pw::spa::sys::SPA_TYPE_OBJECT_Props,
        id: pw::spa::sys::SPA_PARAM_Props,
        properties,
    });
    let (cursor, _) = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &obj)
        .map_err(|error| format!("failed to serialize PipeWire props: {error:?}"))?;
    Ok(cursor.into_inner())
}

fn parse_default_name(value: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(value)
        .ok()
        .and_then(|json| json.get("name")?.as_str().map(str::to_string))
}

fn dict_str(dict: Option<&pw::spa::utils::dict::DictRef>, key: &str) -> String {
    dict.and_then(|d| d.get(key)).unwrap_or("").to_string()
}

pub(super) fn snapshot() -> Result<serde_json::Value, String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context.connect_rc(None).map_err(|e| e.to_string())?;
    let registry = core.get_registry_rc().map_err(|e| e.to_string())?;

    let failure = Rc::new(RefCell::new(None::<String>));
    let nodes: Rc<RefCell<HashMap<u32, NodeSnapshot>>> = Rc::default();
    let proxies: Rc<RefCell<Objects>> = Rc::default();
    let default_sink: Rc<RefCell<Option<String>>> = Rc::default();
    let default_source: Rc<RefCell<Option<String>>> = Rc::default();
    let configured_sink: Rc<RefCell<Option<String>>> = Rc::default();
    let configured_source: Rc<RefCell<Option<String>>> = Rc::default();

    let sync_seq = Rc::new(Cell::new(0i32));
    let round = Rc::new(Cell::new(0u8));

    let weak_loop_done = mainloop.downgrade();
    let weak_loop_err = mainloop.downgrade();
    let failed = failure.clone();
    let core_for_done = core.clone();
    let sync_seq_done = sync_seq.clone();
    let round_done = round.clone();
    let _core = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == pw::core::PW_ID_CORE && seq.raw() == sync_seq_done.get() {
                if round_done.get() == 0 {
                    round_done.set(1);
                    if let Ok(next) = core_for_done.sync(0) {
                        sync_seq_done.set(next.raw());
                        return;
                    }
                }
                if let Some(ml) = weak_loop_done.upgrade() {
                    ml.quit();
                }
            }
        })
        .error(move |id, _, _, message| {
            if id == 0 {
                *failed.borrow_mut() = Some(message.to_string());
                if let Some(ml) = weak_loop_err.upgrade() {
                    ml.quit();
                }
            }
        })
        .register();

    let weak_registry = registry.downgrade();
    let nodes_reg = nodes.clone();
    let proxies_reg = proxies.clone();
    let def_sink_reg = default_sink.clone();
    let def_source_reg = default_source.clone();
    let cfg_sink_reg = configured_sink.clone();
    let cfg_source_reg = configured_source.clone();
    let _registry = registry
        .add_listener_local()
        .global(move |global| {
            let Some(registry) = weak_registry.upgrade() else {
                return;
            };
            let id = global.id;
            match global.type_ {
                ObjectType::Node => {
                    let media_class = dict_str(global.props, "media.class");
                    if !media_class.starts_with("Audio/") && !media_class.starts_with("Stream/") {
                        return;
                    }
                    let snap = NodeSnapshot {
                        id,
                        name: dict_str(global.props, "node.name"),
                        description: dict_str(global.props, "node.description"),
                        nick: dict_str(global.props, "node.nick"),
                        media_class,
                        app_name: dict_str(global.props, "application.name"),
                        media_name: dict_str(global.props, "media.name"),
                        mute: None,
                        volume: None,
                        channel_volumes: Vec::new(),
                    };
                    nodes_reg.borrow_mut().insert(id, snap);
                    if let Ok(node) = registry.bind::<pw::node::Node, _>(global) {
                        let nodes_param = nodes_reg.clone();
                        let listener = node
                            .add_listener_local()
                            .param(move |_, param_id, _, _, pod| {
                                if param_id == pw::spa::param::ParamType::Props
                                    && let Some(pod) = pod
                                    && let Some(entry) = nodes_param.borrow_mut().get_mut(&id)
                                {
                                    let (mute, volume, channel_volumes) = parse_props_pod(pod);
                                    if mute.is_some() {
                                        entry.mute = mute;
                                    }
                                    if volume.is_some() {
                                        entry.volume = volume;
                                    }
                                    if !channel_volumes.is_empty() {
                                        entry.channel_volumes = channel_volumes;
                                    }
                                }
                            })
                            .register();
                        node.enum_params(0, Some(pw::spa::param::ParamType::Props), 0, u32::MAX);
                        proxies_reg.borrow_mut().insert(
                            id,
                            (
                                Box::new(node) as Box<dyn ProxyT>,
                                Box::new(listener) as Box<dyn Listener>,
                            ),
                        );
                    }
                }
                ObjectType::Metadata => {
                    if dict_str(global.props, "metadata.name") != "default" {
                        return;
                    }
                    if let Ok(metadata) = registry.bind::<pw::metadata::Metadata, _>(global) {
                        let ds = def_sink_reg.clone();
                        let dsrc = def_source_reg.clone();
                        let cs = cfg_sink_reg.clone();
                        let csrc = cfg_source_reg.clone();
                        let listener = metadata
                            .add_listener_local()
                            .property(move |_subject, key, _type_, value| {
                                let Some(key) = key else { return 0 };
                                let parsed = value.and_then(parse_default_name);
                                match key {
                                    "default.audio.sink" => *ds.borrow_mut() = parsed,
                                    "default.audio.source" => *dsrc.borrow_mut() = parsed,
                                    "default.configured.audio.sink" => *cs.borrow_mut() = parsed,
                                    "default.configured.audio.source" => *csrc.borrow_mut() = parsed,
                                    _ => {}
                                }
                                0
                            })
                            .register();
                        proxies_reg.borrow_mut().insert(
                            id,
                            (
                                Box::new(metadata) as Box<dyn ProxyT>,
                                Box::new(listener) as Box<dyn Listener>,
                            ),
                        );
                    }
                }
                _ => {}
            }
        })
        .register();

    let seq = core.sync(0).map_err(|e| e.to_string())?;
    sync_seq.set(seq.raw());
    let weak_timer = mainloop.downgrade();
    let _timer = mainloop.loop_().add_timer(move |_| {
        if let Some(ml) = weak_timer.upgrade() {
            ml.quit();
        }
    });
    let _ = _timer.update_timer(Some(std::time::Duration::from_secs(2)), None);
    mainloop.run();

    if let Some(err) = failure.borrow_mut().take() {
        return Err(err);
    }

    let eff_sink = default_sink.borrow().clone().or_else(|| configured_sink.borrow().clone());
    let eff_source = default_source.borrow().clone().or_else(|| configured_source.borrow().clone());

    let mut sinks = Vec::new();
    let mut sources = Vec::new();
    let mut streams = Vec::new();
    let mut sorted = nodes.borrow().values().cloned().collect::<Vec<_>>();
    sorted.sort_by_key(|n| n.id);
    for node in sorted {
        let is_default_sink = eff_sink.as_deref() == Some(node.name.as_str());
        let is_default_source = eff_source.as_deref() == Some(node.name.as_str());
        let entry = serde_json::json!({
            "id": node.id,
            "name": node.name,
            "description": node.description,
            "nick": node.nick,
            "app_name": node.app_name,
            "media_name": node.media_name,
            "media_class": node.media_class,
            "volume": node.volume.unwrap_or(1.0),
            "mute": node.mute.unwrap_or(false),
            "channel_volumes": node.channel_volumes,
            "default": is_default_sink || is_default_source,
        });
        if node.media_class == "Audio/Sink" || node.media_class == "Audio/Duplex" {
            sinks.push(entry);
        } else if node.media_class == "Audio/Source" || node.media_class == "Audio/Source/Virtual" {
            sources.push(entry);
        } else {
            streams.push(entry);
        }
    }

    Ok(serde_json::json!({
        "sinks": sinks,
        "sources": sources,
        "streams": streams,
        "default_sink": eff_sink,
        "default_source": eff_source,
    }))
}

fn with_core_sync(
    setup: impl FnOnce(
        &pw::registry::RegistryRc,
        &pw::core::CoreRc,
        Rc<RefCell<Option<String>>>,
        Rc<Cell<bool>>,
    ) -> Result<pw::registry::Listener, String>,
) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context.connect_rc(None).map_err(|e| e.to_string())?;
    let registry = core.get_registry_rc().map_err(|e| e.to_string())?;
    let failure = Rc::new(RefCell::new(None::<String>));
    let done_flag = Rc::new(Cell::new(false));
    let sync_seq = Rc::new(Cell::new(0i32));

    let weak_loop_done = mainloop.downgrade();
    let weak_loop_err = mainloop.downgrade();
    let failed = failure.clone();
    let sync_seq_done = sync_seq.clone();
    let done_flag_cb = done_flag.clone();
    let _core = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == pw::core::PW_ID_CORE && seq.raw() == sync_seq_done.get() && done_flag_cb.get() {
                if let Some(ml) = weak_loop_done.upgrade() {
                    ml.quit();
                }
            }
        })
        .error(move |id, _, _, message| {
            if id == 0 {
                *failed.borrow_mut() = Some(message.to_string());
                if let Some(ml) = weak_loop_err.upgrade() {
                    ml.quit();
                }
            }
        })
        .register();

    let _listener = setup(&registry, &core, failure.clone(), done_flag.clone())?;
    let seq = core.sync(0).map_err(|e| e.to_string())?;
    sync_seq.set(seq.raw());
    let weak_timer = mainloop.downgrade();
    let _timer = mainloop.loop_().add_timer(move |_| {
        if let Some(ml) = weak_timer.upgrade() {
            ml.quit();
        }
    });
    let _ = _timer.update_timer(Some(std::time::Duration::from_secs(2)), None);
    mainloop.run();
    failure.borrow_mut().take().map_or(Ok(()), Err)
}

pub(super) fn set_volume(node_id: u32, volume: f64) -> Result<(), String> {
    let clamped = volume.clamp(0.0, 1.5) as f32;
    let linear = clamped.powi(3);
    let pod_bytes = serialize_props_pod(vec![
        pw::spa::pod::Property::new(
            pw::spa::sys::SPA_PROP_volume,
            pw::spa::pod::Value::Float(linear),
        ),
        pw::spa::pod::Property::new(
            pw::spa::sys::SPA_PROP_channelVolumes,
            pw::spa::pod::Value::ValueArray(pw::spa::pod::ValueArray::Float(vec![linear, linear])),
        ),
    ])?;
    let found = Rc::new(Cell::new(false));
    let found_ret = found.clone();
    with_core_sync(|registry, core, failure, done_flag| {
        let weak_reg = registry.downgrade();
        let core_ref = core.clone();
        let node_holder: Rc<RefCell<Option<pw::node::Node>>> = Rc::default();
        let listener = registry
            .add_listener_local()
            .global(move |global| {
                if global.id != node_id || global.type_ != ObjectType::Node {
                    return;
                }
                let Some(reg) = weak_reg.upgrade() else {
                    return;
                };
                match reg.bind::<pw::node::Node, _>(global) {
                    Ok(node) => {
                        if let Some(pod_ref) = pw::spa::pod::Pod::from_bytes(&pod_bytes) {
                            node.set_param(pw::spa::param::ParamType::Props, 0, pod_ref);
                        }
                        *node_holder.borrow_mut() = Some(node);
                        found.set(true);
                        done_flag.set(true);
                        let _ = core_ref.sync(0);
                    }
                    Err(e) => *failure.borrow_mut() = Some(e.to_string()),
                }
            })
            .register();
        Ok(listener)
    })?;
    if !found_ret.get() {
        return Err(format!("PipeWire node {node_id} not found"));
    }
    Ok(())
}

pub(super) fn set_mute(node_id: u32, muted: bool) -> Result<(), String> {
    let pod_bytes = serialize_props_pod(vec![pw::spa::pod::Property::new(
        pw::spa::sys::SPA_PROP_mute,
        pw::spa::pod::Value::Bool(muted),
    )])?;
    let found = Rc::new(Cell::new(false));
    let found_ret = found.clone();
    with_core_sync(|registry, core, failure, done_flag| {
        let weak_reg = registry.downgrade();
        let core_ref = core.clone();
        let node_holder: Rc<RefCell<Option<pw::node::Node>>> = Rc::default();
        let listener = registry
            .add_listener_local()
            .global(move |global| {
                if global.id != node_id || global.type_ != ObjectType::Node {
                    return;
                }
                let Some(reg) = weak_reg.upgrade() else {
                    return;
                };
                match reg.bind::<pw::node::Node, _>(global) {
                    Ok(node) => {
                        if let Some(pod_ref) = pw::spa::pod::Pod::from_bytes(&pod_bytes) {
                            node.set_param(pw::spa::param::ParamType::Props, 0, pod_ref);
                        }
                        *node_holder.borrow_mut() = Some(node);
                        found.set(true);
                        done_flag.set(true);
                        let _ = core_ref.sync(0);
                    }
                    Err(e) => *failure.borrow_mut() = Some(e.to_string()),
                }
            })
            .register();
        Ok(listener)
    })?;
    if !found_ret.get() {
        return Err(format!("PipeWire node {node_id} not found"));
    }
    Ok(())
}

pub(super) fn set_default(node_id: u32) -> Result<(), String> {
    let target_info: Rc<RefCell<Option<(String, String)>>> = Rc::default();
    let default_meta: Rc<RefCell<Option<pw::metadata::Metadata>>> = Rc::default();
    let applied = Rc::new(Cell::new(false));
    let applied_ret = applied.clone();

    with_core_sync(|registry, core, failure, done_flag| {
        let weak_reg = registry.downgrade();
        let core_ref = core.clone();
        let target_try = target_info.clone();
        let meta_try = default_meta.clone();
        let applied_try = applied.clone();
        let target_cb = target_info.clone();
        let meta_cb = default_meta.clone();
        let try_apply = move |core_ref: &pw::core::CoreRc| {
            if applied_try.get() {
                return;
            }
            if let (Some((name, media_class)), Some(meta)) =
                (target_try.borrow().as_ref(), meta_try.borrow().as_ref())
            {
                let key = if media_class.contains("Source") {
                    "default.configured.audio.source"
                } else {
                    "default.configured.audio.sink"
                };
                let value = serde_json::json!({ "name": name }).to_string();
                meta.set_property(0, key, Some("Spa:String:JSON"), Some(&value));
                applied_try.set(true);
                done_flag.set(true);
                let _ = core_ref.sync(0);
            }
        };
        let listener = registry
            .add_listener_local()
            .global(move |global| {
                let Some(reg) = weak_reg.upgrade() else {
                    return;
                };
                if global.id == node_id && global.type_ == ObjectType::Node {
                    let name = dict_str(global.props, "node.name");
                    let media_class = dict_str(global.props, "media.class");
                    if !name.is_empty() {
                        *target_cb.borrow_mut() = Some((name, media_class));
                        try_apply(&core_ref);
                    }
                } else if global.type_ == ObjectType::Metadata
                    && dict_str(global.props, "metadata.name") == "default"
                {
                    match reg.bind::<pw::metadata::Metadata, _>(global) {
                        Ok(meta) => {
                            *meta_cb.borrow_mut() = Some(meta);
                            try_apply(&core_ref);
                        }
                        Err(e) => *failure.borrow_mut() = Some(e.to_string()),
                    }
                }
            })
            .register();
        Ok(listener)
    })?;
    if !applied_ret.get() {
        return Err(format!(
            "PipeWire node {node_id} or default metadata not found"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pw::node::NodeChangeMask;

    #[test]
    fn pipewire_state_invalidates_only_on_entry_to_or_exit_from_running() {
        let previous = Cell::new(None);
        assert!(!activity_changed(&previous, NodeChangeMask::STATE, false));
        assert!(!activity_changed(&previous, NodeChangeMask::PARAMS, true));
        assert!(activity_changed(&previous, NodeChangeMask::STATE, true));
        for _ in 0..1000 {
            assert!(!activity_changed(&previous, NodeChangeMask::PARAMS, false));
            assert!(!activity_changed(&previous, NodeChangeMask::STATE, true));
        }
        assert!(activity_changed(&previous, NodeChangeMask::STATE, false));
        assert!(!activity_changed(&previous, NodeChangeMask::STATE, false));
    }
}

#[cfg(test)]
mod isolated;
