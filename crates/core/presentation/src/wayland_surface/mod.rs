//! wlr-layer-shell backend.
//!
//! Replaces `dev_window` (minifb XDG-toplevel) with real layer-shell surfaces so
//! panels/launchers/overlays are placed by the compositor as shell chrome
//! instead of being tiled as windows.

mod backend;
mod handlers;
mod idle_inhibit;
mod keyboard_hold;
mod outside_dismissal;
mod popup;
mod session_lock;
mod state;
mod transfer;
pub use transfer::{DragAction, DragEvent};

pub use backend::{
    ContentExtent, LayerSurfaceSizePolicy, LayerWireExtent, LayerWireSize, SurfaceConfig,
    SurfaceExtent, SurfaceExtentError, SurfacePadding, UnmeasuredSize, WaylandSurfaceBackend,
};
pub use state::PresentationSample;
pub use popup::{
    PlacedPopup, PopupAnchor, PopupConfig, PopupConstraint, PopupGravity, PopupPlacement,
};

use crate::dev_window::{DevWindowEvent, DevWindowKeyEvent, KeyMods};
use crate::{
    PresentStatus, PresentationError, SurfaceGeneration, SurfaceLifecycleEvent, SurfaceStateStatus,
};
use mesh_core_wayland::{
    Edge, KeyboardMode, Layer as MeshLayer, SurfaceRole, WindowDecorations, WindowOptions,
    WindowStates,
};
use rustix::event::{PollFd, PollFlags, poll};
use smithay_client_toolkit::{
    activation::{ActivationHandler, ActivationState, RequestData},
    compositor::{CompositorHandler, CompositorState, Region, Surface},
    delegate_activation, delegate_compositor, delegate_keyboard, delegate_layer, delegate_output,
    delegate_pointer, delegate_registry, delegate_seat, delegate_shm, delegate_touch,
    delegate_xdg_popup, delegate_xdg_window,
    globals::GlobalData,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability as SeatCapability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keymap, Keysym, Modifiers, RepeatInfo},
        pointer::{
            AxisScroll, CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec,
            ThemedPointer,
        },
        touch::TouchHandler,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            XdgPositioner, XdgShell, XdgSurface as XdgSurfaceExt,
            popup::{ConfigureKind, Popup, PopupConfigure, PopupHandler},
            window::{
                Window, WindowConfigure, WindowDecorations as SctkWindowDecorations, WindowHandler,
            },
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use state::State;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle,
    backend::{ObjectId, WaylandError},
    globals::registry_queue_init,
    protocol::{
        wl_callback, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface, wl_touch,
    },
};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::{self, ExtBackgroundEffectManagerV1},
    ext_background_effect_surface_v1::{self, ExtBackgroundEffectSurfaceV1},
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1, wp_fractional_scale_v1::WpFractionalScaleV1,
};
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
    zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_hold_v1, zwp_pointer_gesture_hold_v1::ZwpPointerGestureHoldV1,
    zwp_pointer_gesture_pinch_v1, zwp_pointer_gesture_pinch_v1::ZwpPointerGesturePinchV1,
    zwp_pointer_gesture_swipe_v1, zwp_pointer_gesture_swipe_v1::ZwpPointerGestureSwipeV1,
    zwp_pointer_gestures_v1, zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3,
    zwp_text_input_v3::ZwpTextInputV3,
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::{self, ExtIdleNotifierV1},
};
use wayland_protocols::wp::presentation_time::client::{
    wp_presentation::{self, WpPresentation},
    wp_presentation_feedback::{self, WpPresentationFeedback},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter, wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::{
    self, ZxdgDecorationManagerV1,
};
use wayland_protocols::xdg::shell::client::xdg_surface;
use wayland_protocols_hyprland::focus_grab::v1::client::{
    hyprland_focus_grab_manager_v1, hyprland_focus_grab_manager_v1::HyprlandFocusGrabManagerV1,
    hyprland_focus_grab_v1, hyprland_focus_grab_v1::HyprlandFocusGrabV1,
};
use wayland_protocols_plasma::blur::client::{
    org_kde_kwin_blur, org_kde_kwin_blur::OrgKdeKwinBlur, org_kde_kwin_blur_manager,
    org_kde_kwin_blur_manager::OrgKdeKwinBlurManager,
};

/// Size of the shared SHM pool before any surface paints on the CPU, and
/// what it returns to once none does.
const INITIAL_SHM_POOL_BYTES: usize = 256 * 256 * 4;
