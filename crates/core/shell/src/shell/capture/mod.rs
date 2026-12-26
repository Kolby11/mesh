//! One portal-approved window, rendered only by its requesting root.

mod portal;
mod stream;

use super::*;
use mesh_core_resources::frame::{FrameObserver, FrameOwner};
use serde_json::{Value, json};
use std::sync::{Mutex, Weak};

const START: &str = "service.capture.control";

#[derive(Default)]
pub(super) struct Capture {
    session: Option<Session>,
    error: Option<&'static str>,
    published: bool,
    #[cfg(feature = "gpu")]
    gpu_frame: bool,
}

struct Session {
    root: String,
    module: String,
    audience: Weak<dyn FrameObserver>,
    owner: FrameOwner,
    frame: Option<Arc<str>>,
    inbox: Arc<Inbox>,
    // Dropping the sender also cancels a picker whose response never came.
    _cancel: tokio::sync::oneshot::Sender<()>,
}

struct Pixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

enum Frame {
    Cpu(Pixels),
    #[cfg(feature = "gpu")]
    Gpu(mesh_core_render::gpu::capture::ImportedFrame),
}

struct Inbox {
    #[cfg(feature = "gpu")]
    importer: Option<mesh_core_render::gpu::capture::FrameImporter>,
    wake: WakeHandle,
    pending: Mutex<Option<Result<Frame, &'static str>>>,
}

impl Inbox {
    fn send(&self, message: Result<Pixels, &'static str>) {
        self.enqueue(message.map(Frame::Cpu));
    }

    #[cfg(feature = "gpu")]
    fn send_gpu(&self, frame: mesh_core_render::gpu::capture::ImportedFrame) {
        self.enqueue(Ok(Frame::Gpu(frame)));
    }

    fn enqueue(&self, message: Result<Frame, &'static str>) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        // A terminal message wins over any last callback from PipeWire.
        if !matches!(*pending, Some(Err(_))) && pending.replace(message).is_none() {
            self.wake.wake();
        }
    }

    fn take(&self) -> Option<Result<Frame, &'static str>> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Capture {
    fn payload(&self) -> Value {
        let session = self.session.as_ref();
        let frame = session.and_then(|s| s.frame.as_deref());
        let phase = match (self.error, session, frame) {
            (Some(_), _, _) => "failed",
            (_, None, _) => "idle",
            (_, _, None) => "selecting",
            _ => "streaming",
        };
        json!({
            "phase": phase,
            "active": session.is_some(),
            "owner": session.map(|s| s.module.as_str()),
            "frame": frame,
            "error": self.error,
        })
    }
}

impl Shell {
    fn capture_audience(&self, root: &str, module: &str) -> Option<Weak<dyn FrameObserver>> {
        if self.session_lock.phase() != session_lock::LockPhase::Unlocked
            || self.core.shutting_down
            || self.shutdown_started
            || !self.surface_is_effectively_visible(root)
            || !self
                .effective_capabilities
                .get(module)?
                .granted_ids()
                .any(|id| id == START)
            || self
                .profile_handoff
                .as_ref()
                .is_some_and(|h| h.retiring().iter().any(|id| id == root))
        {
            return None;
        }
        let runtime = self.components.iter().find(|r| r.surface_id == root)?;
        (runtime.mounted && !runtime.quarantined && runtime.component.id() == module)
            .then(|| runtime.parent.resource_paints.frame_audience())
    }

    #[cfg(feature = "gpu")]
    fn capture_importer(
        &self,
        root: &str,
    ) -> Option<mesh_core_render::gpu::capture::FrameImporter> {
        let runtime = self.components.iter().find(|r| r.surface_id == root)?;
        if !runtime.parent.paint_buffer.as_ref()?.is_scene() {
            return None;
        }
        self.presentation_engine.frame_importer()
    }

    pub(super) fn apply_capture_command(
        &mut self,
        command: &str,
        module: &str,
        call_id: u64,
    ) -> Value {
        let refuse = |reason: &str| json!({"ok": false, "status": "refused", "error": reason});
        if command == "stop" {
            self.retire_capture(None);
            return json!({"ok": true, "status": "applied"});
        }
        if command != "start" || self.capture.session.is_some() {
            return refuse("capture_busy");
        }
        let Some(route) = self.pending_service_call_routes.get(&call_id) else {
            return refuse("root_required");
        };
        let root = route.instance_id.clone();
        let Some(audience) = self.capture_audience(&root, module) else {
            return refuse("visible_root_required");
        };
        let Some(context) = self.backend_respawn.as_ref() else {
            return refuse("unavailable");
        };
        if !self.capture_user_gesture(&root, module) {
            return refuse("user_gesture_required");
        }
        self.user_activation = None;
        let inbox = Arc::new(Inbox {
            #[cfg(feature = "gpu")]
            importer: self.capture_importer(&root),
            wake: context.wake.clone(),
            pending: Mutex::default(),
        });
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let worker = Arc::clone(&inbox);
        context.handle.spawn(async move {
            let reason = portal::run(Arc::clone(&worker), cancelled).await;
            worker.send(Err(reason));
        });
        self.capture = Capture {
            session: Some(Session {
                root,
                module: module.to_owned(),
                owner: FrameOwner::for_consumer(audience.clone()),
                audience,
                frame: None,
                inbox,
                _cancel: cancel,
            }),
            ..Default::default()
        };
        json!({"ok": true, "status": "applied"})
    }

    pub(super) fn retire_capture_for(&mut self, root: &str) {
        if self
            .capture
            .session
            .as_ref()
            .is_some_and(|s| s.root == root)
        {
            self.retire_capture(None);
        }
    }

    fn retire_capture(&mut self, error: Option<&'static str>) {
        self.capture.error = error;
        self.capture.published = false;
        #[cfg(feature = "gpu")]
        {
            self.capture.gpu_frame = false;
        }
        let Some(session) = self.capture.session.take() else {
            return;
        };
        session.owner.clear();
        if session.frame.is_none() {
            return;
        }
        self.presentation_engine.cancel_pending_scene(&session.root);
        // A retained canvas or a theme crossfade can replay a recorded image
        // without resolving its frame handle again.
        if let Some(runtime) = self
            .components
            .iter_mut()
            .find(|r| r.surface_id == session.root)
        {
            let target = &mut runtime.parent;
            target.appearance_fade = None;
            target.paint_buffer = None;
            target.last_wallpaper_frame = None;
            target.pending_present_damage.clear();
            target.force_full_present = true;
            target.last_paint_resource_revision = None;
            runtime.component.request_resource_paint(None);
        }
    }

    pub(super) fn sync_capture(&mut self) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if let Some(session) = &self.capture.session
            && !self
                .capture_audience(&session.root, &session.module)
                .is_some_and(|current| current.ptr_eq(&session.audience))
        {
            self.retire_capture(None);
        }
        #[cfg(feature = "gpu")]
        let current_worker = self.capture.session.as_ref().is_some_and(|session| {
            session.inbox.importer.as_ref().is_some_and(|original| {
                self.capture_importer(&session.root)
                    .is_some_and(|active| active.shares_live_worker(original))
            })
        });
        #[cfg(feature = "gpu")]
        if self.capture.gpu_frame && !current_worker {
            self.retire_capture(Some("renderer_unavailable"));
        }
        if let Some(session) = &mut self.capture.session
            && let Some(message) = session.inbox.take()
        {
            match message {
                Err("closed") => self.retire_capture(None),
                Err(reason) => self.retire_capture(Some(reason)),
                #[cfg(feature = "gpu")]
                Ok(Frame::Gpu(_)) if !current_worker => {
                    self.retire_capture(Some("renderer_unavailable"));
                }
                Ok(frame) => {
                    #[cfg(feature = "gpu")]
                    {
                        self.capture.gpu_frame = matches!(frame, Frame::Gpu(_));
                    }
                    let published = match frame {
                        Frame::Cpu(pixels) => session.owner.publish(
                            "window",
                            pixels.width,
                            pixels.height,
                            pixels.rgba,
                        ),
                        #[cfg(feature = "gpu")]
                        Frame::Gpu(image) => {
                            let (w, h) = image.size();
                            session.owner.publish_external("window", w, h, image)
                        }
                    };
                    match published {
                        Ok(handle) if session.frame.is_none() => {
                            session.frame = Some(handle);
                            self.capture.published = false;
                        }
                        Ok(_) => {}
                        Err(_) => self.retire_capture(Some("frame_budget")),
                    }
                }
            }
        }
        if self.capture.published {
            return Ok(VecDeque::new());
        }
        self.capture.published = true;
        self.broadcast_service_event(ServiceEvent::Updated {
            service: "mesh.capture".into(),
            source_module: "@mesh/shell".into(),
            payload: self.capture.payload(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_capability::{CapabilityPolicy, CapabilitySet};
    use mesh_core_resources::frame::latest_frame;

    const ROOT: &str = "@test/preview";

    fn fixture() -> (Shell, Arc<Inbox>) {
        let mut shell = Shell::new();
        shell.presentation_engine =
            mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
        shell.register_component(crate::shell::tests::named_component(ROOT));
        shell.mount_components().unwrap();
        shell.core.surfaces.get_mut(ROOT).unwrap().visible = true;
        let capabilities = vec![START.to_owned()];
        let granted = CapabilityPolicy::from_approvals([(ROOT.to_owned(), capabilities.clone())])
            .resolve(ROOT, &capabilities, &[])
            .unwrap();
        shell.effective_capabilities = Arc::new(HashMap::from([(ROOT.to_owned(), granted)]));
        let audience = shell.capture_audience(ROOT, ROOT).unwrap();
        let inbox = Arc::new(Inbox {
            #[cfg(feature = "gpu")]
            importer: None,
            wake: WakeHandle::testing(),
            pending: Mutex::default(),
        });
        shell.capture.session = Some(Session {
            root: ROOT.into(),
            module: ROOT.into(),
            audience: audience.clone(),
            owner: FrameOwner::for_consumer(audience),
            frame: None,
            inbox: Arc::clone(&inbox),
            _cancel: tokio::sync::oneshot::channel().0,
        });
        (shell, inbox)
    }

    fn pixels(value: u8) -> Result<Pixels, &'static str> {
        Ok(Pixels {
            width: 1,
            height: 1,
            rgba: vec![value; 4],
        })
    }

    #[test]
    fn only_a_visible_root_can_start_and_only_a_stop_grant_can_end_capture() {
        let (mut shell, _) = fixture();
        let mut action = |command: &str, grant: &str| {
            shell.dispatch_service_command(
                "mesh.capture",
                command,
                &json!({}),
                ROOT,
                &CapabilitySet::from_ids([grant]),
            )
        };
        assert_eq!(
            action("start", "service.capture.read")["status"],
            "capability_denied"
        );
        assert_eq!(
            action("stop", "service.capture.read")["status"],
            "capability_denied"
        );
        assert_eq!(action("start", START)["error"], "capture_busy");
        assert_eq!(action("stop", "service.capture.stop")["ok"], true);
        assert_eq!(action("start", START)["error"], "root_required");
        assert!(shell.capture.session.is_none());
    }

    #[test]
    fn late_frames_cannot_revive_a_stopped_or_revoked_lease() {
        let (mut shell, inbox) = fixture();
        assert_eq!(shell.capture.payload()["phase"], "selecting");
        inbox.send(pixels(1));
        inbox.send(pixels(2));
        shell.sync_capture().unwrap();
        let state = shell.capture.payload();
        let handle = state["frame"].as_str().unwrap();
        let audience = shell.capture_audience(ROOT, ROOT).unwrap();
        assert_eq!(
            latest_frame(handle, Some(audience.clone()))
                .unwrap()
                .rgba()
                .unwrap(),
            &[2; 4]
        );
        assert!(latest_frame(handle, None).is_none());
        assert_eq!(state["phase"], "streaming");
        shell.effective_capabilities = Default::default();
        inbox.send(pixels(3));
        shell.sync_capture().unwrap();
        assert!(latest_frame(handle, Some(audience)).is_none());
        assert!(shell.components[0].parent.force_full_present);
        inbox.send(pixels(4));
        shell.sync_capture().unwrap();
        assert_eq!(shell.capture.payload()["phase"], "idle");
    }

    #[test]
    fn replacement_and_portal_closure_win_over_queued_pixels() {
        let (mut shell, inbox) = fixture();
        shell.components[0].parent.resource_paints = Default::default();
        inbox.send(pixels(1));
        shell.sync_capture().unwrap();
        assert!(shell.capture.session.is_none());

        let (mut shell, inbox) = fixture();
        inbox.send(pixels(1));
        inbox.send(Err("cancelled"));
        inbox.send(pixels(2));
        shell.sync_capture().unwrap();
        assert_eq!(shell.capture.payload()["error"], "cancelled");
        assert!(shell.capture.session.is_none());
    }
}
