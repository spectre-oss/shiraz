// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/metal_probe.hpp"

#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#if defined(__APPLE__)
#import <QuartzCore/CAMetalLayer.h>
#endif

#include <cstring>

namespace shiraz {
namespace {

void copy_string(char* dst, std::size_t cap, const char* src) {
    if (!dst || cap == 0)
        return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    const std::size_t len = std::strlen(src);
    const std::size_t n = len < cap - 1 ? len : cap - 1;
    std::memcpy(dst, src, n);
    dst[n] = '\0';
}

const char* infer_vendor(NSString* name) {
    if (!name)
        return "Metal";
    if ([name rangeOfString:@"Apple" options:NSCaseInsensitiveSearch].location != NSNotFound)
        return "Apple";
    if ([name rangeOfString:@"AMD" options:NSCaseInsensitiveSearch].location != NSNotFound ||
        [name rangeOfString:@"Radeon" options:NSCaseInsensitiveSearch].location != NSNotFound)
        return "AMD";
    if ([name rangeOfString:@"Intel" options:NSCaseInsensitiveSearch].location != NSNotFound)
        return "Intel";
    return "Metal";
}
#if defined(__APPLE__)

CAMetalLayer* find_metal_layer(CALayer* layer, int depth) {
    if (!layer || depth > 8)
        return nil;
    if ([layer isKindOfClass:[CAMetalLayer class]])
        return static_cast<CAMetalLayer*>(layer);
    for (CALayer* sub in [layer sublayers]) {
        if (CAMetalLayer* found = find_metal_layer(sub, depth + 1))
            return found;
    }
    return nil;
}
#endif

} // namespace

bool darwin_metal_device_info(char* deviceName, std::size_t deviceCap, char* vendorName,
                              std::size_t vendorCap) {
    if (deviceName && deviceCap > 0)
        deviceName[0] = '\0';
    if (vendorName && vendorCap > 0)
        vendorName[0] = '\0';
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device)
            return false;
        NSString* name = [device name];
        const char* utf8 = name ? [name UTF8String] : nullptr;
        if (!utf8 || !*utf8)
            utf8 = "Apple Metal GPU";
        copy_string(deviceName, deviceCap, utf8);
        copy_string(vendorName, vendorCap, infer_vendor(name));
        return true;
    }
}

void* darwin_begin_presentation_activity(const char* reason) {
    @autoreleasepool {
        NSString* text = (reason && *reason) ? [NSString stringWithUTF8String:reason] : nil;
        if (!text)
            text = @"Shiraz interactive presentation";
        const NSActivityOptions options =
            NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical;
        id<NSObject> token = [[NSProcessInfo processInfo] beginActivityWithOptions:options
                                                                            reason:text];
        return token ? (__bridge_retained void*)token : nullptr;
    }
}

void darwin_end_presentation_activity(void* token) {
    if (!token)
        return;
    @autoreleasepool {
        id<NSObject> activity = (__bridge_transfer id<NSObject>)token;
        [[NSProcessInfo processInfo] endActivity:activity];
    }
}

float darwin_presentation_refresh_hz() {
    @autoreleasepool {
        double best = 0.0;
        if ([NSThread isMainThread]) {
            NSScreen* screen = [NSScreen mainScreen];
            if (screen && [screen respondsToSelector:@selector(maximumFramesPerSecond)]) {
                const NSInteger fps = [screen maximumFramesPerSecond];
                if (fps >= 24 && fps <= 480) {
                    best = static_cast<double>(fps);
                }
            }
        }
        CGDisplayModeRef mode = CGDisplayCopyDisplayMode(CGMainDisplayID());
        if (mode) {
            const double rate = CGDisplayModeGetRefreshRate(mode);
            CGDisplayModeRelease(mode);
            if (rate >= 24.0 && rate <= 480.0 && rate > best) {
                best = rate;
            }
        }
        return best >= 24.0 ? static_cast<float>(best) : 60.0f;
    }
}
#if defined(__APPLE__)

bool darwin_window_metal_layer_info(void* sdlMetalLayer, void* nsWindow, void** outLayer,
                                    double* outScale) {
    if (outLayer)
        *outLayer = nullptr;
    if (outScale)
        *outScale = 0.0;
    @autoreleasepool {
        if (sdlMetalLayer) {
            id obj = (__bridge id)sdlMetalLayer;
            if (outLayer)
                *outLayer = sdlMetalLayer;
            if (outScale) {
                if ([obj isKindOfClass:[CAMetalLayer class]]) {
                    const CGFloat scale = [static_cast<CAMetalLayer*>(obj) contentsScale];
                    *outScale = scale > 0.0 ? static_cast<double>(scale) : 1.0;
                } else {
                    *outScale = 1.0;
                }
            }
            return true;
        }
        if (nsWindow && [NSThread isMainThread]) {
            NSWindow* win = (__bridge NSWindow*)nsWindow;
            NSView* view = [win contentView];
            CAMetalLayer* found = view ? find_metal_layer([view layer], 0) : nil;
            if (found) {
                CGFloat scale = [found contentsScale];
                if (scale <= 0.0)
                    scale = [win backingScaleFactor];
                if (outLayer)
                    *outLayer = (__bridge void*)found;
                if (outScale)
                    *outScale = scale > 0.0 ? static_cast<double>(scale) : 1.0;
                return true;
            }
        }
        return false;
    }
}
#endif

} // namespace shiraz
