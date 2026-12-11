use super::*;

/// The picker's panoramas, from `PARALLAX_PANORAMAS` (a directory of the
/// wallpaper service's 1600×900 previews).
fn panoramas() -> Option<Vec<String>> {
    let dir = std::env::var("PARALLAX_PANORAMAS").ok()?;
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path().display().to_string()))
        .filter(|path| path.ends_with(".jpg"))
        .collect();
    files.sort();
    Some(files)
}

// PARALLAX_PANORAMAS=~/.cache/mesh/wallpaper-panoramas \
// cargo test -p mesh-core-frontend-runtime --release --lib parallax_scroll_profile -- --ignored --nocapture
#[test]
#[ignore = "release wallpaper strip scroll profile"]
fn parallax_scroll_profile() {
    let Some(files) = panoramas() else {
        eprintln!("PARALLAX_PANORAMAS is not set");
        return;
    };
    let wallpapers: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(index, path)| {
            serde_json::json!({
                "path": path, "name": format!("w{index:02}"), "thumbnail": path,
                "panorama": path, "color": "",
            })
        })
        .collect();
    let mut component = host("wallpaper-parallax");
    update(
        &mut component,
        "mesh.wallpapers",
        serde_json::json!({"available": true, "directory": "/walls", "wallpapers": wallpapers}),
    );
    let (width, height) = (1400, 640);
    let theme = theme();
    let extent = SurfaceExtent::unpadded(width, height);
    let mut pixels = PixelBuffer::new(width, height);
    for _ in 0..60 {
        component.tick().unwrap();
        component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
        std::thread::sleep(Duration::from_millis(16));
    }
    component.set_profiling_enabled(true);
    let _ = component.take_invalidation_snapshot();
    let mut rows = Vec::new();
    for frame in 0..80 {
        let scrolled = frame < 24 && frame % 3 == 0;
        let started = std::time::Instant::now();
        if scrolled {
            component
                .call_namespaced_handler(
                    "onScroll",
                    &[serde_json::json!({"type": "scroll", "delta": {"x": 0, "y": 1}})],
                )
                .unwrap();
        }
        component.tick().unwrap();
        let ticked = started.elapsed();
        component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
        let painted = started.elapsed() - ticked;
        let snapshot = component.take_invalidation_snapshot();
        let rebuild = snapshot.as_ref().is_some_and(|snapshot| snapshot.full_rebuild);
        let slots = first_node_by_class(component.last_tree.as_ref().unwrap(), "stage")
            .map_or(0, |stage| stage.children.len());
        rows.push((ticked, painted, rebuild));
        eprintln!(
            "frame {frame:02}{} tick {:6.2} ms paint {:6.2} ms rebuild {rebuild} slots {slots}",
            if scrolled { "*" } else { " " },
            ticked.as_secs_f64() * 1000.0,
            painted.as_secs_f64() * 1000.0,
        );
        std::thread::sleep(Duration::from_millis(16));
    }
    let rebuilds = rows.iter().filter(|row| row.2).count();
    let mut ticks: Vec<_> = rows.iter().map(|row| row.0).collect();
    let mut paints: Vec<_> = rows.iter().map(|row| row.1).collect();
    ticks.sort();
    paints.sort();
    eprintln!(
        "PARALLAX {} frames: tick p50 {:.2} p90 {:.2} max {:.2} ms; paint p50 {:.2} p90 {:.2} max {:.2} ms; full rebuilds {rebuilds}",
        rows.len(),
        ticks[40].as_secs_f64() * 1000.0,
        ticks[72].as_secs_f64() * 1000.0,
        ticks[79].as_secs_f64() * 1000.0,
        paints[40].as_secs_f64() * 1000.0,
        paints[72].as_secs_f64() * 1000.0,
        paints[79].as_secs_f64() * 1000.0,
    );
}
