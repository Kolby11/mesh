#pragma once

#include "paint.hpp"

#include <future>
#include <string>
#include <unordered_map>

namespace Titlebars {
    // Application icons by window class, through the installed desktop entries.
    // The entries are read once on a worker thread; until it is done, windows
    // have no icon and `ready()` tells the caller when to repaint.
    class CIcons {
      public:
        void    start();
        bool    ready();
        Surface find(const std::string& windowClass, const std::string& theme);

      private:
        using Index = std::unordered_map<std::string, std::string>;

        std::future<Index>                       m_pending;
        Index                                    m_index;
        bool                                     m_ready = false;
        std::unordered_map<std::string, Surface> m_surfaces;
    };
}
