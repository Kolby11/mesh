use std::collections::HashSet;

use crate::FractionalScale;
use crate::display_list::{
    BackdropRegion, CheckmarkKind, DisplayCheckmarkPaint, DisplayListClip, DisplayPaintCommand,
    DisplayPaintCommandKind, DisplayPaintContent, DisplayPaintNode, DisplayPaintStyle,
    NamedRenderSource, RetainedDisplayList, SelectedDisplayListPaint,
};
use mesh_core_elements::AffineTransform;
use mesh_core_elements::style::{Corners, Edges, GradientGeometry, Outline};
use smallvec::SmallVec;

use super::*;
use crate::surface::{PaintCommandAttribution, PaintCommandClass};
use crate::surface::resource_broker::{
    SurfaceExport, frame_reads, parent_picture, publish_surface_exports,
};

impl FrontendRenderEngine {
    fn prepare_named_render_sources(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        module_id: Option<&str>,
    ) {
        session.render_sources.clear();
        if commands.render_sources.is_empty() {
            publish_surface_exports(Default::default());
            return;
        }
        let available: HashSet<_> = commands
            .render_sources
            .iter()
            .filter_map(|source| match source {
                NamedRenderSource::Capture { node, .. } => node.render_source.as_ref(),
                NamedRenderSource::Alias { key, .. } => Some(key),
            })
            .collect();
        let wanted: HashSet<_> = commands
            .iter()
            .filter(|cmd| cmd.kind == DisplayPaintCommandKind::PushFilterLayer)
            .filter_map(|cmd| cmd.node.style.material.as_ref()?.input_source.as_ref())
            .filter(|key| available.contains(key))
            .collect();
        let shared: HashSet<_> = commands.render_sources.iter().filter_map(|source| {
            let NamedRenderSource::Capture { node, viewport: Some(_), .. } = source else {
                return None;
            };
            let key = node.render_source.as_ref()?;
            (node.render_export && key.name.starts_with("shared:") && key.name.len() > 7)
                .then_some(key)
        }).collect();
        if wanted.is_empty() && shared.is_empty() {
            publish_surface_exports(Default::default());
            return;
        }
        let mut producers = Vec::new();
        let imports: HashSet<_> = commands
            .render_sources
            .iter()
            .filter_map(|source| match source {
                NamedRenderSource::Alias { key, exported } if wanted.contains(key) => {
                    Some(exported)
                }
                _ => None,
            })
            .collect();
        let surface_width = session.width();
        let surface_height = session.height();
        let mut pixel_budget = 8 * 1024 * 1024;
        let mut command_budget: usize = 16_384;
        let mut exports = HashSet::new();
        for source in commands.render_sources {
            let NamedRenderSource::Capture {
                node,
                commands,
                viewport,
            } = source
            else {
                continue;
            };
            use std::collections::hash_map::Entry;
            let key = node.render_source.as_ref().expect("named producer");
            if node.render_export {
                exports.insert(key);
            }
            match session.render_sources.entry(key.clone()) {
                Entry::Occupied(mut repeated) => {
                    repeated.insert(None);
                }
                Entry::Vacant(slot) => {
                    let bounds = viewport.map_or_else(
                        || scaled_display_node_bounds(node, scale),
                        |viewport| scaled_display_clip(viewport, scale),
                    );
                    let pixels = i64::from(bounds.width) * i64::from(bounds.height);
                    // A producer cannot sample a named source. This keeps the
                    // capture independent of paint order and excludes cycles.
                    let supported = !node.in_scroll_content
                        && bounds.width > 0
                        && bounds.height > 0
                        && pixels <= pixel_budget
                        && !commands.is_empty()
                        && commands.len() <= command_budget
                        && commands.iter().all(|command| {
                            !command
                                .node
                                .style
                                .material
                                .as_ref()
                                .is_some_and(|material| material.input_source.is_some())
                                && !matches!(
                                    command.kind,
                                    DisplayPaintCommandKind::ApplyBackdropRefraction
                                        | DisplayPaintCommandKind::ApplyBackdropFilterCompositor
                                        | DisplayPaintCommandKind::ApplyBackdropFilterInSurface
                                )
                        });
                    if !supported {
                        slot.insert(None);
                        continue;
                    }
                    pixel_budget -= pixels;
                    command_budget -= commands.len();
                    // Budget and collision handling are independent of damage. Only
                    // recording the admitted picture depends on this pass's consumers.
                    if !(shared.contains(key) || wanted.contains(key)
                        || node.render_export && imports.contains(key)) {
                        slot.insert(None);
                        continue;
                    }
                    let rect = skia_safe::Rect::from_xywh(
                        bounds.x as f32,
                        bounds.y as f32,
                        bounds.width as f32,
                        bounds.height as f32,
                    );
                    let mut recorder = skia_safe::PictureRecorder::new();
                    let canvas = recorder.begin_recording(rect, false);
                    let size = if viewport.is_some() {
                        (bounds.width as u32, bounds.height as u32)
                    } else {
                        (surface_width, surface_height)
                    };
                    let mut capture = PixelCanvasSession::on_recording(
                        canvas,
                        size.0,
                        size.1,
                        Default::default(),
                    );
                    let mut node_commands = Vec::new();
                    let before = frame_reads();
                    for command in commands.iter() {
                        self.render_display_command(
                            command,
                            command.kind,
                            &mut capture,
                            scale,
                            bounds,
                            None,
                            module_id,
                            &mut node_commands,
                            Some(&[]),
                        );
                    }
                    self.close_painter_layers(&mut capture);
                    drop(capture);
                    if shared.contains(key) && frame_reads() == before {
                        producers.push((key, std::sync::Arc::downgrade(node)));
                    }
                    slot.insert(recorder.finish_recording_as_picture(None).map(|picture| {
                        super::material::NamedRenderPicture {
                            picture,
                            bounds: rect,
                        }
                    }));
                }
            }
        }
        // Resolve against actual captures before adding aliases. An imported
        // name cannot become an export from a different component instance.
        let alias_keys: HashSet<_> = commands
            .render_sources
            .iter()
            .filter_map(|source| match source {
                NamedRenderSource::Alias { key, .. } => Some(key),
                _ => None,
            })
            .collect();
        let aliases: Vec<_> = commands
            .render_sources
            .iter()
            .filter_map(|source| {
                let NamedRenderSource::Alias { key, exported } = source else {
                    return None;
                };
                let picture = (exports.contains(exported) && !alias_keys.contains(exported))
                    .then(|| session.render_sources.get(exported).cloned().flatten())
                    .flatten();
                Some((key.clone(), picture))
            })
            .collect();
        for (key, picture) in aliases {
            use std::collections::hash_map::Entry;
            match session.render_sources.entry(key) {
                Entry::Occupied(mut duplicate) => {
                    duplicate.insert(None);
                }
                Entry::Vacant(slot) => {
                    slot.insert(picture);
                }
            }
        }
        publish_surface_exports(producers.into_iter().filter_map(|(key, producer)| {
            let picture = session.render_sources.get(key)?.clone()?;
            Some((key.clone(), SurfaceExport { producer, picture }))
        }).collect());
    }

    pub fn render_tree(&self, root: &WidgetNode, buffer: &mut PixelBuffer, scale: f32) {
        self.render_tree_at(root, buffer, scale, 0.0, 0.0);
    }

    pub fn render_tree_at(
        &self,
        root: &WidgetNode,
        buffer: &mut PixelBuffer,
        scale: f32,
        offset_x: f32,
        offset_y: f32,
    ) {
        self.render_tree_at_for_module(root, buffer, scale, offset_x, offset_y, None);
    }

    /// Render variant that knows which module owns the tree, so icon
    /// resolution can consult that module's bindings (preferred pack,
    /// declared mappings, user overrides) before falling back to shell-wide
    /// defaults.
    pub fn render_tree_at_for_module(
        &self,
        root: &WidgetNode,
        buffer: &mut PixelBuffer,
        scale: f32,
        offset_x: f32,
        offset_y: f32,
        module_id: Option<&str>,
    ) {
        self.render_tree_display_list(
            root, buffer, scale, offset_x, offset_y, None, None, module_id,
        );
    }

    pub fn render_tree_at_for_module_clipped(
        &self,
        root: &WidgetNode,
        buffer: &mut PixelBuffer,
        scale: f32,
        offset_x: f32,
        offset_y: f32,
        clip: (u32, u32, u32, u32),
        module_id: Option<&str>,
    ) {
        self.render_tree_display_list(
            root,
            buffer,
            scale,
            offset_x,
            offset_y,
            Some(clip),
            None,
            module_id,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_tree_at_for_module_clipped_filtered(
        &self,
        root: &WidgetNode,
        buffer: &mut PixelBuffer,
        scale: f32,
        offset_x: f32,
        offset_y: f32,
        clip: (u32, u32, u32, u32),
        paint_nodes: &HashSet<mesh_core_elements::NodeId>,
        module_id: Option<&str>,
    ) {
        self.render_tree_display_list(
            root,
            buffer,
            scale,
            offset_x,
            offset_y,
            Some(clip),
            Some(paint_nodes),
            module_id,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tree_display_list(
        &self,
        root: &WidgetNode,
        buffer: &mut PixelBuffer,
        scale: f32,
        offset_x: f32,
        offset_y: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        let mut display_list = RetainedDisplayList::default();
        display_list.set_backdrop_blur_policy(self.backdrop_blur_policy());
        display_list.update_at(
            root,
            offset_x,
            offset_y,
            buffer.width(),
            buffer.height(),
            true,
            true,
        );
        let selected = display_list.select_paint_commands(
            Some(crate::DamageRect {
                x: 0,
                y: 0,
                width: buffer.width(),
                height: buffer.height(),
            }),
            crate::display_list::DisplayListRepaintPolicy::FullSurface,
        );
        self.render_selected_display_list_for_module(
            &selected,
            buffer,
            scale,
            clip,
            paint_nodes,
            module_id,
        );
    }

    pub fn render_display_list_for_module(
        &self,
        commands: &[DisplayPaintCommand],
        buffer: &mut PixelBuffer,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        self.render_display_list_for_module_in_session(
            commands,
            &mut PixelCanvasSession::new(buffer),
            scale,
            clip,
            paint_nodes,
            module_id,
        );
    }

    pub fn render_display_list_for_module_in_session(
        &self,
        commands: &[DisplayPaintCommand],
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        let surface_clip = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let paint_clip = clip
            .map(|clip| {
                intersect_clip(
                    surface_clip,
                    ClipRect {
                        x: clip.0 as i32,
                        y: clip.1 as i32,
                        width: clip.2 as i32,
                        height: clip.3 as i32,
                    },
                )
            })
            .unwrap_or(surface_clip);

        let mut scratch = self.render_scratch.borrow_mut();
        scratch.prepare(commands.len());
        for command in commands {
            let kind = command.kind;
            if session.scene_cache.is_none()
                && self.try_append_display_self_paint_batch(
                    command,
                    kind,
                    scale,
                    paint_clip,
                    paint_nodes,
                    &mut scratch.batched_commands,
                )
            {
                continue;
            }
            if !scratch.batched_commands.is_empty() {
                self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                scratch.batched_commands.clear();
            }
            self.render_display_command(
                command,
                kind,
                session,
                scale,
                paint_clip,
                paint_nodes,
                module_id,
                &mut scratch.node_commands,
                None,
            );
        }
        if !scratch.batched_commands.is_empty() {
            self.execute_painter_commands_in_session(session, &scratch.batched_commands);
        }
        self.close_painter_layers(session);
    }

    pub fn render_selected_display_list_for_module(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        buffer: &mut PixelBuffer,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        self.render_selected_display_list_for_module_in_session(
            commands,
            &mut PixelCanvasSession::new(buffer),
            scale,
            clip,
            paint_nodes,
            module_id,
        );
    }

    pub fn render_selected_display_list_for_module_in_session(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        let surface_clip = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let paint_clip = clip
            .map(|clip| {
                intersect_clip(
                    surface_clip,
                    ClipRect {
                        x: clip.0 as i32,
                        y: clip.1 as i32,
                        width: clip.2 as i32,
                        height: clip.3 as i32,
                    },
                )
            })
            .unwrap_or(surface_clip);

        self.prepare_named_render_sources(commands, session, scale, module_id);
        let mut scratch = self.render_scratch.borrow_mut();
        scratch.prepare(commands.len());
        for (command, kind) in commands.iter_with_kinds() {
            if session.scene_cache.is_none()
                && self.try_append_display_self_paint_batch(
                    command,
                    kind,
                    scale,
                    paint_clip,
                    paint_nodes,
                    &mut scratch.batched_commands,
                )
            {
                continue;
            }
            if !scratch.batched_commands.is_empty() {
                self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                scratch.batched_commands.clear();
            }
            self.render_display_command(
                command,
                kind,
                session,
                scale,
                paint_clip,
                paint_nodes,
                module_id,
                &mut scratch.node_commands,
                Some(commands.backdrop_regions()),
            );
        }
        if !scratch.batched_commands.is_empty() {
            self.execute_painter_commands_in_session(session, &scratch.batched_commands);
        }
        self.close_painter_layers(session);
    }

    /// Paint one selected command stream through several disjoint damage
    /// clips. The command stream is traversed once and the Skia canvas session
    /// is shared across every region; commands spanning more than one region
    /// are replayed only for the clips they intersect.
    pub fn render_selected_display_list_regions_for_module(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        buffer: &mut PixelBuffer,
        scale: f32,
        clips: &[(u32, u32, u32, u32)],
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        self.render_selected_display_list_regions_for_module_in_session(
            commands,
            &mut PixelCanvasSession::new(buffer),
            scale,
            clips,
            paint_nodes,
            module_id,
        );
    }

    pub fn render_selected_display_list_regions_for_module_in_session(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clips: &[(u32, u32, u32, u32)],
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) {
        let surface_clip = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let paint_clips = clipped_paint_regions(surface_clip, clips);
        if paint_clips.is_empty() {
            return;
        }

        let overlap = paint_regions_overlap(&paint_clips);
        let layered = !overlap && selection_has_layer_scopes(commands);
        if layered && let Some(region) = compact_damage_region(&paint_clips) {
            paint_with_region_clip(session, &region, |session, bounds| {
                self.render_selected_display_list_for_module_in_session(
                    commands,
                    session,
                    scale,
                    Some(bounds),
                    paint_nodes,
                    module_id,
                );
            });
            return;
        }
        self.prepare_named_render_sources(commands, session, scale, module_id);
        let mut scratch = self.render_scratch.borrow_mut();
        scratch.prepare(
            commands
                .len()
                .saturating_mul(paint_clips.len())
                .min(MAX_RETAINED_BATCH_COMMANDS),
        );
        if overlap || layered {
            for &paint_clip in &paint_clips {
                for (command, kind) in commands.iter_with_kinds() {
                    if session.scene_cache.is_none()
                        && self.try_append_display_self_paint_batch(
                            command,
                            kind,
                            scale,
                            paint_clip,
                            paint_nodes,
                            &mut scratch.batched_commands,
                        )
                    {
                        continue;
                    }
                    if !scratch.batched_commands.is_empty() {
                        self.execute_painter_commands_in_session(
                            session,
                            &scratch.batched_commands,
                        );
                        scratch.batched_commands.clear();
                    }
                    self.render_display_command(
                        command,
                        kind,
                        session,
                        scale,
                        paint_clip,
                        paint_nodes,
                        module_id,
                        &mut scratch.node_commands,
                        Some(commands.backdrop_regions()),
                    );
                }
                if !scratch.batched_commands.is_empty() {
                    self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                    scratch.batched_commands.clear();
                }
                self.close_painter_layers(session);
            }
            return;
        }
        for (command, kind) in commands.iter_with_kinds() {
            if paint_nodes.is_some_and(|nodes| !nodes.contains(&command.node.id)) {
                continue;
            }
            let command_clip = scaled_display_clip(command.clip, scale);
            for &paint_clip in &paint_clips {
                let effective_clip = intersect_clip(paint_clip, command_clip);
                if effective_clip.width <= 0 || effective_clip.height <= 0 {
                    continue;
                }
                if session.scene_cache.is_none()
                    && self.try_append_display_self_paint_batch(
                        command,
                        kind,
                        scale,
                        paint_clip,
                        paint_nodes,
                        &mut scratch.batched_commands,
                    )
                {
                    continue;
                }
                if !scratch.batched_commands.is_empty() {
                    self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                    scratch.batched_commands.clear();
                }
                self.render_display_command(
                    command,
                    kind,
                    session,
                    scale,
                    paint_clip,
                    paint_nodes,
                    module_id,
                    &mut scratch.node_commands,
                    Some(commands.backdrop_regions()),
                );
            }
        }
        if !scratch.batched_commands.is_empty() {
            self.execute_painter_commands_in_session(session, &scratch.batched_commands);
        }
        self.close_painter_layers(session);
    }

    /// Paint a selected display list while attributing raster time to a small,
    /// fixed set of command classes. Kept as a separate hot loop so normal
    /// painting pays no per-command clock or profiling branch cost.
    pub fn render_selected_display_list_for_module_with_attribution(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        buffer: &mut PixelBuffer,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) -> PaintCommandAttribution {
        self.render_selected_display_list_for_module_with_attribution_in_session(
            commands,
            &mut PixelCanvasSession::new(buffer),
            scale,
            clip,
            paint_nodes,
            module_id,
        )
    }

    pub fn render_selected_display_list_for_module_with_attribution_in_session(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) -> PaintCommandAttribution {
        let surface_clip = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let paint_clip = clip
            .map(|clip| {
                intersect_clip(
                    surface_clip,
                    ClipRect {
                        x: clip.0 as i32,
                        y: clip.1 as i32,
                        width: clip.2 as i32,
                        height: clip.3 as i32,
                    },
                )
            })
            .unwrap_or(surface_clip);

        let mut attribution = PaintCommandAttribution::default();
        self.prepare_named_render_sources(commands, session, scale, module_id);
        let mut scratch = self.render_scratch.borrow_mut();
        scratch.prepare(commands.len());
        let mut batched_command_count = 0_u64;
        for (command, kind) in commands.iter_with_kinds() {
            if session.scene_cache.is_none()
                && self.try_append_display_self_paint_batch(
                    command,
                    kind,
                    scale,
                    paint_clip,
                    paint_nodes,
                    &mut scratch.batched_commands,
                )
            {
                batched_command_count = batched_command_count.saturating_add(1);
                continue;
            }
            if !scratch.batched_commands.is_empty() {
                let started = std::time::Instant::now();
                self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                attribution.record(
                    PaintCommandClass::Primitive,
                    batched_command_count,
                    started.elapsed(),
                );
                scratch.batched_commands.clear();
                batched_command_count = 0;
            }
            let class = paint_command_class(command, kind);
            let started = std::time::Instant::now();
            self.render_display_command(
                command,
                kind,
                session,
                scale,
                paint_clip,
                paint_nodes,
                module_id,
                &mut scratch.node_commands,
                Some(commands.backdrop_regions()),
            );
            attribution.record(class, 1, started.elapsed());
        }
        if !scratch.batched_commands.is_empty() {
            let started = std::time::Instant::now();
            self.execute_painter_commands_in_session(session, &scratch.batched_commands);
            attribution.record(
                PaintCommandClass::Primitive,
                batched_command_count,
                started.elapsed(),
            );
        }
        self.close_painter_layers(session);
        attribution
    }

    /// Multi-region counterpart to
    /// [`Self::render_selected_display_list_for_module_with_attribution`].
    /// Attribution counts actual command/clip replays, matching the sum that
    /// callers previously produced by painting each region independently.
    pub fn render_selected_display_list_regions_for_module_with_attribution(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        buffer: &mut PixelBuffer,
        scale: f32,
        clips: &[(u32, u32, u32, u32)],
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) -> PaintCommandAttribution {
        self.render_selected_display_list_regions_for_module_with_attribution_in_session(
            commands,
            &mut PixelCanvasSession::new(buffer),
            scale,
            clips,
            paint_nodes,
            module_id,
        )
    }

    pub fn render_selected_display_list_regions_for_module_with_attribution_in_session(
        &self,
        commands: &SelectedDisplayListPaint<'_>,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clips: &[(u32, u32, u32, u32)],
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
    ) -> PaintCommandAttribution {
        let surface_clip = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let paint_clips = clipped_paint_regions(surface_clip, clips);
        if paint_clips.is_empty() {
            return PaintCommandAttribution::default();
        }

        let overlap = paint_regions_overlap(&paint_clips);
        let layered = !overlap && selection_has_layer_scopes(commands);
        if layered && let Some(region) = compact_damage_region(&paint_clips) {
            return paint_with_region_clip(session, &region, |session, bounds| {
                self.render_selected_display_list_for_module_with_attribution_in_session(
                    commands,
                    session,
                    scale,
                    Some(bounds),
                    paint_nodes,
                    module_id,
                )
            })
            .unwrap_or_default();
        }
        let mut attribution = PaintCommandAttribution::default();
        self.prepare_named_render_sources(commands, session, scale, module_id);
        let mut scratch = self.render_scratch.borrow_mut();
        scratch.prepare(
            commands
                .len()
                .saturating_mul(paint_clips.len())
                .min(MAX_RETAINED_BATCH_COMMANDS),
        );
        let mut batched_command_count = 0_u64;
        if overlap || layered {
            for &paint_clip in &paint_clips {
                for (command, kind) in commands.iter_with_kinds() {
                    if session.scene_cache.is_none()
                        && self.try_append_display_self_paint_batch(
                            command,
                            kind,
                            scale,
                            paint_clip,
                            paint_nodes,
                            &mut scratch.batched_commands,
                        )
                    {
                        batched_command_count = batched_command_count.saturating_add(1);
                        continue;
                    }
                    if !scratch.batched_commands.is_empty() {
                        let started = std::time::Instant::now();
                        self.execute_painter_commands_in_session(
                            session,
                            &scratch.batched_commands,
                        );
                        attribution.record(
                            PaintCommandClass::Primitive,
                            batched_command_count,
                            started.elapsed(),
                        );
                        scratch.batched_commands.clear();
                        batched_command_count = 0;
                    }
                    let class = paint_command_class(command, kind);
                    let started = std::time::Instant::now();
                    self.render_display_command(
                        command,
                        kind,
                        session,
                        scale,
                        paint_clip,
                        paint_nodes,
                        module_id,
                        &mut scratch.node_commands,
                        Some(commands.backdrop_regions()),
                    );
                    attribution.record(class, 1, started.elapsed());
                }
                if !scratch.batched_commands.is_empty() {
                    let started = std::time::Instant::now();
                    self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                    attribution.record(
                        PaintCommandClass::Primitive,
                        batched_command_count,
                        started.elapsed(),
                    );
                    scratch.batched_commands.clear();
                    batched_command_count = 0;
                }
                self.close_painter_layers(session);
            }
            return attribution;
        }
        for (command, kind) in commands.iter_with_kinds() {
            if paint_nodes.is_some_and(|nodes| !nodes.contains(&command.node.id)) {
                continue;
            }
            let command_clip = scaled_display_clip(command.clip, scale);
            for &paint_clip in &paint_clips {
                let effective_clip = intersect_clip(paint_clip, command_clip);
                if effective_clip.width <= 0 || effective_clip.height <= 0 {
                    continue;
                }
                if session.scene_cache.is_none()
                    && self.try_append_display_self_paint_batch(
                        command,
                        kind,
                        scale,
                        paint_clip,
                        paint_nodes,
                        &mut scratch.batched_commands,
                    )
                {
                    batched_command_count = batched_command_count.saturating_add(1);
                    continue;
                }
                if !scratch.batched_commands.is_empty() {
                    let started = std::time::Instant::now();
                    self.execute_painter_commands_in_session(session, &scratch.batched_commands);
                    attribution.record(
                        PaintCommandClass::Primitive,
                        batched_command_count,
                        started.elapsed(),
                    );
                    scratch.batched_commands.clear();
                    batched_command_count = 0;
                }
                let class = paint_command_class(command, kind);
                let started = std::time::Instant::now();
                self.render_display_command(
                    command,
                    kind,
                    session,
                    scale,
                    paint_clip,
                    paint_nodes,
                    module_id,
                    &mut scratch.node_commands,
                    Some(commands.backdrop_regions()),
                );
                attribution.record(class, 1, started.elapsed());
            }
        }
        if !scratch.batched_commands.is_empty() {
            let started = std::time::Instant::now();
            self.execute_painter_commands_in_session(session, &scratch.batched_commands);
            attribution.record(
                PaintCommandClass::Primitive,
                batched_command_count,
                started.elapsed(),
            );
        }
        self.close_painter_layers(session);
        attribution
    }

    fn try_append_display_self_paint_batch(
        &self,
        command: &DisplayPaintCommand,
        kind: DisplayPaintCommandKind,
        scale: f32,
        paint_clip: ClipRect,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        batched_commands: &mut Vec<PainterCommand>,
    ) -> bool {
        if kind != DisplayPaintCommandKind::Node {
            return false;
        }
        if paint_nodes.is_some_and(|nodes| !nodes.contains(&command.node.id)) {
            return false;
        }
        if command.node.requires_affine_paint() {
            return false;
        }
        if command.node.in_scroll_content {
            // The active canvas owns the content translation and viewport.
            // Flush batches at the coordinate boundary rather than moving a
            // batch's surface-space clips into a different canvas space.
            return false;
        }
        if !matches!(command.node.content, DisplayPaintContent::None) {
            return false;
        }
        let command_clip = scaled_display_clip(command.clip, scale);
        let clip = intersect_clip(paint_clip, command_clip);
        if clip.width <= 0 || clip.height <= 0 {
            return false;
        }
        let node_bounds = scaled_display_node_bounds(&command.node, scale);
        append_display_node_self_paint_commands(
            &command.node,
            scale,
            node_bounds,
            clip,
            batched_commands,
        )
    }

    /// `backdrop_regions` are the display list's in-surface backdrop read
    /// regions when known; `None` blurs every in-surface backdrop.
    fn render_display_command(
        &self,
        command: &DisplayPaintCommand,
        kind: DisplayPaintCommandKind,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        paint_clip: ClipRect,
        paint_nodes: Option<&HashSet<mesh_core_elements::NodeId>>,
        module_id: Option<&str>,
        node_commands: &mut Vec<PainterCommand>,
        backdrop_regions: Option<&[BackdropRegion]>,
    ) {
        if let Some(cache) = &session.scene_cache
            && (kind != DisplayPaintCommandKind::Node || command.node.in_scroll_content)
        {
            cache.borrow_mut().metrics.live_commands += 1;
        }
        let content_paint_clip = if command.node.in_scroll_content {
            let (_, dx, dy) = session.scroll_replay.expect("balanced scroll replay scope");
            local_clip_for(AffineTransform::translation(dx, dy), 1.0, paint_clip)
        } else {
            paint_clip
        };
        // Layer scope commands are bookkeeping, not drawing: a push runs even
        // when its region is outside the damage clip or its node is filtered
        // out of this pass, because dropping it would either leave the pop
        // restoring a layer that was never opened or paint the subtree
        // unblurred.
        let has_backdrop_input = |kind| {
            backdrop_regions.map_or(
                kind == DisplayPaintCommandKind::ApplyBackdropFilterInSurface,
                |regions| regions.iter().any(|r| r.node_id == command.node.id),
            )
        };
        match kind {
            DisplayPaintCommandKind::PushScrollContent => {
                debug_assert!(session.scroll_replay.is_none());
                let dx = -command.node.scrollbars.scroll_x * scale;
                let dy = -command.node.scrollbars.scroll_y * scale;
                let viewport = intersect_clip(paint_clip, scaled_display_clip(command.clip, scale));
                let clips: Vec<_> = command
                    .node
                    .ancestor_clips
                    .iter()
                    .map(|clip| mesh_core_elements::AffineClip {
                        transform: AffineTransform::scale(scale, scale).then(clip.transform),
                        ..clip.clone()
                    })
                    .collect();
                let save = self.paint_backend.begin_affine_node(
                    session,
                    AffineTransform::translation(dx, dy),
                    &clips,
                    1.0,
                    viewport,
                );
                session.scroll_replay = Some((save, dx, dy));
                return;
            }
            DisplayPaintCommandKind::PopScrollContent => {
                if let Some((save, _, _)) = session.scroll_replay.take() {
                    self.paint_backend.end_affine_node(session, save);
                }
                return;
            }
            DisplayPaintCommandKind::ApplyBackdropFilterCompositor
            | DisplayPaintCommandKind::ApplyBackdropFilterInSurface => {
                if !self.paint_backend_supports_backdrop_blur() {
                    if kind == DisplayPaintCommandKind::ApplyBackdropFilterInSurface {
                        self.record_painter_diagnostic(PainterDiagnostic {
                            backend_id: self.paint_backend_id(),
                            feature: UnsupportedPainterFeature::BackdropBlur,
                            message: "in-surface backdrop blur is unsupported; painting flat"
                                .to_string(),
                            source: Some(PainterDiagnosticSource {
                                node_id: Some(command.node.id),
                                property: Some("backdrop-filter".to_string()),
                            }),
                        });
                    }
                    return;
                }
                if has_backdrop_input(kind) {
                    self.render_backdrop_command(session, command, kind, scale, paint_clip);
                }
                return;
            }
            DisplayPaintCommandKind::ApplyBackdropRefraction
            | DisplayPaintCommandKind::ApplyBackdropRim => {
                self.render_backdrop_command(session, command, kind, scale, paint_clip);
                return;
            }
            DisplayPaintCommandKind::ApplyBackdropFilterRejected => {
                self.record_painter_diagnostic(PainterDiagnostic {
                    backend_id: self.paint_backend_id(),
                    feature: UnsupportedPainterFeature::BackdropBlur,
                    message: "backdrop blur rejected by presentation policy; painting flat"
                        .to_string(),
                    source: Some(PainterDiagnosticSource {
                        node_id: Some(command.node.id),
                        property: Some("backdrop-filter".to_string()),
                    }),
                });
                return;
            }
            DisplayPaintCommandKind::PushCompositingLayer => {
                let root = scaled_display_clip(command.clip, scale);
                let mut layer = PainterLayer::isolated(
                    intersect_clip(content_paint_clip, root),
                    command.node.style.opacity,
                    PainterBlendMode::from_style(command.node.style.mix_blend_mode),
                );
                layer.backdrop_root = root;
                layer.mask = command
                    .node
                    .has_mask()
                    .then(|| display_node_mask(&command.node, scale));
                if self.paint_backend_supports_backdrop_blur()
                    && command.node.group_backdrop.is_some_and(has_backdrop_input)
                {
                    let region = backdrop_regions
                        .and_then(|regions| regions.iter().find(|r| r.node_id == command.node.id));
                    let read = region.map_or(content_paint_clip, |r| {
                        FractionalScale::new(scale).device_rect(r.region)
                    });
                    layer.bounds = intersect_clip(content_paint_clip, root.union_bounds(read));
                    layer.copy_backdrop = true;
                }
                self.execute_painter_commands_in_session(
                    session,
                    &[PainterCommand::PushLayer(layer)],
                );
                return;
            }
            DisplayPaintCommandKind::PopCompositingLayer => {
                self.execute_painter_commands_in_session(session, &[PainterCommand::PopLayer]);
                return;
            }
            DisplayPaintCommandKind::PushFilterLayer => {
                let root = scaled_display_clip(command.clip, scale);
                let bounds = intersect_clip(paint_clip, root);
                let mut layer = PainterLayer::blurred(
                    bounds,
                    scaled_visual_filter(command.node.style.filter, scale),
                    self.blur_quality(),
                );
                layer.backdrop_root = root;
                if command.node.ancestor_clips.iter().any(|clip| clip.mask.is_some()) {
                    layer.clip_masks = Some((std::sync::Arc::clone(&command.node.ancestor_clips), scale));
                }
                if let Some(material) = &command.node.style.material {
                    layer.material = Some(super::material::PainterMaterial {
                        shader: material.clone(),
                        node_id: command.node.id,
                        bounds: scaled_display_node_bounds(&command.node, scale),
                        tint: command.node.style.color,
                        named_source: material.input_source.as_ref().and_then(|key| {
                            session.render_sources.get(key).cloned()
                                .unwrap_or_else(|| parent_picture(key))
                        }),
                    });
                }
                self.execute_painter_commands_in_session(
                    session,
                    &[PainterCommand::PushLayer(layer)],
                );
                return;
            }
            DisplayPaintCommandKind::PopFilterLayer => {
                self.execute_painter_commands_in_session(session, &[PainterCommand::PopLayer]);
                return;
            }
            _ => {}
        }
        if paint_nodes.is_some_and(|nodes| !nodes.contains(&command.node.id)) {
            return;
        }
        let command_clip = scaled_display_clip(command.clip, scale);
        let clip = intersect_clip(content_paint_clip, command_clip);
        if clip.width <= 0 || clip.height <= 0 {
            return;
        }
        match kind {
            DisplayPaintCommandKind::Node => {
                let node_bounds = scaled_display_node_bounds(&command.node, scale);
                // Scroll content draws under its scroll offset's translation;
                // a recording is reused only at the offset it was made at.
                let origin = if command.node.in_scroll_content {
                    session.with_canvas(|canvas| {
                        let matrix = canvas.local_to_device_as_3x3();
                        matrix.is_translate().then(|| {
                            (matrix.translate_x().to_bits(), matrix.translate_y().to_bits())
                        })
                    })
                    .flatten()
                } else {
                    Some((0, 0))
                };
                if let Some(cache) = session.scene_cache.clone()
                    && let Some(origin) = origin
                {
                    let key = crate::prepared_scene::NodePaintKey {
                        scale: scale.to_bits(),
                        bounds: (
                            node_bounds.x,
                            node_bounds.y,
                            node_bounds.width,
                            node_bounds.height,
                        ),
                        clip: (
                            clip.x - node_bounds.x,
                            clip.y - node_bounds.y,
                            clip.width,
                            clip.height,
                        ),
                        origin,
                        module: module_id.map(str::to_owned),
                        font_aliases: self.text_renderer.font_alias_fingerprint(),
                    };
                    let cached = cache.borrow_mut().get(&command.node, &key);
                    let (recording, offset) = cached.unwrap_or_else(|| {
                        let epoch = (
                            crate::prepared_scene::resource_completion_epoch(),
                            crate::surface::completion_snapshot(),
                        );
                        // Playback culls a picture by its bounds under the
                        // current matrix. Scroll content records in content
                        // coordinates, beyond the surface rectangle, so its
                        // bounds are the content-space clip it was painted to.
                        let bounds = if command.node.in_scroll_content {
                            skia_safe::Rect::from_xywh(
                                clip.x as f32,
                                clip.y as f32,
                                clip.width as f32,
                                clip.height as f32,
                            )
                        } else {
                            skia_safe::Rect::from_wh(
                                session.width() as f32,
                                session.height() as f32,
                            )
                        };
                        let mut recorder = skia_safe::PictureRecorder::new();
                        let canvas = recorder.begin_recording(bounds, false);
                        let images = crate::prepared_scene::SceneImages::default();
                        self.render_display_node_self(
                            &command.node,
                            &mut PixelCanvasSession::on_recording(
                                canvas,
                                session.width(),
                                session.height(),
                                images.clone(),
                            ),
                            scale,
                            node_bounds,
                            clip,
                            node_commands,
                            module_id,
                        );
                        let mut drawable = recorder
                            .finish_recording_as_drawable()
                            .expect("node recording");
                        let recording = std::rc::Rc::new(crate::prepared_scene::NodePicture {
                            picture: drawable.make_picture_snapshot(),
                            drawable: std::cell::RefCell::new(drawable),
                            images: images.borrow().values().cloned().collect(),
                        });
                        cache.borrow_mut().insert(&command.node, key, recording.clone(), epoch);
                        (recording, (0, 0))
                    });
                    session.with_canvas(|canvas| {
                        for image in &recording.images {
                            crate::prepared_scene::retain_image(image);
                        }
                        // Skia inlines small pictures into recording canvases. A drawable
                        // keeps one reference here and freezes its immutable record at snapshot.
                        if offset == (0, 0) {
                            canvas.draw_drawable(&mut recording.drawable.borrow_mut(), None);
                        } else {
                            let matrix = skia_safe::Matrix::translate((offset.0 as f32, offset.1 as f32));
                            canvas.draw_drawable(&mut recording.drawable.borrow_mut(), Some(&matrix));
                        }
                    });
                } else {
                    self.render_display_node_self(
                        &command.node,
                        session,
                        scale,
                        node_bounds,
                        clip,
                        node_commands,
                        module_id,
                    );
                }
            }
            DisplayPaintCommandKind::Scrollbars => {
                let bounds = scaled_display_node_bounds(&command.node, scale);
                let node = &command.node;
                if node.requires_affine_paint() {
                    let local_bounds = scaled_display_local_bounds(node, scale);
                    let local_clip = local_clip_for(node.transform, scale, clip);
                    let save_count = self.paint_backend.begin_affine_node(
                        session,
                        node.transform,
                        &node.ancestor_clips,
                        scale,
                        clip,
                    );
                    self.render_display_scrollbars_in_session(
                        node,
                        session,
                        scale,
                        local_bounds,
                        local_clip,
                    );
                    self.paint_backend.end_affine_node(session, save_count);
                } else {
                    self.render_display_scrollbars_in_session(node, session, scale, bounds, clip);
                }
            }
            DisplayPaintCommandKind::PushFilterLayer | DisplayPaintCommandKind::PopFilterLayer => {}
            DisplayPaintCommandKind::PushCompositingLayer
            | DisplayPaintCommandKind::PopCompositingLayer
            | DisplayPaintCommandKind::ApplyBackdropFilterCompositor
            | DisplayPaintCommandKind::ApplyBackdropFilterInSurface
            | DisplayPaintCommandKind::ApplyBackdropFilterRejected
            | DisplayPaintCommandKind::ApplyBackdropRefraction
            | DisplayPaintCommandKind::ApplyBackdropRim => {}
            DisplayPaintCommandKind::PushScrollContent
            | DisplayPaintCommandKind::PopScrollContent => {}
        }
    }

    fn render_display_node_self(
        &self,
        node: &DisplayPaintNode,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        bounds: ClipRect,
        clip: ClipRect,
        node_commands: &mut Vec<PainterCommand>,
        module_id: Option<&str>,
    ) {
        if node.requires_affine_paint() {
            let local_bounds = scaled_display_local_bounds(node, scale);
            let local_clip = local_clip_for(node.transform, scale, clip);
            let save_count = self.paint_backend.begin_affine_node(
                session,
                node.transform,
                &node.ancestor_clips,
                scale,
                clip,
            );
            self.render_display_node_self_in_space(
                node,
                session,
                scale,
                local_bounds,
                local_clip,
                node_commands,
                module_id,
            );
            self.paint_backend.end_affine_node(session, save_count);
            return;
        }
        self.render_display_node_self_in_space(
            node,
            session,
            scale,
            bounds,
            clip,
            node_commands,
            module_id,
        );
    }

    fn render_backdrop_command(
        &self,
        session: &mut PixelCanvasSession<'_>,
        command: &DisplayPaintCommand,
        kind: DisplayPaintCommandKind,
        scale: f32,
        paint_clip: ClipRect,
    ) {
        let node = &command.node;
        let device_clip = intersect_clip(paint_clip, scaled_display_clip(command.clip, scale));
        let (bounds, clip, local_to_surface, save) = if node.requires_affine_paint() {
            (
                scaled_display_local_bounds(node, scale),
                local_clip_for(node.transform, scale, device_clip),
                crate::shape_geometry::device_transform(node.transform, scale),
                self.paint_backend.begin_affine_node(
                    session,
                    node.transform,
                    &node.ancestor_clips,
                    scale,
                    device_clip,
                ),
            )
        } else {
            (
                scaled_display_node_bounds(node, scale),
                device_clip,
                AffineTransform::IDENTITY,
                None,
            )
        };
        let filter = scaled_visual_filter(node.style.backdrop_filter, scale);
        let commands = scooped_backdrop_commands(node, scale, bounds, kind, |radii| match kind {
            DisplayPaintCommandKind::ApplyBackdropRefraction => {
                let frame = self.backdrop_frame();
                PainterCommand::DrawBackdropRefraction {
                    rect: bounds,
                    radii,
                    filter,
                    local_to_surface,
                    frame: super::super::backdrop::BackdropFrame {
                        origin: (frame.origin.0 * scale, frame.origin.1 * scale),
                        output: (frame.output.0 * scale, frame.output.1 * scale),
                        source_beneath: frame.source_beneath,
                        compositor_glass: frame.compositor_glass,
                    },
                    clip,
                }
            }
            DisplayPaintCommandKind::ApplyBackdropRim => PainterCommand::DrawGlassRim {
                rect: bounds,
                radii,
                // A grain-only command under compositor glass stays unlit.
                filter: VisualFilter {
                    refract_edge: if self.backdrop_frame().compositor_glass {
                        0.0
                    } else {
                        filter.refract_edge
                    },
                    ..filter
                },
                clip,
            },
            _ => PainterCommand::ApplyFilter {
                rect: bounds,
                radii,
                filter: PainterFilter::Backdrop(filter, Some(node.id)),
                clip,
            },
        });
        self.execute_painter_commands_in_session(session, &commands);
        self.paint_backend.end_affine_node(session, save);
    }

    fn render_display_node_self_in_space(
        &self,
        node: &DisplayPaintNode,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        bounds: ClipRect,
        clip: ClipRect,
        node_commands: &mut Vec<PainterCommand>,
        module_id: Option<&str>,
    ) {
        let style = &node.style;
        let node_clip = intersect_clip(clip, bounds);
        if node_clip.width <= 0 || node_clip.height <= 0 {
            return;
        }

        let x = bounds.x;
        let y = bounds.y;

        node_commands.clear();
        if !matches!(node.content, DisplayPaintContent::Shape { .. }) {
            push_box_commands(node_commands, style, scale, bounds, clip, node_clip);
        }
        self.execute_painter_commands_in_session(session, node_commands);
        node_commands.clear();

        // While a layout animation resizes the box, content keeps its final
        // size at the painted origin and is clipped only where the box clips.
        let (w, h, node_clip) = match node.content_size {
            Some((width, height)) => {
                let w = (width * scale).round() as i32;
                let h = (height * scale).round() as i32;
                let content = ClipRect {
                    x,
                    y,
                    width: w.max(bounds.width),
                    height: h.max(bounds.height),
                };
                (w, h, intersect_clip(clip, content))
            }
            None => (bounds.width, bounds.height, node_clip),
        };

        match &node.content {
            DisplayPaintContent::Text(text) => {
                self.render_display_text_node(node, text, session, scale, x, y, node_clip, clip);
            }
            DisplayPaintContent::Input(input) => {
                self.render_display_input_node(node, input, session, scale, x, y, node_clip);
            }
            DisplayPaintContent::Icon(icon) => {
                self.render_display_icon_node(
                    node,
                    icon,
                    session,
                    x,
                    y,
                    w,
                    h,
                    node_clip,
                    node.module_id.as_deref().or(module_id),
                );
            }
            DisplayPaintContent::Checkmark(mark) => {
                self.render_display_checkmark_node(node, *mark, session, bounds, node_clip);
            }
            DisplayPaintContent::Shape { geometry: Some(shape), .. } => {
                shape_commands(node_commands, shape, style, scale, bounds, clip);
                self.execute_painter_commands_in_session(session, node_commands);
            }
            DisplayPaintContent::Shape { geometry: None, .. } | DisplayPaintContent::None => {}
        }
    }

    /// Paints the selected-state glyph of a `checkbox`/`radio` as a vector
    /// path tinted with the element's content color (session path).
    fn render_display_checkmark_node(
        &self,
        node: &DisplayPaintNode,
        mark: DisplayCheckmarkPaint,
        session: &mut PixelCanvasSession<'_>,
        bounds: ClipRect,
        clip: ClipRect,
    ) {
        if let Some(command) = checkmark_command(mark.kind, bounds, node.style.color, clip) {
            self.execute_painter_commands_in_session(session, &[command]);
        }
    }
}

fn clipped_paint_regions(
    surface_clip: ClipRect,
    clips: &[(u32, u32, u32, u32)],
) -> SmallVec<[ClipRect; 16]> {
    clips
        .iter()
        .filter_map(|&(x, y, width, height)| {
            let clip = intersect_clip(
                surface_clip,
                ClipRect {
                    x: x.min(i32::MAX as u32) as i32,
                    y: y.min(i32::MAX as u32) as i32,
                    width: width.min(i32::MAX as u32) as i32,
                    height: height.min(i32::MAX as u32) as i32,
                },
            );
            (clip.width > 0 && clip.height > 0).then_some(clip)
        })
        .collect()
}

fn compact_damage_region(clips: &[ClipRect]) -> Option<skia_safe::Region> {
    if clips.len() < 2 {
        return None;
    }
    let rects: SmallVec<[skia_safe::IRect; 16]> = clips
        .iter()
        .map(|clip| skia_safe::IRect::from_xywh(clip.x, clip.y, clip.width, clip.height))
        .collect();
    let mut region = skia_safe::Region::new();
    if !region.set_rects(&rects) {
        return None;
    }
    let bounds = region.bounds();
    let covered: i64 = rects
        .iter()
        .map(|r| i64::from(r.width()) * i64::from(r.height()))
        .sum();
    // An isolated Skia layer allocates across the bounding box, including
    // holes. Widely spaced damage was slower than separate clipped replays.
    (i64::from(bounds.width()) * i64::from(bounds.height()) <= covered.saturating_mul(4))
        .then_some(region)
}

fn paint_with_region_clip<R>(
    session: &mut PixelCanvasSession<'_>,
    region: &skia_safe::Region,
    paint: impl FnOnce(&mut PixelCanvasSession<'_>, (u32, u32, u32, u32)) -> R,
) -> Option<R> {
    let bounds = region.bounds();
    let saved = session.with_canvas(|canvas| {
        let saved = canvas.save();
        canvas.clip_region(region, None);
        saved
    })?;
    let result = paint(
        session,
        (
            bounds.left as u32,
            bounds.top as u32,
            bounds.width() as u32,
            bounds.height() as u32,
        ),
    );
    session.with_canvas(|canvas| {
        canvas.restore_to_count(saved);
    });
    Some(result)
}

fn selection_has_layer_scopes(commands: &SelectedDisplayListPaint<'_>) -> bool {
    commands
        .iter_with_kinds()
        .any(|(_, kind)| kind.is_layer_scope())
}

fn paint_regions_overlap(clips: &[ClipRect]) -> bool {
    clips.iter().enumerate().any(|(index, left)| {
        clips[index + 1..].iter().any(|right| {
            let overlap = intersect_clip(*left, *right);
            overlap.width > 0 && overlap.height > 0
        })
    })
}

fn paint_command_class(
    command: &DisplayPaintCommand,
    kind: DisplayPaintCommandKind,
) -> PaintCommandClass {
    if kind == DisplayPaintCommandKind::Scrollbars {
        return PaintCommandClass::Scrollbar;
    }
    match command.node.content {
        DisplayPaintContent::None => PaintCommandClass::Primitive,
        DisplayPaintContent::Text(_) => PaintCommandClass::Text,
        DisplayPaintContent::Icon(_) => PaintCommandClass::Icon,
        DisplayPaintContent::Input(_)
        | DisplayPaintContent::Checkmark(_)
        | DisplayPaintContent::Shape { .. } => PaintCommandClass::Control,
    }
}

fn append_display_node_self_paint_commands(
    node: &DisplayPaintNode,
    scale: f32,
    bounds: ClipRect,
    clip: ClipRect,
    commands: &mut Vec<PainterCommand>,
) -> bool {
    let style = &node.style;
    let node_clip = intersect_clip(clip, bounds);
    if node_clip.width <= 0 || node_clip.height <= 0 {
        return false;
    }

    let start_len = commands.len();
    push_box_commands(commands, style, scale, bounds, clip, node_clip);
    commands.len() > start_len
}

/// Shadows, background and border of one node. A box with scooped corners
/// paints its squared-off shape under a clip that removes the scoops, and its
/// outer shadows are kept out of them.
fn push_box_commands(
    commands: &mut Vec<PainterCommand>,
    style: &DisplayPaintStyle,
    scale: f32,
    bounds: ClipRect,
    clip: ClipRect,
    node_clip: ClipRect,
) {
    let radii = scale_corners(style.border_radius, scale);
    let scooped = style.corner_shape.scoops(radii);
    let paint_radii = if scooped {
        style.corner_shape.round_radii(radii)
    } else {
        radii
    };
    let mark = commands.len();
    if scooped {
        commands.push(PainterCommand::PushClip(PainterClip {
            mode: PainterClipMode::OutsideScoops,
            ..PainterClip::shape(bounds, radii, style.corner_shape)
        }));
    }
    let shadows = style
        .additional_box_shadows
        .iter()
        .rev()
        .chain(std::iter::once(&style.box_shadow))
        .copied()
        .filter(|shadow| !shadow.is_none())
        .map(|shadow| scaled_shadow(shadow, scale));
    let mut has_inset = false;
    for shadow in shadows.clone() {
        if shadow.inset {
            has_inset = true;
        } else {
            commands.push(PainterCommand::DrawShadow {
                rect: bounds,
                radii: paint_radii,
                shadow,
                clip,
            });
        }
    }
    close_scoop_clip(commands, scooped, mark);

    let mark = commands.len();
    if scooped {
        commands.push(PainterCommand::PushClip(PainterClip::shape(
            bounds,
            radii,
            style.corner_shape,
        )));
    }
    if style.background_color.a > 0 {
        push_fill_shape_command(
            commands,
            bounds,
            paint_radii,
            style.background_color,
            node_clip,
        );
    }
    push_background_paint_command(
        commands,
        &style.background_paint,
        BackgroundTiling {
            size: style.background_size,
            repeat: style.background_repeat,
            scale,
        },
        style.background_image_alpha,
        bounds,
        paint_radii,
        node_clip,
    );
    if has_inset {
        let widths = style.border_width;
        let edge = |value: f32| (value * scale).round().max(0.0);
        let widths = Edges {
            left: edge(widths.left),
            right: edge(widths.right),
            top: edge(widths.top),
            bottom: edge(widths.bottom),
        };
        if let Some(ring) =
            backend::ring_shape(bounds, paint_radii, widths).and_then(|shape| shape.ring)
        {
            let rect = ClipRect::new(
                bounds.x.saturating_add(widths.left as i32),
                bounds.y.saturating_add(widths.top as i32),
                bounds.width - widths.left as i32 - widths.right as i32,
                bounds.height - widths.top as i32 - widths.bottom as i32,
            );
            for shadow in shadows.filter(|shadow| shadow.inset) {
                commands.push(PainterCommand::DrawShadow {
                    rect,
                    radii: ring.inner,
                    shadow,
                    clip: node_clip,
                });
            }
        }
    }
    push_border_commands(
        commands,
        bounds,
        &style.border_width,
        style.border_style,
        paint_radii,
        style.border_color,
        scale,
        node_clip,
    );
    if scooped {
        push_scoop_border_commands(commands, style, scale, bounds, radii, node_clip);
    }
    close_scoop_clip(commands, scooped, mark);
    push_outline_command(commands, bounds, paint_radii, style.outline, scale, clip);
}

/// The border along each scooped corner's inward arc. The squared-off border
/// ends where the scoop clip removes the corner; a circle stroked around the
/// corner point, just outside the scoop, fills the band in between, and the
/// enclosing scoop clip keeps only the part inside the box. Its width is the
/// mean of the two edges meeting there.
fn push_scoop_border_commands(
    commands: &mut Vec<PainterCommand>,
    style: &DisplayPaintStyle,
    scale: f32,
    bounds: ClipRect,
    radii: Corners,
    clip: ClipRect,
) {
    let radii =
        crate::shape_geometry::normalize_corners(bounds.width as f32, bounds.height as f32, radii);
    let widths = &style.border_width;
    let colors = style.border_color;
    let (left, top) = (bounds.x as f32, bounds.y as f32);
    let (right, bottom) = (left + bounds.width as f32, top + bounds.height as f32);
    let shapes = style.corner_shape;
    // A scooped arc is one stroke, so it takes the color of the wider of the
    // two sides meeting there.
    let wider = |block: (f32, Color), inline: (f32, Color)| {
        if inline.0 > block.0 { inline.1 } else { block.1 }
    };
    let (top_side, right_side) = ((widths.top, colors.top), (widths.right, colors.right));
    let (bottom_side, left_side) = ((widths.bottom, colors.bottom), (widths.left, colors.left));
    for (shape, radius, cx, cy, width, color) in [
        (
            shapes.top_left,
            radii.top_left,
            left,
            top,
            (widths.top + widths.left) / 2.0,
            wider(top_side, left_side),
        ),
        (
            shapes.top_right,
            radii.top_right,
            right,
            top,
            (widths.top + widths.right) / 2.0,
            wider(top_side, right_side),
        ),
        (
            shapes.bottom_right,
            radii.bottom_right,
            right,
            bottom,
            (widths.bottom + widths.right) / 2.0,
            wider(bottom_side, right_side),
        ),
        (
            shapes.bottom_left,
            radii.bottom_left,
            left,
            bottom,
            (widths.bottom + widths.left) / 2.0,
            wider(bottom_side, left_side),
        ),
    ] {
        let width = width * scale;
        if shape != mesh_core_elements::style::CornerShape::Scoop
            || radius <= 0.0
            || width <= 0.0
            || color.a == 0
        {
            continue;
        }
        commands.push(PainterCommand::DrawPath {
            path: circle_path(cx, cy, radius + width / 2.0),
            paint: PainterPaint::stroke(color, width),
            clip,
        });
    }
}

/// The outline ring sits outside the border box like a shadow, so it uses
/// the shadow clip rather than the node's own.
fn push_outline_command(
    commands: &mut Vec<PainterCommand>,
    bounds: ClipRect,
    radii: Corners,
    outline: Outline,
    scale: f32,
    clip: ClipRect,
) {
    if outline.is_none() {
        return;
    }
    let width = outline.width * scale;
    let reach = (outline.extent() * scale).round() as i32;
    let rect = ClipRect {
        x: bounds.x - reach,
        y: bounds.y - reach,
        width: bounds.width + reach * 2,
        height: bounds.height + reach * 2,
    };
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let grow = |radius: f32| {
        if radius > 0.0 {
            radius + reach as f32
        } else {
            0.0
        }
    };
    commands.push(PainterCommand::DrawBorder {
        rect,
        radii: Corners {
            top_left: grow(radii.top_left),
            top_right: grow(radii.top_right),
            bottom_right: grow(radii.bottom_right),
            bottom_left: grow(radii.bottom_left),
        },
        widths: Edges::all(width),
        paint: PainterPaint::fill(outline.color),
        clip,
    });
}

/// Pop the scoop clip pushed at `mark`, or drop it when nothing was drawn
/// under it.
fn close_scoop_clip(commands: &mut Vec<PainterCommand>, scooped: bool, mark: usize) {
    if !scooped {
        return;
    }
    if commands.len() == mark + 1 {
        commands.truncate(mark);
    } else {
        commands.push(PainterCommand::PopClip);
    }
}

/// Glass shades the corner geometry itself. A backdrop blur uses the shape mask.
fn scooped_backdrop_commands(
    node: &DisplayPaintNode,
    scale: f32,
    bounds: ClipRect,
    kind: DisplayPaintCommandKind,
    command: impl FnOnce(Corners) -> PainterCommand,
) -> SmallVec<[PainterCommand; 3]> {
    let radii = scale_corners(node.style.border_radius, scale);
    let shapes = node.style.corner_shape;
    let mut commands = SmallVec::new();
    if !shapes.scoops(radii) {
        commands.push(command(radii));
        return commands;
    }
    if matches!(
        kind,
        DisplayPaintCommandKind::ApplyBackdropRefraction
            | DisplayPaintCommandKind::ApplyBackdropRim
    ) || node.style.backdrop_filter.refraction_reach() > 0.0
    {
        let radii = crate::shape_geometry::normalize_corners(
            bounds.width as f32,
            bounds.height as f32,
            radii,
        );
        // Negative shader radii identify the disks cut out of the rounded box.
        let signed = |radius: f32, shape| {
            if shape == mesh_core_elements::style::CornerShape::Scoop {
                -radius
            } else {
                radius
            }
        };
        let paint_radii = Corners {
            top_left: signed(radii.top_left, shapes.top_left),
            top_right: signed(radii.top_right, shapes.top_right),
            bottom_left: signed(radii.bottom_left, shapes.bottom_left),
            bottom_right: signed(radii.bottom_right, shapes.bottom_right),
        };
        commands.push(command(paint_radii));
        return commands;
    }
    commands.push(PainterCommand::PushClip(PainterClip::shape(
        bounds, radii, shapes,
    )));
    commands.push(command(shapes.round_radii(radii)));
    commands.push(PainterCommand::PopClip);
    commands
}

fn shape_commands(
    commands: &mut Vec<PainterCommand>,
    shape: &mesh_core_elements::ShapeGeometry,
    style: &DisplayPaintStyle,
    scale: f32,
    bounds: ClipRect,
    clip: ClipRect,
) {
    use mesh_core_elements::ShapeKind;
    let path = PainterPath {
        elements: shape_path_elements(shape.outline(), bounds.x, bounds.y, scale),
        fill_rule: shape.fill_rule(),
        round_stroke: matches!(shape.kind(), ShapeKind::Path(_)),
    };
    let node_clip = intersect_clip(clip, bounds);
    if shape.is_filled() {
        if style.background_color.a > 0 {
            commands.push(PainterCommand::DrawPath {
                path: path.clone(),
                paint: PainterPaint::fill(style.background_color),
                clip: node_clip,
            });
        }
        if style.background_paint != BackgroundPaint::None {
            commands.push(PainterCommand::PushPathClip { path: path.clone(), clip: node_clip });
            push_background_paint_command(
                commands,
                &style.background_paint,
                BackgroundTiling {
                    size: style.background_size,
                    repeat: style.background_repeat,
                    scale,
                },
                style.background_image_alpha,
                bounds,
                Corners::zero(),
                node_clip,
            );
            commands.push(PainterCommand::PopClip);
        }
    }
    let stroke_width = style.border_width.top * scale;
    if stroke_width > 0.0 && style.border_color.top.a > 0 {
        commands.push(PainterCommand::DrawPath {
            path: path.clone(),
            paint: PainterPaint::stroke(style.border_color.top, stroke_width),
            clip: node_clip,
        });
    }
    if !style.outline.is_none() {
        let reach = (style.outline.extent() * scale).floor() as i32;
        let clip = bounds.outset_intersect(reach, clip);
        commands.push(PainterCommand::DrawPathOutline {
            path,
            color: style.outline.color,
            width: style.outline.width * scale,
            gap: style.outline.offset.max(0.0) * scale,
            filled: shape.is_filled(),
            clip,
        });
    }
}

pub(super) fn shape_path_elements(
    outline: Vec<mesh_core_elements::ShapeOp>,
    x: i32,
    y: i32,
    scale: f32,
) -> Vec<PainterPathElement> {
    use mesh_core_elements::ShapeOp;
    let project_x = |value| x as f32 + value * scale;
    let project_y = |value| y as f32 + value * scale;
    outline
        .into_iter()
        .map(|op| match op {
            ShapeOp::Move(x, y) => PainterPathElement::MoveTo(project_x(x), project_y(y)),
            ShapeOp::Line(x, y) => PainterPathElement::LineTo(project_x(x), project_y(y)),
            ShapeOp::Quad(x1, y1, x, y) => PainterPathElement::QuadTo(
                project_x(x1), project_y(y1), project_x(x), project_y(y),
            ),
            ShapeOp::Cubic(x1, y1, x2, y2, x, y) => PainterPathElement::CubicTo(
                project_x(x1), project_y(y1), project_x(x2), project_y(y2), project_x(x), project_y(y),
            ),
            ShapeOp::Close => PainterPathElement::Close,
        })
        .collect()
}

/// Builds the vector-path draw command for a checkbox tick or radio dot.
fn checkmark_command(
    kind: CheckmarkKind,
    bounds: ClipRect,
    color: Color,
    clip: ClipRect,
) -> Option<PainterCommand> {
    if color.a == 0 || bounds.width <= 0 || bounds.height <= 0 {
        return None;
    }
    let x = bounds.x as f32;
    let y = bounds.y as f32;
    let w = bounds.width as f32;
    let h = bounds.height as f32;
    let min = w.min(h);
    Some(match kind {
        CheckmarkKind::Check => PainterCommand::DrawPath {
            path: PainterPath {
                elements: vec![
                    PainterPathElement::MoveTo(x + w * 0.22, y + h * 0.52),
                    PainterPathElement::LineTo(x + w * 0.42, y + h * 0.72),
                    PainterPathElement::LineTo(x + w * 0.78, y + h * 0.28),
                ],
                ..PainterPath::default()
            },
            paint: PainterPaint::stroke(color, (min * 0.14).max(1.5)),
            clip,
        },
        CheckmarkKind::Dot => PainterCommand::DrawPath {
            path: circle_path(x + w * 0.5, y + h * 0.5, min * 0.28),
            paint: PainterPaint::fill(color),
            clip,
        },
    })
}

/// Builds a closed circle path centered at (`cx`, `cy`) using the standard
/// four-cubic-bezier approximation (control-point ratio kappa ≈ 0.5523).
fn circle_path(cx: f32, cy: f32, r: f32) -> PainterPath {
    let k = r * 0.552_284_8;
    PainterPath {
        elements: vec![
            PainterPathElement::MoveTo(cx, cy - r),
            PainterPathElement::CubicTo(cx + k, cy - r, cx + r, cy - k, cx + r, cy),
            PainterPathElement::CubicTo(cx + r, cy + k, cx + k, cy + r, cx, cy + r),
            PainterPathElement::CubicTo(cx - k, cy + r, cx - r, cy + k, cx - r, cy),
            PainterPathElement::CubicTo(cx - r, cy - k, cx - k, cy - r, cx, cy - r),
            PainterPathElement::Close,
        ],
        ..PainterPath::default()
    }
}

fn push_fill_shape_command(
    commands: &mut Vec<PainterCommand>,
    rect: ClipRect,
    radii: Corners,
    color: Color,
    clip: ClipRect,
) {
    let paint = PainterPaint::fill(color);
    if corners_have_radius(radii) {
        commands.push(PainterCommand::DrawRoundedRect {
            rect,
            radii,
            paint,
            clip,
        });
    } else {
        commands.push(PainterCommand::DrawRect { rect, paint, clip });
    }
}

/// How `background-size` and `background-repeat` lay out a background.
#[derive(Debug, Clone, Copy)]
pub(super) struct BackgroundTiling {
    pub(super) size: mesh_core_elements::style::BackgroundSize,
    pub(super) repeat: mesh_core_elements::style::BackgroundRepeat,
    /// Device pixels per logical pixel.
    pub(super) scale: f32,
}

impl BackgroundTiling {
    /// Whether one tile covers `rect` whatever the image's own size, so the
    /// background draws untiled.
    fn covers(self, rect: ClipRect, intrinsic_matters: bool) -> bool {
        use mesh_core_elements::style::{BackgroundLength, BackgroundSize};
        if intrinsic_matters
            && !matches!(
                self.size,
                BackgroundSize::Explicit { width, height }
                    if width != BackgroundLength::Auto && height != BackgroundLength::Auto
            )
        {
            return false;
        }
        super::background_tiling::tile_layout(
            (rect.width as f32, rect.height as f32),
            None,
            self.size,
            self.repeat,
            self.scale,
        )
        .is_none_or(|layout| layout.covers_box(rect.width as f32, rect.height as f32))
    }
}

/// The gradient a legacy evenly spaced `to bottom` variant draws.
fn vertical_style_gradient(colors: &[Color]) -> mesh_core_elements::style::StyleGradient {
    let last = colors.len().saturating_sub(1).max(1) as f32;
    mesh_core_elements::style::StyleGradient {
        geometry: GradientGeometry::Linear {
            angle_degrees: 180.0,
        },
        stops: colors
            .iter()
            .enumerate()
            .map(|(index, &color)| mesh_core_elements::style::GradientStop {
                color,
                position: index as f32 / last,
            })
            .collect(),
        interpolation: None,
    }
}

pub(super) fn push_background_paint_command(
    commands: &mut Vec<PainterCommand>,
    paint: &BackgroundPaint,
    tiling: BackgroundTiling,
    image_alpha: u8,
    rect: ClipRect,
    radii: Corners,
    clip: ClipRect,
) {
    let intrinsic_matters = matches!(paint, BackgroundPaint::Image(_));
    if *paint != BackgroundPaint::None && !tiling.covers(rect, intrinsic_matters) {
        let source = match paint {
            BackgroundPaint::None => return,
            BackgroundPaint::Image(source) => TiledBackgroundSource::Image(PainterImage {
                source: PainterImageSource::Path(source.path.clone()),
            }),
            BackgroundPaint::LinearGradient(gradient) => TiledBackgroundSource::Gradient(
                vertical_style_gradient(&[gradient.from, gradient.to]),
            ),
            BackgroundPaint::MultiStopLinearGradient(colors) => {
                TiledBackgroundSource::Gradient(vertical_style_gradient(colors))
            }
            BackgroundPaint::Gradient(gradient) => TiledBackgroundSource::Gradient(gradient.clone()),
        };
        commands.push(PainterCommand::DrawTiledBackground {
            background: TiledBackground {
                source,
                size: tiling.size,
                repeat: tiling.repeat,
                scale: tiling.scale,
                alpha: image_alpha,
            },
            rect,
            radii,
            clip,
        });
        return;
    }
    match paint {
        BackgroundPaint::None => {}
        BackgroundPaint::Image(source) => {
            if corners_have_radius(radii) {
                commands.push(PainterCommand::PushClip(PainterClip::shape(
                    rect,
                    radii,
                    Default::default(),
                )));
            }
            commands.push(PainterCommand::DrawImage {
                image: PainterImage {
                    source: PainterImageSource::Path(source.path.clone()),
                },
                rect,
                paint: PainterPaint::fill(Color {
                    a: image_alpha,
                    ..Color::WHITE
                }),
                clip,
            });
            if corners_have_radius(radii) {
                commands.push(PainterCommand::PopClip);
            }
        }
        BackgroundPaint::MultiStopLinearGradient(colors) => {
            if colors.len() >= 2 {
                commands.push(PainterCommand::DrawLinearGradient {
                    gradient: PainterLinearGradient {
                        from: colors[0],
                        to: colors[colors.len() - 1],
                        intermediate: colors[1..colors.len() - 1].to_vec(),
                    },
                    rect,
                    radii,
                    clip,
                });
            }
        }
        BackgroundPaint::LinearGradient(gradient) => {
            commands.push(PainterCommand::DrawLinearGradient {
                gradient: PainterLinearGradient {
                    intermediate: Vec::new(),
                    from: gradient.from,
                    to: gradient.to,
                },
                rect,
                radii,
                clip,
            });
        }
        BackgroundPaint::Gradient(gradient) => {
            commands.push(PainterCommand::DrawGradient {
                gradient: gradient.clone(),
                rect,
                radii,
                clip,
            });
        }
    }
}

pub(super) fn push_border_commands(
    commands: &mut Vec<PainterCommand>,
    bounds: ClipRect,
    border_widths: &Edges,
    border_style: mesh_core_elements::BorderStyle,
    radii: Corners,
    colors: mesh_core_elements::style::BorderColors,
    scale: f32,
    clip: ClipRect,
) {
    if border_style == mesh_core_elements::BorderStyle::None || !colors.paints(border_widths) {
        return;
    }
    let widths = Edges {
        top: (border_widths.top * scale).max(0.0),
        right: (border_widths.right * scale).max(0.0),
        bottom: (border_widths.bottom * scale).max(0.0),
        left: (border_widths.left * scale).max(0.0),
    };
    let Some(color) = colors.uniform(border_widths) else {
        push_border_side_commands(commands, bounds, widths, border_style, radii, colors, clip);
        return;
    };
    commands.push(PainterCommand::DrawBorder {
        rect: bounds,
        radii,
        widths,
        paint: PainterPaint::fill(color).with_border_style(border_style),
        clip,
    });
}

/// Borders whose visible sides differ in color. Each distinct color draws the
/// whole border ring clipped to its sides' regions, which meet along the CSS
/// mitre line from the outer corner through the padding-box corner. The line
/// runs on past the inner corner arc so a rounded corner splits along it too.
fn push_border_side_commands(
    commands: &mut Vec<PainterCommand>,
    bounds: ClipRect,
    widths: Edges,
    border_style: mesh_core_elements::BorderStyle,
    radii: Corners,
    colors: mesh_core_elements::style::BorderColors,
    clip: ClipRect,
) {
    let (x0, y0) = (bounds.x as f32, bounds.y as f32);
    let (x1, y1) = (x0 + bounds.width as f32, y0 + bounds.height as f32);
    let (center_x, center_y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    // The far end of a corner's mitre line: past the inner corner arc by a
    // pixel, so the region's inner edge never trims the ring's own edge
    // coverage, and never beyond the box centre, so regions cannot cross.
    let mitre_end = |corner_x: f32, corner_y: f32, inline: f32, block: f32, radius: f32| {
        let (sign_x, sign_y) = (
            if corner_x < center_x { 1.0 } else { -1.0 },
            if corner_y < center_y { 1.0 } else { -1.0 },
        );
        let inner_radius = (radius - inline.max(block)).max(0.0);
        let shorter = match (inline > 0.0, block > 0.0) {
            (true, true) => inline.min(block),
            _ => inline.max(block),
        };
        if shorter <= 0.0 {
            return (corner_x, corner_y);
        }
        let mut reach = 1.0 + (inner_radius + 1.0) / shorter;
        if inline > 0.0 {
            reach = reach.min((center_x - corner_x).abs() / inline);
        }
        if block > 0.0 {
            reach = reach.min((center_y - corner_y).abs() / block);
        }
        (
            corner_x + sign_x * inline * reach,
            corner_y + sign_y * block * reach,
        )
    };
    let top_left = mitre_end(x0, y0, widths.left, widths.top, radii.top_left);
    let top_right = mitre_end(x1, y0, widths.right, widths.top, radii.top_right);
    let bottom_right = mitre_end(x1, y1, widths.right, widths.bottom, radii.bottom_right);
    let bottom_left = mitre_end(x0, y1, widths.left, widths.bottom, radii.bottom_left);
    let sides = [
        (widths.top, colors.top, [(x0, y0), (x1, y0), top_right, top_left]),
        (widths.right, colors.right, [(x1, y0), (x1, y1), bottom_right, top_right]),
        (widths.bottom, colors.bottom, [(x1, y1), (x0, y1), bottom_left, bottom_right]),
        (widths.left, colors.left, [(x0, y1), (x0, y0), top_left, bottom_left]),
    ];
    let paints = |width: f32, color: Color| width > 0.0 && color.a > 0;
    for (index, &(width, color, _)) in sides.iter().enumerate() {
        if !paints(width, color)
            || sides[..index]
                .iter()
                .any(|&(width, earlier, _)| paints(width, earlier) && earlier == color)
        {
            continue;
        }
        let mut elements = Vec::new();
        for (_, _, region) in sides
            .iter()
            .filter(|&&(width, other, _)| paints(width, other) && other == color)
        {
            elements.push(PainterPathElement::MoveTo(region[0].0, region[0].1));
            elements.extend(
                region[1..]
                    .iter()
                    .map(|&(x, y)| PainterPathElement::LineTo(x, y)),
            );
            elements.push(PainterPathElement::Close);
        }
        commands.push(PainterCommand::PushPathClip {
            path: PainterPath {
                elements,
                ..PainterPath::default()
            },
            clip,
        });
        commands.push(PainterCommand::DrawBorder {
            rect: bounds,
            radii,
            widths,
            paint: PainterPaint::fill(color).with_border_style(border_style),
            clip,
        });
        commands.push(PainterCommand::PopClip);
    }
}

fn scale_corners(corners: Corners, scale: f32) -> Corners {
    Corners {
        top_left: corners.top_left * scale,
        top_right: corners.top_right * scale,
        bottom_right: corners.bottom_right * scale,
        bottom_left: corners.bottom_left * scale,
    }
}

fn corners_have_radius(corners: Corners) -> bool {
    corners.top_left > 0.5
        || corners.top_right > 0.5
        || corners.bottom_right > 0.5
        || corners.bottom_left > 0.5
}

fn scaled_visual_filter(filter: VisualFilter, scale: f32) -> VisualFilter {
    VisualFilter {
        blur_radius: filter.blur_radius * scale,
        refract: filter.refract,
        refract_depth: filter.refract_depth * scale,
        refract_edge: filter.refract_edge * scale,
        refract_curve: filter.refract_curve,
        dispersion: filter.dispersion,
        grain: filter.grain,
        reflection: filter.reflection,
        saturate: filter.saturate,
        brightness: filter.brightness,
    }
}

/// The node's `mask-image` and `scroll-fade` over its border box. A scroll
/// fade covers only the edges with content scrolled past them, growing with
/// the scroll distance up to the authored length.
fn display_node_mask(node: &DisplayPaintNode, scale: f32) -> super::backend::PainterMask {
    let (transform, width, height) = if node.requires_affine_paint() {
        (
            crate::shape_geometry::device_transform(node.transform, scale),
            node.local_layout.width * scale,
            node.local_layout.height * scale,
        )
    } else {
        let bounds = scaled_display_node_bounds(node, scale);
        (
            AffineTransform::translation(bounds.x as f32, bounds.y as f32),
            bounds.width as f32,
            bounds.height as f32,
        )
    };
    let fade = node.style.scroll_fade;
    let scroll = node.scrollbars;
    let edge = |distance: f32| (fade.min(distance.max(0.0))) * scale;
    super::backend::PainterMask {
        transform,
        width,
        height,
        scale,
        image: node.style.mask_image.clone(),
        fade: if fade > 0.0 {
            [
                edge(scroll.scroll_y),
                edge(scroll.max_x - scroll.scroll_x),
                edge(scroll.max_y - scroll.scroll_y),
                edge(scroll.scroll_x),
            ]
        } else {
            [0.0; 4]
        },
    }
}

fn scaled_display_local_bounds(node: &DisplayPaintNode, scale: f32) -> ClipRect {
    FractionalScale::new(scale).device_layout_rect(mesh_core_elements::LayoutRect {
        x: 0.0,
        y: 0.0,
        width: node.local_layout.width,
        height: node.local_layout.height,
    })
}

fn local_clip_for(transform: AffineTransform, scale: f32, clip: ClipRect) -> ClipRect {
    let device_transform = crate::shape_geometry::device_transform(transform, scale);
    let Some(inverse) = device_transform.inverse() else {
        return ClipRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    };
    let local = inverse.transform_rect(mesh_core_elements::LayoutRect {
        x: clip.x as f32,
        y: clip.y as f32,
        width: clip.width.max(0) as f32,
        height: clip.height.max(0) as f32,
    });
    FractionalScale::identity().device_layout_rect(local)
}

fn scaled_display_node_bounds(node: &DisplayPaintNode, scale: f32) -> ClipRect {
    FractionalScale::new(scale).device_layout_rect(node.layout)
}

fn scaled_display_clip(clip: DisplayListClip, scale: f32) -> ClipRect {
    FractionalScale::new(scale).device_layout_rect(mesh_core_elements::LayoutRect {
        x: clip.x as f32,
        y: clip.y as f32,
        width: clip.width.max(0) as f32,
        height: clip.height.max(0) as f32,
    })
}
