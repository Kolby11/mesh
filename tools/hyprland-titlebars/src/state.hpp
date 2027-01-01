#pragma once

#include "icons.hpp"
#include "paint.hpp"

#include <hyprland/src/desktop/DesktopTypes.hpp>
#include <hyprland/src/devices/IKeyboard.hpp>
#include <hyprland/src/devices/IPointer.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/helpers/signal/Signal.hpp>
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/render/Texture.hpp>

#include <chrono>
#include <optional>
#include <vector>

class CTitlebar;

// Everything the plugin owns; PLUGIN_EXIT drops it whole, listeners included.
struct SPluginState {
    HANDLE                           handle = nullptr;
    Titlebars::CPainter              painter;
    Titlebars::CIcons                icons;
    std::string                      iconTheme;
    uint64_t                         styleRevision = 1;
    bool                             iconsSeen     = false;
    bool                             wasEnabled    = false;
    std::vector<WP<CTitlebar>>       bars;

    struct {
        bool                                  open = false;
        PHLWINDOWREF                          window;
        Vector2D                              position;
        Titlebars::SMenuState                 state;
        Titlebars::SMenuState                 painted;
        double                                paintedScale = 0;
        SP<Render::ITexture>                  texture;
        std::chrono::steady_clock::time_point openedAt;
    } menu;

    struct {
        WP<CTitlebar>                         bar;
        Titlebars::eButton                    button = Titlebars::BUTTON_NONE;
        bool                                  title    = false; // pressed on the caption, not on a button
        bool                                  dragging = false;
        bool                                  swallowRelease = false;
        Vector2D                              at;
    } press;

    WP<CTitlebar>                         hovered;
    PHLWINDOWREF                          activeWindow;
    WP<CTitlebar>                         lastCaption;
    std::chrono::steady_clock::time_point lastCaptionAt;

    std::vector<CHyprSignalListener>      listeners;
};

inline UP<SPluginState> g_state;

namespace Titlebars {
    void attach(const PHLWINDOW& window);
    void reloadBars();
    void openMenu(const PHLWINDOW& window, const Vector2D& at);
    void closeMenu();
    void listen();
}
