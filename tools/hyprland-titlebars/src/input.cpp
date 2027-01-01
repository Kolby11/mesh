#include "state.hpp"
#include "titlebar.hpp"

#include <hyprland/src/Compositor.hpp>
#include <hyprland/src/config/shared/actions/ConfigActions.hpp>
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/state/ViewHitTester.hpp>
#include <hyprland/src/desktop/state/WindowState.hpp>
#include <hyprland/src/desktop/view/window/Window.hpp>
#include <hyprland/src/layout/LayoutManager.hpp>
#include <hyprland/src/managers/SeatManager.hpp>
#include <hyprland/src/managers/eventLoop/EventLoopManager.hpp>
#include <hyprland/src/managers/fullscreen/FullscreenController.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/protocols/LayerShell.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/render/pass/TexPassElement.hpp>
#include <hyprland/src/state/MonitorState.hpp>

#include <linux/input-event-codes.h>
#include <xkbcommon/xkbcommon.h>


using namespace Titlebars;
using namespace std::chrono_literals;

namespace {
    // The special workspace minimized windows wait on; `@mesh/hyprland-wm`
    // reports windows on it as minimized and brings them back.
    constexpr const char* MINIMIZED    = "special:minimized";
    constexpr auto        DOUBLE_CLICK = 400ms;
    constexpr double      DRAG_SLOP    = 3;

    bool isMaximized(const PHLWINDOW& window) {
        return Fullscreen::controller()->isFullscreen(window, Fullscreen::FSMODE_MAXIMIZED);
    }

    // Actions change windows and focus, so they run after the input event that
    // asked for them has been dispatched.
    void later(const PHLWINDOW& window, void (*action)(const PHLWINDOW&)) {
        g_pEventLoopManager->doLater([ref = PHLWINDOWREF{window}, action] {
            if (const auto WINDOW = ref.lock(); validMapped(WINDOW))
                action(WINDOW);
        });
    }

    void minimize(const PHLWINDOW& window) {
        if (isMaximized(window))
            (void)Config::Actions::fullscreenWindow(Fullscreen::FSMODE_MAXIMIZED, false, window);
        (void)Config::Actions::moveToWorkspace(MINIMIZED, true, window);
    }

    void toggleMaximized(const PHLWINDOW& window) {
        (void)Config::Actions::fullscreenWindow(Fullscreen::FSMODE_MAXIMIZED, false, window);
    }

    void close(const PHLWINDOW& window) {
        (void)Config::Actions::closeWindow(window);
    }

    // Hyprland places a floating window by its content alone, so a tall one can
    // open with its title bar above the screen, where nothing can reach it.
    void keepReachable(const PHLWINDOW& window) {
        const auto  MONITOR = window->m_monitor.lock();
        const auto& STYLE   = g_state->painter.style();
        if (!MONITOR || !STYLE.enabled || !window->isFloating() || Fullscreen::controller()->isFullscreen(window))
            return;
        auto area = MONITOR->logicalBoxMinusReserved();
        area      = {area.x + STYLE.frame, area.y + STYLE.height, area.w - 2 * STYLE.frame, area.h - STYLE.height - STYLE.frame};
        if (area.w < 1 || area.h < 1)
            return;
        const auto     SIZE = window->size(Desktop::View::IGeometric::GEOMETRIC_GOAL);
        const Vector2D FIT{std::min(SIZE.x, area.w), std::min(SIZE.y, area.h)};
        if (FIT != SIZE)
            (void)Config::Actions::resize(FIT, false, window);
        const auto     AT = window->position(Desktop::View::IGeometric::GEOMETRIC_GOAL);
        const Vector2D TO{std::clamp(AT.x, area.x, area.x + area.w - FIT.x), std::clamp(AT.y, area.y, area.y + area.h - FIT.y)};
        if (TO != AT)
            (void)Config::Actions::move(TO, false, window);
    }

    void toggleFloating(const PHLWINDOW& window) {
        (void)Config::Actions::floatWindow(Config::Actions::TOGGLE_ACTION_TOGGLE, window);
        keepReachable(window);
    }

    // Hyprland pins floating windows only.
    void toggleOnTop(const PHLWINDOW& window) {
        if (!window->isFloating())
            toggleFloating(window);
        (void)Config::Actions::pinWindow(Config::Actions::TOGGLE_ACTION_TOGGLE, window);
    }

    void run(eMenuItem item, const PHLWINDOW& window) {
        switch (item) {
            case MENU_RESTORE:
            case MENU_MAXIMIZE: later(window, toggleMaximized); break;
            case MENU_MINIMIZE: later(window, minimize); break;
            case MENU_FLOAT: later(window, toggleFloating); break;
            case MENU_TOP: later(window, toggleOnTop); break;
            case MENU_CLOSE: later(window, close); break;
            default: break;
        }
    }

    // The title bar under the pointer, unless a layer, popup or grab covers it.
    SP<CTitlebar> barAt(const Vector2D& at) {
        const auto MONITOR = State::monitorState()->query().vec(at).run();
        if (!MONITOR)
            return nullptr;
        Desktop::CViewHitTester hitTester{*Desktop::viewState()};
        PHLLS                   layer = nullptr;
        Vector2D                local;
        for (const auto LEVEL : {ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY, ZWLR_LAYER_SHELL_V1_LAYER_TOP}) {
            hitTester.layerSurfaceAt(at, &MONITOR->m_layerSurfaceLayers[LEVEL], &local, &layer);
            if (layer)
                return nullptr;
        }
        const auto WINDOW = hitTester.windowAt(at, Desktop::View::RESERVED_EXTENTS | Desktop::View::INPUT_EXTENTS | Desktop::View::ALLOW_FLOATING);
        if (!WINDOW || WINDOW->hasPopupAt(at))
            return nullptr;
        if (g_pSeatManager->m_seatGrab && !g_pSeatManager->m_seatGrab->accepts(WINDOW->wlSurface()->resource()))
            return nullptr;
        for (const auto& ref : g_state->bars) {
            const auto BAR = ref.lock();
            if (BAR && BAR->window() == WINDOW)
                return BAR->visible() && BAR->box().containsPoint(at) ? BAR : nullptr;
        }
        return nullptr;
    }

    eButton buttonUnder(const SP<CTitlebar>& bar, const Vector2D& at) {
        const auto BOX = bar->box();
        return g_state->painter.buttonAt(at.x - BOX.x, at.y - BOX.y, BOX.w);
    }

    CBox menuBox() {
        return {g_state->menu.position.x, g_state->menu.position.y, g_state->painter.menuWidth(), g_state->painter.menuHeight()};
    }

    int menuItemAt(const Vector2D& at) {
        const auto LOCAL = at - g_state->menu.position;
        for (int item = 0; item < MENU_COUNT; ++item) {
            if (g_state->painter.menuItemBox(item).contains(LOCAL.x, LOCAL.y))
                return item;
        }
        return -1;
    }

    void selectMenuItem(int item) {
        if (g_state->menu.state.selected == item)
            return;
        g_state->menu.state.selected = item;
        g_pHyprRenderer->damageBox(menuBox());
    }

    void activateMenuItem(int item) {
        if (item < 0 || !g_state->menu.state.enabled[item])
            return;
        const auto WINDOW = g_state->menu.window.lock();
        closeMenu();
        if (validMapped(WINDOW))
            run(static_cast<eMenuItem>(item), WINDOW);
    }

    void onPress(const IPointer::SButtonEvent& event, Event::SCallbackInfo& info) {
        const auto AT    = g_pInputManager->getMouseCoordsInternal();
        auto&      menu  = g_state->menu;
        auto&      press = g_state->press;

        const auto NOW = std::chrono::steady_clock::now();
        if (menu.open) {
            info.cancelled       = true;
            press.swallowRelease = true;
            if (menuBox().containsPoint(AT))
                return;
            const auto WINDOW = menu.window.lock();
            const bool DOUBLE = event.button == BTN_LEFT && NOW - menu.openedAt < DOUBLE_CLICK;
            closeMenu();
            // Double-clicking the icon closes the window, as in Windows.
            if (const auto BAR = barAt(AT); DOUBLE && BAR && BAR->window() == WINDOW && buttonUnder(BAR, AT) == BUTTON_ICON)
                later(WINDOW, close);
            return;
        }

        const auto BAR = barAt(AT);
        if (!BAR || (event.button != BTN_LEFT && event.button != BTN_RIGHT))
            return;
        const auto WINDOW = BAR->window();
        info.cancelled    = true;
        if (Desktop::focusState()->window() != WINDOW)
            Desktop::focusState()->fullWindowFocus(WINDOW, Desktop::FOCUS_REASON_CLICK);
        if (WINDOW->isFloating())
            Desktop::windowState()->raise(WINDOW);

        const auto BUTTON    = buttonUnder(BAR, AT);
        press                = {};
        press.swallowRelease = true;
        if (event.button == BTN_RIGHT) {
            openMenu(WINDOW, AT);
            return;
        }
        if (BUTTON == BUTTON_ICON) {
            const auto BOX = BAR->box();
            openMenu(WINDOW, {BOX.x + g_state->painter.style().frame, BOX.y + BOX.h});
            return;
        }
        press.bar = BAR;
        press.at  = AT;
        if (BUTTON != BUTTON_NONE) {
            press.button = BUTTON;
            BAR->setPointer(BUTTON, BUTTON);
            return;
        }
        if (g_state->lastCaption.lock() == BAR && NOW - g_state->lastCaptionAt < DOUBLE_CLICK) {
            g_state->lastCaption.reset();
            later(WINDOW, toggleMaximized);
            return;
        }
        g_state->lastCaption   = BAR;
        g_state->lastCaptionAt = NOW;
        press.title            = true;
    }

    void onRelease(Event::SCallbackInfo& info) {
        auto&      press = g_state->press;
        const auto AT    = g_pInputManager->getMouseCoordsInternal();
        if (press.swallowRelease)
            info.cancelled = true;
        if (press.dragging)
            g_layoutManager->endDragTarget();

        const auto BAR    = press.bar.lock();
        const auto BUTTON = press.button;
        press             = {};
        if (BAR && BUTTON != BUTTON_NONE) {
            const auto UNDER = barAt(AT) == BAR ? buttonUnder(BAR, AT) : BUTTON_NONE;
            BAR->setPointer(UNDER, BUTTON_NONE);
            if (UNDER == BUTTON && validMapped(BAR->window()))
                later(BAR->window(), BUTTON == BUTTON_CLOSE ? close : BUTTON == BUTTON_MINIMIZE ? minimize : toggleMaximized);
            return;
        }
        if (g_state->menu.open)
            activateMenuItem(menuItemAt(AT));
    }

    void onMove(const Vector2D& at) {
        if (g_state->menu.open) {
            selectMenuItem(menuItemAt(at));
            return;
        }
        auto& press = g_state->press;
        if (press.dragging)
            return;
        if (press.title) {
            const auto BAR = press.bar.lock();
            if (!BAR || !validMapped(BAR->window()))
                press.title = false;
            else if (at.distance(press.at) > DRAG_SLOP && !Fullscreen::controller()->isFullscreen(BAR->window())) {
                press.title    = false;
                press.dragging = true;
                g_layoutManager->beginDragTarget(BAR->window()->layoutTarget(), MBIND_MOVE);
            }
            return;
        }
        if (g_state->bars.empty() || !g_state->painter.style().enabled)
            return;
        const auto BAR = barAt(at);
        const auto OLD = g_state->hovered.lock();
        if (OLD && OLD != BAR)
            OLD->setPointer(BUTTON_NONE, press.bar.lock() == OLD ? press.button : BUTTON_NONE);
        if (BAR) {
            // While a button is held only that button reacts, as in Windows.
            const auto UNDER = buttonUnder(BAR, at);
            const bool HELD  = press.button != BUTTON_NONE;
            BAR->setPointer(HELD && UNDER != press.button ? BUTTON_NONE : UNDER, press.bar.lock() == BAR ? press.button : BUTTON_NONE);
        }
        g_state->hovered = BAR;
    }

    void onKey(const IKeyboard::SKeyEvent& event, Event::SCallbackInfo& info) {
        auto& menu = g_state->menu;
        if (!menu.open || event.state != WL_KEYBOARD_KEY_STATE_PRESSED)
            return;
        const auto step = [&](int by) {
            int item = menu.state.selected < 0 && by < 0 ? 0 : menu.state.selected;
            for (int tries = 0; tries < MENU_COUNT; ++tries) {
                item = (item + by + MENU_COUNT) % MENU_COUNT;
                if (menu.state.enabled[item])
                    break;
            }
            selectMenuItem(item);
        };
        const auto KEYBOARD = g_pSeatManager->m_keyboard.lock();
        if (!KEYBOARD || !KEYBOARD->m_xkbState)
            return;
        // Symbols, not key codes, so remapped keys work.
        switch (xkb_state_key_get_one_sym(KEYBOARD->m_xkbState, event.keycode + 8)) {
            case XKB_KEY_Escape: closeMenu(); break;
            case XKB_KEY_Down: step(1); break;
            case XKB_KEY_Up: step(-1); break;
            case XKB_KEY_Return:
            case XKB_KEY_KP_Enter: activateMenuItem(menu.state.selected); break;
            default: return;
        }
        info.cancelled = true;
    }

    void drawMenu(const PHLMONITOR& monitor, Render::CRenderContext& ctx) {
        auto& menu = g_state->menu;
        if (!menu.open)
            return;
        if (!validMapped(menu.window.lock())) {
            closeMenu();
            return;
        }
        auto box = menuBox();
        if (!box.overlaps({monitor->m_position, monitor->m_size}))
            return;
        const double SCALE = monitor->m_scale;
        if (!menu.texture || menu.painted.selected != menu.state.selected || menu.paintedScale != SCALE) {
            const auto SURFACE = g_state->painter.menu(menu.state, SCALE);
            cairo_surface_flush(SURFACE.get());
            menu.texture      = g_pHyprRenderer->createTexture(SURFACE.get());
            menu.painted      = menu.state;
            menu.paintedScale = SCALE;
        }
        CTexPassElement::SRenderData data;
        data.tex = menu.texture;
        data.box = box.translate(-monitor->m_position).scale(SCALE).round();
        Render::IHyprRenderer::addPassElement(ctx, makeUnique<CTexPassElement>(std::move(data)));
    }

    void onIconsReady() {
        if (g_state->iconsSeen || !g_state->icons.ready())
            return;
        g_state->iconsSeen = true;
        for (const auto& bar : g_state->bars) {
            if (bar)
                bar->damageEntire();
        }
    }
}

void Titlebars::openMenu(const PHLWINDOW& window, const Vector2D& at) {
    closeMenu();
    auto& menu            = g_state->menu;
    menu.open             = true;
    menu.window           = window;
    menu.openedAt         = std::chrono::steady_clock::now();
    menu.state            = {};
    const bool MAXIMIZED  = isMaximized(window);
    menu.state.enabled    = {MAXIMIZED, true, !MAXIMIZED, true, true, true};
    menu.state.checked    = {false, false, false, window->isFloating(), bool(window->m_state & Desktop::View::WINDOW_STATE_PINNED), false};
    menu.position         = at;
    if (const auto MONITOR = State::monitorState()->query().vec(at).run()) {
        const auto END  = MONITOR->m_position + MONITOR->m_size;
        menu.position.x = std::max(MONITOR->m_position.x, std::min(at.x, END.x - g_state->painter.menuWidth()));
        menu.position.y = std::max(MONITOR->m_position.y, std::min(at.y, END.y - g_state->painter.menuHeight()));
    }
    g_pHyprRenderer->damageBox(menuBox());
}

void Titlebars::closeMenu() {
    if (!g_state->menu.open)
        return;
    g_pHyprRenderer->damageBox(menuBox());
    g_state->menu = {};
}

void Titlebars::attach(const PHLWINDOW& window) {
    if (!validMapped(window) || window->backend().traits().overrideRedirect)
        return;
    if (std::ranges::any_of(g_state->bars, [&](const auto& bar) { return bar && bar->window() == window; }))
        return;
    auto bar = makeShared<CTitlebar>(window);
    g_state->bars.emplace_back(bar);
    HyprlandAPI::addWindowDecoration(g_state->handle, window, bar);
}

void Titlebars::reloadBars() {
    ++g_state->styleRevision;
    closeMenu();
    const bool ENABLED = g_state->painter.style().enabled;
    if (ENABLED && !g_state->wasEnabled) {
        for (const auto& window : Desktop::windowState()->windows())
            later(window, keepReachable);
    }
    g_state->wasEnabled = ENABLED;
    for (const auto& ref : std::vector(g_state->bars)) {
        if (const auto BAR = ref.lock())
            BAR->reload();
    }
}

void Titlebars::listen() {
    auto&      events    = Event::bus()->m_events;
    auto&      listeners = g_state->listeners;
    const auto damage    = [](const PHLWINDOW& window) {
        for (const auto& bar : g_state->bars) {
            if (bar && (!window || bar->window() == window))
                bar->damageEntire();
        }
    };
    listeners.emplace_back(events.window.open.listen([](PHLWINDOW window) {
        attach(window);
        later(window, keepReachable);
    }));
    listeners.emplace_back(events.window.close.listen([](PHLWINDOW window) {
        if (g_state->menu.window.lock() == window)
            closeMenu();
    }));
    listeners.emplace_back(events.window.active.listen([damage](PHLWINDOW window, Desktop::eFocusReason) {
        const auto PREVIOUS   = g_state->activeWindow.lock();
        g_state->activeWindow = window;
        if (PREVIOUS && PREVIOUS != window)
            damage(PREVIOUS);
        if (window)
            damage(window);
    }));
    listeners.emplace_back(events.window.title.listen([damage](PHLWINDOW window) { damage(window); }));
    listeners.emplace_back(events.window.fullscreen.listen([damage](PHLWINDOW window) { damage(window); }));
    listeners.emplace_back(events.input.mouse.button.listen([](IPointer::SButtonEvent event, Event::SCallbackInfo& info) {
        if (info.cancelled)
            return;
        if (event.state == WL_POINTER_BUTTON_STATE_PRESSED)
            onPress(event, info);
        else
            onRelease(info);
    }));
    listeners.emplace_back(events.input.mouse.move.listen([](Vector2D at, Event::SCallbackInfo&) { onMove(at); }));
    listeners.emplace_back(events.input.keyboard.key.listen([](IKeyboard::SKeyEvent event, Event::SCallbackInfo& info) { onKey(event, info); }));
    listeners.emplace_back(events.render.stage.listen([](const Event::SRenderStageEvent& event) {
        if (event.stage == RENDER_PRE)
            onIconsReady();
        else if (event.stage == RENDER_LAST_MOMENT && event.context)
            drawMenu(event.monitor, event.context->get());
    }));
}
