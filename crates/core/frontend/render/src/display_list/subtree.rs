use std::sync::Arc;

use mesh_core_elements::{AffineClipStack, AffineTransform, NodeId};

use super::blur::*;
use super::build::*;
use super::paint_node::*;
use super::sequence::PaintSequence;
use super::spans::{PaintSpanSequence, SpanLink};
use super::types::*;

#[derive(Debug, Clone)]
pub(super) struct RetainedPaintSubtree {
    pub(super) generation: u64,
    pub(super) commands: Arc<PaintSequence<DisplayPaintCommand>>,
    pub(super) effect_overflow_count: u64,
    pub(super) pruning: PruningMetrics,
    pub(super) command_span: Option<RetainedSubtreeSpan>,
    pub(super) child_coverage: super::coverage::ChildCoverage,
    pub(super) spans: Arc<PaintSpanSequence>,
    pub(super) scroll_viewport: Option<DamageRect>,
    /// The owner's scroll offset when `scroll_viewport` is set.
    pub(super) scroll_offset: (f32, f32),
    /// Whether the owner clips its children to its box.
    pub(super) clips_children: bool,
    /// What the subtree inherited when it was built. A clean node paints the
    /// same commands for as long as this is unchanged.
    pub(super) space: Option<PaintSpace>,
}

impl Default for RetainedPaintSubtree {
    fn default() -> Self {
        Self {
            generation: 0,
            commands: Arc::new(PaintSequence::default()),
            effect_overflow_count: 0,
            pruning: PruningMetrics::default(),
            command_span: None,
            child_coverage: Default::default(),
            spans: Arc::new(PaintSpanSequence::default()),
            scroll_viewport: None,
            scroll_offset: (0.0, 0.0),
            clips_children: false,
            space: None,
        }
    }
}

/// The coordinate space and clips a node paints in.
#[derive(Debug, Clone)]
pub(super) struct PaintSpace {
    pub(super) transform: AffineTransform,
    pub(super) ancestor_clips: AffineClipStack,
    pub(super) clip: DisplayListClip,
    pub(super) in_scroll_content: bool,
}

impl PartialEq for PaintSpace {
    fn eq(&self, other: &Self) -> bool {
        self.transform == other.transform
            && self.clip == other.clip
            && self.in_scroll_content == other.in_scroll_content
            && self.ancestor_clips.as_slice() == other.ancestor_clips.as_slice()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RetainedSubtreeSpan {
    pub(super) bounds: DamageRect,
    pub(super) local_bounds: DamageRect,
    pub(super) includes_scrollbars: bool,
    pub(super) local_includes_scrollbars: bool,
}

#[derive(Debug, Default)]
pub(super) struct PaintSubtreeBuilder {
    pub(super) commands: Vec<DisplayPaintCommand>,
    command_children: Vec<(usize, Arc<PaintSequence<DisplayPaintCommand>>)>,
    child_command_count: usize,
    pub(super) effect_overflow_count: u64,
    pub(super) pruning: PruningMetrics,
    pub(super) bounds: DamageRect,
    pub(super) local_bounds: DamageRect,
    /// Union of the children's bounds only. A blur layer inflates this — and
    /// not the node's own bounds, which `visual_clip_for` already padded — to
    /// find the region the layer composites.
    pub(super) child_bounds: DamageRect,
    pub(super) includes_scrollbars: bool,
    pub(super) local_includes_scrollbars: bool,
    pub(super) local_command_count: usize,
    pub(super) child_spans: Vec<SpanLink>,
    child_coverage: Vec<(NodeId, DamageRect)>,
}

impl PaintSubtreeBuilder {
    pub(super) fn with_children(count: usize) -> Self {
        Self {
            command_children: Vec::with_capacity(count),
            child_spans: Vec::with_capacity(count),
            child_coverage: Vec::with_capacity(count),
            ..Self::default()
        }
    }

    pub(super) fn push_command(&mut self, command: DisplayPaintCommand) {
        let bounds = command_bounds(&command);
        if command_has_effect_overflow(&command) {
            self.effect_overflow_count = self.effect_overflow_count.saturating_add(1);
        }
        self.bounds = if self.bounds.width == 0 || self.bounds.height == 0 {
            bounds
        } else {
            self.bounds.union(bounds)
        };
        self.local_bounds = if self.local_bounds.width == 0 || self.local_bounds.height == 0 {
            bounds
        } else {
            self.local_bounds.union(bounds)
        };
        if matches!(command.kind, DisplayPaintCommandKind::Scrollbars) {
            self.includes_scrollbars = true;
            self.local_includes_scrollbars = true;
        }
        self.local_command_count = self.local_command_count.saturating_add(1);
        self.commands.push(command);
    }

    pub(super) fn append_child(&mut self, id: NodeId, child_subtree: &RetainedPaintSubtree) {
        self.child_coverage.push((
            id,
            child_subtree
                .command_span
                .map_or(DamageRect::default(), |span| span.bounds),
        ));
        self.effect_overflow_count = self
            .effect_overflow_count
            .saturating_add(child_subtree.effect_overflow_count);
        if let Some(span) = child_subtree.command_span {
            self.bounds = if self.bounds.width == 0 || self.bounds.height == 0 {
                span.bounds
            } else {
                self.bounds.union(span.bounds)
            };
            self.child_bounds = if self.child_bounds.width == 0 || self.child_bounds.height == 0 {
                span.bounds
            } else {
                self.child_bounds.union(span.bounds)
            };
            self.includes_scrollbars |= span.includes_scrollbars;
        }

        let child_offset = self.commands.len() + self.child_command_count;
        if let Some(link) = child_subtree.spans.child_link(child_offset) {
            self.child_spans.push(link);
        }
        self.command_children
            .push((self.commands.len(), Arc::clone(&child_subtree.commands)));
        self.child_command_count += child_subtree.commands.len();
    }

    pub(super) fn append_pruning(&mut self, child_subtree: &RetainedPaintSubtree) {
        self.pruning.omitted_subtrees = self
            .pruning
            .omitted_subtrees
            .saturating_add(child_subtree.pruning.omitted_subtrees);
        self.pruning.omitted_nodes = self
            .pruning
            .omitted_nodes
            .saturating_add(child_subtree.pruning.omitted_nodes);
        self.pruning.omitted_commands = self
            .pruning
            .omitted_commands
            .saturating_add(child_subtree.pruning.omitted_commands);
        self.pruning.preclipped_descendants = self
            .pruning
            .preclipped_descendants
            .saturating_add(child_subtree.pruning.preclipped_descendants);
    }

    /// Widens the open filter layer's push clip to the region the layer
    /// composites: this node's own visual bounds (already padded by
    /// `visual_clip_for`) unioned with its descendants' bounds grown by the
    /// blur kernel's reach, clipped to what the node was allowed to paint
    /// into. The subtree's extent is only known once its children have been
    /// appended, so the push command is emitted first and patched here.
    pub(super) fn grow_filter_layer_bounds(&mut self, clip: DisplayListClip, blur_pad: f32) {
        let pad = blur_pad.ceil() as i32;
        let viewport = crate::DeviceRect::from(clip);
        let own =
            crate::DeviceRect::from_damage_rect(self.local_bounds).intersection_bounds(viewport);
        let region = if self.child_bounds.width > 0 && self.child_bounds.height > 0 {
            let children = crate::DeviceRect::from_damage_rect(self.child_bounds)
                .outset_intersect(pad, viewport);
            own.union_bounds(children)
        } else {
            own
        };
        let region = DisplayListClip::from(region);
        let Some(push) = self
            .commands
            .iter_mut()
            .find(|command| command.kind == DisplayPaintCommandKind::PushFilterLayer)
        else {
            return;
        };
        push.clip = region;
        // The layer composites the whole padded region, so the subtree's
        // damage bounds have to cover it or a repaint would leave a stale
        // blur ring behind.
        let padded = DamageRect {
            x: region.x.max(0) as u32,
            y: region.y.max(0) as u32,
            width: region.width.max(0) as u32,
            height: region.height.max(0) as u32,
        };
        self.bounds = self.bounds.union(padded);
        self.local_bounds = self.local_bounds.union(padded);
    }

    /// Widens the outer compositing group to cover every visual pixel in the
    /// subtree. This is patched after children and any inner filter layer have
    /// been appended, so nested effects are included in the group bounds.
    pub(super) fn grow_compositing_layer_bounds(&mut self, clip: DisplayListClip) {
        let region = intersect_display_clip(
            clip,
            DisplayListClip {
                x: self.bounds.x as i32,
                y: self.bounds.y as i32,
                width: self.bounds.width as i32,
                height: self.bounds.height as i32,
            },
        );
        let Some(push) = self
            .commands
            .iter_mut()
            .find(|command| command.kind == DisplayPaintCommandKind::PushCompositingLayer)
        else {
            return;
        };
        push.clip = region;
    }

    pub(super) fn into_retained(
        self,
        generation: u64,
        layer_scope: bool,
        owner: NodeId,
    ) -> RetainedPaintSubtree {
        let command_count = self.local_command_count;
        let subtree_end = self.commands.len() + self.child_command_count;
        let command_span = if subtree_end == 0 {
            None
        } else {
            Some(RetainedSubtreeSpan {
                bounds: self.bounds,
                local_bounds: self.local_bounds,
                includes_scrollbars: self.includes_scrollbars,
                local_includes_scrollbars: self.local_includes_scrollbars,
            })
        };
        let mut trailing = Vec::new();
        let spans = match command_span {
            Some(span) if layer_scope => vec![RetainedCommandSpan {
                owner,
                start: 0,
                end: subtree_end,
                bounds: span.bounds,
                command_count: subtree_end,
                includes_scrollbars: span.includes_scrollbars,
            }],
            Some(span) if command_count > 0 => {
                let has_children = subtree_end > command_count;
                let leading =
                    command_count.saturating_sub(usize::from(span.local_includes_scrollbars));
                let mut spans = Vec::with_capacity(1);
                if !has_children {
                    spans.push(RetainedCommandSpan {
                        owner,
                        start: 0,
                        end: command_count,
                        bounds: span.local_bounds,
                        command_count,
                        includes_scrollbars: span.local_includes_scrollbars,
                    });
                } else {
                    spans.push(RetainedCommandSpan {
                        owner,
                        start: 0,
                        end: leading,
                        bounds: span.local_bounds,
                        command_count: leading,
                        includes_scrollbars: false,
                    });
                    if span.local_includes_scrollbars {
                        let scrollbar_index = subtree_end.saturating_sub(1);
                        trailing.push(RetainedCommandSpan {
                            owner,
                            start: scrollbar_index,
                            end: subtree_end,
                            bounds: span.local_bounds,
                            command_count: 1,
                            includes_scrollbars: true,
                        });
                    }
                }
                spans
            }
            _ => Vec::new(),
        };
        let children = if layer_scope {
            Vec::new()
        } else {
            self.child_spans
        };
        RetainedPaintSubtree {
            generation,
            commands: Arc::new(PaintSequence::assemble(
                self.commands,
                self.command_children,
            )),
            effect_overflow_count: self.effect_overflow_count,
            pruning: self.pruning,
            command_span,
            child_coverage: super::coverage::ChildCoverage::new(self.child_coverage),
            spans: Arc::new(PaintSpanSequence::compose_links(spans, children, trailing)),
            scroll_viewport: None,
            scroll_offset: (0.0, 0.0),
            clips_children: false,
            space: None,
        }
    }
}

pub(super) type RetainedCommandSpan = FramePaintReplaySpan;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SelectedCommandSpan {
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct LocalReuseMetrics {
    pub(super) reused_segments: u64,
    pub(super) rebuilt_segments: u64,
    pub(super) rebuilt_commands: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalReuseDecision {
    RebuildDirtySubtrees,
    FallbackFull { broad_dirty: bool },
}
