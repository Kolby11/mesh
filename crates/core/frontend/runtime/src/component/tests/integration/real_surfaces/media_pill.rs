use super::*;
use crate::component::testing::glass::{GlassCatalog, reference, update};

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn texts(component: &mut FrontendSurfaceComponent) -> Vec<String> {
    let mut pixels = PixelBuffer::new(420, 60);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(420, 60),
            &mut pixels,
            1.0,
        )
        .unwrap();
    let text = rendered_text(component);
    assert!(
        !text
            .iter()
            .any(|text| text.contains("frontend runtime") || text.contains("script error")),
        "{text:?}"
    );
    text
}

/// The shipped TypeScript example reads `mesh.media`, calls `play_pause` and
/// ticks its elapsed time with `mesh.every` only while a track plays.
#[test]
fn typescript_media_pill_follows_the_service_and_calls_it() {
    let catalog = GlassCatalog::with_extra_modules(&["media-pill"]);
    let mut component = catalog.mount("media-pill");
    assert!(texts(&mut component).contains(&"Nothing playing".to_string()));
    assert_eq!(component.next_tick_deadline(), None, "no ticker before playback");

    update(
        &mut component,
        "mesh.media",
        serde_json::json!({
            "available": true, "playback_state": "playing", "player": "test", "title": "Midnight City",
            "artist": "M83", "album": "", "art_path": "", "position": 40, "length": 240,
            "updated_at": now(),
        }),
    );
    let text = texts(&mut component);
    assert!(text.contains(&"Midnight City — M83".to_string()), "{text:?}");
    assert!(text.contains(&"0:40 / 4:00".to_string()), "{text:?}");

    let due = component
        .next_tick_deadline()
        .expect("a playing track schedules the one-second ticker");
    std::thread::sleep(due.saturating_duration_since(std::time::Instant::now()));
    component.tick().unwrap();
    let text = texts(&mut component);
    assert!(text.contains(&"0:41 / 4:00".to_string()), "{text:?}");

    let key = reference(&component, "mediaToggle");
    let tree = component.last_tree.take().unwrap();
    let requests = component.call_node_handler(&tree, &key, "click", &[]).unwrap();
    component.last_tree = Some(tree);
    assert!(
        requests.iter().any(|request| service_request_parts(request)
            .is_some_and(|(service, method, _)| service == "mesh.media" && method == "play_pause")),
        "{requests:?}"
    );

    update(
        &mut component,
        "mesh.media",
        serde_json::json!({
            "available": true, "playback_state": "paused", "player": "test", "title": "Midnight City",
            "artist": "M83", "album": "", "art_path": "", "position": 41, "length": 240,
            "updated_at": now(),
        }),
    );
    let text = texts(&mut component);
    assert!(text.contains(&"0:41 / 4:00".to_string()), "{text:?}");
    assert_eq!(component.next_tick_deadline(), None, "pausing cancels the ticker");
}
