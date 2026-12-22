// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <fontconfig/fontconfig.h>
#include <cstdlib>
#include <memory>
#include <string>

namespace shiraz::fonts {
using Config = std::unique_ptr<FcConfig, decltype(&FcConfigDestroy)>;

inline Config loadConfig(const char* directory) {
    Config config(nullptr, FcConfigDestroy);
    const char* file = std::getenv("FONTCONFIG_FILE");
    if (file && directory && directory[0] == '/' && std::string(directory) + ".conf" == file) {
        // Standalone and AppImage ship fonts.conf next to fonts/. Load it
        // explicitly. FcInitLoadConfigAndFonts also parses the host's entire
        // conf.avail catalogue, which can require a newer Fontconfig.
        config.reset(FcConfigCreate());
        if (!config ||
            !FcConfigParseAndLoad(config.get(), reinterpret_cast<const FcChar8*>(file), FcTrue) ||
            !FcConfigBuildFonts(config.get()) ||
            // FcDefaultSubstitute also consults the process default on
            // newer releases. Keep that lookup on the packaged config.
            !FcConfigSetCurrent(config.get()))
            config.reset();
        return config;
    }

    // Developer and platform builds can use a separate system configuration.
    config.reset(FcInitLoadConfigAndFonts());
    if (config && directory && *directory &&
        !FcConfigAppFontAddDir(config.get(), reinterpret_cast<const FcChar8*>(directory)))
        config.reset();
    return config;
}
} // namespace shiraz::fonts
