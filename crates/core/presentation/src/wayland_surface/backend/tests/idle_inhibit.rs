use super::*;
use mesh_core_render::DamageRect;

fn map(backend: &mut WaylandSurfaceBackend, id: &str) {
    let config = SurfaceConfig {
        namespace: "@mesh/idle-test".into(),
        wire_size: LayerWireSize {
            width: LayerWireExtent::fixed(24).unwrap(),
            height: LayerWireExtent::fixed(12).unwrap(),
        },
        extent: SurfaceExtent::from_content_and_padding(
            ContentExtent::from_size((24, 12)).unwrap(),
            SurfacePadding::default(),
        )
        .unwrap(),
        ..Default::default()
    };
    backend.configure(id, config).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !backend.state.surfaces[id].configured {
        assert!(Instant::now() < deadline, "configure timed out: {id}");
        backend.pump().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(backend.state.surfaces[id].idle_inhibitor.is_none());
    let (width, height) = backend.surface_size_if_known(id).unwrap();
    let mut canvas =
        mesh_core_render::SurfaceCanvas::from(mesh_core_render::PixelBuffer::new(width, height));
    let damage = DamageRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    assert_eq!(
        backend
            .present_with_damage(id, "", true, &mut canvas, &[damage])
            .unwrap(),
        PresentStatus::Presented
    );
    backend.pump().unwrap();
}

#[test]
fn idle_inhibition_tracks_mapped_roots_and_lock_state_on_live_compositor() {
    use crate::SessionLockStatus;
    if !super::super::live_compositor_tests_requested() {
        return;
    }
    let mut backend = WaylandSurfaceBackend::new().unwrap();
    if !backend.idle_inhibition_supported() {
        backend.set_idle_inhibited(true);
        assert!(!backend.state.idle_inhibition_enabled);
        return;
    }
    map(&mut backend, "one");
    backend.set_idle_inhibited(true);
    let first = backend.state.surfaces["one"]
        .idle_inhibitor
        .clone()
        .unwrap();
    backend.set_idle_inhibited(true);
    assert_eq!(
        backend.state.surfaces["one"].idle_inhibitor.as_ref(),
        Some(&first)
    );
    map(&mut backend, "two");
    let second = backend.state.surfaces["two"]
        .idle_inhibitor
        .clone()
        .unwrap();
    assert_ne!(first, second);
    backend.destroy_surface("one");
    assert!(!first.is_alive());
    assert!(second.is_alive());
    backend.destroy_surface("two");
    assert!(!second.is_alive());
    map(&mut backend, "one");
    let replacement = backend.state.surfaces["one"]
        .idle_inhibitor
        .clone()
        .unwrap();
    assert_ne!(first, replacement);
    // Exercise lock gating without ever taking the developer's session lock.
    for status in [SessionLockStatus::Pending, SessionLockStatus::Locked] {
        backend.state.session_lock.status = status;
        backend.set_idle_inhibited(true);
        assert!(backend.state.surfaces["one"].idle_inhibitor.is_none());
    }
    assert!(!replacement.is_alive());
    backend.state.session_lock.status = SessionLockStatus::Unlocked;
    backend.set_idle_inhibited(true);
    assert!(backend.state.surfaces["one"].idle_inhibitor.is_some());
    backend.set_idle_inhibited(false);
    assert!(backend.state.surfaces["one"].idle_inhibitor.is_none());
    backend.destroy_surface("one");
    backend.pump().unwrap();
}

#[test]
#[ignore = "requires an isolated compositor with idle-notify, no other inhibitors or input"]
fn idle_inhibition_prevents_idle_notifications_until_released() {
    assert!(super::super::live_compositor_tests_requested());
    let mut backend = WaylandSurfaceBackend::new().unwrap();
    assert!(backend.idle_inhibition_supported());
    backend.set_idle_inhibited(true);
    map(&mut backend, "root");
    let state = &mut backend.state;
    let seat = state.seat_state.seats().next().unwrap();
    let id = seat.id();
    state.drop_idle_notification_for_seat(&id);
    // The usual session-idle probe deliberately ignores inhibitors on v2.
    let notification = state.idle_notifier.as_ref().unwrap().get_idle_notification(
        150,
        &seat,
        &state.qh,
        id.clone(),
    );
    state
        .idle_notifications
        .insert(id.clone(), (notification, false));
    let idled = |backend: &mut WaylandSurfaceBackend, timeout| {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            backend.pump().unwrap();
            if backend.state.idle_notifications[&id].1 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    };
    assert!(!idled(&mut backend, Duration::from_millis(500)));
    backend.set_idle_inhibited(false);
    assert!(idled(&mut backend, Duration::from_secs(3)));
    backend.destroy_surface("root");
}

#[test]
#[ignore = "requires an isolated compositor with idle-notify, no other inhibitors or input"]
fn idle_inhibition_recovers_a_lost_request_without_input_and_ignores_stale_events() {
    assert!(super::super::live_compositor_tests_requested());
    let mut backend = WaylandSurfaceBackend::new().unwrap();
    map(&mut backend, "root");
    let seat = backend.state.seat_state.seats().next().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while backend.state.surfaces["root"].active_output().is_none() {
        assert!(Instant::now() < deadline);
        backend.pump().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let id = seat.id();
    assert!(backend.state.inhibition_checks.is_empty());
    backend.set_idle_inhibited(true);
    let old = backend.state.inhibition_checks[&id].clone();
    backend.set_idle_inhibited(false);
    assert!(!old.is_alive());
    backend.set_idle_inhibited(true);
    let current = backend.state.inhibition_checks[&id].clone();
    let initial = backend.state.surfaces["root"]
        .idle_inhibitor
        .clone()
        .unwrap();
    backend.state.recover_idle_inhibition(&id, &old);
    assert!(initial.is_alive());
    backend.state.recover_idle_inhibition(&id, &current);
    assert!(!initial.is_alive());
    let renewed = backend.state.surfaces["root"]
        .idle_inhibitor
        .clone()
        .unwrap();
    backend.state.recover_idle_inhibition(&id, &current);
    assert!(renewed.is_alive());
    backend.set_idle_inhibited(false);
    backend.set_idle_inhibited(true);
    let current = backend.state.inhibition_checks[&id].clone();
    let entry = backend.state.surfaces.get_mut("root").unwrap();
    entry.idle_inhibitor.take().unwrap().destroy();
    let deadline = Instant::now() + Duration::from_secs(4);
    while backend.state.surfaces["root"].idle_inhibitor.is_none() {
        assert!(
            Instant::now() < deadline,
            "compositor did not trigger a retry"
        );
        backend.pump().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let recovered = backend.state.surfaces["root"]
        .idle_inhibitor
        .clone()
        .unwrap();
    backend.state.drop_idle_notification_for_seat(&id);
    assert!(!current.is_alive());
    backend.state.recover_idle_inhibition(&id, &current);
    assert!(recovered.is_alive());
    backend.state.ensure_idle_notification_for_seat(&seat);
    assert!(backend.state.inhibition_checks[&id].is_alive());
    backend.set_idle_inhibited(false);
    assert!(!recovered.is_alive());
    assert!(backend.state.inhibition_checks.is_empty());
    backend.destroy_surface("root");
}
