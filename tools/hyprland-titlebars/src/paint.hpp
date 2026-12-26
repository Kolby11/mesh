#pragma once

#include <cairo/cairo.h>

#include <array>
#include <cstdint>
#include <map>
#include <memory>
#include <string>
#include <vector>

// Painting only: nothing here knows Hyprland, so `preview` can link it alone.
namespace Titlebars {
    struct SColor {
        double r = 0, g = 0, b = 0, a = 1;
    };

    struct SRect {
        double x = 0, y = 0, w = 0, h = 0;
        bool   contains(double px, double py) const {
            return px >= x && py >= y && px < x + w && py < y + h;
        }
    };

    using Surface = std::shared_ptr<cairo_surface_t>;

    enum eButton : uint8_t {
        BUTTON_NONE = 0,
        BUTTON_ICON,
        BUTTON_MINIMIZE,
        BUTTON_MAXIMIZE,
        BUTTON_CLOSE,
    };

    enum eMenuItem : uint8_t {
        MENU_RESTORE = 0,
        MENU_MINIMIZE,
        MENU_MAXIMIZE,
        MENU_FLOAT,
        MENU_TOP,
        MENU_CLOSE,
        MENU_COUNT,
    };

    // How buttons without a skin image are drawn.
    enum eButtonShape : uint8_t {
        SHAPE_GLYPH = 0, // a bare glyph in the title's color
        SHAPE_BOX,       // a glyph in an outlined box
        SHAPE_DOT,       // a filled circle in the button's own color
        SHAPE_TEXT,      // "[x]" in the title font
    };

    struct SStyle {
        bool        enabled = false;
        double      height  = 28;
        double      frame   = 0;
        double      textSize = 13;
        std::string font     = "Sans";
        std::string skin; // directory of the skin's images; empty paints flat colors
        SColor      background, backgroundInactive;
        SColor      backgroundEnd, backgroundInactiveEnd; // lower end of the vertical gradient
        SColor      line{0, 0, 0, 0};                     // hairline between bar and window
        bool        centered    = false;
        bool        showIcon    = true;
        bool        buttonsLeft = false;
        eButtonShape shape      = SHAPE_GLYPH;
        SColor      closeColor, minimizeColor, maximizeColor; // SHAPE_DOT
        SColor      text, textInactive;
        SColor      textShadow{0, 0, 0, 0};
        SColor      menuBackground, menuText, menuDisabled, menuBorder, menuSelected, menuSelectedText;
        std::array<std::string, MENU_COUNT> labels{"Restore", "Minimize", "Maximize", "Float", "Always on Top", "Close"};
        std::vector<std::string>            exclude;
    };

    struct STitleState {
        double      width = 0; // of the whole decoration, frame included
        std::string title;
        Surface     icon;
        bool        active    = false;
        bool        maximized = false;
        eButton     hover     = BUTTON_NONE;
        eButton     pressed   = BUTTON_NONE;
        double      rounding  = 0;

        bool        operator==(const STitleState&) const = default;
    };

    struct SMenuState {
        std::array<bool, MENU_COUNT> enabled{};
        std::array<bool, MENU_COUNT> checked{};
        int                          selected = -1;
    };

    enum eFramePart : uint8_t {
        FRAME_LEFT = 0,
        FRAME_RIGHT,
        FRAME_BOTTOM,
    };

    class CPainter {
      public:
        void               setStyle(SStyle style);
        const SStyle&      style() const;

        // Boxes are logical pixels relative to the decoration's top-left corner.
        SRect              buttonBox(eButton button, double width) const;
        eButton            buttonAt(double x, double y, double width) const;

        // The returned surface is `height` tall, plus `rounding` with the
        // window's rounded top cut out so the bar meets its corners.
        Surface            title(const STitleState& state, double scale);
        Surface            frame(eFramePart part, bool active, double length, double scale);

        SRect              menuItemBox(int item) const;
        double             menuWidth() const;
        double             menuHeight() const;
        Surface            menu(const SMenuState& state, double scale);

      private:
        Surface     image(const std::string& name);
        Surface     firstImage(std::initializer_list<std::string> names);
        double      skinFactor() const;
        void        drawImage(cairo_t* cr, const Surface& image, const SRect& to, double scale);
        double      buttonWidth() const;
        void        drawButton(cairo_t* cr, eButton button, const STitleState& state, double scale);
        void        drawGlyph(cairo_t* cr, eButton button, bool maximized, const SRect& box, const SColor& color);

        SStyle                         m_style;
        double                         m_nativeHeight = 0;
        double                         m_nativeButton = 21;
        mutable double                 m_menuWidth    = 0;
        std::map<std::string, Surface> m_images;
    };

    Surface makeSurface(int width, int height);
}
