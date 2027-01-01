#include "titlebar.hpp"
#include "state.hpp"

#include <hyprland/src/desktop/rule/windowRule/WindowRuleApplicator.hpp>
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/view/window/Window.hpp>
#include <hyprland/src/desktop/view/window/WindowPresentation.hpp>
#include <hyprland/src/managers/fullscreen/FullscreenController.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/render/decorations/DecorationPositioner.hpp>
#include <hyprland/src/render/pass/TexPassElement.hpp>
#include <hyprland/src/workspace/HLWorkspace.hpp>

#include <algorithm>

using namespace Titlebars;

namespace {
    // Between the border (10000) and the window, so a border wraps the bar.
    constexpr uint32_t PRIORITY = 10005;

    // Set by the window rules `@mesh/hyprland-config` writes.
    constexpr const char* NO_TITLEBAR = "mesh-no-titlebar";

    bool equalsIgnoringCase(const std::string& a, const std::string& b) {
        return std::ranges::equal(a, b, [](unsigned char x, unsigned char y) { return std::tolower(x) == std::tolower(y); });
    }

    SP<Render::ITexture> upload(const Surface& surface) {
        cairo_surface_flush(surface.get());
        return g_pHyprRenderer->createTexture(surface.get());
    }
}

CTitlebar::CTitlebar(PHLWINDOW window) : IHyprWindowDecoration(window), m_window(window), m_shown(visible()) {}

CTitlebar::~CTitlebar() {
    if (g_state)
        std::erase_if(g_state->bars, [this](const auto& bar) { return !bar || bar.get() == this; });
}

PHLWINDOW CTitlebar::window() const {
    return m_window.lock();
}

bool CTitlebar::visible() const {
    const auto  WINDOW = m_window.lock();
    const auto& STYLE  = g_state->painter.style();
    if (!WINDOW || !STYLE.enabled || STYLE.height < 1)
        return false;
    if (!WINDOW->m_ruleApplicator->decorate().valueOrDefault() || WINDOW->m_ruleApplicator->m_tagKeeper.isTagged(NO_TITLEBAR))
        return false;
    return std::ranges::none_of(STYLE.exclude, [&](const auto& name) { return equalsIgnoringCase(name, WINDOW->metadata().appID()); });
}

SDecorationPositioningInfo CTitlebar::getPositioningInfo() {
    const auto&                STYLE = g_state->painter.style();
    const bool                 SHOWN = visible();
    const double               T     = SHOWN ? STYLE.frame : 0;
    const double               TOP   = SHOWN ? STYLE.height : 0;
    SDecorationPositioningInfo info;
    info.reserved = true;
    info.priority = PRIORITY;
    if (T > 0) {
        info.policy         = DECORATION_POSITION_ABSOLUTE;
        info.edges          = DECORATION_EDGE_TOP | DECORATION_EDGE_LEFT | DECORATION_EDGE_RIGHT | DECORATION_EDGE_BOTTOM;
        info.desiredExtents = {Vector2D{T, TOP}, Vector2D{T, T}};
    } else {
        info.policy         = DECORATION_POSITION_STICKY;
        info.edges          = DECORATION_EDGE_TOP;
        info.desiredExtents = {Vector2D{0.0, TOP}, Vector2D{}};
    }
    return info;
}

void CTitlebar::onPositioningReply(const SDecorationPositioningReply& reply) {
    m_assigned = reply.assignedGeometry;
}

CBox CTitlebar::box() const {
    const auto WINDOW = m_window.lock();
    if (!validMapped(WINDOW))
        return {};
    const auto& STYLE = g_state->painter.style();
    CBox        box;
    if (STYLE.frame > 0) {
        const auto MAIN = WINDOW->getWindowMainSurfaceBox();
        box             = {MAIN.x - STYLE.frame, MAIN.y - STYLE.height, MAIN.w + 2 * STYLE.frame, STYLE.height};
    } else {
        box = m_assigned;
        box.translate(g_pDecorationPositioner->getEdgeDefinedPoint(DECORATION_EDGE_TOP, m_window));
    }
    const auto WORKSPACE = WINDOW->m_workspace;
    if (WORKSPACE && !(WINDOW->m_state & Desktop::View::WINDOW_STATE_PINNED))
        box.translate(WORKSPACE->m_renderOffset->value());
    return box;
}

void CTitlebar::draw(Render::CRenderContext& ctx, PHLMONITOR monitor, const float& a, const Render::SWindowRenderPresentation&) {
    const auto WINDOW = m_window.lock();
    const bool SHOWN  = visible();
    if (SHOWN != m_shown) {
        m_shown = SHOWN;
        g_pDecorationPositioner->repositionDeco(this);
    }
    if (!SHOWN || !validMapped(WINDOW))
        return;

    auto&        painter = g_state->painter;
    const auto&  STYLE   = painter.style();
    const double SCALE   = monitor->m_scale;
    const auto   OFFSET  = WINDOW->presentation().floatingOffset() - monitor->m_position;
    const auto   BOX     = box().translate(OFFSET);
    if (BOX.w < 1 || BOX.h < 1)
        return;

    STitleState state{
        .width     = BOX.w,
        .title     = WINDOW->metadata().title(),
        .icon      = STYLE.showIcon ? g_state->icons.find(WINDOW->metadata().appID(), g_state->iconTheme) : nullptr,
        .active    = Desktop::focusState()->window() == WINDOW,
        .maximized = Fullscreen::controller()->isFullscreen(WINDOW, Fullscreen::FSMODE_MAXIMIZED),
        .hover     = m_hover,
        .pressed   = m_pressed,
        .rounding  = STYLE.frame > 0 ? 0.0 : WINDOW->presentation().rounding(),
    };
    auto& slot = m_slots[state.active ? 1 : 0];
    if (!slot.titleTexture || state != slot.painted || SCALE != slot.paintedScale || g_state->styleRevision != slot.paintedStyle) {
        const bool FRAMES = STYLE.frame > 0 &&
            (!slot.leftTexture || state.width != slot.painted.width || SCALE != slot.paintedScale || g_state->styleRevision != slot.paintedStyle);
        slot.titleTexture = upload(painter.title(state, SCALE));
        if (FRAMES) {
            slot.leftTexture   = upload(painter.frame(FRAME_LEFT, state.active, 1, SCALE));
            slot.rightTexture  = upload(painter.frame(FRAME_RIGHT, state.active, 1, SCALE));
            slot.bottomTexture = upload(painter.frame(FRAME_BOTTOM, state.active, BOX.w, SCALE));
        }
        slot.painted      = state;
        slot.paintedScale = SCALE;
        slot.paintedStyle = g_state->styleRevision;
    }

    const auto place = [&](const SP<Render::ITexture>& texture, CBox at) {
        if (!texture || at.w < 1 || at.h < 1)
            return;
        CTexPassElement::SRenderData data;
        data.tex = texture;
        data.box = at.scale(SCALE).round();
        data.a   = a;
        Render::IHyprRenderer::addPassElement(ctx, makeUnique<CTexPassElement>(std::move(data)));
    };
    place(slot.titleTexture, {BOX.x, BOX.y, BOX.w, BOX.h + state.rounding});
    if (STYLE.frame > 0) {
        const auto   MAIN   = WINDOW->getWindowMainSurfaceBox();
        const double BODY   = MAIN.h;
        const double BOTTOM = BOX.y + BOX.h + BODY;
        place(slot.leftTexture, {BOX.x, BOX.y + BOX.h, STYLE.frame, BODY});
        place(slot.rightTexture, {BOX.x + BOX.w - STYLE.frame, BOX.y + BOX.h, STYLE.frame, BODY});
        place(slot.bottomTexture, {BOX.x, BOTTOM, BOX.w, STYLE.frame});
    }
}

eDecorationType CTitlebar::getDecorationType() {
    return DECORATION_CUSTOM;
}

void CTitlebar::updateWindow(PHLWINDOW) {
    damageEntire();
}

void CTitlebar::damageEntire() {
    const auto WINDOW = m_window.lock();
    if (!validMapped(WINDOW))
        return;
    const auto&  STYLE  = g_state->painter.style();
    const double T      = STYLE.frame;
    const auto   OFFSET = WINDOW->presentation().floatingOffset();
    const auto   TOP    = box().translate(OFFSET);
    const double ROUND  = T > 0 ? 0.0 : std::max<double>(0.0, WINDOW->presentation().rounding());
    g_pHyprRenderer->damageBox(CBox{TOP.x, TOP.y, TOP.w, TOP.h + ROUND}.expand(1));
    if (T > 0) {
        const double BODY   = WINDOW->getWindowMainSurfaceBox().h;
        const double BOTTOM = TOP.y + TOP.h + BODY;
        g_pHyprRenderer->damageBox(CBox{TOP.x, TOP.y + TOP.h, T, BODY}.expand(1));
        g_pHyprRenderer->damageBox(CBox{TOP.x + TOP.w - T, TOP.y + TOP.h, T, BODY}.expand(1));
        g_pHyprRenderer->damageBox(CBox{TOP.x, BOTTOM, TOP.w, T}.expand(1));
    }
}

eDecorationLayer CTitlebar::getDecorationLayer() {
    return DECORATION_LAYER_UNDER;
}

uint64_t CTitlebar::getDecorationFlags() {
    return DECORATION_ALLOWS_MOUSE_INPUT | DECORATION_PART_OF_MAIN_WINDOW;
}

std::string CTitlebar::getDisplayName() {
    return "MeshTitlebar";
}

void CTitlebar::setPointer(eButton hover, eButton pressed) {
    if (hover == m_hover && pressed == m_pressed)
        return;
    m_hover   = hover;
    m_pressed = pressed;
    damageEntire();
}

void CTitlebar::reload() {
    damageEntire();
    m_shown = visible();
    g_pDecorationPositioner->repositionDeco(this);
    if (const auto WINDOW = m_window.lock(); validMapped(WINDOW))
        g_pDecorationPositioner->forceRecalcFor(WINDOW);
    damageEntire();
}
