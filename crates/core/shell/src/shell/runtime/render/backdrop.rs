use super::*;
use mesh_core_render::DisplayPaintCommand;
use mesh_core_wayland::Edge;
use std::cell::RefCell;

/// Which display list a memoized scan read. Within one retained list the
/// generation changes whenever its commands do. A rebuilt list restarts its
/// generations, but it paints freshly allocated nodes, and holding the first
/// one here keeps its address from being reused.
struct ScannedList {
    generation: u64,
    first: Option<DisplayPaintCommand>,
}

impl ScannedList {
    fn of(component: &dyn ShellComponent) -> Self {
        Self {
            generation: component.display_list_generation(),
            first: component.display_list_first_paint_command().cloned(),
        }
    }

    fn is(&self, component: &dyn ShellComponent) -> bool {
        self.generation == component.display_list_generation()
            && match (&self.first, component.display_list_first_paint_command()) {
                (Some(held), Some(current)) => Arc::ptr_eq(&held.node, &current.node),
                (None, None) => true,
                _ => false,
            }
    }
}

/// A surface's last backdrop display-list scans, so the per-turn wallpaper
/// eligibility check reads commands only after a list or its geometry
/// changes (spec 04 §11).
#[derive(Default)]
pub(in crate::shell) struct BackdropScans {
    read_extent: RefCell<Option<ExtentScan>>,
    source_covers: RefCell<Option<CoverScan>>,
}

struct ExtentScan {
    list: ScannedList,
    size: (u32, u32),
    extent: Option<mesh_core_render::DamageRect>,
}

struct CoverScan {
    list: ScannedList,
    rect: [u32; 4],
    covers: bool,
}

impl BackdropScans {
    fn read_extent(
        &self,
        component: &dyn ShellComponent,
        size: (u32, u32),
    ) -> Option<mesh_core_render::DamageRect> {
        let mut memo = self.read_extent.borrow_mut();
        if let Some(scan) = memo.as_ref()
            && scan.size == size
            && scan.list.is(component)
        {
            return scan.extent;
        }
        let extent = mesh_core_render::backdrop_read_extent(
            component.display_list_paint_commands(),
            mesh_core_render::DamageRect {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            },
        );
        *memo = Some(ExtentScan {
            list: ScannedList::of(component),
            size,
            extent,
        });
        extent
    }

    /// Whether `wallpaper` shows the backdrop source across `rect`; the memo
    /// belongs to the reading surface, whose rect it remembers.
    fn source_covers(
        &self,
        wallpaper: &dyn ShellComponent,
        rect: mesh_core_elements::LayoutRect,
    ) -> bool {
        let key = [rect.x, rect.y, rect.width, rect.height].map(f32::to_bits);
        let mut memo = self.source_covers.borrow_mut();
        if let Some(scan) = memo.as_ref()
            && scan.rect == key
            && scan.list.is(wallpaper)
        {
            return scan.covers;
        }
        let covers =
            mesh_core_render::backdrop_source_covers(wallpaper.display_list_paint_commands(), rect);
        *memo = Some(CoverScan {
            list: ScannedList::of(wallpaper),
            rect: key,
            covers,
        });
        covers
    }
}

/// Layer-shell arranges higher layers first, so their exclusive zones push the
/// surfaces of lower layers inward.
fn layer_rank(layer: Option<Layer>) -> u8 {
    match layer.unwrap_or(Layer::Top) {
        Layer::Background => 0,
        Layer::Bottom => 1,
        Layer::Top => 2,
        Layer::Overlay => 3,
    }
}

/// The parts of a surface record that decide its position on the output.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Placement {
    active_output: Option<u32>,
    visible: bool,
    width: u32,
    height: u32,
    edge: Option<Edge>,
    layer: Option<Layer>,
    exclusive_zone: i32,
    margin_top: i32,
    margin_right: i32,
    margin_bottom: i32,
    margin_left: i32,
}

impl Placement {
    fn on_output(surface: &SurfaceIntent, active_output: Option<u32>) -> Self {
        Self {
            active_output,
            visible: surface.visible,
            width: surface.width,
            height: surface.height,
            edge: surface.edge,
            layer: surface.layer,
            exclusive_zone: surface.exclusive_zone,
            margin_top: surface.margin_top,
            margin_right: surface.margin_right,
            margin_bottom: surface.margin_bottom,
            margin_left: surface.margin_left,
        }
    }
}

/// Where a layer surface sits on its output, predicted the way a wlroots-style
/// compositor arranges it: anchor edge, margins, centering on an unanchored or
/// narrower axis, and the exclusive zones MESH's own surfaces reserve before
/// it. Layer-shell never tells a client its position, and foreign surfaces'
/// zones are invisible to MESH, so a frame is exact only when MESH owns every
/// exclusive zone on that edge (spec 04 §11).
pub(super) fn predicted_origin(
    surface: Placement,
    others: impl Iterator<Item = Placement>,
    output: (f32, f32),
) -> (f32, f32) {
    let (out_w, out_h) = output;
    let w = if surface.width == 0 {
        out_w
    } else {
        surface.width as f32
    };
    let h = if surface.height == 0 {
        out_h
    } else {
        surface.height as f32
    };
    let [top, right, bottom, left] = if surface.exclusive_zone < 0 {
        [0.0; 4]
    } else {
        others
            .filter(|other| {
                surface.active_output.is_some()
                    && other.active_output == surface.active_output
                    && other.visible
                    && other.exclusive_zone > 0
                    && (layer_rank(other.layer) > layer_rank(surface.layer)
                        || (surface.exclusive_zone == 0 && other.layer == surface.layer))
            })
            .fold([0.0; 4], |mut zones, other| {
                let index = match other.edge {
                    Some(Edge::Top) => 0,
                    Some(Edge::Right) => 1,
                    Some(Edge::Bottom) => 2,
                    Some(Edge::Left) => 3,
                    _ => return zones,
                };
                zones[index] += other.exclusive_zone as f32;
                zones
            })
    };
    let (ml, mr, mt, mb) = (
        surface.margin_left as f32,
        surface.margin_right as f32,
        surface.margin_top as f32,
        surface.margin_bottom as f32,
    );
    let centered_x = (out_w - w) / 2.0 + (ml - mr) / 2.0;
    let centered_y = (out_h - h) / 2.0 + (mt - mb) / 2.0;
    let span_x = if surface.width == 0 { ml } else { centered_x };
    let span_y = if surface.height == 0 { mt } else { centered_y };
    match surface.edge {
        Some(Edge::Top) => (span_x, top + mt),
        Some(Edge::Bottom) => (span_x, out_h - bottom - mb - h),
        Some(Edge::Left) => (left + ml, span_y),
        Some(Edge::Right) => (out_w - right - mr - w, span_y),
        Some(Edge::TopLeft) => (left + ml, top + mt),
        Some(Edge::TopRight) => (out_w - right - mr - w, top + mt),
        Some(Edge::BottomLeft) => (left + ml, out_h - bottom - mb - h),
        Some(Edge::BottomRight) => (out_w - right - mr - w, out_h - bottom - mb - h),
        None => (centered_x, centered_y),
    }
}

impl Shell {
    pub(in crate::shell) fn wallpaper_placement_changed(
        &self,
        target: &types::SurfaceTarget,
    ) -> bool {
        target.last_wallpaper_frame.is_some_and(|previous| {
            let id = target.surface_id.as_str();
            self.surface_is_effectively_visible(id) && previous != self.backdrop_frame(id)
        })
    }

    /// Where a surface above the background layer sits when the MESH
    /// wallpaper is provably what shows behind everything its glass reads
    /// (spec 04 §11): the compositor reports its rectangle, no tiled window
    /// can be under it, the frontmost layer behind that extent is a MESH
    /// surface painting the backdrop source there, and the compositor does
    /// not refract by itself.
    pub(in crate::shell) fn wallpaper_beneath_origin(&self, surface_id: &str) -> Option<(f32, f32)> {
        let surface = self.surfaces.get(surface_id)?;
        let (layers, pane) = self.reported_layer_bounds(surface_id)?;
        if layers.compositor_refraction {
            return None;
        }
        // Windows never go under a bottom-layer surface. Above them, only an
        // extent the surface reserves is known to be free of tiled windows.
        if surface.layer != Some(Layer::Bottom) {
            let reserved = match surface.edge? {
                Edge::Top => surface.margin_top + pane.height,
                Edge::Bottom => surface.margin_bottom + pane.height,
                Edge::Left => surface.margin_left + pane.width,
                Edge::Right => surface.margin_right + pane.width,
                Edge::TopLeft | Edge::TopRight | Edge::BottomLeft | Edge::BottomRight => return None,
            };
            if surface.exclusive_zone <= 0 || reserved > surface.exclusive_zone {
                return None;
            }
        }
        // Only what the glass reads must be wallpaper: a spanning surface's
        // transparent ends may overlap foreign layers, such as a 1x1 idle
        // inhibitor in a screen corner.
        let reader = self
            .components
            .iter()
            .find(|runtime| runtime.surface_id == surface_id)?;
        let scans = &reader.parent.backdrop_scans;
        let glass = scans.read_extent(
            reader.component.as_ref(),
            (
                u32::try_from(pane.width).ok()?,
                u32::try_from(pane.height).ok()?,
            ),
        )?;
        let glass = crate::shell::surface_geometry::LayerBox {
            x: pane.x.checked_add(i32::try_from(glass.x).ok()?)?,
            y: pane.y.checked_add(i32::try_from(glass.y).ok()?)?,
            width: i32::try_from(glass.width).ok()?,
            height: i32::try_from(glass.height).ok()?,
            depth: pane.depth,
        };
        let wallpaper = self.components.iter().find(|runtime| {
            let id = runtime.surface_id.as_str();
            id != surface_id
                && self
                    .surfaces
                    .get(id)
                    .is_some_and(|s| s.layer == Some(Layer::Background))
                && self.surface_is_effectively_visible(id)
                && self
                    .presentation_engine
                    .with_layer_placement_identity(surface_id, |output, _| {
                        let beneath = layers.visible_layer_beneath(output, glass)?;
                        self.presentation_engine.with_layer_placement_identity(
                            id,
                            |wallpaper_output, namespace| {
                                (wallpaper_output == output && namespace == beneath).then_some(())
                            },
                        )
                    })
                    .is_some()
        })?;
        let (_, sheet) = self.reported_layer_bounds(&wallpaper.surface_id)?;
        scans
            .source_covers(
                wallpaper.component.as_ref(),
                mesh_core_elements::LayoutRect {
                    x: (glass.x - sheet.x) as f32,
                    y: (glass.y - sheet.y) as f32,
                    width: glass.width as f32,
                    height: glass.height as f32,
                },
            )
            .then_some((pane.x as f32, pane.y as f32))
    }

    pub(in crate::shell) fn backdrop_frame(
        &self,
        surface_id: &str,
    ) -> mesh_core_render::BackdropFrame {
        let unsampled = mesh_core_render::BackdropFrame {
            compositor_glass: self.compositor_draws_glass(),
            ..Default::default()
        };
        let Some(surface) = self.surfaces.get(surface_id) else {
            return unsampled;
        };
        let Some((out_w, out_h)) = self.presentation_engine.output_logical_size(surface_id) else {
            return unsampled;
        };
        let output = (out_w as f32, out_h as f32);
        if surface.layer != Some(Layer::Background) {
            // Prediction cannot prove what lies beneath a higher layer.
            let origin = mesh_core_render::has_backdrop_image()
                .then(|| self.wallpaper_beneath_origin(surface_id))
                .flatten();
            return origin.map_or(unsampled, |origin| mesh_core_render::BackdropFrame {
                origin,
                output,
                source_beneath: true,
                compositor_glass: false,
            });
        }
        let origin = self.layer_origin(surface_id, surface, output);
        mesh_core_render::BackdropFrame {
            origin,
            output,
            source_beneath: true,
            compositor_glass: unsampled.compositor_glass,
        }
    }

    pub(in crate::shell) fn layer_origin(
        &self,
        surface_id: &str,
        surface: &SurfaceIntent,
        output: (f32, f32),
    ) -> (f32, f32) {
        let placement = |id: &str, surface: &SurfaceIntent| {
            Placement::on_output(surface, self.presentation_engine.active_output_id(id))
        };
        let others = self
            .surfaces
            .iter()
            .filter(|(id, _)| id.as_str() != surface_id)
            .map(|(id, other)| placement(id, other));
        self.reported_layer_origin(surface_id)
            .unwrap_or_else(|| predicted_origin(placement(surface_id, surface), others, output))
    }
}

#[cfg(test)]
mod scan_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn layer_surface(edge: Edge, layer: Layer, size: (u32, u32), zone: i32) -> Placement {
        Placement {
            active_output: Some(1),
            visible: true,
            width: size.0,
            height: size.1,
            edge: Some(edge),
            layer: Some(layer),
            exclusive_zone: zone,
            ..Placement::default()
        }
    }

    #[test]
    fn exclusive_zones_follow_active_output_membership() {
        let pane = layer_surface(Edge::Top, Layer::Background, (0, 100), 0);
        let bar = layer_surface(Edge::Top, Layer::Top, (0, 24), 24);
        let mut other = bar;
        other.active_output = Some(2);
        let mut unmapped = bar;
        unmapped.active_output = None;
        let origin =
            |pane| predicted_origin(pane, [bar, other, unmapped].into_iter(), (800.0, 600.0));
        assert_eq!(origin(pane), (0.0, 24.0));
        assert_eq!(
            origin(Placement {
                active_output: Some(3),
                ..pane
            }),
            (0.0, 0.0)
        );
        assert_eq!(
            origin(Placement {
                active_output: None,
                ..pane
            }),
            (0.0, 0.0)
        );
    }

    #[test]
    fn corner_origins_respect_both_margins_and_exclusive_strips() {
        let dock = layer_surface(Edge::Bottom, Layer::Top, (0, 40), 40);
        let rail = layer_surface(Edge::Left, Layer::Top, (56, 0), 56);
        let mut cards = layer_surface(Edge::BottomLeft, Layer::Top, (300, 180), 0);
        cards.margin_bottom = 7;
        cards.margin_left = 11;
        cards.margin_right = 14;
        cards.margin_top = 9;
        for (edge, expected) in [
            (Edge::BottomLeft, (67.0, 493.0)),
            (Edge::BottomRight, (966.0, 493.0)),
            (Edge::TopLeft, (67.0, 9.0)),
            (Edge::TopRight, (966.0, 9.0)),
        ] {
            cards.edge = Some(edge);
            assert_eq!(
                predicted_origin(cards, [dock, rail].into_iter(), (1280.0, 720.0)),
                expected
            );
        }
    }

    #[test]
    fn origins_follow_anchor_margins_and_higher_layer_zones() {
        let output = (2880.0, 1800.0);
        let mut bar = layer_surface(Edge::Top, Layer::Top, (2846, 40), 52);
        bar.margin_top = 8;
        assert_eq!(
            predicted_origin(bar, std::iter::empty(), output),
            (17.0, 8.0)
        );

        let drawer = layer_surface(Edge::Top, Layer::Top, (800, 300), 0);
        assert_eq!(
            predicted_origin(drawer, std::iter::once(bar), output),
            (1040.0, 52.0),
            "a nonexclusive drawer starts below a strip on its own layer"
        );

        let mut cards = layer_surface(Edge::Top, Layer::Bottom, (0, 600), 0);
        cards.margin_top = 490;
        assert_eq!(
            predicted_origin(cards, std::iter::once(bar), output),
            (0.0, 542.0),
            "a zone-respecting surface moves below a higher layer's exclusive zone"
        );

        let wallpaper = layer_surface(Edge::Top, Layer::Background, (0, 1800), -1);
        assert_eq!(
            predicted_origin(wallpaper, std::iter::once(bar), output),
            (0.0, 0.0)
        );

        let mut dock = layer_surface(Edge::Bottom, Layer::Top, (700, 106), 117);
        dock.margin_bottom = 11;
        assert_eq!(
            predicted_origin(dock, std::iter::empty(), output),
            (1090.0, 1683.0)
        );
    }
}
