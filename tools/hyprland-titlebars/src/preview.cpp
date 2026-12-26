// Paints a skin to a PNG without a compositor:
//   preview <out.png> <scale> <height> <frame> <font> [skin directory] [key=value...]
// Keys: background, end, inactive, inactive-end, line, text, text-inactive,
// close, minimize, maximize (rrggbb or rrggbbaa), buttons=left, align=center,
// shape=box|dot|text, icon=none, rounding=<px>.
#include "paint.hpp"

#include <cstdio>
#include <cstdlib>
#include <string_view>

using namespace Titlebars;

static SColor color(const std::string& text) {
    const auto VALUE = std::strtoul(text.c_str(), nullptr, 16) << (text.size() == 6 ? 8 : 0) | (text.size() == 6 ? 255 : 0);
    return {((VALUE >> 24) & 255) / 255.0, ((VALUE >> 16) & 255) / 255.0, ((VALUE >> 8) & 255) / 255.0, (VALUE & 255) / 255.0};
}

int main(int argc, char** argv) {
    if (argc < 6) {
        std::fprintf(stderr, "usage: preview <out.png> <scale> <height> <frame> <font> [skin directory] [key=value...]\n");
        return 2;
    }
    const double SCALE = std::atof(argv[2]);
    SStyle       style;
    style.height             = std::atof(argv[3]);
    style.frame              = std::atof(argv[4]);
    style.font               = argv[5];
    style.skin               = argc > 6 && !std::string_view(argv[6]).contains('=') ? argv[6] : "";
    style.background         = {0.18, 0.22, 0.3, 1};
    style.backgroundInactive = {0.28, 0.3, 0.34, 1};
    style.text               = {1, 1, 1, 1};
    style.textInactive       = {0.85, 0.89, 0.97, 1};
    style.textShadow         = {0, 0, 0.3, 0.8};
    style.menuBackground     = {1, 1, 1, 1};
    style.menuText           = {0, 0, 0, 1};
    style.menuDisabled       = {0.67, 0.66, 0.6, 1};
    style.menuBorder         = {0.67, 0.66, 0.6, 1};
    style.menuSelected       = {0.19, 0.42, 0.77, 1};
    style.menuSelectedText   = {1, 1, 1, 1};
    style.backgroundEnd = style.background;
    style.backgroundInactiveEnd = style.backgroundInactive;
    style.closeColor    = {0.93, 0.42, 0.37, 1};
    style.minimizeColor = {0.96, 0.75, 0.31, 1};
    style.maximizeColor = {0.38, 0.77, 0.33, 1};
    double rounding     = style.frame > 0 ? 0 : 10;
    for (int index = 6; index < argc; ++index) {
        const std::string TEXT  = argv[index];
        const auto        SPLIT = TEXT.find('=');
        if (SPLIT == std::string::npos)
            continue;
        const auto KEY = TEXT.substr(0, SPLIT), VALUE = TEXT.substr(SPLIT + 1);
        if (KEY == "background") style.background = style.backgroundEnd = color(VALUE);
        else if (KEY == "end") style.backgroundEnd = color(VALUE);
        else if (KEY == "inactive") style.backgroundInactive = style.backgroundInactiveEnd = color(VALUE);
        else if (KEY == "inactive-end") style.backgroundInactiveEnd = color(VALUE);
        else if (KEY == "line") style.line = color(VALUE);
        else if (KEY == "text") style.text = color(VALUE);
        else if (KEY == "text-inactive") style.textInactive = color(VALUE);
        else if (KEY == "close") style.closeColor = color(VALUE);
        else if (KEY == "minimize") style.minimizeColor = color(VALUE);
        else if (KEY == "maximize") style.maximizeColor = color(VALUE);
        else if (KEY == "buttons") style.buttonsLeft = VALUE == "left";
        else if (KEY == "align") style.centered = VALUE == "center";
        else if (KEY == "icon") style.showIcon = VALUE != "none";
        else if (KEY == "rounding") rounding = std::atof(VALUE.c_str());
        else if (KEY == "shape") style.shape = VALUE == "box" ? SHAPE_BOX : VALUE == "dot" ? SHAPE_DOT : VALUE == "text" ? SHAPE_TEXT : SHAPE_GLYPH;
    }
    if (argc > 6 && !style.skin.empty() && style.frame > 0)
        rounding = 0;
    CPainter painter;
    painter.setStyle(style);

    const double W = 380, BODY = 24;
    const double ROW = style.height + BODY + style.frame + 8;
    auto         out = makeSurface((W + painter.menuWidth() + 24) * SCALE, (ROW * 4 + 8) * SCALE);
    auto*        cr  = cairo_create(out.get());
    cairo_set_source_rgb(cr, 0.5, 0.62, 0.5);
    cairo_paint(cr);

    const auto place = [&](const Surface& s, double x, double y, double stretch = 0) {
        cairo_save(cr);
        cairo_translate(cr, x * SCALE, y * SCALE);
        if (stretch > 0)
            cairo_scale(cr, 1, stretch * SCALE);
        cairo_set_source_surface(cr, s.get(), 0, 0);
        cairo_pattern_set_filter(cairo_get_source(cr), CAIRO_FILTER_NEAREST);
        cairo_paint(cr);
        cairo_restore(cr);
    };
    const eButton HOVERS[] = {BUTTON_NONE, BUTTON_CLOSE, BUTTON_MAXIMIZE, BUTTON_NONE};
    for (int row = 0; row < 4; ++row) {
        const bool   ACTIVE = row < 3;
        const double Y      = 8 + row * ROW;
        cairo_set_source_rgb(cr, 1, 1, 1);
        cairo_rectangle(cr, (8 + style.frame) * SCALE, (Y + style.height) * SCALE, (W - 2 * style.frame) * SCALE, BODY * SCALE);
        cairo_fill(cr);
        place(painter.title({.width = W, .title = "My Documents - a longer window title that is cut off", .active = ACTIVE, .maximized = row == 2, .hover = HOVERS[row],
                             .pressed = row == 2 ? BUTTON_MAXIMIZE : BUTTON_NONE, .rounding = rounding},
                            SCALE),
              8, Y);
        if (style.frame > 0) {
            place(painter.frame(FRAME_LEFT, ACTIVE, 1, SCALE), 8, Y + style.height, BODY);
            place(painter.frame(FRAME_RIGHT, ACTIVE, 1, SCALE), 8 + W - style.frame, Y + style.height, BODY);
            place(painter.frame(FRAME_BOTTOM, ACTIVE, W, SCALE), 8, Y + style.height + BODY);
        }
    }
    place(painter.menu({.enabled = {false, true, true, true, true, true}, .checked = {false, false, false, false, true, false}, .selected = MENU_MAXIMIZE}, SCALE), W + 16, 8);
    cairo_destroy(cr);
    return cairo_surface_write_to_png(out.get(), argv[1]) == CAIRO_STATUS_SUCCESS ? 0 : 1;
}
