#include "paint.hpp"

#include <pango/pangocairo.h>

#include <algorithm>
#include <cmath>

using namespace Titlebars;

namespace {
    // Windows XP's metrics at its native 29 px caption.
    constexpr double BUTTON_TOP      = 5;
    constexpr double BUTTON_RIGHT    = 6;
    constexpr double BUTTON_GAP      = 2;
    constexpr double ICON_SIZE       = 16;
    constexpr double ICON_LEFT       = 7;
    constexpr double FLAT_HEIGHT     = 28;
    constexpr double MENU_ITEM       = 20;
    constexpr double MENU_SEPARATOR  = 9;
    constexpr double MENU_PADDING    = 3;
    constexpr double MENU_GUTTER     = 24;

    struct SContext {
        explicit SContext(const Surface& surface) : cr(cairo_create(surface.get())) {}
        ~SContext() {
            cairo_destroy(cr);
        }
        cairo_t* cr;
    };

    void source(cairo_t* cr, const SColor& c) {
        cairo_set_source_rgba(cr, c.r, c.g, c.b, c.a);
    }

    void rect(cairo_t* cr, const SRect& r) {
        cairo_rectangle(cr, r.x, r.y, r.w, r.h);
    }

    // Rounds only the top corners when `bottom` is false.
    void roundedRect(cairo_t* cr, const SRect& r, double radius, bool bottom) {
        radius = std::min({radius, r.w / 2, r.h / 2});
        cairo_new_sub_path(cr);
        cairo_arc(cr, r.x + r.w - radius, r.y + radius, radius, -M_PI / 2, 0);
        if (bottom) {
            cairo_arc(cr, r.x + r.w - radius, r.y + r.h - radius, radius, 0, M_PI / 2);
            cairo_arc(cr, r.x + radius, r.y + r.h - radius, radius, M_PI / 2, M_PI);
        } else {
            cairo_line_to(cr, r.x + r.w, r.y + r.h);
            cairo_line_to(cr, r.x, r.y + r.h);
        }
        cairo_arc(cr, r.x + radius, r.y + radius, radius, M_PI, 3 * M_PI / 2);
        cairo_close_path(cr);
    }

    struct SLayout {
        SLayout(cairo_t* cr, const std::string& text, const std::string& font, double px, bool bold) : layout(pango_cairo_create_layout(cr)) {
            auto* desc = pango_font_description_from_string(font.c_str());
            pango_font_description_set_absolute_size(desc, px * PANGO_SCALE);
            pango_font_description_set_weight(desc, bold ? PANGO_WEIGHT_BOLD : PANGO_WEIGHT_NORMAL);
            pango_layout_set_font_description(layout, desc);
            pango_font_description_free(desc);
            pango_layout_set_text(layout, text.data(), static_cast<int>(text.size()));
            pango_layout_set_single_paragraph_mode(layout, true);
        }
        ~SLayout() {
            g_object_unref(layout);
        }
        void size(int& w, int& h) const {
            pango_layout_get_pixel_size(layout, &w, &h);
        }
        PangoLayout* layout;
    };
}

Surface Titlebars::makeSurface(int width, int height) {
    return Surface(cairo_image_surface_create(CAIRO_FORMAT_ARGB32, std::max(width, 1), std::max(height, 1)), cairo_surface_destroy);
}

void CPainter::setStyle(SStyle style) {
    if (style.skin != m_style.skin)
        m_images.clear();
    m_style        = std::move(style);
    m_menuWidth    = 0;
    const auto BAR = image("title-active");
    const auto BTN = image("close");
    m_nativeHeight = BAR ? cairo_image_surface_get_height(BAR.get()) : 0;
    m_nativeButton = BTN ? cairo_image_surface_get_height(BTN.get()) : 21;
}

const SStyle& CPainter::style() const {
    return m_style;
}

double CPainter::skinFactor() const {
    return m_style.height / (m_nativeHeight > 0 ? m_nativeHeight : FLAT_HEIGHT);
}

Surface CPainter::image(const std::string& name) {
    if (m_style.skin.empty())
        return nullptr;
    const auto [it, fresh] = m_images.try_emplace(name);
    if (fresh) {
        Surface loaded(cairo_image_surface_create_from_png((m_style.skin + "/" + name + ".png").c_str()), cairo_surface_destroy);
        if (cairo_surface_status(loaded.get()) == CAIRO_STATUS_SUCCESS)
            it->second = std::move(loaded);
    }
    return it->second;
}

Surface CPainter::firstImage(std::initializer_list<std::string> names) {
    for (const auto& name : names) {
        if (auto found = image(name))
            return found;
    }
    return nullptr;
}

SRect CPainter::buttonBox(eButton button, double width) const {
    const double F    = skinFactor();
    const double SIZE = std::round(m_nativeButton * F);
    if (button == BUTTON_ICON) {
        const double ICON = std::round(ICON_SIZE * F);
        return {std::round(ICON_LEFT * F), std::round((m_style.height - ICON) / 2) + 1, ICON, ICON};
    }
    const int    SLOT = BUTTON_CLOSE - button;
    const double TOP  = m_nativeHeight > 0 ? std::round(BUTTON_TOP * F) : std::round((m_style.height - SIZE) / 2);
    return {width - std::round(BUTTON_RIGHT * F) - SIZE - SLOT * (SIZE + std::round(BUTTON_GAP * F)), TOP, SIZE, SIZE};
}

eButton CPainter::buttonAt(double x, double y, double width) const {
    for (const auto BUTTON : {BUTTON_CLOSE, BUTTON_MAXIMIZE, BUTTON_MINIMIZE, BUTTON_ICON}) {
        if (buttonBox(BUTTON, width).contains(x, y))
            return BUTTON;
    }
    return BUTTON_NONE;
}

// Resampling to exact device pixels here keeps the native size pixel-exact and
// leaves the GPU nothing to filter.
void CPainter::drawImage(cairo_t* cr, const Surface& picture, const SRect& to, double scale) {
    const double X = std::round(to.x * scale), Y = std::round(to.y * scale);
    const double W = std::round((to.x + to.w) * scale) - X, H = std::round((to.y + to.h) * scale) - Y;
    const int    SW = cairo_image_surface_get_width(picture.get()), SH = cairo_image_surface_get_height(picture.get());
    if (W < 1 || H < 1 || SW < 1 || SH < 1)
        return;
    cairo_save(cr);
    cairo_identity_matrix(cr);
    cairo_rectangle(cr, X, Y, W, H);
    cairo_clip(cr);
    cairo_translate(cr, X, Y);
    cairo_scale(cr, W / SW, H / SH);
    cairo_set_source_surface(cr, picture.get(), 0, 0);
    cairo_pattern_set_filter(cairo_get_source(cr), W == SW && H == SH ? CAIRO_FILTER_NEAREST : CAIRO_FILTER_BEST);
    cairo_pattern_set_extend(cairo_get_source(cr), CAIRO_EXTEND_PAD);
    cairo_paint(cr);
    cairo_restore(cr);
}

void CPainter::drawGlyph(cairo_t* cr, eButton button, bool maximized, const SRect& box, const SColor& color) {
    const double U = box.w / 21;
    const double X = box.x, Y = box.y;
    source(cr, color);
    cairo_set_line_width(cr, 2 * U);
    switch (button) {
        case BUTTON_MINIMIZE: rect(cr, {X + 6 * U, Y + 13 * U, 8 * U, 2 * U}); cairo_fill(cr); break;
        case BUTTON_MAXIMIZE:
            cairo_set_line_width(cr, 1.5 * U);
            if (maximized) {
                rect(cr, {X + 8 * U, Y + 5.5 * U, 7 * U, 6 * U});
                rect(cr, {X + 5.5 * U, Y + 9 * U, 7 * U, 6 * U});
            } else
                rect(cr, {X + 6 * U, Y + 6 * U, 9 * U, 9 * U});
            cairo_stroke(cr);
            break;
        case BUTTON_CLOSE:
            cairo_move_to(cr, X + 6 * U, Y + 6 * U);
            cairo_line_to(cr, X + 15 * U, Y + 15 * U);
            cairo_move_to(cr, X + 15 * U, Y + 6 * U);
            cairo_line_to(cr, X + 6 * U, Y + 15 * U);
            cairo_stroke(cr);
            break;
        default: break;
    }
}

void CPainter::drawButton(cairo_t* cr, eButton button, const STitleState& state, double scale) {
    const auto  BOX     = buttonBox(button, state.width);
    const bool  HOVER   = state.hover == button;
    const bool  PRESSED = state.pressed == button && HOVER;
    std::string name    = button == BUTTON_CLOSE ? "close" : button == BUTTON_MINIMIZE ? "minimize" : state.maximized ? "restore" : "maximize";

    Surface     picture;
    if (PRESSED)
        picture = firstImage({name + "-pressed", name + "-hover", name});
    else if (state.active)
        picture = HOVER ? firstImage({name + "-hover", name}) : image(name);
    else
        picture = HOVER ? firstImage({name + "-inactive-hover", name + "-hover", name}) : firstImage({name + "-inactive", name});

    if (picture) {
        drawImage(cr, picture, BOX, scale);
        return;
    }

    const auto& INK = state.active ? m_style.text : m_style.textInactive;
    if (HOVER) {
        source(cr, button == BUTTON_CLOSE ? SColor{0.78, 0.2, 0.16, PRESSED ? 1 : 0.85} : SColor{INK.r, INK.g, INK.b, PRESSED ? 0.3 : 0.16});
        roundedRect(cr, BOX, BOX.w / 5, true);
        cairo_fill(cr);
    }
    drawGlyph(cr, button, state.maximized, BOX, HOVER && button == BUTTON_CLOSE ? SColor{1, 1, 1, 1} : INK);
}

Surface CPainter::title(const STitleState& state, double scale) {
    const double ROUNDING = std::max(0.0, state.rounding);
    const double H        = m_style.height;
    const double F        = skinFactor();
    auto         surface  = makeSurface(std::round(state.width * scale), std::round((H + ROUNDING) * scale));
    SContext     context(surface);
    auto*        cr = context.cr;
    cairo_scale(cr, scale, scale);

    const std::string SUFFIX = state.active ? "title-active" : "title-inactive";
    if (const auto MIDDLE = image(SUFFIX)) {
        const auto   LEFT = image(SUFFIX + "-left"), RIGHT = image(SUFFIX + "-right");
        const double LW = LEFT ? cairo_image_surface_get_width(LEFT.get()) * F : 0;
        const double RW = RIGHT ? cairo_image_surface_get_width(RIGHT.get()) * F : 0;
        drawImage(cr, MIDDLE, {LW, 0, state.width - LW - RW, H}, scale);
        if (LEFT)
            drawImage(cr, LEFT, {0, 0, LW, H}, scale);
        if (RIGHT)
            drawImage(cr, RIGHT, {state.width - RW, 0, RW, H}, scale);
    } else {
        source(cr, state.active ? m_style.background : m_style.backgroundInactive);
        roundedRect(cr, {0, 0, state.width, H + ROUNDING}, ROUNDING, false);
        cairo_fill(cr);
        if (ROUNDING > 0) {
            cairo_set_operator(cr, CAIRO_OPERATOR_DEST_OUT);
            cairo_set_source_rgba(cr, 0, 0, 0, 1);
            roundedRect(cr, {0, H, state.width, ROUNDING * 2}, ROUNDING, false);
            cairo_fill(cr);
            cairo_set_operator(cr, CAIRO_OPERATOR_OVER);
        }
    }

    const auto ICONBOX = buttonBox(BUTTON_ICON, state.width);
    if (state.icon)
        drawImage(cr, state.icon, ICONBOX, scale);

    for (const auto BUTTON : {BUTTON_MINIMIZE, BUTTON_MAXIMIZE, BUTTON_CLOSE})
        drawButton(cr, BUTTON, state, scale);

    const double LEFT  = state.icon ? ICONBOX.x + ICONBOX.w + 4 * F : ICONBOX.x;
    const double ROOM  = buttonBox(BUTTON_MINIMIZE, state.width).x - 6 * F - LEFT;
    if (state.title.empty() || ROOM < 8)
        return surface;

    // Lay out in device pixels: hinted glyphs stay crisp at fractional scales.
    cairo_identity_matrix(cr);
    SLayout layout(cr, state.title, m_style.font, std::round(m_style.textSize * F * scale), true);
    pango_layout_set_ellipsize(layout.layout, PANGO_ELLIPSIZE_END);
    pango_layout_set_width(layout.layout, static_cast<int>(ROOM * scale) * PANGO_SCALE);
    int w = 0, h = 0;
    layout.size(w, h);
    const double X = std::round(LEFT * scale), Y = std::round((H * scale - h) / 2 + (m_nativeHeight > 0 ? F * scale : 0));
    if (state.active && m_style.textShadow.a > 0) {
        const double D = std::max(1.0, std::round(F * scale));
        source(cr, m_style.textShadow);
        cairo_move_to(cr, X + D, Y + D);
        pango_cairo_show_layout(cr, layout.layout);
    }
    source(cr, state.active ? m_style.text : m_style.textInactive);
    cairo_move_to(cr, X, Y);
    pango_cairo_show_layout(cr, layout.layout);
    return surface;
}

Surface CPainter::frame(eFramePart part, bool active, double length, double scale) {
    const double      T      = m_style.frame;
    const std::string PREFIX = active ? "frame-active-" : "frame-inactive-";
    const auto&       FLAT   = active ? m_style.background : m_style.backgroundInactive;

    if (part != FRAME_BOTTOM) {
        auto       surface = makeSurface(std::round(T * scale), 1);
        SContext   context(surface);
        const auto PICTURE = image(PREFIX + (part == FRAME_LEFT ? "left" : "right"));
        if (PICTURE)
            drawImage(context.cr, PICTURE, {0, 0, T, 1 / scale}, scale);
        else {
            source(context.cr, FLAT);
            cairo_paint(context.cr);
        }
        return surface;
    }

    auto       surface = makeSurface(std::round(length * scale), std::round(T * scale));
    SContext   context(surface);
    auto*      cr = context.cr;
    const auto MIDDLE = image(PREFIX + "bottom");
    if (!MIDDLE) {
        source(cr, FLAT);
        cairo_paint(cr);
        return surface;
    }
    drawImage(cr, MIDDLE, {T, 0, length - 2 * T, T}, scale);
    if (const auto CORNER = image(PREFIX + "bottom-left"))
        drawImage(cr, CORNER, {0, 0, T, T}, scale);
    if (const auto CORNER = image(PREFIX + "bottom-right"))
        drawImage(cr, CORNER, {length - T, 0, T, T}, scale);
    return surface;
}

double CPainter::menuWidth() const {
    if (m_menuWidth > 0)
        return m_menuWidth;
    const auto SCRATCH = makeSurface(1, 1);
    SContext   context(SCRATCH);
    const double F      = skinFactor();
    int          widest = 0;
    for (const auto& label : m_style.labels) {
        int w = 0, h = 0;
        SLayout(context.cr, label, m_style.font, 11.5 * F, true).size(w, h);
        widest = std::max(widest, w);
    }
    m_menuWidth = std::round((MENU_GUTTER * 2 + 2 * MENU_PADDING) * F + widest);
    return m_menuWidth;
}

// The last item, Close, sits below a separator.
SRect CPainter::menuItemBox(int item) const {
    const double F = skinFactor();
    const double Y = MENU_PADDING + item * MENU_ITEM + (item == MENU_CLOSE ? MENU_SEPARATOR : 0);
    return {MENU_PADDING * F, Y * F, menuWidth() - 2 * MENU_PADDING * F, MENU_ITEM * F};
}

double CPainter::menuHeight() const {
    const auto LAST = menuItemBox(MENU_COUNT - 1);
    return std::round(LAST.y + LAST.h + MENU_PADDING * skinFactor());
}

Surface CPainter::menu(const SMenuState& state, double scale) {
    const double F = skinFactor(), W = menuWidth(), H = menuHeight();
    auto         surface = makeSurface(std::round(W * scale), std::round(H * scale));
    SContext     context(surface);
    auto*        cr = context.cr;
    source(cr, m_style.menuBackground);
    cairo_paint(cr);
    source(cr, m_style.menuBorder);
    cairo_set_line_width(cr, 2);
    cairo_rectangle(cr, 0, 0, cairo_image_surface_get_width(surface.get()), cairo_image_surface_get_height(surface.get()));
    cairo_stroke(cr);

    cairo_scale(cr, scale, scale);
    const auto CLOSE = menuItemBox(MENU_CLOSE);
    rect(cr, {CLOSE.x, std::round(CLOSE.y - MENU_SEPARATOR * F / 2), CLOSE.w, 1});
    cairo_fill(cr);

    for (int item = 0; item < MENU_COUNT; ++item) {
        const auto BOX      = menuItemBox(item);
        const bool SELECTED = item == state.selected && state.enabled[item];
        if (SELECTED) {
            source(cr, m_style.menuSelected);
            rect(cr, BOX);
            cairo_fill(cr);
        }
        const auto& INK = !state.enabled[item] ? m_style.menuDisabled : SELECTED ? m_style.menuSelectedText : m_style.menuText;
        const SRect GLYPH{BOX.x + 1 * F, BOX.y, BOX.h, BOX.h};
        if (state.checked[item]) {
            source(cr, INK);
            cairo_set_line_width(cr, 2 * F);
            cairo_move_to(cr, GLYPH.x + 6 * F, GLYPH.y + 10 * F);
            cairo_line_to(cr, GLYPH.x + 9 * F, GLYPH.y + 13 * F);
            cairo_line_to(cr, GLYPH.x + 14 * F, GLYPH.y + 6.5 * F);
            cairo_stroke(cr);
        } else if (item == MENU_CLOSE)
            drawGlyph(cr, BUTTON_CLOSE, false, GLYPH, INK);
        else if (item == MENU_MINIMIZE)
            drawGlyph(cr, BUTTON_MINIMIZE, false, GLYPH, INK);
        else if (item == MENU_MAXIMIZE || item == MENU_RESTORE)
            drawGlyph(cr, BUTTON_MAXIMIZE, item == MENU_RESTORE, GLYPH, INK);

        cairo_save(cr);
        cairo_identity_matrix(cr);
        SLayout layout(cr, m_style.labels[item], m_style.font, 11.5 * F * scale, item == MENU_CLOSE);
        int     w = 0, h = 0;
        layout.size(w, h);
        source(cr, INK);
        cairo_move_to(cr, std::round((BOX.x + MENU_GUTTER * F) * scale), std::round((BOX.y + BOX.h / 2) * scale - h / 2.0));
        pango_cairo_show_layout(cr, layout.layout);
        cairo_restore(cr);
    }
    return surface;
}
