#include "icons.hpp"

#include <hyprgraphics/image/Image.hpp>

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <set>
#include <sstream>

using namespace Titlebars;
namespace fs = std::filesystem;

namespace {
    std::string lower(std::string text) {
        std::ranges::transform(text, text.begin(), [](unsigned char c) { return std::tolower(c); });
        return text;
    }

    std::vector<fs::path> dataDirs() {
        std::vector<fs::path> dirs;
        const auto            add = [&](const fs::path& dir) {
            if (!dir.empty() && !std::ranges::contains(dirs, dir))
                dirs.push_back(dir);
        };
        const char* home = std::getenv("HOME");
        if (const char* data = std::getenv("XDG_DATA_HOME"); data && *data)
            add(data);
        else if (home)
            add(fs::path(home) / ".local/share");
        const char*       list = std::getenv("XDG_DATA_DIRS");
        std::stringstream dirList(list && *list ? list : "/usr/local/share:/usr/share");
        for (std::string dir; std::getline(dirList, dir, ':');)
            add(dir);
        return dirs;
    }

    // Earlier data directories win, as in the desktop entry specification.
    std::unordered_map<std::string, std::string> readEntries() {
        std::unordered_map<std::string, std::string> byId, byClass;
        for (const auto& dir : dataDirs()) {
            std::error_code error;
            for (const auto& file : fs::recursive_directory_iterator(dir / "applications", fs::directory_options::skip_permission_denied, error)) {
                if (file.path().extension() != ".desktop")
                    continue;
                std::ifstream stream(file.path());
                std::string   icon, wmClass;
                bool          entry = false;
                for (std::string line; std::getline(stream, line);) {
                    if (line.starts_with('['))
                        entry = line.starts_with("[Desktop Entry]");
                    else if (entry && line.starts_with("Icon="))
                        icon = line.substr(5);
                    else if (entry && line.starts_with("StartupWMClass="))
                        wmClass = line.substr(15);
                }
                if (icon.empty())
                    continue;
                byId.try_emplace(lower(file.path().stem()), icon);
                if (!wmClass.empty())
                    byClass.try_emplace(lower(wmClass), icon);
            }
        }
        byClass.merge(byId);
        return byClass;
    }

    std::string iconFile(const std::string& name, const std::string& theme) {
        std::error_code error;
        if (name.starts_with('/'))
            return fs::exists(name, error) ? name : "";
        static const char* SIZES[] = {"16x16", "22x22", "24x24", "32x32", "48x48", "64x64", "128x128", "256x256", "scalable"};
        const auto         DIRS    = dataDirs();
        for (const auto& pack : {theme, std::string("hicolor"), std::string("Papirus"), std::string("breeze"), std::string("Adwaita")}) {
            if (pack.empty())
                continue;
            for (const auto& dir : DIRS) {
                const auto ROOT = dir / "icons" / pack;
                if (!fs::is_directory(ROOT, error))
                    continue;
                for (const auto* size : SIZES) {
                    for (const auto* extension : {".png", ".svg"}) {
                        const auto FILE = ROOT / size / "apps" / (name + extension);
                        if (fs::exists(FILE, error))
                            return FILE;
                    }
                }
            }
        }
        for (const auto& dir : DIRS) {
            for (const auto* extension : {".png", ".svg"}) {
                const auto FILE = dir / "pixmaps" / (name + extension);
                if (fs::exists(FILE, error))
                    return FILE;
            }
        }
        return "";
    }
}

void CIcons::start() {
    if (!m_ready && !m_pending.valid())
        m_pending = std::async(std::launch::async, readEntries);
}

bool CIcons::ready() {
    if (!m_ready && m_pending.valid() && m_pending.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        m_index = m_pending.get();
        m_ready = true;
    }
    return m_ready;
}

Surface CIcons::find(const std::string& windowClass, const std::string& theme) {
    if (!ready() || windowClass.empty())
        return nullptr;
    const auto [it, fresh] = m_surfaces.try_emplace(theme + "\n" + windowClass);
    if (!fresh)
        return it->second;

    const auto KEY   = lower(windowClass);
    const auto ENTRY = m_index.find(KEY);
    // A class with no entry of its own often names its icon directly.
    const auto FILE = iconFile(ENTRY != m_index.end() ? ENTRY->second : KEY, theme);
    if (FILE.empty())
        return nullptr;

    Hyprgraphics::CImage image(FILE, {64, 64});
    if (!image.success() || !image.cairoSurface())
        return nullptr;
    const auto SOURCE = image.cairoSurface();
    // Own copy: the image's surface dies with the image.
    auto  copy = makeSurface(SOURCE->size().x, SOURCE->size().y);
    auto* cr   = cairo_create(copy.get());
    cairo_set_source_surface(cr, SOURCE->cairo(), 0, 0);
    cairo_paint(cr);
    cairo_destroy(cr);
    it->second = copy;
    return copy;
}
