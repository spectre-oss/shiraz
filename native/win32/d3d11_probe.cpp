// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/win32/d3d11_probe.hpp"

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <d3d11.h>
#include <dxgi.h>

#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace shiraz {

namespace {

void copy_utf8(char* dst, std::size_t cap, const char* src) {
    if (!dst || cap == 0)
        return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    std::snprintf(dst, cap, "%s", src);
}

void wide_to_utf8(char* dst, std::size_t cap, const wchar_t* src) {
    if (!dst || cap == 0)
        return;
    dst[0] = '\0';
    if (!src || !src[0])
        return;
    const int needed =
        WideCharToMultiByte(CP_UTF8, 0, src, -1, dst, static_cast<int>(cap), nullptr, nullptr);
    if (needed <= 0)
        dst[0] = '\0';
}

} // namespace

bool win32_enable_per_monitor_v2_dpi() {
    static const bool enabled = []() -> bool {
        if (HMODULE user32 = GetModuleHandleW(L"user32.dll")) {
            using SetDpiCtxFn = BOOL(WINAPI*)(void*);
            FARPROC raw = GetProcAddress(user32, "SetProcessDpiAwarenessContext");
            if (raw) {
                SetDpiCtxFn fn = nullptr;
                std::memcpy(&fn, &raw, sizeof(fn));
                // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (DPI_AWARENESS_CONTEXT)-4
                if (fn(reinterpret_cast<void*>(static_cast<std::intptr_t>(-4))))
                    return true;
                if (GetLastError() == ERROR_ACCESS_DENIED)
                    return true; // Already configured by manifest or earlier call.
            }
        }
        if (HMODULE shcore = LoadLibraryW(L"shcore.dll")) {
            using SetAwarenessFn = HRESULT(WINAPI*)(int);
            FARPROC raw = GetProcAddress(shcore, "SetProcessDpiAwareness");
            bool ok = false;
            if (raw) {
                SetAwarenessFn fn = nullptr;
                std::memcpy(&fn, &raw, sizeof(fn));
                const HRESULT hr = fn(2); // PROCESS_PER_MONITOR_DPI_AWARE
                ok = SUCCEEDED(hr) || hr == E_ACCESSDENIED;
            }
            FreeLibrary(shcore);
            if (ok)
                return true;
        }
        return SetProcessDPIAware() != 0;
    }();
    return enabled;
}

int win32_window_dpi_density(void* hwnd) {
    unsigned int dpi = 96;
    if (HMODULE user32 = GetModuleHandleW(L"user32.dll")) {
        using GetDpiForWindowFn = UINT(WINAPI*)(HWND);
        using GetDpiForSystemFn = UINT(WINAPI*)();
        if (hwnd) {
            if (FARPROC raw = GetProcAddress(user32, "GetDpiForWindow")) {
                GetDpiForWindowFn fn = nullptr;
                std::memcpy(&fn, &raw, sizeof(fn));
                const UINT queried = fn(static_cast<HWND>(hwnd));
                if (queried >= 48 && queried <= 1920)
                    dpi = queried;
            }
        } else if (FARPROC raw = GetProcAddress(user32, "GetDpiForSystem")) {
            GetDpiForSystemFn fn = nullptr;
            std::memcpy(&fn, &raw, sizeof(fn));
            const UINT queried = fn();
            if (queried >= 48 && queried <= 1920)
                dpi = queried;
        }
    }
    return win32_dpi_to_android_density(dpi);
}

bool win32_angle_d3d11_available() {
    if (const char* eglEnv = std::getenv("SHIRAZ_EGL_LIBRARY"); eglEnv && *eglEnv) {
        if (HMODULE h = LoadLibraryA(eglEnv)) {
            const bool hasProc = GetProcAddress(h, "eglGetProcAddress") != nullptr;
            FreeLibrary(h);
            return hasProc;
        }
        return false;
    }
    if (HMODULE h = LoadLibraryW(L"libEGL.dll")) {
        const bool hasProc = GetProcAddress(h, "eglGetProcAddress") != nullptr;
        FreeLibrary(h);
        return hasProc;
    }
    return false;
}

bool win32_d3d11_device_info(char* deviceName, std::size_t deviceCap, char* vendorName,
                             std::size_t vendorCap) {
    copy_utf8(deviceName, deviceCap, "");
    copy_utf8(vendorName, vendorCap, "");

    IDXGIFactory1* factory = nullptr;
    if (FAILED(CreateDXGIFactory1(__uuidof(IDXGIFactory1), reinterpret_cast<void**>(&factory))) ||
        !factory) {
        return false;
    }

    DXGI_ADAPTER_DESC1 chosen{};
    bool foundHardware = false;
    bool foundAny = false;

    for (UINT index = 0;; ++index) {
        IDXGIAdapter1* adapter = nullptr;
        const HRESULT hr = factory->EnumAdapters1(index, &adapter);
        if (hr == DXGI_ERROR_NOT_FOUND)
            break;
        if (FAILED(hr) || !adapter)
            continue;
        DXGI_ADAPTER_DESC1 desc{};
        if (SUCCEEDED(adapter->GetDesc1(&desc))) {
            const bool isSoftware = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0;
            if (!foundAny) {
                chosen = desc;
                foundAny = true;
            }
            if (!isSoftware && !foundHardware) {
                chosen = desc;
                foundHardware = true;
            }
        }
        adapter->Release();
        if (foundHardware)
            break;
    }

    factory->Release();
    if (!foundAny)
        return false;

    wide_to_utf8(deviceName, deviceCap, chosen.Description);
    copy_utf8(vendorName, vendorCap, win32_vendor_name(chosen.VendorId));
    return deviceName && deviceName[0] != '\0';
}

float win32_presentation_refresh_hz() {
    DEVMODEW dm{};
    dm.dmSize = sizeof(dm);
    if (EnumDisplaySettingsW(nullptr, ENUM_CURRENT_SETTINGS, &dm) && dm.dmDisplayFrequency >= 24 &&
        dm.dmDisplayFrequency <= 480) {
        return static_cast<float>(dm.dmDisplayFrequency);
    }
    return 60.0f;
}

bool win32_begin_presentation_activity() {
    return SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) != 0;
}

void win32_end_presentation_activity() {
    SetThreadExecutionState(ES_CONTINUOUS);
}

bool win32_d3d11_window_render_smoke(Win32D3d11SmokeResult* out) {
    if (out)
        *out = Win32D3d11SmokeResult{};
    (void)win32_enable_per_monitor_v2_dpi();

    HINSTANCE inst = GetModuleHandleW(nullptr);
    HWND hwnd = CreateWindowExW(0, L"STATIC", L"ShirazD3D11Smoke", WS_POPUP, 0, 0, 64, 64, nullptr,
                                nullptr, inst, nullptr);
    if (!hwnd)
        return false;

    const int dpi = win32_window_dpi_density(hwnd);

    DXGI_SWAP_CHAIN_DESC scDesc{};
    scDesc.BufferCount = 1;
    scDesc.BufferDesc.Width = 64;
    scDesc.BufferDesc.Height = 64;
    scDesc.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    scDesc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    scDesc.OutputWindow = hwnd;
    scDesc.SampleDesc.Count = 1;
    scDesc.SampleDesc.Quality = 0;
    scDesc.Windowed = TRUE;
    scDesc.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;

    const D3D_FEATURE_LEVEL levels[] = {
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    };

    ID3D11Device* device = nullptr;
    ID3D11DeviceContext* context = nullptr;
    IDXGISwapChain* swapChain = nullptr;
    D3D_FEATURE_LEVEL chosenLevel = D3D_FEATURE_LEVEL_10_0;
    bool hardware = false;

    HRESULT hr = D3D11CreateDeviceAndSwapChain(
        nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0, levels,
        static_cast<UINT>(sizeof(levels) / sizeof(levels[0])), D3D11_SDK_VERSION, &scDesc,
        &swapChain, &device, &chosenLevel, &context);
    if (SUCCEEDED(hr) && device && context && swapChain) {
        hardware = true;
    } else {
        if (swapChain) {
            swapChain->Release();
            swapChain = nullptr;
        }
        if (context) {
            context->Release();
            context = nullptr;
        }
        if (device) {
            device->Release();
            device = nullptr;
        }
        hr = D3D11CreateDeviceAndSwapChain(nullptr, D3D_DRIVER_TYPE_WARP, nullptr, 0, levels,
                                           static_cast<UINT>(sizeof(levels) / sizeof(levels[0])),
                                           D3D11_SDK_VERSION, &scDesc, &swapChain, &device,
                                           &chosenLevel, &context);
    }
    if (FAILED(hr) || !device || !context || !swapChain) {
        if (swapChain)
            swapChain->Release();
        if (context)
            context->Release();
        if (device)
            device->Release();
        DestroyWindow(hwnd);
        return false;
    }

    bool ok = false;
    ID3D11Texture2D* backBuffer = nullptr;
    ID3D11RenderTargetView* rtv = nullptr;
    ID3D11Texture2D* staging = nullptr;
    std::uint8_t px[4] = {};

    if (SUCCEEDED(swapChain->GetBuffer(0, __uuidof(ID3D11Texture2D),
                                       reinterpret_cast<void**>(&backBuffer))) &&
        backBuffer && SUCCEEDED(device->CreateRenderTargetView(backBuffer, nullptr, &rtv)) && rtv) {
        const float clearColor[4] = {64.0f / 255.0f, 128.0f / 255.0f, 192.0f / 255.0f, 1.0f};
        context->OMSetRenderTargets(1, &rtv, nullptr);
        context->ClearRenderTargetView(rtv, clearColor);

        D3D11_TEXTURE2D_DESC stDesc{};
        backBuffer->GetDesc(&stDesc);
        stDesc.BindFlags = 0;
        stDesc.MiscFlags = 0;
        stDesc.Usage = D3D11_USAGE_STAGING;
        stDesc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        if (SUCCEEDED(device->CreateTexture2D(&stDesc, nullptr, &staging)) && staging) {
            context->CopyResource(staging, backBuffer);
            D3D11_MAPPED_SUBRESOURCE mapped{};
            if (SUCCEEDED(context->Map(staging, 0, D3D11_MAP_READ, 0, &mapped)) && mapped.pData) {
                const auto* row =
                    static_cast<const std::uint8_t*>(mapped.pData) + 32U * mapped.RowPitch;
                px[0] = row[32U * 4U + 0U];
                px[1] = row[32U * 4U + 1U];
                px[2] = row[32U * 4U + 2U];
                px[3] = row[32U * 4U + 3U];
                context->Unmap(staging, 0);
                if (SUCCEEDED(swapChain->Present(0, 0))) {
                    ok = std::abs(static_cast<int>(px[0]) - 64) <= 1 &&
                         std::abs(static_cast<int>(px[1]) - 128) <= 1 &&
                         std::abs(static_cast<int>(px[2]) - 192) <= 1 && px[3] == 255 && dpi >= 80;
                }
            }
        }
    }

    if (staging)
        staging->Release();
    if (rtv)
        rtv->Release();
    if (backBuffer)
        backBuffer->Release();
    context->ClearState();
    context->Flush();
    swapChain->Release();
    context->Release();
    device->Release();
    DestroyWindow(hwnd);

    if (ok && out) {
        out->hardware = hardware;
        out->dpiDensity = dpi;
        std::memcpy(out->rgba, px, sizeof(px));
        copy_utf8(out->driver, sizeof(out->driver), hardware ? "hardware" : "warp");
    }
    return ok;
}

} // namespace shiraz
#endif
