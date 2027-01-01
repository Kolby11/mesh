#include "state.hpp"
#include "titlebar.hpp"

#include <hyprland/src/Compositor.hpp>
#include <hyprland/src/config/lua/bindings/LuaBindingsInternal.hpp>
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/state/WindowState.hpp>
#include <hyprland/src/desktop/view/window/Window.hpp>
#include <hyprland/src/layout/LayoutManager.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/state/MonitorState.hpp>

#include <cmath>

extern "C" {
#include <lauxlib.h>
#include <lua.h>
}

using namespace Titlebars;

namespace {
    double numberField(lua_State* L, const char* name, double fallback, double low, double high) {
        lua_getfield(L, 1, name);
        const double VALUE = lua_isnumber(L, -1) ? lua_tonumber(L, -1) : fallback;
        lua_pop(L, 1);
        return std::isfinite(VALUE) ? std::clamp(VALUE, low, high) : fallback;
    }

    std::string stringField(lua_State* L, const char* name, const std::string& fallback) {
        lua_getfield(L, 1, name);
        const std::string VALUE = lua_type(L, -1) == LUA_TSTRING ? lua_tostring(L, -1) : fallback;
        lua_pop(L, 1);
        return VALUE;
    }

    // Colors arrive as "rgba(rrggbbaa)", the form the rest of the include uses.
    SColor colorField(lua_State* L, const char* name, const SColor& fallback) {
        const auto TEXT = stringField(L, name, "");
        if (TEXT.size() != 14 || !TEXT.starts_with("rgba(") || TEXT.back() != ')' || TEXT.find_first_not_of("0123456789abcdefABCDEF", 5) != 13)
            return fallback;
        const auto VALUE = std::stoul(TEXT.substr(5, 8), nullptr, 16);
        return {((VALUE >> 24) & 255) / 255.0, ((VALUE >> 16) & 255) / 255.0, ((VALUE >> 8) & 255) / 255.0, (VALUE & 255) / 255.0};
    }

    bool boolField(lua_State* L, const char* name, bool fallback) {
        lua_getfield(L, 1, name);
        const bool VALUE = lua_isboolean(L, -1) ? lua_toboolean(L, -1) : fallback;
        lua_pop(L, 1);
        return VALUE;
    }

    eButtonShape shapeField(lua_State* L, const char* name) {
        const auto TEXT = stringField(L, name, "");
        return TEXT == "box" ? SHAPE_BOX : TEXT == "dot" ? SHAPE_DOT : TEXT == "text" ? SHAPE_TEXT : SHAPE_GLYPH;
    }

    // configure({ enabled, height, frame, skin, font, ... }): replaces the whole style.
    int configure(lua_State* L) {
        if (!lua_istable(L, 1))
            return Config::Lua::Bindings::Internal::configError(L, "mesh_titlebars.configure: expected a table");
        SStyle style;
        lua_getfield(L, 1, "enabled");
        style.enabled = lua_toboolean(L, -1);
        lua_pop(L, 1);
        style.height             = std::round(numberField(L, "height", 28, 16, 96));
        style.frame              = std::round(numberField(L, "frame", 0, 0, 24));
        style.textSize           = numberField(L, "text_size", 13, 6, 48);
        style.font               = stringField(L, "font", "Sans");
        style.skin               = stringField(L, "skin", "");
        style.background         = colorField(L, "background", {0.2, 0.2, 0.2, 1});
        style.backgroundInactive = colorField(L, "background_inactive", {0.3, 0.3, 0.3, 1});
        style.backgroundEnd         = colorField(L, "background_end", style.background);
        style.backgroundInactiveEnd = colorField(L, "background_inactive_end", style.backgroundInactive);
        style.line                  = colorField(L, "line", {0, 0, 0, 0});
        style.centered              = stringField(L, "align", "") == "center";
        style.showIcon              = boolField(L, "icon", true);
        style.buttonsLeft           = stringField(L, "buttons", "") == "left";
        style.shape                 = shapeField(L, "button_shape");
        style.closeColor            = colorField(L, "button_close", {0.93, 0.42, 0.37, 1});
        style.minimizeColor         = colorField(L, "button_minimize", {0.96, 0.75, 0.31, 1});
        style.maximizeColor         = colorField(L, "button_maximize", {0.38, 0.77, 0.33, 1});
        style.text               = colorField(L, "text", {1, 1, 1, 1});
        style.textInactive       = colorField(L, "text_inactive", {0.8, 0.8, 0.8, 1});
        style.textShadow         = colorField(L, "text_shadow", {0, 0, 0, 0});
        style.menuBackground     = colorField(L, "menu_background", {1, 1, 1, 1});
        style.menuText           = colorField(L, "menu_text", {0, 0, 0, 1});
        style.menuDisabled       = colorField(L, "menu_disabled", {0.6, 0.6, 0.6, 1});
        style.menuBorder         = colorField(L, "menu_border", {0.6, 0.6, 0.6, 1});
        style.menuSelected       = colorField(L, "menu_selected", {0.2, 0.4, 0.8, 1});
        style.menuSelectedText   = colorField(L, "menu_selected_text", {1, 1, 1, 1});

        static const char* KEYS[MENU_COUNT] = {"restore", "minimize", "maximize", "float", "top", "close"};
        lua_getfield(L, 1, "labels");
        if (lua_istable(L, -1)) {
            for (int item = 0; item < MENU_COUNT; ++item) {
                lua_getfield(L, -1, KEYS[item]);
                if (lua_type(L, -1) == LUA_TSTRING)
                    style.labels[item] = lua_tostring(L, -1);
                lua_pop(L, 1);
            }
        }
        lua_pop(L, 1);

        lua_getfield(L, 1, "exclude");
        if (lua_istable(L, -1)) {
            for (int index = 1;; ++index) {
                lua_rawgeti(L, -1, index);
                const bool TEXT = lua_type(L, -1) == LUA_TSTRING;
                if (TEXT)
                    style.exclude.emplace_back(lua_tostring(L, -1));
                lua_pop(L, 1);
                if (!TEXT)
                    break;
            }
        }
        lua_pop(L, 1);

        g_state->iconTheme = stringField(L, "icon_theme", "");
        if (style.enabled)
            g_state->icons.start();
        g_state->painter.setStyle(std::move(style));
        reloadBars();
        return 0;
    }

    // menu(): the focused window's menu below its title bar, for a key bind.
    int menu(lua_State*) {
        const auto WINDOW = Desktop::focusState()->window();
        for (const auto& bar : g_state->bars) {
            if (bar && WINDOW && bar->window() == WINDOW && bar->visible()) {
                const auto BOX = bar->box();
                openMenu(WINDOW, {BOX.x + g_state->painter.style().frame, BOX.y + BOX.h});
                break;
            }
        }
        return 0;
    }
}

APICALL EXPORT std::string PLUGIN_API_VERSION() {
    return HYPRLAND_API_VERSION;
}

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    if (std::string(__hyprland_api_get_hash()) != __hyprland_api_get_client_hash())
        throw std::runtime_error("mesh-titlebars was built for another Hyprland; rebuild it with tools/hyprland-titlebars/install");

    g_state         = makeUnique<SPluginState>();
    g_state->handle = handle;
    g_state->activeWindow = Desktop::focusState()->window();
    HyprlandAPI::addLuaFunction(handle, "mesh_titlebars", "configure", ::configure);
    HyprlandAPI::addLuaFunction(handle, "mesh_titlebars", "menu", ::menu);
    listen();
    for (const auto& window : Desktop::windowState()->windows())
        attach(window);
    return {"mesh-titlebars", "Theme-skinned title bars with window buttons and a window menu", "MESH", "1.0"};
}

APICALL EXPORT void PLUGIN_EXIT() {
    closeMenu();
    g_state->listeners.clear();
    if (g_state->press.dragging)
        g_layoutManager->endDragTarget();
    for (const auto& monitor : State::monitorState()->monitors())
        monitor->m_scheduledRecalc = true;
    // Queued frames hold textures whose code lives in this library.
    g_pHyprRenderer->context().m_pass.removeAllOfType("CTexPassElement");
    for (const auto& ref : std::vector(g_state->bars)) {
        if (const auto BAR = ref.lock())
            HyprlandAPI::removeWindowDecoration(g_state->handle, BAR.get());
    }
    g_state.reset();
}
