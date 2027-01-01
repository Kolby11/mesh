#pragma once

#include "paint.hpp"

#include <hyprland/src/desktop/DesktopTypes.hpp>
#include <hyprland/src/render/Texture.hpp>
#include <hyprland/src/render/decorations/IHyprWindowDecoration.hpp>

class CTitlebar : public IHyprWindowDecoration {
  public:
    explicit CTitlebar(PHLWINDOW window);
    ~CTitlebar() override;

    SDecorationPositioningInfo getPositioningInfo() override;
    void                       onPositioningReply(const SDecorationPositioningReply& reply) override;
    void                       draw(Render::CRenderContext& ctx, PHLMONITOR monitor, const float& a, const Render::SWindowRenderPresentation& presentation) override;
    eDecorationType            getDecorationType() override;
    void                       updateWindow(PHLWINDOW window) override;
    void                       damageEntire() override;
    eDecorationLayer           getDecorationLayer() override;
    uint64_t                   getDecorationFlags() override;
    std::string                getDisplayName() override;

    PHLWINDOW                  window() const;
    // Whether this window shows a title bar under the current style and rules.
    bool                       visible() const;
    // The title bar in global layout coordinates, frame columns included.
    CBox                       box() const;
    void                       setPointer(Titlebars::eButton hover, Titlebars::eButton pressed);
    void                       reload();

  private:
    PHLWINDOWREF           m_window;
    CBox                   m_assigned;
    Titlebars::eButton     m_hover   = Titlebars::BUTTON_NONE;
    Titlebars::eButton     m_pressed = Titlebars::BUTTON_NONE;
    bool                   m_shown   = false;

    struct SSlot {
        Titlebars::STitleState painted;
        double                 paintedScale = 0;
        uint64_t               paintedStyle = 0;
        SP<Render::ITexture>   titleTexture, leftTexture, rightTexture, bottomTexture;
    };
    SSlot m_slots[2];
};
