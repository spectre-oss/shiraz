// SPDX-License-Identifier: GPL-3.0-only
// Android NDK libvulkan.so dynamic loader/ICD bridge with VK_KHR_android_surface,
// ANativeWindow-backed swapchain presentation, and
// VK_ANDROID_external_memory_android_hardware_buffer support.
#include "shiraz/ndk/vulkan.h"

#include "shiraz/hardware_buffer.h"
#include "shiraz/native_window.h"

#include <algorithm>
#include <atomic>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <dlfcn.h>
#endif

namespace {

using PFN_vkGetInstanceProcAddr = PFN_vkVoidFunction (*)(VkInstance, const char*);
using PFN_vkGetDeviceProcAddr = PFN_vkVoidFunction (*)(VkDevice, const char*);
using PFN_vkEnumerateInstanceVersion = VkResult (*)(uint32_t*);
using PFN_vkEnumerateInstanceExtensionProperties = VkResult (*)(const char*, uint32_t*,
                                                                VkExtensionProperties*);
using PFN_vkEnumerateInstanceLayerProperties = VkResult (*)(uint32_t*, VkLayerProperties*);
using PFN_vkCreateInstance = VkResult (*)(const VkInstanceCreateInfo*, const VkAllocationCallbacks*,
                                          VkInstance*);
using PFN_vkDestroyInstance = void (*)(VkInstance, const VkAllocationCallbacks*);
using PFN_vkEnumeratePhysicalDevices = VkResult (*)(VkInstance, uint32_t*, VkPhysicalDevice*);
using PFN_vkGetPhysicalDeviceProperties = void (*)(VkPhysicalDevice, VkPhysicalDeviceProperties*);
using PFN_vkGetPhysicalDeviceFeatures = void (*)(VkPhysicalDevice, VkPhysicalDeviceFeatures*);
using PFN_vkGetPhysicalDeviceQueueFamilyProperties = void (*)(VkPhysicalDevice, uint32_t*,
                                                              VkQueueFamilyProperties*);
using PFN_vkGetPhysicalDeviceMemoryProperties = void (*)(VkPhysicalDevice,
                                                         VkPhysicalDeviceMemoryProperties*);
using PFN_vkEnumerateDeviceExtensionProperties = VkResult (*)(VkPhysicalDevice, const char*,
                                                              uint32_t*, VkExtensionProperties*);
using PFN_vkCreateDevice = VkResult (*)(VkPhysicalDevice, const VkDeviceCreateInfo*,
                                        const VkAllocationCallbacks*, VkDevice*);
using PFN_vkDestroyDevice = void (*)(VkDevice, const VkAllocationCallbacks*);
using PFN_vkGetDeviceQueue = void (*)(VkDevice, uint32_t, uint32_t, VkQueue*);
using PFN_vkGetDeviceQueue2 = void (*)(VkDevice, const VkDeviceQueueInfo2*, VkQueue*);
using PFN_vkDeviceWaitIdle = VkResult (*)(VkDevice);
using PFN_vkQueueSubmit = VkResult (*)(VkQueue, uint32_t, const VkSubmitInfo*, VkFence);
using PFN_vkQueueWaitIdle = VkResult (*)(VkQueue);
using PFN_vkAllocateMemory = VkResult (*)(VkDevice, const VkMemoryAllocateInfo*,
                                          const VkAllocationCallbacks*, VkDeviceMemory*);
using PFN_vkFreeMemory = void (*)(VkDevice, VkDeviceMemory, const VkAllocationCallbacks*);
using PFN_vkCreateImage = VkResult (*)(VkDevice, const VkImageCreateInfo*,
                                       const VkAllocationCallbacks*, VkImage*);
using PFN_vkDestroyImage = void (*)(VkDevice, VkImage, const VkAllocationCallbacks*);
using PFN_vkGetImageMemoryRequirements = void (*)(VkDevice, VkImage, VkMemoryRequirements*);
using PFN_vkBindImageMemory = VkResult (*)(VkDevice, VkImage, VkDeviceMemory, VkDeviceSize);
using PFN_vkCreateBuffer = VkResult (*)(VkDevice, const VkBufferCreateInfo*,
                                        const VkAllocationCallbacks*, VkBuffer*);
using PFN_vkDestroyBuffer = void (*)(VkDevice, VkBuffer, const VkAllocationCallbacks*);
using PFN_vkGetBufferMemoryRequirements = void (*)(VkDevice, VkBuffer, VkMemoryRequirements*);
using PFN_vkBindBufferMemory = VkResult (*)(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize);
using PFN_vkMapMemory = VkResult (*)(VkDevice, VkDeviceMemory, VkDeviceSize, VkDeviceSize,
                                     VkMemoryMapFlags, void**);
using PFN_vkUnmapMemory = void (*)(VkDevice, VkDeviceMemory);
using PFN_vkInvalidateMappedMemoryRanges = VkResult (*)(VkDevice, uint32_t,
                                                        const VkMappedMemoryRange*);
using PFN_vkCreateFence = VkResult (*)(VkDevice, const VkFenceCreateInfo*,
                                       const VkAllocationCallbacks*, VkFence*);
using PFN_vkDestroyFence = void (*)(VkDevice, VkFence, const VkAllocationCallbacks*);
using PFN_vkResetFences = VkResult (*)(VkDevice, uint32_t, const VkFence*);
using PFN_vkWaitForFences = VkResult (*)(VkDevice, uint32_t, const VkFence*, VkBool32, uint64_t);
using PFN_vkCreateCommandPool = VkResult (*)(VkDevice, const VkCommandPoolCreateInfo*,
                                             const VkAllocationCallbacks*, VkCommandPool*);
using PFN_vkDestroyCommandPool = void (*)(VkDevice, VkCommandPool, const VkAllocationCallbacks*);
using PFN_vkAllocateCommandBuffers = VkResult (*)(VkDevice, const VkCommandBufferAllocateInfo*,
                                                  VkCommandBuffer*);
using PFN_vkResetCommandBuffer = VkResult (*)(VkCommandBuffer, VkCommandBufferResetFlags);
using PFN_vkBeginCommandBuffer = VkResult (*)(VkCommandBuffer, const VkCommandBufferBeginInfo*);
using PFN_vkEndCommandBuffer = VkResult (*)(VkCommandBuffer);
using PFN_vkCmdPipelineBarrier = void (*)(VkCommandBuffer, VkPipelineStageFlags,
                                          VkPipelineStageFlags, VkDependencyFlags, uint32_t,
                                          const VkMemoryBarrier*, uint32_t,
                                          const VkBufferMemoryBarrier*, uint32_t,
                                          const VkImageMemoryBarrier*);
using PFN_vkCmdClearColorImage = void (*)(VkCommandBuffer, VkImage, VkImageLayout,
                                          const VkClearColorValue*, uint32_t,
                                          const VkImageSubresourceRange*);
using PFN_vkCmdCopyImageToBuffer = void (*)(VkCommandBuffer, VkImage, VkImageLayout, VkBuffer,
                                            uint32_t, const VkBufferImageCopy*);
using PFN_vkCreateSwapchainKHR = VkResult (*)(VkDevice, const VkSwapchainCreateInfoKHR*,
                                              const VkAllocationCallbacks*, VkSwapchainKHR*);
using PFN_vkDestroySwapchainKHR = void (*)(VkDevice, VkSwapchainKHR, const VkAllocationCallbacks*);
using PFN_vkGetSwapchainImagesKHR = VkResult (*)(VkDevice, VkSwapchainKHR, uint32_t*, VkImage*);
using PFN_vkAcquireNextImageKHR = VkResult (*)(VkDevice, VkSwapchainKHR, uint64_t, VkSemaphore,
                                               VkFence, uint32_t*);
using PFN_vkAcquireNextImage2KHR = VkResult (*)(VkDevice, const VkAcquireNextImageInfoKHR*,
                                                uint32_t*);
using PFN_vkQueuePresentKHR = VkResult (*)(VkQueue, const VkPresentInfoKHR*);

template <typename Fn> Fn load_dlsym(void* handle, const char* name) {
    if (!handle || !name) {
        return nullptr;
    }
#if defined(_WIN32)
    FARPROC raw = ::GetProcAddress(static_cast<HMODULE>(handle), name);
#else
    void* raw = ::dlsym(handle, name);
#endif
    Fn fn = nullptr;
    if (raw) {
        std::memcpy(&fn, &raw, sizeof(fn));
    }
    return fn;
}

template <typename Fn> Fn cast_pfn(PFN_vkVoidFunction raw) {
    Fn fn = nullptr;
    if (raw) {
        std::memcpy(&fn, &raw, sizeof(fn));
    }
    return fn;
}

struct HostVulkanLoader {
    void* handle = nullptr;
    PFN_vkGetInstanceProcAddr getInstanceProcAddr = nullptr;
    PFN_vkGetDeviceProcAddr getDeviceProcAddr = nullptr;

    HostVulkanLoader() {
        if (const char* disabled = std::getenv("SHIRAZ_VULKAN_DISABLE");
            disabled && std::strcmp(disabled, "1") == 0) {
            return;
        }
        std::vector<std::string> candidates;
        if (const char* envIcd = std::getenv("SHIRAZ_VULKAN_ICD"); envIcd && *envIcd) {
            candidates.emplace_back(envIcd);
        }
#if defined(_WIN32)
        candidates.emplace_back("vulkan-1.dll");
#elif defined(__APPLE__)
        candidates.emplace_back("@loader_path/libMoltenVK.dylib");
        candidates.emplace_back("@loader_path/../../.local/lib/libMoltenVK.dylib");
        candidates.emplace_back("libvulkan.1.dylib");
        candidates.emplace_back("libvulkan.dylib");
        candidates.emplace_back("libMoltenVK.dylib");
        candidates.emplace_back("/opt/homebrew/lib/libvulkan.1.dylib");
        candidates.emplace_back("/opt/homebrew/lib/libMoltenVK.dylib");
        candidates.emplace_back("/usr/local/lib/libvulkan.1.dylib");
        candidates.emplace_back("/usr/local/lib/libMoltenVK.dylib");
#else
        candidates.emplace_back("libvulkan.so.1");
        candidates.emplace_back("/usr/lib/x86_64-linux-gnu/libvulkan.so.1");
        candidates.emplace_back("/usr/lib/aarch64-linux-gnu/libvulkan.so.1");
        candidates.emplace_back("/usr/lib64/libvulkan.so.1");
#endif
        for (const auto& path : candidates) {
#if defined(_WIN32)
            void* h = static_cast<void*>(::LoadLibraryA(path.c_str()));
#else
            void* h = ::dlopen(path.c_str(), RTLD_LAZY | RTLD_LOCAL);
#endif
            if (!h) {
                continue;
            }
            auto gipa = load_dlsym<PFN_vkGetInstanceProcAddr>(h, "vkGetInstanceProcAddr");
            if (!gipa) {
#if defined(_WIN32)
                ::FreeLibrary(static_cast<HMODULE>(h));
#else
                ::dlclose(h);
#endif
                continue;
            }
            handle = h;
            getInstanceProcAddr = gipa;
            getDeviceProcAddr = load_dlsym<PFN_vkGetDeviceProcAddr>(h, "vkGetDeviceProcAddr");
            break;
        }
    }

    bool available() const {
        return handle != nullptr && getInstanceProcAddr != nullptr;
    }

    template <typename Fn> Fn instanceProc(VkInstance instance, const char* name) const {
        if (!available()) {
            return nullptr;
        }
        return cast_pfn<Fn>(getInstanceProcAddr(instance, name));
    }

    template <typename Fn> Fn deviceProc(VkDevice device, const char* name) const {
        if (!available()) {
            return nullptr;
        }
        if (getDeviceProcAddr && device) {
            if (auto fn = cast_pfn<Fn>(getDeviceProcAddr(device, name))) {
                return fn;
            }
        }
        return load_dlsym<Fn>(handle, name);
    }
};

const HostVulkanLoader& host_loader() {
    static HostVulkanLoader loader;
    return loader;
}
#if defined(__APPLE__)
bool darwin_host_has_layer(const HostVulkanLoader& loader, const char* layerName) {
    if (!layerName || !*layerName) {
        return true;
    }
    auto fn = loader.instanceProc<PFN_vkEnumerateInstanceLayerProperties>(
        nullptr, "vkEnumerateInstanceLayerProperties");
    if (!fn) {
        return false;
    }
    uint32_t count = 0;
    if (fn(&count, nullptr) != VK_SUCCESS || count == 0) {
        return false;
    }
    std::vector<VkLayerProperties> layers(count);
    if (fn(&count, layers.data()) != VK_SUCCESS) {
        return false;
    }
    for (uint32_t i = 0; i < count; ++i) {
        if (std::strcmp(layers[i].layerName, layerName) == 0) {
            return true;
        }
    }
    return false;
}
#endif

struct AndroidSurfaceRecord {
    VkInstance instance = nullptr;
    ANativeWindow* window = nullptr;
};

struct HostDeviceRecord {
    VkPhysicalDevice physicalDevice = nullptr;
    VkPhysicalDeviceMemoryProperties memProps{};
    uint32_t defaultQueueFamily = 0;
    VkQueue defaultQueue = nullptr;
    std::shared_ptr<std::mutex> queueMutex;
};

struct QueueRecord {
    VkDevice device = nullptr;
    uint32_t queueFamilyIndex = 0;
    std::shared_ptr<std::mutex> queueMutex;
};

struct SwapchainImageSlot {
    VkImage image = VK_NULL_HANDLE;
    AHardwareBuffer* buffer = nullptr;
    bool acquired = false;
};

struct GpuSwapchainSlot {
    VkImage image = VK_NULL_HANDLE;
    VkDeviceMemory imageMemory = VK_NULL_HANDLE;
    VkBuffer readbackBuffer = VK_NULL_HANDLE;
    VkDeviceMemory readbackMemory = VK_NULL_HANDLE;
    VkDeviceSize readbackAllocSize = 0;
    void* readbackMapped = nullptr;
    bool readbackCoherent = true;
};

struct GpuSwapchainContext {
    VkDevice device = nullptr;
    VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t queueFamilyIndex = 0;
    VkQueue defaultQueue = nullptr;
    std::shared_ptr<std::mutex> queueMutex;
    std::mutex presentMutex;
    VkCommandPool cmdPool = VK_NULL_HANDLE;
    VkCommandBuffer cmdBuf = nullptr;
    VkFence fence = VK_NULL_HANDLE;
    std::vector<GpuSwapchainSlot> slots;
    bool tornDown = false;
};

struct ShirazSwapchainRecord {
    VkDevice device = nullptr;
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    ANativeWindow* window = nullptr;
    VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t nextAcquireIndex = 0;
    uint64_t presentCount = 0;
    bool retired = false;
    std::shared_ptr<GpuSwapchainContext> gpu;
    std::vector<SwapchainImageSlot> slots;
};

struct AhbMemoryRecord {
    VkDevice device = nullptr;
    AHardwareBuffer* buffer = nullptr;
    bool hostAllocated = false;
};

struct VulkanState {
    std::mutex mu;
    std::atomic<uint64_t> nextHandle{1};
    std::unordered_map<VkDevice, HostDeviceRecord> hostDevices;
    std::unordered_map<VkQueue, QueueRecord> queues;
    std::unordered_map<VkSurfaceKHR, AndroidSurfaceRecord> surfaces;
    std::unordered_map<VkSwapchainKHR, ShirazSwapchainRecord> swapchains;
    std::unordered_map<VkDeviceMemory, AhbMemoryRecord> ahbMemories;
};

VulkanState& vk_state() {
    static VulkanState s;
    return s;
}

uint32_t find_memory_type(const VkPhysicalDeviceMemoryProperties& props, uint32_t typeBits,
                          VkMemoryPropertyFlags required) {
    for (uint32_t i = 0; i < props.memoryTypeCount && i < VK_MAX_MEMORY_TYPES; ++i) {
        if ((typeBits & (1U << i)) != 0 &&
            (props.memoryTypes[i].propertyFlags & required) == required) {
            return i;
        }
    }
    return UINT32_MAX;
}

void destroy_gpu_swapchain_context(const std::shared_ptr<GpuSwapchainContext>& gpu) {
    if (!gpu || !gpu->device) {
        return;
    }
    std::lock_guard<std::mutex> lock(gpu->presentMutex);
    gpu->tornDown = true;
    const auto& loader = host_loader();
    if (auto fnWait = loader.deviceProc<PFN_vkDeviceWaitIdle>(gpu->device, "vkDeviceWaitIdle")) {
        fnWait(gpu->device);
    }
    if (gpu->fence != VK_NULL_HANDLE) {
        if (auto fn = loader.deviceProc<PFN_vkDestroyFence>(gpu->device, "vkDestroyFence")) {
            fn(gpu->device, gpu->fence, nullptr);
        }
        gpu->fence = VK_NULL_HANDLE;
    }
    if (gpu->cmdPool != VK_NULL_HANDLE) {
        if (auto fn =
                loader.deviceProc<PFN_vkDestroyCommandPool>(gpu->device, "vkDestroyCommandPool")) {
            fn(gpu->device, gpu->cmdPool, nullptr);
        }
        gpu->cmdPool = VK_NULL_HANDLE;
        gpu->cmdBuf = nullptr;
    }
    auto fnUnmap = loader.deviceProc<PFN_vkUnmapMemory>(gpu->device, "vkUnmapMemory");
    auto fnDestroyBuf = loader.deviceProc<PFN_vkDestroyBuffer>(gpu->device, "vkDestroyBuffer");
    auto fnDestroyImg = loader.deviceProc<PFN_vkDestroyImage>(gpu->device, "vkDestroyImage");
    auto fnFreeMem = loader.deviceProc<PFN_vkFreeMemory>(gpu->device, "vkFreeMemory");
    for (auto& slot : gpu->slots) {
        if (slot.readbackMapped && slot.readbackMemory != VK_NULL_HANDLE && fnUnmap) {
            fnUnmap(gpu->device, slot.readbackMemory);
            slot.readbackMapped = nullptr;
        }
        if (slot.readbackBuffer != VK_NULL_HANDLE && fnDestroyBuf) {
            fnDestroyBuf(gpu->device, slot.readbackBuffer, nullptr);
            slot.readbackBuffer = VK_NULL_HANDLE;
        }
        if (slot.readbackMemory != VK_NULL_HANDLE && fnFreeMem) {
            fnFreeMem(gpu->device, slot.readbackMemory, nullptr);
            slot.readbackMemory = VK_NULL_HANDLE;
        }
        if (slot.image != VK_NULL_HANDLE && fnDestroyImg) {
            fnDestroyImg(gpu->device, slot.image, nullptr);
            slot.image = VK_NULL_HANDLE;
        }
        if (slot.imageMemory != VK_NULL_HANDLE && fnFreeMem) {
            fnFreeMem(gpu->device, slot.imageMemory, nullptr);
            slot.imageMemory = VK_NULL_HANDLE;
        }
    }
    gpu->slots.clear();
}

void release_swapchain_resources(ShirazSwapchainRecord& rec) {
    if (rec.gpu) {
        destroy_gpu_swapchain_context(rec.gpu);
        rec.gpu.reset();
    }
    for (auto& slot : rec.slots) {
        if (slot.buffer) {
            AHardwareBuffer_release(slot.buffer);
            slot.buffer = nullptr;
        }
    }
    rec.slots.clear();
    if (rec.window) {
        ANativeWindow_release(rec.window);
        rec.window = nullptr;
    }
}

bool has_extension(const std::vector<VkExtensionProperties>& list, const char* name) {
    for (const auto& ext : list) {
        if (std::strcmp(ext.extensionName, name) == 0) {
            return true;
        }
    }
    return false;
}

#if defined(__APPLE__)
bool has_extension_name(const std::vector<const char*>& list, const char* name) {
    for (const char* ext : list) {
        if (ext && std::strcmp(ext, name) == 0) {
            return true;
        }
    }
    return false;
}
#endif

void append_extension(std::vector<VkExtensionProperties>& list, const char* name,
                      uint32_t specVersion) {
    if (has_extension(list, name)) {
        return;
    }
    VkExtensionProperties prop{};
    std::strncpy(prop.extensionName, name, VK_MAX_EXTENSION_NAME_SIZE - 1);
    prop.extensionName[VK_MAX_EXTENSION_NAME_SIZE - 1] = '\0';
    prop.specVersion = specVersion;
    list.push_back(prop);
}

bool host_supports_instance_extension(const char* extName) {
    const auto& loader = host_loader();
    auto fn = loader.instanceProc<PFN_vkEnumerateInstanceExtensionProperties>(
        nullptr, "vkEnumerateInstanceExtensionProperties");
    if (!fn) {
        return false;
    }
    uint32_t count = 0;
    if (fn(nullptr, &count, nullptr) != VK_SUCCESS || count == 0) {
        return false;
    }
    std::vector<VkExtensionProperties> props(count);
    if (fn(nullptr, &count, props.data()) != VK_SUCCESS) {
        return false;
    }
    props.resize(count);
    return has_extension(props, extName);
}

// Map Android AHardwareBuffer format constants (hardware_buffer.h / AHardwareBuffer_Format)
// to Vulkan VkFormat and bytes per pixel.
void describe_ahb_format(uint32_t ahbFormat, VkFormat* outVkFormat, uint32_t* outBpp) {
    switch (ahbFormat) {
    case 1: // AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM
    case 2: // AHARDWAREBUFFER_FORMAT_R8G8B8X8_UNORM
        *outVkFormat = VK_FORMAT_R8G8B8A8_UNORM;
        *outBpp = 4;
        break;
    case 3: // AHARDWAREBUFFER_FORMAT_R8G8B8_UNORM
        *outVkFormat = VK_FORMAT_R8G8B8_UNORM;
        *outBpp = 3;
        break;
    case 4: // AHARDWAREBUFFER_FORMAT_R5G6B5_UNORM
        *outVkFormat = VK_FORMAT_R5G6B5_UNORM_PACK16;
        *outBpp = 2;
        break;
    case 22: // AHARDWAREBUFFER_FORMAT_R16G16B16A16_FLOAT
        *outVkFormat = VK_FORMAT_R16G16B16A16_SFLOAT;
        *outBpp = 8;
        break;
    case 43: // AHARDWAREBUFFER_FORMAT_R10G10B10A2_UNORM
        *outVkFormat = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
        *outBpp = 4;
        break;
    case 33: // AHARDWAREBUFFER_FORMAT_BLOB
        *outVkFormat = VK_FORMAT_UNDEFINED;
        *outBpp = 1;
        break;
    default:
        *outVkFormat = VK_FORMAT_UNDEFINED;
        *outBpp = 4;
        break;
    }
}

constexpr uint32_t kAhbFormatRgba8888 = 1U;
constexpr uint64_t kAhbUsageCpuReadOften = 0x3ULL;
constexpr uint64_t kAhbUsageCpuWriteOften = 0x30ULL;
constexpr uint64_t kAhbUsageGpuSampledImage = 0x100ULL;
constexpr uint64_t kAhbUsageGpuFramebuffer = 0x200ULL;

bool is_bgra_format(VkFormat fmt) {
    return fmt == VK_FORMAT_B8G8R8A8_UNORM || fmt == VK_FORMAT_B8G8R8A8_SRGB;
}

VkResult post_pixels_to_window(ANativeWindow* window, const uint8_t* srcBytes, uint32_t srcStride,
                               VkFormat format, uint32_t width, uint32_t height) {
    if (!window || !srcBytes) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    ANativeWindow_Buffer dst{};
    if (ANativeWindow_lock(window, &dst, nullptr) != 0 || !dst.bits) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }

    const uint32_t copyW =
        std::min<uint32_t>(width, dst.width > 0 ? static_cast<uint32_t>(dst.width) : 0U);
    const uint32_t copyH =
        std::min<uint32_t>(height, dst.height > 0 ? static_cast<uint32_t>(dst.height) : 0U);
    const uint32_t dstStride =
        dst.stride > 0 ? static_cast<uint32_t>(dst.stride) : static_cast<uint32_t>(dst.width);
    const bool swapRB = is_bgra_format(format);
    auto* dstBytes = static_cast<uint8_t*>(dst.bits);

    for (uint32_t y = 0; y < copyH; ++y) {
        const uint8_t* srcRow = srcBytes + static_cast<size_t>(y) * srcStride * 4U;
        uint8_t* dstRow = dstBytes + static_cast<size_t>(y) * dstStride * 4U;
        if (!swapRB) {
            std::memcpy(dstRow, srcRow, static_cast<size_t>(copyW) * 4U);
        } else {
            for (uint32_t x = 0; x < copyW; ++x) {
                const uint8_t* sp = srcRow + static_cast<size_t>(x) * 4U;
                uint8_t* dp = dstRow + static_cast<size_t>(x) * 4U;
                dp[0] = sp[2]; // R <- B
                dp[1] = sp[1]; // G <- G
                dp[2] = sp[0]; // B <- R
                dp[3] = sp[3]; // A <- A
            }
        }
    }

    if (ANativeWindow_unlockAndPost(window) != 0) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    return VK_SUCCESS;
}

VkResult present_slot_to_window(ANativeWindow* window, AHardwareBuffer* buffer, VkFormat format,
                                uint32_t width, uint32_t height) {
    if (!window || !buffer) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    const int32_t curW = ANativeWindow_getWidth(window);
    const int32_t curH = ANativeWindow_getHeight(window);
    if (curW <= 0 || curH <= 0) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    if (static_cast<uint32_t>(curW) != width || static_cast<uint32_t>(curH) != height) {
        return VK_ERROR_OUT_OF_DATE_KHR;
    }

    AHardwareBuffer_Desc desc{};
    AHardwareBuffer_describe(buffer, &desc);
    void* srcRaw = nullptr;
    if (AHardwareBuffer_lock(buffer, kAhbUsageCpuReadOften, -1, nullptr, &srcRaw) != 0 || !srcRaw) {
        return VK_ERROR_DEVICE_LOST;
    }

    const uint32_t srcStride = desc.stride >= width ? desc.stride : width;
    const VkResult res = post_pixels_to_window(window, static_cast<const uint8_t*>(srcRaw),
                                               srcStride, format, width, height);
    AHardwareBuffer_unlock(buffer, nullptr);
    return res;
}

VkResult present_gpu_slot_to_window(ANativeWindow* window,
                                    const std::shared_ptr<GpuSwapchainContext>& gpu,
                                    uint32_t imageIndex, VkQueue submitQueue,
                                    uint32_t submitQueueFamily, uint32_t waitSemaphoreCount,
                                    const VkSemaphore* pWaitSemaphores) {
    if (!window || !gpu || !gpu->device) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    const auto& loader = host_loader();
    auto fnSubmit = loader.deviceProc<PFN_vkQueueSubmit>(gpu->device, "vkQueueSubmit");
    auto fnWaitFences = loader.deviceProc<PFN_vkWaitForFences>(gpu->device, "vkWaitForFences");
    auto fnResetFences = loader.deviceProc<PFN_vkResetFences>(gpu->device, "vkResetFences");
    auto fnCreatePool =
        loader.deviceProc<PFN_vkCreateCommandPool>(gpu->device, "vkCreateCommandPool");
    auto fnDestroyPool =
        loader.deviceProc<PFN_vkDestroyCommandPool>(gpu->device, "vkDestroyCommandPool");
    auto fnAllocCmd =
        loader.deviceProc<PFN_vkAllocateCommandBuffers>(gpu->device, "vkAllocateCommandBuffers");
    auto fnResetCmd =
        loader.deviceProc<PFN_vkResetCommandBuffer>(gpu->device, "vkResetCommandBuffer");
    auto fnBeginCmd =
        loader.deviceProc<PFN_vkBeginCommandBuffer>(gpu->device, "vkBeginCommandBuffer");
    auto fnEndCmd = loader.deviceProc<PFN_vkEndCommandBuffer>(gpu->device, "vkEndCommandBuffer");
    auto fnBarrier =
        loader.deviceProc<PFN_vkCmdPipelineBarrier>(gpu->device, "vkCmdPipelineBarrier");
    auto fnCopy =
        loader.deviceProc<PFN_vkCmdCopyImageToBuffer>(gpu->device, "vkCmdCopyImageToBuffer");
    auto fnInvalidate = loader.deviceProc<PFN_vkInvalidateMappedMemoryRanges>(
        gpu->device, "vkInvalidateMappedMemoryRanges");

    if (!fnSubmit || !fnWaitFences || !fnResetFences || !fnBeginCmd || !fnEndCmd || !fnBarrier ||
        !fnCopy) {
        return VK_ERROR_DEVICE_LOST;
    }

    const int32_t curW = ANativeWindow_getWidth(window);
    const int32_t curH = ANativeWindow_getHeight(window);
    if (curW <= 0 || curH <= 0) {
        return VK_ERROR_SURFACE_LOST_KHR;
    }

    std::lock_guard<std::mutex> presentLock(gpu->presentMutex);
    if (gpu->tornDown || imageIndex >= gpu->slots.size()) {
        return VK_ERROR_OUT_OF_DATE_KHR;
    }
    VkQueue activeQueue = submitQueue ? submitQueue : gpu->defaultQueue;
    uint32_t activeFamily = submitQueue ? submitQueueFamily : gpu->queueFamilyIndex;
    if (!activeQueue) {
        return VK_ERROR_DEVICE_LOST;
    }

    if (static_cast<uint32_t>(curW) != gpu->width || static_cast<uint32_t>(curH) != gpu->height) {
        if (waitSemaphoreCount > 0 && pWaitSemaphores) {
            std::vector<VkPipelineStageFlags> stages(waitSemaphoreCount,
                                                     VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
            VkSubmitInfo waitOnly{};
            waitOnly.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
            waitOnly.waitSemaphoreCount = waitSemaphoreCount;
            waitOnly.pWaitSemaphores = pWaitSemaphores;
            waitOnly.pWaitDstStageMask = stages.data();
            if (gpu->queueMutex) {
                std::lock_guard<std::mutex> qlock(*gpu->queueMutex);
                fnSubmit(activeQueue, 1U, &waitOnly, VK_NULL_HANDLE);
            } else {
                fnSubmit(activeQueue, 1U, &waitOnly, VK_NULL_HANDLE);
            }
        }
        return VK_ERROR_OUT_OF_DATE_KHR;
    }

    const GpuSwapchainSlot& slot = gpu->slots[imageIndex];
    if (slot.image == VK_NULL_HANDLE || slot.readbackBuffer == VK_NULL_HANDLE ||
        !slot.readbackMapped || gpu->fence == VK_NULL_HANDLE) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }

    if (activeFamily != gpu->queueFamilyIndex || gpu->cmdPool == VK_NULL_HANDLE || !gpu->cmdBuf) {
        if (!fnCreatePool || !fnAllocCmd) {
            return VK_ERROR_DEVICE_LOST;
        }
        if (gpu->cmdPool != VK_NULL_HANDLE && fnDestroyPool) {
            fnDestroyPool(gpu->device, gpu->cmdPool, nullptr);
            gpu->cmdPool = VK_NULL_HANDLE;
            gpu->cmdBuf = nullptr;
        }
        VkCommandPoolCreateInfo poolInfo{};
        poolInfo.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
        poolInfo.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
        poolInfo.queueFamilyIndex = activeFamily;
        if (fnCreatePool(gpu->device, &poolInfo, nullptr, &gpu->cmdPool) != VK_SUCCESS) {
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }
        VkCommandBufferAllocateInfo allocInfo{};
        allocInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        allocInfo.commandPool = gpu->cmdPool;
        allocInfo.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        allocInfo.commandBufferCount = 1;
        if (fnAllocCmd(gpu->device, &allocInfo, &gpu->cmdBuf) != VK_SUCCESS) {
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }
        gpu->queueFamilyIndex = activeFamily;
    }

    if (fnResetCmd) {
        fnResetCmd(gpu->cmdBuf, 0);
    }
    VkCommandBufferBeginInfo beginInfo{};
    beginInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (fnBeginCmd(gpu->cmdBuf, &beginInfo) != VK_SUCCESS) {
        return VK_ERROR_DEVICE_LOST;
    }

    VkImageMemoryBarrier toSrc{};
    toSrc.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
    toSrc.srcAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
    toSrc.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
    toSrc.oldLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    toSrc.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
    toSrc.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    toSrc.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    toSrc.image = slot.image;
    toSrc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    fnBarrier(gpu->cmdBuf, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0,
              nullptr, 0, nullptr, 1, &toSrc);

    VkBufferImageCopy region{};
    region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    region.imageExtent = {gpu->width, gpu->height, 1};
    fnCopy(gpu->cmdBuf, slot.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, slot.readbackBuffer, 1,
           &region);

    VkImageMemoryBarrier toPresent = toSrc;
    toPresent.srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
    toPresent.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
    toPresent.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
    toPresent.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    fnBarrier(gpu->cmdBuf, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0,
              nullptr, 0, nullptr, 1, &toPresent);

    if (fnEndCmd(gpu->cmdBuf) != VK_SUCCESS) {
        return VK_ERROR_DEVICE_LOST;
    }

    if (fnResetFences(gpu->device, 1, &gpu->fence) != VK_SUCCESS) {
        return VK_ERROR_DEVICE_LOST;
    }

    std::vector<VkPipelineStageFlags> waitStages(waitSemaphoreCount,
                                                 VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
    VkSubmitInfo submit{};
    submit.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    submit.waitSemaphoreCount =
        (waitSemaphoreCount > 0 && pWaitSemaphores) ? waitSemaphoreCount : 0;
    submit.pWaitSemaphores = submit.waitSemaphoreCount ? pWaitSemaphores : nullptr;
    submit.pWaitDstStageMask = submit.waitSemaphoreCount ? waitStages.data() : nullptr;
    submit.commandBufferCount = 1;
    submit.pCommandBuffers = &gpu->cmdBuf;

    VkResult submitRes = VK_SUCCESS;
    if (gpu->queueMutex) {
        std::lock_guard<std::mutex> qlock(*gpu->queueMutex);
        submitRes = fnSubmit(activeQueue, 1U, &submit, gpu->fence);
    } else {
        submitRes = fnSubmit(activeQueue, 1U, &submit, gpu->fence);
    }
    if (submitRes != VK_SUCCESS) {
        return submitRes;
    }
    if (fnWaitFences(gpu->device, 1, &gpu->fence, VK_TRUE, 5000000000ULL) != VK_SUCCESS) {
        return VK_ERROR_DEVICE_LOST;
    }
    if (!slot.readbackCoherent && fnInvalidate) {
        VkMappedMemoryRange range{};
        range.sType = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE;
        range.memory = slot.readbackMemory;
        range.offset = 0;
        range.size = VK_WHOLE_SIZE;
        fnInvalidate(gpu->device, 1, &range);
    }

    return post_pixels_to_window(window, static_cast<const uint8_t*>(slot.readbackMapped),
                                 gpu->width, gpu->format, gpu->width, gpu->height);
}

VkResult create_gpu_swapchain_context(VkDevice device, const HostDeviceRecord& devRec,
                                      const VkSwapchainCreateInfoKHR* pCreateInfo, VkFormat format,
                                      uint32_t width, uint32_t height, uint32_t imageCount,
                                      std::shared_ptr<GpuSwapchainContext>* outGpu) {
    *outGpu = nullptr;
    const auto& loader = host_loader();
    auto fnCreateImg = loader.deviceProc<PFN_vkCreateImage>(device, "vkCreateImage");
    auto fnGetImgReqs =
        loader.deviceProc<PFN_vkGetImageMemoryRequirements>(device, "vkGetImageMemoryRequirements");
    auto fnAllocMem = loader.deviceProc<PFN_vkAllocateMemory>(device, "vkAllocateMemory");
    auto fnBindImg = loader.deviceProc<PFN_vkBindImageMemory>(device, "vkBindImageMemory");
    auto fnCreateBuf = loader.deviceProc<PFN_vkCreateBuffer>(device, "vkCreateBuffer");
    auto fnGetBufReqs = loader.deviceProc<PFN_vkGetBufferMemoryRequirements>(
        device, "vkGetBufferMemoryRequirements");
    auto fnBindBuf = loader.deviceProc<PFN_vkBindBufferMemory>(device, "vkBindBufferMemory");
    auto fnMapMem = loader.deviceProc<PFN_vkMapMemory>(device, "vkMapMemory");
    auto fnCreatePool = loader.deviceProc<PFN_vkCreateCommandPool>(device, "vkCreateCommandPool");
    auto fnAllocCmd =
        loader.deviceProc<PFN_vkAllocateCommandBuffers>(device, "vkAllocateCommandBuffers");
    auto fnBeginCmd = loader.deviceProc<PFN_vkBeginCommandBuffer>(device, "vkBeginCommandBuffer");
    auto fnEndCmd = loader.deviceProc<PFN_vkEndCommandBuffer>(device, "vkEndCommandBuffer");
    auto fnBarrier = loader.deviceProc<PFN_vkCmdPipelineBarrier>(device, "vkCmdPipelineBarrier");
    auto fnClear = loader.deviceProc<PFN_vkCmdClearColorImage>(device, "vkCmdClearColorImage");
    auto fnCreateFence = loader.deviceProc<PFN_vkCreateFence>(device, "vkCreateFence");
    auto fnWaitFences = loader.deviceProc<PFN_vkWaitForFences>(device, "vkWaitForFences");
    auto fnSubmit = loader.deviceProc<PFN_vkQueueSubmit>(device, "vkQueueSubmit");

    if (!fnCreateImg || !fnGetImgReqs || !fnAllocMem || !fnBindImg || !fnCreateBuf ||
        !fnGetBufReqs || !fnBindBuf || !fnMapMem || !fnCreatePool || !fnAllocCmd || !fnBeginCmd ||
        !fnEndCmd || !fnBarrier || !fnClear || !fnCreateFence || !fnWaitFences || !fnSubmit) {
        return VK_ERROR_INCOMPATIBLE_DRIVER;
    }

    auto gpu = std::make_shared<GpuSwapchainContext>();
    gpu->device = device;
    gpu->format = format;
    gpu->width = width;
    gpu->height = height;
    gpu->queueFamilyIndex = devRec.defaultQueueFamily;
    gpu->defaultQueue = devRec.defaultQueue;
    gpu->queueMutex = devRec.queueMutex;
    gpu->slots.reserve(imageCount);

    VkCommandPoolCreateInfo poolInfo{};
    poolInfo.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    poolInfo.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    poolInfo.queueFamilyIndex = gpu->queueFamilyIndex;
    if (fnCreatePool(device, &poolInfo, nullptr, &gpu->cmdPool) != VK_SUCCESS) {
        destroy_gpu_swapchain_context(gpu);
        return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    }

    VkCommandBufferAllocateInfo cmdAlloc{};
    cmdAlloc.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    cmdAlloc.commandPool = gpu->cmdPool;
    cmdAlloc.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cmdAlloc.commandBufferCount = 1;
    if (fnAllocCmd(device, &cmdAlloc, &gpu->cmdBuf) != VK_SUCCESS) {
        destroy_gpu_swapchain_context(gpu);
        return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    }

    VkFenceCreateInfo fenceInfo{};
    fenceInfo.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
    if (fnCreateFence(device, &fenceInfo, nullptr, &gpu->fence) != VK_SUCCESS) {
        destroy_gpu_swapchain_context(gpu);
        return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    }

    std::vector<VkFormat> viewFormats;
    VkImageFormatListCreateInfo formatListCopy{};
    bool hasFormatList = false;
    if ((pCreateInfo->flags & VK_SWAPCHAIN_CREATE_MUTABLE_FORMAT_BIT_KHR) != 0) {
        const auto* next = static_cast<const VkBaseInStructure*>(pCreateInfo->pNext);
        while (next) {
            if (next->sType == VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO) {
                const auto* srcList = reinterpret_cast<const VkImageFormatListCreateInfo*>(next);
                if (srcList->viewFormatCount > 0 && srcList->pViewFormats) {
                    viewFormats.assign(srcList->pViewFormats,
                                       srcList->pViewFormats + srcList->viewFormatCount);
                    formatListCopy.sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO;
                    formatListCopy.viewFormatCount = static_cast<uint32_t>(viewFormats.size());
                    formatListCopy.pViewFormats = viewFormats.data();
                    hasFormatList = true;
                }
                break;
            }
            next = next->pNext;
        }
    }

    const uint32_t arrayLayers = std::max<uint32_t>(1U, pCreateInfo->imageArrayLayers);
    const VkDeviceSize readbackBytes =
        static_cast<VkDeviceSize>(width) * static_cast<VkDeviceSize>(height) * 4ULL;

    for (uint32_t i = 0; i < imageCount; ++i) {
        GpuSwapchainSlot slot{};
        VkImageCreateInfo imgInfo{};
        imgInfo.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
        imgInfo.pNext = hasFormatList ? &formatListCopy : nullptr;
        imgInfo.flags = (pCreateInfo->flags & VK_SWAPCHAIN_CREATE_MUTABLE_FORMAT_BIT_KHR) != 0
                            ? VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT
                            : 0U;
        imgInfo.imageType = VK_IMAGE_TYPE_2D;
        imgInfo.format = format;
        imgInfo.extent = {width, height, 1U};
        imgInfo.mipLevels = 1;
        imgInfo.arrayLayers = arrayLayers;
        imgInfo.samples = VK_SAMPLE_COUNT_1_BIT;
        imgInfo.tiling = VK_IMAGE_TILING_OPTIMAL;
        imgInfo.usage = pCreateInfo->imageUsage | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
                        VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
        imgInfo.sharingMode = pCreateInfo->imageSharingMode;
        imgInfo.queueFamilyIndexCount = pCreateInfo->queueFamilyIndexCount;
        imgInfo.pQueueFamilyIndices = pCreateInfo->pQueueFamilyIndices;
        imgInfo.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        if (fnCreateImg(device, &imgInfo, nullptr, &slot.image) != VK_SUCCESS) {
            gpu->slots.push_back(slot);
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }

        VkMemoryRequirements imgReqs{};
        fnGetImgReqs(device, slot.image, &imgReqs);
        uint32_t imgMemType = find_memory_type(devRec.memProps, imgReqs.memoryTypeBits,
                                               VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
        if (imgMemType == UINT32_MAX) {
            imgMemType = find_memory_type(devRec.memProps, imgReqs.memoryTypeBits, 0);
        }
        if (imgMemType == UINT32_MAX) {
            gpu->slots.push_back(slot);
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }
        VkMemoryAllocateInfo imgAlloc{};
        imgAlloc.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        imgAlloc.allocationSize = imgReqs.size;
        imgAlloc.memoryTypeIndex = imgMemType;
        if (fnAllocMem(device, &imgAlloc, nullptr, &slot.imageMemory) != VK_SUCCESS ||
            fnBindImg(device, slot.image, slot.imageMemory, 0) != VK_SUCCESS) {
            gpu->slots.push_back(slot);
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }

        VkBufferCreateInfo bufInfo{};
        bufInfo.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bufInfo.size = readbackBytes;
        bufInfo.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT;
        bufInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        if (fnCreateBuf(device, &bufInfo, nullptr, &slot.readbackBuffer) != VK_SUCCESS) {
            gpu->slots.push_back(slot);
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }

        VkMemoryRequirements bufReqs{};
        fnGetBufReqs(device, slot.readbackBuffer, &bufReqs);
        uint32_t bufMemType = find_memory_type(devRec.memProps, bufReqs.memoryTypeBits,
                                               VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                                                   VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
        slot.readbackCoherent = (bufMemType != UINT32_MAX);
        if (bufMemType == UINT32_MAX) {
            bufMemType = find_memory_type(devRec.memProps, bufReqs.memoryTypeBits,
                                          VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT);
        }
        if (bufMemType == UINT32_MAX) {
            gpu->slots.push_back(slot);
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }
        VkMemoryAllocateInfo bufAlloc{};
        bufAlloc.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        bufAlloc.allocationSize = bufReqs.size;
        bufAlloc.memoryTypeIndex = bufMemType;
        slot.readbackAllocSize = bufReqs.size;
        if (fnAllocMem(device, &bufAlloc, nullptr, &slot.readbackMemory) != VK_SUCCESS ||
            fnBindBuf(device, slot.readbackBuffer, slot.readbackMemory, 0) != VK_SUCCESS ||
            fnMapMem(device, slot.readbackMemory, 0, bufReqs.size, 0, &slot.readbackMapped) !=
                VK_SUCCESS ||
            !slot.readbackMapped) {
            gpu->slots.push_back(slot);
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }

        gpu->slots.push_back(slot);
    }

    if (gpu->defaultQueue) {
        VkCommandBufferBeginInfo beginInfo{};
        beginInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
        beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
        if (fnBeginCmd(gpu->cmdBuf, &beginInfo) != VK_SUCCESS) {
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_DEVICE_LOST;
        }
        std::vector<VkImageMemoryBarrier> toDst(gpu->slots.size());
        std::vector<VkImageMemoryBarrier> toPresent(gpu->slots.size());
        VkClearColorValue zeroColor{};
        for (size_t i = 0; i < gpu->slots.size(); ++i) {
            VkImageMemoryBarrier& b0 = toDst[i];
            b0.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            b0.srcAccessMask = 0;
            b0.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
            b0.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
            b0.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            b0.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            b0.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            b0.image = gpu->slots[i].image;
            b0.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, arrayLayers};

            VkImageMemoryBarrier& b1 = toPresent[i];
            b1.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
            b1.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
            b1.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
            b1.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            b1.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
            b1.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            b1.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            b1.image = gpu->slots[i].image;
            b1.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, arrayLayers};
        }
        fnBarrier(gpu->cmdBuf, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0,
                  0, nullptr, 0, nullptr, static_cast<uint32_t>(toDst.size()), toDst.data());
        for (size_t i = 0; i < gpu->slots.size(); ++i) {
            VkImageSubresourceRange range = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, arrayLayers};
            fnClear(gpu->cmdBuf, gpu->slots[i].image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    &zeroColor, 1, &range);
        }
        fnBarrier(gpu->cmdBuf, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                  0, 0, nullptr, 0, nullptr, static_cast<uint32_t>(toPresent.size()),
                  toPresent.data());
        if (fnEndCmd(gpu->cmdBuf) != VK_SUCCESS) {
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_DEVICE_LOST;
        }
        VkSubmitInfo submit{};
        submit.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
        submit.commandBufferCount = 1;
        submit.pCommandBuffers = &gpu->cmdBuf;
        VkResult initRes = VK_SUCCESS;
        if (gpu->queueMutex) {
            std::lock_guard<std::mutex> qlock(*gpu->queueMutex);
            initRes = fnSubmit(gpu->defaultQueue, 1U, &submit, gpu->fence);
        } else {
            initRes = fnSubmit(gpu->defaultQueue, 1U, &submit, gpu->fence);
        }
        if (initRes != VK_SUCCESS ||
            fnWaitFences(device, 1, &gpu->fence, VK_TRUE, 5000000000ULL) != VK_SUCCESS) {
            destroy_gpu_swapchain_context(gpu);
            return VK_ERROR_DEVICE_LOST;
        }
    }

    *outGpu = std::move(gpu);
    return VK_SUCCESS;
}

void signal_acquire_sync(const std::shared_ptr<GpuSwapchainContext>& gpu, VkSemaphore semaphore,
                         VkFence fence) {
    if (!gpu || !gpu->device || !gpu->defaultQueue ||
        (semaphore == VK_NULL_HANDLE && fence == VK_NULL_HANDLE)) {
        return;
    }
    const auto& loader = host_loader();
    auto fnSubmit = loader.deviceProc<PFN_vkQueueSubmit>(gpu->device, "vkQueueSubmit");
    if (!fnSubmit) {
        return;
    }
    VkSubmitInfo submit{};
    submit.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    if (semaphore != VK_NULL_HANDLE) {
        submit.signalSemaphoreCount = 1U;
        submit.pSignalSemaphores = &semaphore;
    }
    if (gpu->queueMutex) {
        std::lock_guard<std::mutex> qlock(*gpu->queueMutex);
        fnSubmit(gpu->defaultQueue, 1U, &submit, fence);
    } else {
        fnSubmit(gpu->defaultQueue, 1U, &submit, fence);
    }
}

PFN_vkVoidFunction lookup_shiraz_export(const char* pName) {
    if (!pName) {
        return nullptr;
    }
#define SHIRAZ_VK_MATCH(sym)                                                                       \
    if (std::strcmp(pName, #sym) == 0) {                                                           \
        return reinterpret_cast<PFN_vkVoidFunction>(&sym);                                         \
    }
    SHIRAZ_VK_MATCH(vkGetInstanceProcAddr)
    SHIRAZ_VK_MATCH(vkGetDeviceProcAddr)
    SHIRAZ_VK_MATCH(vkEnumerateInstanceVersion)
    SHIRAZ_VK_MATCH(vkEnumerateInstanceExtensionProperties)
    SHIRAZ_VK_MATCH(vkEnumerateInstanceLayerProperties)
    SHIRAZ_VK_MATCH(vkCreateInstance)
    SHIRAZ_VK_MATCH(vkDestroyInstance)
    SHIRAZ_VK_MATCH(vkEnumeratePhysicalDevices)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceProperties)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceFeatures)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceQueueFamilyProperties)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceMemoryProperties)
    SHIRAZ_VK_MATCH(vkEnumerateDeviceExtensionProperties)
    SHIRAZ_VK_MATCH(vkCreateDevice)
    SHIRAZ_VK_MATCH(vkDestroyDevice)
    SHIRAZ_VK_MATCH(vkGetDeviceQueue)
    SHIRAZ_VK_MATCH(vkGetDeviceQueue2)
    SHIRAZ_VK_MATCH(vkDeviceWaitIdle)
    SHIRAZ_VK_MATCH(vkQueueSubmit)
    SHIRAZ_VK_MATCH(vkQueueWaitIdle)
    SHIRAZ_VK_MATCH(vkAllocateMemory)
    SHIRAZ_VK_MATCH(vkFreeMemory)
    SHIRAZ_VK_MATCH(vkCreateAndroidSurfaceKHR)
    SHIRAZ_VK_MATCH(vkDestroySurfaceKHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceSurfaceSupportKHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceSurfaceCapabilitiesKHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceSurfaceFormatsKHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceSurfacePresentModesKHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceSurfaceCapabilities2KHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDeviceSurfaceFormats2KHR)
    SHIRAZ_VK_MATCH(vkGetPhysicalDevicePresentRectanglesKHR)
    SHIRAZ_VK_MATCH(vkCreateSwapchainKHR)
    SHIRAZ_VK_MATCH(vkDestroySwapchainKHR)
    SHIRAZ_VK_MATCH(vkGetSwapchainImagesKHR)
    SHIRAZ_VK_MATCH(vkAcquireNextImageKHR)
    SHIRAZ_VK_MATCH(vkAcquireNextImage2KHR)
    SHIRAZ_VK_MATCH(vkQueuePresentKHR)
    SHIRAZ_VK_MATCH(vkGetAndroidHardwareBufferPropertiesANDROID)
    SHIRAZ_VK_MATCH(vkGetMemoryAndroidHardwareBufferANDROID)
#undef SHIRAZ_VK_MATCH
    return nullptr;
}

} // namespace

extern "C" {

PFN_vkVoidFunction vkGetInstanceProcAddr(VkInstance instance, const char* pName) {
    if (!pName) {
        return nullptr;
    }
    // Global commands allowed with instance == nullptr per Vulkan spec.
    if (!instance) {
        if (std::strcmp(pName, "vkGetInstanceProcAddr") == 0 ||
            std::strcmp(pName, "vkEnumerateInstanceVersion") == 0 ||
            std::strcmp(pName, "vkEnumerateInstanceExtensionProperties") == 0 ||
            std::strcmp(pName, "vkEnumerateInstanceLayerProperties") == 0 ||
            std::strcmp(pName, "vkCreateInstance") == 0) {
            return lookup_shiraz_export(pName);
        }
        return nullptr;
    }
    if (auto local = lookup_shiraz_export(pName)) {
        return local;
    }
    const auto& loader = host_loader();
    if (loader.available()) {
        return loader.getInstanceProcAddr(instance, pName);
    }
    return nullptr;
}

PFN_vkVoidFunction vkGetDeviceProcAddr(VkDevice device, const char* pName) {
    if (!device || !pName) {
        return nullptr;
    }
    if (std::strcmp(pName, "vkGetDeviceProcAddr") == 0 ||
        std::strcmp(pName, "vkDestroyDevice") == 0 || std::strcmp(pName, "vkGetDeviceQueue") == 0 ||
        std::strcmp(pName, "vkGetDeviceQueue2") == 0 ||
        std::strcmp(pName, "vkDeviceWaitIdle") == 0 || std::strcmp(pName, "vkQueueSubmit") == 0 ||
        std::strcmp(pName, "vkQueueWaitIdle") == 0 || std::strcmp(pName, "vkAllocateMemory") == 0 ||
        std::strcmp(pName, "vkFreeMemory") == 0 ||
        std::strcmp(pName, "vkCreateSwapchainKHR") == 0 ||
        std::strcmp(pName, "vkDestroySwapchainKHR") == 0 ||
        std::strcmp(pName, "vkGetSwapchainImagesKHR") == 0 ||
        std::strcmp(pName, "vkAcquireNextImageKHR") == 0 ||
        std::strcmp(pName, "vkAcquireNextImage2KHR") == 0 ||
        std::strcmp(pName, "vkQueuePresentKHR") == 0 ||
        std::strcmp(pName, "vkGetAndroidHardwareBufferPropertiesANDROID") == 0 ||
        std::strcmp(pName, "vkGetMemoryAndroidHardwareBufferANDROID") == 0) {
        return lookup_shiraz_export(pName);
    }
    const auto& loader = host_loader();
    if (loader.available() && loader.getDeviceProcAddr) {
        return loader.getDeviceProcAddr(device, pName);
    }
    return nullptr;
}

VkResult vkEnumerateInstanceVersion(uint32_t* pApiVersion) {
    if (!pApiVersion) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.instanceProc<PFN_vkEnumerateInstanceVersion>(
            nullptr, "vkEnumerateInstanceVersion")) {
        return fn(pApiVersion);
    }
    *pApiVersion = VK_API_VERSION_1_3;
    return VK_SUCCESS;
}

VkResult vkEnumerateInstanceExtensionProperties(const char* pLayerName, uint32_t* pPropertyCount,
                                                VkExtensionProperties* pProperties) {
    if (!pPropertyCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    const auto& loader = host_loader();
    if (pLayerName && *pLayerName) {
#if defined(__APPLE__)
        if (!darwin_host_has_layer(loader, pLayerName)) {
            *pPropertyCount = 0;
            return VK_ERROR_LAYER_NOT_PRESENT;
        }
#endif
        if (auto fn = loader.instanceProc<PFN_vkEnumerateInstanceExtensionProperties>(
                nullptr, "vkEnumerateInstanceExtensionProperties")) {
            return fn(pLayerName, pPropertyCount, pProperties);
        }
        *pPropertyCount = 0;
        return VK_ERROR_LAYER_NOT_PRESENT;
    }

    std::vector<VkExtensionProperties> extensions;
    if (auto fn = loader.instanceProc<PFN_vkEnumerateInstanceExtensionProperties>(
            nullptr, "vkEnumerateInstanceExtensionProperties")) {
        uint32_t count = 0;
        if (fn(nullptr, &count, nullptr) == VK_SUCCESS && count > 0) {
            extensions.resize(count);
            if (fn(nullptr, &count, extensions.data()) == VK_SUCCESS) {
                extensions.resize(count);
            } else {
                extensions.clear();
            }
        }
    }
    append_extension(extensions, VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_SURFACE_SPEC_VERSION);
    append_extension(extensions, VK_KHR_ANDROID_SURFACE_EXTENSION_NAME,
                     VK_KHR_ANDROID_SURFACE_SPEC_VERSION);
    append_extension(extensions, VK_KHR_GET_SURFACE_CAPABILITIES_2_EXTENSION_NAME,
                     VK_KHR_GET_SURFACE_CAPABILITIES_2_SPEC_VERSION);

    if (!pProperties) {
        *pPropertyCount = static_cast<uint32_t>(extensions.size());
        return VK_SUCCESS;
    }
    const uint32_t capacity = *pPropertyCount;
    const uint32_t toCopy = std::min<uint32_t>(capacity, static_cast<uint32_t>(extensions.size()));
    for (uint32_t i = 0; i < toCopy; ++i) {
        pProperties[i] = extensions[i];
    }
    *pPropertyCount = toCopy;
    return toCopy < extensions.size() ? VK_INCOMPLETE : VK_SUCCESS;
}

VkResult vkEnumerateInstanceLayerProperties(uint32_t* pPropertyCount,
                                            VkLayerProperties* pProperties) {
    if (!pPropertyCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.instanceProc<PFN_vkEnumerateInstanceLayerProperties>(
            nullptr, "vkEnumerateInstanceLayerProperties")) {
        return fn(pPropertyCount, pProperties);
    }
    *pPropertyCount = 0;
    return VK_SUCCESS;
}

VkResult vkCreateInstance(const VkInstanceCreateInfo* pCreateInfo,
                          const VkAllocationCallbacks* pAllocator, VkInstance* pInstance) {
    if (!pCreateInfo || !pInstance ||
        pCreateInfo->sType != VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    *pInstance = nullptr;
    const auto& loader = host_loader();
    auto fn = loader.instanceProc<PFN_vkCreateInstance>(nullptr, "vkCreateInstance");
    if (!fn) {
        return VK_ERROR_INCOMPATIBLE_DRIVER;
    }

    // Strip Android-only extensions (and get_surface_capabilities2 when host ICD lacks it).
    const bool hostHasSurfCaps2 =
        host_supports_instance_extension(VK_KHR_GET_SURFACE_CAPABILITIES_2_EXTENSION_NAME);
    std::vector<const char*> filteredExts;
    filteredExts.reserve(pCreateInfo->enabledExtensionCount + 1);
    for (uint32_t i = 0; i < pCreateInfo->enabledExtensionCount; ++i) {
        const char* ext = pCreateInfo->ppEnabledExtensionNames[i];
        if (!ext) {
            continue;
        }
        if (std::strcmp(ext, VK_KHR_ANDROID_SURFACE_EXTENSION_NAME) == 0) {
            continue;
        }
        if (!hostHasSurfCaps2 &&
            std::strcmp(ext, VK_KHR_GET_SURFACE_CAPABILITIES_2_EXTENSION_NAME) == 0) {
            continue;
        }
        filteredExts.push_back(ext);
    }
    VkInstanceCreateInfo forwarded = *pCreateInfo;
#if defined(__APPLE__)
    // MoltenVK / Vulkan-Loader on macOS requires VK_KHR_portability_enumeration to expose
    // Apple Silicon / Metal physical devices.
    if (host_supports_instance_extension(VK_KHR_PORTABILITY_ENUMERATION_EXTENSION_NAME)) {
        if (!has_extension_name(filteredExts, VK_KHR_PORTABILITY_ENUMERATION_EXTENSION_NAME)) {
            filteredExts.push_back(VK_KHR_PORTABILITY_ENUMERATION_EXTENSION_NAME);
        }
        forwarded.flags |= VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR;
    }
#endif
    forwarded.enabledExtensionCount = static_cast<uint32_t>(filteredExts.size());
    forwarded.ppEnabledExtensionNames = filteredExts.empty() ? nullptr : filteredExts.data();
    return fn(&forwarded, pAllocator, pInstance);
}

void vkDestroyInstance(VkInstance instance, const VkAllocationCallbacks* pAllocator) {
    if (!instance) {
        return;
    }
    std::vector<ANativeWindow*> windowsToRelease;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        for (auto it = st.surfaces.begin(); it != st.surfaces.end();) {
            if (it->second.instance == instance) {
                if (it->second.window) {
                    windowsToRelease.push_back(it->second.window);
                }
                it = st.surfaces.erase(it);
            } else {
                ++it;
            }
        }
    }
    for (ANativeWindow* w : windowsToRelease) {
        ANativeWindow_release(w);
    }
    const auto& loader = host_loader();
    if (auto fn = loader.instanceProc<PFN_vkDestroyInstance>(instance, "vkDestroyInstance")) {
        fn(instance, pAllocator);
    }
}

VkResult vkEnumeratePhysicalDevices(VkInstance instance, uint32_t* pPhysicalDeviceCount,
                                    VkPhysicalDevice* pPhysicalDevices) {
    if (!instance || !pPhysicalDeviceCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.instanceProc<PFN_vkEnumeratePhysicalDevices>(
            instance, "vkEnumeratePhysicalDevices")) {
        return fn(instance, pPhysicalDeviceCount, pPhysicalDevices);
    }
    *pPhysicalDeviceCount = 0;
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

void vkGetPhysicalDeviceProperties(VkPhysicalDevice physicalDevice,
                                   VkPhysicalDeviceProperties* pProperties) {
    if (!physicalDevice || !pProperties) {
        return;
    }
    std::memset(pProperties, 0, sizeof(*pProperties));
    const auto& loader = host_loader();
    if (auto fn = load_dlsym<PFN_vkGetPhysicalDeviceProperties>(loader.handle,
                                                                "vkGetPhysicalDeviceProperties")) {
        fn(physicalDevice, pProperties);
    }
}

void vkGetPhysicalDeviceFeatures(VkPhysicalDevice physicalDevice,
                                 VkPhysicalDeviceFeatures* pFeatures) {
    if (!physicalDevice || !pFeatures) {
        return;
    }
    std::memset(pFeatures, 0, sizeof(*pFeatures));
    const auto& loader = host_loader();
    if (auto fn = load_dlsym<PFN_vkGetPhysicalDeviceFeatures>(loader.handle,
                                                              "vkGetPhysicalDeviceFeatures")) {
        fn(physicalDevice, pFeatures);
    }
}

void vkGetPhysicalDeviceQueueFamilyProperties(VkPhysicalDevice physicalDevice,
                                              uint32_t* pQueueFamilyPropertyCount,
                                              VkQueueFamilyProperties* pQueueFamilyProperties) {
    if (!pQueueFamilyPropertyCount) {
        return;
    }
    if (!physicalDevice) {
        *pQueueFamilyPropertyCount = 0;
        return;
    }
    const auto& loader = host_loader();
    if (auto fn = load_dlsym<PFN_vkGetPhysicalDeviceQueueFamilyProperties>(
            loader.handle, "vkGetPhysicalDeviceQueueFamilyProperties")) {
        fn(physicalDevice, pQueueFamilyPropertyCount, pQueueFamilyProperties);
        return;
    }
    *pQueueFamilyPropertyCount = 0;
}

void vkGetPhysicalDeviceMemoryProperties(VkPhysicalDevice physicalDevice,
                                         VkPhysicalDeviceMemoryProperties* pMemoryProperties) {
    if (!physicalDevice || !pMemoryProperties) {
        return;
    }
    std::memset(pMemoryProperties, 0, sizeof(*pMemoryProperties));
    const auto& loader = host_loader();
    if (auto fn = load_dlsym<PFN_vkGetPhysicalDeviceMemoryProperties>(
            loader.handle, "vkGetPhysicalDeviceMemoryProperties")) {
        fn(physicalDevice, pMemoryProperties);
    }
}

VkResult vkEnumerateDeviceExtensionProperties(VkPhysicalDevice physicalDevice,
                                              const char* pLayerName, uint32_t* pPropertyCount,
                                              VkExtensionProperties* pProperties) {
    if (!physicalDevice || !pPropertyCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    const auto& loader = host_loader();
    if (pLayerName && *pLayerName) {
#if defined(__APPLE__)
        if (!darwin_host_has_layer(loader, pLayerName)) {
            *pPropertyCount = 0;
            return VK_ERROR_LAYER_NOT_PRESENT;
        }
#endif
        if (auto fn = load_dlsym<PFN_vkEnumerateDeviceExtensionProperties>(
                loader.handle, "vkEnumerateDeviceExtensionProperties")) {
            return fn(physicalDevice, pLayerName, pPropertyCount, pProperties);
        }
        *pPropertyCount = 0;
        return VK_ERROR_LAYER_NOT_PRESENT;
    }

    std::vector<VkExtensionProperties> extensions;
    if (auto fn = load_dlsym<PFN_vkEnumerateDeviceExtensionProperties>(
            loader.handle, "vkEnumerateDeviceExtensionProperties")) {
        uint32_t count = 0;
        if (fn(physicalDevice, nullptr, &count, nullptr) == VK_SUCCESS && count > 0) {
            extensions.resize(count);
            if (fn(physicalDevice, nullptr, &count, extensions.data()) == VK_SUCCESS) {
                extensions.resize(count);
            } else {
                extensions.clear();
            }
        }
    }
    append_extension(extensions, VK_KHR_SWAPCHAIN_EXTENSION_NAME, VK_KHR_SWAPCHAIN_SPEC_VERSION);
    append_extension(extensions, VK_ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_EXTENSION_NAME,
                     VK_ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_SPEC_VERSION);

    if (!pProperties) {
        *pPropertyCount = static_cast<uint32_t>(extensions.size());
        return VK_SUCCESS;
    }
    const uint32_t capacity = *pPropertyCount;
    const uint32_t toCopy = std::min<uint32_t>(capacity, static_cast<uint32_t>(extensions.size()));
    for (uint32_t i = 0; i < toCopy; ++i) {
        pProperties[i] = extensions[i];
    }
    *pPropertyCount = toCopy;
    return toCopy < extensions.size() ? VK_INCOMPLETE : VK_SUCCESS;
}

VkResult vkCreateDevice(VkPhysicalDevice physicalDevice, const VkDeviceCreateInfo* pCreateInfo,
                        const VkAllocationCallbacks* pAllocator, VkDevice* pDevice) {
    if (!physicalDevice || !pCreateInfo || !pDevice ||
        pCreateInfo->sType != VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    *pDevice = nullptr;
    const auto& loader = host_loader();
    auto fn = load_dlsym<PFN_vkCreateDevice>(loader.handle, "vkCreateDevice");
    if (!fn) {
        return VK_ERROR_INCOMPATIBLE_DRIVER;
    }

    std::vector<const char*> filteredExts;
    filteredExts.reserve(pCreateInfo->enabledExtensionCount);
    for (uint32_t i = 0; i < pCreateInfo->enabledExtensionCount; ++i) {
        const char* ext = pCreateInfo->ppEnabledExtensionNames[i];
        if (ext &&
            std::strcmp(ext, VK_ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_EXTENSION_NAME) ==
                0) {
            continue;
        }
        filteredExts.push_back(ext);
    }
    VkDeviceCreateInfo forwarded = *pCreateInfo;
    forwarded.enabledExtensionCount = static_cast<uint32_t>(filteredExts.size());
    forwarded.ppEnabledExtensionNames = filteredExts.empty() ? nullptr : filteredExts.data();
    VkResult res = fn(physicalDevice, &forwarded, pAllocator, pDevice);
    if (res == VK_SUCCESS && *pDevice) {
        HostDeviceRecord devRec{};
        devRec.physicalDevice = physicalDevice;
        devRec.defaultQueueFamily =
            (pCreateInfo->queueCreateInfoCount > 0 && pCreateInfo->pQueueCreateInfos)
                ? pCreateInfo->pQueueCreateInfos[0].queueFamilyIndex
                : 0U;
        devRec.queueMutex = std::make_shared<std::mutex>();
        vkGetPhysicalDeviceMemoryProperties(physicalDevice, &devRec.memProps);
        if (pCreateInfo->queueCreateInfoCount > 0 && pCreateInfo->pQueueCreateInfos &&
            pCreateInfo->pQueueCreateInfos[0].flags == 0) {
            if (auto fnGetQ =
                    loader.deviceProc<PFN_vkGetDeviceQueue>(*pDevice, "vkGetDeviceQueue")) {
                fnGetQ(*pDevice, devRec.defaultQueueFamily, 0, &devRec.defaultQueue);
            }
        } else if (pCreateInfo->queueCreateInfoCount > 0 && pCreateInfo->pQueueCreateInfos) {
            if (auto fnGetQ2 =
                    loader.deviceProc<PFN_vkGetDeviceQueue2>(*pDevice, "vkGetDeviceQueue2")) {
                VkDeviceQueueInfo2 qInfo2{};
                qInfo2.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2;
                qInfo2.flags = pCreateInfo->pQueueCreateInfos[0].flags;
                qInfo2.queueFamilyIndex = devRec.defaultQueueFamily;
                qInfo2.queueIndex = 0;
                fnGetQ2(*pDevice, &qInfo2, &devRec.defaultQueue);
            }
        }
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        if (devRec.defaultQueue) {
            st.queues[devRec.defaultQueue] =
                QueueRecord{*pDevice, devRec.defaultQueueFamily, devRec.queueMutex};
        }
        st.hostDevices[*pDevice] = std::move(devRec);
    }
    return res;
}

void vkDestroyDevice(VkDevice device, const VkAllocationCallbacks* pAllocator) {
    if (!device) {
        return;
    }
    bool wasHostDevice = false;
    std::vector<ShirazSwapchainRecord> orphanedSwapchains;
    std::vector<AHardwareBuffer*> orphanedAhbs;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        wasHostDevice = st.hostDevices.erase(device) > 0;
        for (auto it = st.queues.begin(); it != st.queues.end();) {
            if (it->second.device == device) {
                it = st.queues.erase(it);
            } else {
                ++it;
            }
        }
        for (auto it = st.swapchains.begin(); it != st.swapchains.end();) {
            if (it->second.device == device) {
                orphanedSwapchains.push_back(std::move(it->second));
                it = st.swapchains.erase(it);
            } else {
                ++it;
            }
        }
        for (auto it = st.ahbMemories.begin(); it != st.ahbMemories.end();) {
            if (it->second.device == device) {
                if (it->second.buffer) {
                    orphanedAhbs.push_back(it->second.buffer);
                }
                it = st.ahbMemories.erase(it);
            } else {
                ++it;
            }
        }
    }
    for (auto& rec : orphanedSwapchains) {
        release_swapchain_resources(rec);
    }
    for (AHardwareBuffer* buf : orphanedAhbs) {
        AHardwareBuffer_release(buf);
    }
    if (wasHostDevice) {
        const auto& loader = host_loader();
        if (auto fn = loader.deviceProc<PFN_vkDestroyDevice>(device, "vkDestroyDevice")) {
            fn(device, pAllocator);
        }
    }
}

void vkGetDeviceQueue(VkDevice device, uint32_t queueFamilyIndex, uint32_t queueIndex,
                      VkQueue* pQueue) {
    if (!pQueue) {
        return;
    }
    *pQueue = nullptr;
    if (!device) {
        return;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkGetDeviceQueue>(device, "vkGetDeviceQueue")) {
        fn(device, queueFamilyIndex, queueIndex, pQueue);
    }
    if (*pQueue) {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto devIt = st.hostDevices.find(device);
        std::shared_ptr<std::mutex> qMutex =
            devIt != st.hostDevices.end() ? devIt->second.queueMutex : nullptr;
        st.queues[*pQueue] = QueueRecord{device, queueFamilyIndex, qMutex};
        if (devIt != st.hostDevices.end() && !devIt->second.defaultQueue) {
            devIt->second.defaultQueue = *pQueue;
            devIt->second.defaultQueueFamily = queueFamilyIndex;
        }
    }
}

void vkGetDeviceQueue2(VkDevice device, const VkDeviceQueueInfo2* pQueueInfo, VkQueue* pQueue) {
    if (!pQueue) {
        return;
    }
    *pQueue = nullptr;
    if (!device || !pQueueInfo || pQueueInfo->sType != VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2) {
        return;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkGetDeviceQueue2>(device, "vkGetDeviceQueue2")) {
        fn(device, pQueueInfo, pQueue);
    } else if (pQueueInfo->flags == 0) {
        if (auto fn1 = loader.deviceProc<PFN_vkGetDeviceQueue>(device, "vkGetDeviceQueue")) {
            fn1(device, pQueueInfo->queueFamilyIndex, pQueueInfo->queueIndex, pQueue);
        }
    }
    if (*pQueue) {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto devIt = st.hostDevices.find(device);
        std::shared_ptr<std::mutex> qMutex =
            devIt != st.hostDevices.end() ? devIt->second.queueMutex : nullptr;
        st.queues[*pQueue] = QueueRecord{device, pQueueInfo->queueFamilyIndex, qMutex};
        if (devIt != st.hostDevices.end() && !devIt->second.defaultQueue) {
            devIt->second.defaultQueue = *pQueue;
            devIt->second.defaultQueueFamily = pQueueInfo->queueFamilyIndex;
        }
    }
}

VkResult vkDeviceWaitIdle(VkDevice device) {
    if (!device) {
        return VK_ERROR_DEVICE_LOST;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkDeviceWaitIdle>(device, "vkDeviceWaitIdle")) {
        return fn(device);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

VkResult vkQueueSubmit(VkQueue queue, uint32_t submitCount, const VkSubmitInfo* pSubmits,
                       VkFence fence) {
    if (!queue) {
        return VK_ERROR_DEVICE_LOST;
    }
    VkDevice dev = nullptr;
    std::shared_ptr<std::mutex> queueMutex;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.queues.find(queue);
        if (it != st.queues.end()) {
            dev = it->second.device;
            queueMutex = it->second.queueMutex;
        }
    }
    const auto& loader = host_loader();
    auto fn = dev ? loader.deviceProc<PFN_vkQueueSubmit>(dev, "vkQueueSubmit")
                  : load_dlsym<PFN_vkQueueSubmit>(loader.handle, "vkQueueSubmit");
    if (fn) {
        if (queueMutex) {
            std::lock_guard<std::mutex> qlock(*queueMutex);
            return fn(queue, submitCount, pSubmits, fence);
        }
        return fn(queue, submitCount, pSubmits, fence);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

VkResult vkQueueWaitIdle(VkQueue queue) {
    if (!queue) {
        return VK_ERROR_DEVICE_LOST;
    }
    VkDevice dev = nullptr;
    std::shared_ptr<std::mutex> queueMutex;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.queues.find(queue);
        if (it != st.queues.end()) {
            dev = it->second.device;
            queueMutex = it->second.queueMutex;
        }
    }
    const auto& loader = host_loader();
    auto fn = dev ? loader.deviceProc<PFN_vkQueueWaitIdle>(dev, "vkQueueWaitIdle")
                  : load_dlsym<PFN_vkQueueWaitIdle>(loader.handle, "vkQueueWaitIdle");
    if (fn) {
        if (queueMutex) {
            std::lock_guard<std::mutex> qlock(*queueMutex);
            return fn(queue);
        }
        return fn(queue);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

VkResult vkAllocateMemory(VkDevice device, const VkMemoryAllocateInfo* pAllocateInfo,
                          const VkAllocationCallbacks* pAllocator, VkDeviceMemory* pMemory) {
    if (!device || !pAllocateInfo || !pMemory ||
        pAllocateInfo->sType != VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    *pMemory = VK_NULL_HANDLE;

    AHardwareBuffer* importedAhb = nullptr;
    bool exportAhb = false;
    const auto* next = static_cast<const VkBaseInStructure*>(pAllocateInfo->pNext);
    while (next) {
        if (next->sType == VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID) {
            const auto* importInfo =
                reinterpret_cast<const VkImportAndroidHardwareBufferInfoANDROID*>(next);
            importedAhb = importInfo->buffer;
        } else if (next->sType == VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO) {
            const auto* exportInfo = reinterpret_cast<const VkExportMemoryAllocateInfo*>(next);
            if ((exportInfo->handleTypes &
                 VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID) != 0) {
                exportAhb = true;
            }
        }
        next = next->pNext;
    }

    if (importedAhb || exportAhb) {
        AHardwareBuffer* boundAhb = nullptr;
        if (importedAhb) {
            AHardwareBuffer_Desc desc{};
            AHardwareBuffer_describe(importedAhb, &desc);
            if (desc.width == 0 || desc.height == 0) {
                return VK_ERROR_INVALID_EXTERNAL_HANDLE;
            }
            AHardwareBuffer_acquire(importedAhb);
            boundAhb = importedAhb;
        } else {
            const uint64_t bytes =
                pAllocateInfo->allocationSize > 0 ? pAllocateInfo->allocationSize : 4096ULL;
            const uint64_t pixels = (bytes + 3ULL) / 4ULL;
            uint32_t width = static_cast<uint32_t>(std::min<uint64_t>(pixels, 8192ULL));
            uint32_t height = static_cast<uint32_t>((pixels + width - 1ULL) / width);
            if (width == 0) {
                width = 1;
            }
            if (height == 0) {
                height = 1;
            }
            AHardwareBuffer_Desc desc{};
            desc.width = width;
            desc.height = height;
            desc.layers = 1;
            desc.format = kAhbFormatRgba8888;
            desc.usage = kAhbUsageCpuReadOften | kAhbUsageCpuWriteOften;
            if (AHardwareBuffer_allocate(&desc, &boundAhb) != 0 || !boundAhb) {
                return VK_ERROR_OUT_OF_DEVICE_MEMORY;
            }
        }

        auto& st = vk_state();
        bool isHostDevice = false;
        {
            std::lock_guard<std::mutex> lock(st.mu);
            isHostDevice = st.hostDevices.count(device) > 0;
        }

        VkDeviceMemory memHandle = VK_NULL_HANDLE;
        bool hostAllocated = false;
        if (isHostDevice) {
            const auto& loader = host_loader();
            if (auto fn = loader.deviceProc<PFN_vkAllocateMemory>(device, "vkAllocateMemory")) {
                VkMemoryAllocateInfo stripped = *pAllocateInfo;
                stripped.pNext = nullptr;
                if (stripped.allocationSize == 0) {
                    AHardwareBuffer_Desc desc{};
                    AHardwareBuffer_describe(boundAhb, &desc);
                    VkFormat vkFmt = VK_FORMAT_UNDEFINED;
                    uint32_t bpp = 4;
                    describe_ahb_format(desc.format, &vkFmt, &bpp);
                    const uint64_t rowPixels = desc.stride >= desc.width ? desc.stride : desc.width;
                    const uint64_t layers = desc.layers > 0 ? desc.layers : 1;
                    stripped.allocationSize = rowPixels * desc.height * layers * bpp;
                }
                if (fn(device, &stripped, pAllocator, &memHandle) == VK_SUCCESS &&
                    memHandle != VK_NULL_HANDLE) {
                    hostAllocated = true;
                }
            }
        }
        if (memHandle == VK_NULL_HANDLE) {
            memHandle = st.nextHandle.fetch_add(1, std::memory_order_relaxed) | (1ULL << 62);
        }
        {
            std::lock_guard<std::mutex> lock(st.mu);
            st.ahbMemories[memHandle] = AhbMemoryRecord{device, boundAhb, hostAllocated};
        }
        *pMemory = memHandle;
        return VK_SUCCESS;
    }

    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkAllocateMemory>(device, "vkAllocateMemory")) {
        return fn(device, pAllocateInfo, pAllocator, pMemory);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

void vkFreeMemory(VkDevice device, VkDeviceMemory memory, const VkAllocationCallbacks* pAllocator) {
    if (!device || memory == VK_NULL_HANDLE) {
        return;
    }
    AHardwareBuffer* ahbToRelease = nullptr;
    bool forwardHostFree = true;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.ahbMemories.find(memory);
        if (it != st.ahbMemories.end()) {
            ahbToRelease = it->second.buffer;
            forwardHostFree = it->second.hostAllocated;
            st.ahbMemories.erase(it);
        }
    }
    if (ahbToRelease) {
        AHardwareBuffer_release(ahbToRelease);
    }
    if (forwardHostFree) {
        const auto& loader = host_loader();
        if (auto fn = loader.deviceProc<PFN_vkFreeMemory>(device, "vkFreeMemory")) {
            fn(device, memory, pAllocator);
        }
    }
}

// --- VK_KHR_android_surface & VK_KHR_surface ---

VkResult vkCreateAndroidSurfaceKHR(VkInstance instance,
                                   const VkAndroidSurfaceCreateInfoKHR* pCreateInfo,
                                   const VkAllocationCallbacks* pAllocator,
                                   VkSurfaceKHR* pSurface) {
    (void)pAllocator;
    if (!pCreateInfo || !pSurface ||
        pCreateInfo->sType != VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR ||
        !pCreateInfo->window) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    ANativeWindow_acquire(pCreateInfo->window);
    auto& st = vk_state();
    const VkSurfaceKHR handle = st.nextHandle.fetch_add(1, std::memory_order_relaxed);
    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.surfaces[handle] = AndroidSurfaceRecord{instance, pCreateInfo->window};
    }
    *pSurface = handle;
    return VK_SUCCESS;
}

void vkDestroySurfaceKHR(VkInstance instance, VkSurfaceKHR surface,
                         const VkAllocationCallbacks* pAllocator) {
    (void)instance;
    (void)pAllocator;
    if (surface == VK_NULL_HANDLE) {
        return;
    }
    ANativeWindow* window = nullptr;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.surfaces.find(surface);
        if (it != st.surfaces.end()) {
            window = it->second.window;
            st.surfaces.erase(it);
        }
    }
    if (window) {
        ANativeWindow_release(window);
    }
}

VkResult vkGetPhysicalDeviceSurfaceSupportKHR(VkPhysicalDevice physicalDevice,
                                              uint32_t queueFamilyIndex, VkSurfaceKHR surface,
                                              VkBool32* pSupported) {
    (void)physicalDevice;
    (void)queueFamilyIndex;
    if (!pSupported) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    auto& st = vk_state();
    std::lock_guard<std::mutex> lock(st.mu);
    auto it = st.surfaces.find(surface);
    if (it == st.surfaces.end()) {
        *pSupported = VK_FALSE;
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    *pSupported = VK_TRUE;
    return VK_SUCCESS;
}

VkResult vkGetPhysicalDeviceSurfaceCapabilitiesKHR(VkPhysicalDevice physicalDevice,
                                                   VkSurfaceKHR surface,
                                                   VkSurfaceCapabilitiesKHR* pSurfaceCapabilities) {
    (void)physicalDevice;
    if (!pSurfaceCapabilities) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    ANativeWindow* window = nullptr;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.surfaces.find(surface);
        if (it == st.surfaces.end() || !it->second.window) {
            return VK_ERROR_SURFACE_LOST_KHR;
        }
        window = it->second.window;
        ANativeWindow_acquire(window);
    }
    const int32_t w = ANativeWindow_getWidth(window);
    const int32_t h = ANativeWindow_getHeight(window);
    ANativeWindow_release(window);

    const uint32_t width = w > 0 ? static_cast<uint32_t>(w) : 1U;
    const uint32_t height = h > 0 ? static_cast<uint32_t>(h) : 1U;
    std::memset(pSurfaceCapabilities, 0, sizeof(*pSurfaceCapabilities));
    pSurfaceCapabilities->minImageCount = 2;
    pSurfaceCapabilities->maxImageCount = 4;
    pSurfaceCapabilities->currentExtent = {width, height};
    pSurfaceCapabilities->minImageExtent = {width, height};
    pSurfaceCapabilities->maxImageExtent = {width, height};
    pSurfaceCapabilities->maxImageArrayLayers = 1;
    pSurfaceCapabilities->supportedTransforms = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    pSurfaceCapabilities->currentTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    pSurfaceCapabilities->supportedCompositeAlpha =
        VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR | VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR;
    pSurfaceCapabilities->supportedUsageFlags =
        VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT |
        VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    return VK_SUCCESS;
}

VkResult vkGetPhysicalDeviceSurfaceFormatsKHR(VkPhysicalDevice physicalDevice, VkSurfaceKHR surface,
                                              uint32_t* pSurfaceFormatCount,
                                              VkSurfaceFormatKHR* pSurfaceFormats) {
    (void)physicalDevice;
    if (!pSurfaceFormatCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.surfaces.find(surface) == st.surfaces.end()) {
            return VK_ERROR_SURFACE_LOST_KHR;
        }
    }
    static constexpr VkSurfaceFormatKHR kFormats[] = {
        {VK_FORMAT_R8G8B8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_R8G8B8A8_SRGB, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_B8G8R8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_B8G8R8A8_SRGB, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
    };
    constexpr uint32_t kCount = static_cast<uint32_t>(sizeof(kFormats) / sizeof(kFormats[0]));
    if (!pSurfaceFormats) {
        *pSurfaceFormatCount = kCount;
        return VK_SUCCESS;
    }
    const uint32_t toCopy = std::min<uint32_t>(*pSurfaceFormatCount, kCount);
    for (uint32_t i = 0; i < toCopy; ++i) {
        pSurfaceFormats[i] = kFormats[i];
    }
    *pSurfaceFormatCount = toCopy;
    return toCopy < kCount ? VK_INCOMPLETE : VK_SUCCESS;
}

VkResult vkGetPhysicalDeviceSurfacePresentModesKHR(VkPhysicalDevice physicalDevice,
                                                   VkSurfaceKHR surface,
                                                   uint32_t* pPresentModeCount,
                                                   VkPresentModeKHR* pPresentModes) {
    (void)physicalDevice;
    if (!pPresentModeCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.surfaces.find(surface) == st.surfaces.end()) {
            return VK_ERROR_SURFACE_LOST_KHR;
        }
    }
    static constexpr VkPresentModeKHR kModes[] = {
        VK_PRESENT_MODE_FIFO_KHR,
        VK_PRESENT_MODE_MAILBOX_KHR,
        VK_PRESENT_MODE_IMMEDIATE_KHR,
    };
    constexpr uint32_t kCount = static_cast<uint32_t>(sizeof(kModes) / sizeof(kModes[0]));
    if (!pPresentModes) {
        *pPresentModeCount = kCount;
        return VK_SUCCESS;
    }
    const uint32_t toCopy = std::min<uint32_t>(*pPresentModeCount, kCount);
    for (uint32_t i = 0; i < toCopy; ++i) {
        pPresentModes[i] = kModes[i];
    }
    *pPresentModeCount = toCopy;
    return toCopy < kCount ? VK_INCOMPLETE : VK_SUCCESS;
}

VkResult
vkGetPhysicalDeviceSurfaceCapabilities2KHR(VkPhysicalDevice physicalDevice,
                                           const VkPhysicalDeviceSurfaceInfo2KHR* pSurfaceInfo,
                                           VkSurfaceCapabilities2KHR* pSurfaceCapabilities) {
    if (!pSurfaceInfo ||
        pSurfaceInfo->sType != VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SURFACE_INFO_2_KHR ||
        !pSurfaceCapabilities ||
        pSurfaceCapabilities->sType != VK_STRUCTURE_TYPE_SURFACE_CAPABILITIES_2_KHR) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    return vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physicalDevice, pSurfaceInfo->surface,
                                                     &pSurfaceCapabilities->surfaceCapabilities);
}

VkResult vkGetPhysicalDeviceSurfaceFormats2KHR(VkPhysicalDevice physicalDevice,
                                               const VkPhysicalDeviceSurfaceInfo2KHR* pSurfaceInfo,
                                               uint32_t* pSurfaceFormatCount,
                                               VkSurfaceFormat2KHR* pSurfaceFormats) {
    if (!pSurfaceInfo ||
        pSurfaceInfo->sType != VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SURFACE_INFO_2_KHR ||
        !pSurfaceFormatCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    if (!pSurfaceFormats) {
        return vkGetPhysicalDeviceSurfaceFormatsKHR(physicalDevice, pSurfaceInfo->surface,
                                                    pSurfaceFormatCount, nullptr);
    }
    uint32_t count = *pSurfaceFormatCount;
    std::vector<VkSurfaceFormatKHR> formats(count);
    const VkResult res = vkGetPhysicalDeviceSurfaceFormatsKHR(
        physicalDevice, pSurfaceInfo->surface, &count, formats.empty() ? nullptr : formats.data());
    if (res != VK_SUCCESS && res != VK_INCOMPLETE) {
        return res;
    }
    for (uint32_t i = 0; i < count; ++i) {
        pSurfaceFormats[i].sType = VK_STRUCTURE_TYPE_SURFACE_FORMAT_2_KHR;
        pSurfaceFormats[i].surfaceFormat = formats[i];
    }
    *pSurfaceFormatCount = count;
    return res;
}

VkResult vkGetPhysicalDevicePresentRectanglesKHR(VkPhysicalDevice physicalDevice,
                                                 VkSurfaceKHR surface, uint32_t* pRectCount,
                                                 VkRect2D* pRects) {
    (void)physicalDevice;
    if (!pRectCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    ANativeWindow* window = nullptr;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.surfaces.find(surface);
        if (it == st.surfaces.end() || !it->second.window) {
            return VK_ERROR_SURFACE_LOST_KHR;
        }
        window = it->second.window;
        ANativeWindow_acquire(window);
    }
    const int32_t w = ANativeWindow_getWidth(window);
    const int32_t h = ANativeWindow_getHeight(window);
    ANativeWindow_release(window);
    if (!pRects) {
        *pRectCount = 1;
        return VK_SUCCESS;
    }
    if (*pRectCount == 0) {
        return VK_INCOMPLETE;
    }
    pRects[0].offset = {0, 0};
    pRects[0].extent = {w > 0 ? static_cast<uint32_t>(w) : 1U,
                        h > 0 ? static_cast<uint32_t>(h) : 1U};
    *pRectCount = 1;
    return VK_SUCCESS;
}

// --- VK_KHR_swapchain (ANativeWindow bridge + host ICD passthrough) ---

VkResult vkCreateSwapchainKHR(VkDevice device, const VkSwapchainCreateInfoKHR* pCreateInfo,
                              const VkAllocationCallbacks* pAllocator, VkSwapchainKHR* pSwapchain) {
    if (!device || !pCreateInfo || !pSwapchain ||
        pCreateInfo->sType != VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    *pSwapchain = VK_NULL_HANDLE;

    ANativeWindow* window = nullptr;
    HostDeviceRecord devRec{};
    bool hasHostDevice = false;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.surfaces.find(pCreateInfo->surface);
        if (it != st.surfaces.end() && it->second.window) {
            window = it->second.window;
            ANativeWindow_acquire(window);
        }
        auto devIt = st.hostDevices.find(device);
        if (devIt != st.hostDevices.end()) {
            devRec = devIt->second;
            hasHostDevice = true;
        }
    }

    if (window) {
        const int32_t winW = ANativeWindow_getWidth(window);
        const int32_t winH = ANativeWindow_getHeight(window);
        uint32_t width = pCreateInfo->imageExtent.width;
        uint32_t height = pCreateInfo->imageExtent.height;
        if (width == 0 && winW > 0) {
            width = static_cast<uint32_t>(winW);
        }
        if (height == 0 && winH > 0) {
            height = static_cast<uint32_t>(winH);
        }
        if (width == 0 || height == 0) {
            ANativeWindow_release(window);
            return VK_ERROR_INITIALIZATION_FAILED;
        }
        const uint32_t imageCount = std::clamp<uint32_t>(pCreateInfo->minImageCount, 2U, 4U);

        ShirazSwapchainRecord rec{};
        rec.device = device;
        rec.surface = pCreateInfo->surface;
        rec.window = window;
        rec.format = pCreateInfo->imageFormat != VK_FORMAT_UNDEFINED ? pCreateInfo->imageFormat
                                                                     : VK_FORMAT_R8G8B8A8_UNORM;
        rec.width = width;
        rec.height = height;

        auto& st = vk_state();
        if (hasHostDevice) {
            const VkResult gpuRes = create_gpu_swapchain_context(
                device, devRec, pCreateInfo, rec.format, width, height, imageCount, &rec.gpu);
            if (gpuRes != VK_SUCCESS) {
                release_swapchain_resources(rec);
                return gpuRes;
            }
            rec.slots.resize(imageCount);
            for (uint32_t i = 0; i < imageCount; ++i) {
                rec.slots[i].image = rec.gpu->slots[i].image;
                rec.slots[i].buffer = nullptr;
                rec.slots[i].acquired = false;
            }
        } else {
            rec.slots.reserve(imageCount);
            for (uint32_t i = 0; i < imageCount; ++i) {
                AHardwareBuffer_Desc ahbDesc{};
                ahbDesc.width = width;
                ahbDesc.height = height;
                ahbDesc.layers = 1;
                ahbDesc.format = kAhbFormatRgba8888;
                ahbDesc.usage = kAhbUsageCpuReadOften | kAhbUsageCpuWriteOften |
                                kAhbUsageGpuSampledImage | kAhbUsageGpuFramebuffer;
                AHardwareBuffer* buf = nullptr;
                if (AHardwareBuffer_allocate(&ahbDesc, &buf) != 0 || !buf) {
                    release_swapchain_resources(rec);
                    return VK_ERROR_OUT_OF_DEVICE_MEMORY;
                }
                SwapchainImageSlot slot{};
                slot.image = st.nextHandle.fetch_add(1, std::memory_order_relaxed) | (1ULL << 60);
                slot.buffer = buf;
                slot.acquired = false;
                rec.slots.push_back(slot);
            }
        }

        const VkSwapchainKHR handle =
            st.nextHandle.fetch_add(1, std::memory_order_relaxed) | (1ULL << 61);
        {
            std::lock_guard<std::mutex> lock(st.mu);
            if (pCreateInfo->oldSwapchain != VK_NULL_HANDLE) {
                auto oldIt = st.swapchains.find(pCreateInfo->oldSwapchain);
                if (oldIt != st.swapchains.end()) {
                    oldIt->second.retired = true;
                }
            }
            st.swapchains[handle] = std::move(rec);
        }
        *pSwapchain = handle;
        return VK_SUCCESS;
    }

    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkCreateSwapchainKHR>(device, "vkCreateSwapchainKHR")) {
        return fn(device, pCreateInfo, pAllocator, pSwapchain);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

void vkDestroySwapchainKHR(VkDevice device, VkSwapchainKHR swapchain,
                           const VkAllocationCallbacks* pAllocator) {
    if (!device || swapchain == VK_NULL_HANDLE) {
        return;
    }
    ShirazSwapchainRecord removed{};
    bool foundLocal = false;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.swapchains.find(swapchain);
        if (it != st.swapchains.end()) {
            removed = std::move(it->second);
            st.swapchains.erase(it);
            foundLocal = true;
        }
    }
    if (foundLocal) {
        release_swapchain_resources(removed);
        return;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkDestroySwapchainKHR>(device, "vkDestroySwapchainKHR")) {
        fn(device, swapchain, pAllocator);
    }
}

VkResult vkGetSwapchainImagesKHR(VkDevice device, VkSwapchainKHR swapchain,
                                 uint32_t* pSwapchainImageCount, VkImage* pSwapchainImages) {
    if (!device || swapchain == VK_NULL_HANDLE || !pSwapchainImageCount) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.swapchains.find(swapchain);
        if (it != st.swapchains.end()) {
            const uint32_t total = static_cast<uint32_t>(it->second.slots.size());
            if (!pSwapchainImages) {
                *pSwapchainImageCount = total;
                return VK_SUCCESS;
            }
            const uint32_t toCopy = std::min<uint32_t>(*pSwapchainImageCount, total);
            for (uint32_t i = 0; i < toCopy; ++i) {
                pSwapchainImages[i] = it->second.slots[i].image;
            }
            *pSwapchainImageCount = toCopy;
            return toCopy < total ? VK_INCOMPLETE : VK_SUCCESS;
        }
    }
    const auto& loader = host_loader();
    if (auto fn =
            loader.deviceProc<PFN_vkGetSwapchainImagesKHR>(device, "vkGetSwapchainImagesKHR")) {
        return fn(device, swapchain, pSwapchainImageCount, pSwapchainImages);
    }
    *pSwapchainImageCount = 0;
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

VkResult vkAcquireNextImageKHR(VkDevice device, VkSwapchainKHR swapchain, uint64_t timeout,
                               VkSemaphore semaphore, VkFence fence, uint32_t* pImageIndex) {
    if (!device || swapchain == VK_NULL_HANDLE || !pImageIndex) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    std::shared_ptr<GpuSwapchainContext> gpuToSignal;
    bool foundLocal = false;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto it = st.swapchains.find(swapchain);
        if (it != st.swapchains.end()) {
            foundLocal = true;
            auto& rec = it->second;
            if (rec.retired || !rec.window || rec.slots.empty()) {
                return VK_ERROR_OUT_OF_DATE_KHR;
            }
            const int32_t winW = ANativeWindow_getWidth(rec.window);
            const int32_t winH = ANativeWindow_getHeight(rec.window);
            if (winW <= 0 || winH <= 0) {
                return VK_ERROR_SURFACE_LOST_KHR;
            }
            if (static_cast<uint32_t>(winW) != rec.width ||
                static_cast<uint32_t>(winH) != rec.height) {
                return VK_ERROR_OUT_OF_DATE_KHR;
            }
            const uint32_t count = static_cast<uint32_t>(rec.slots.size());
            uint32_t chosen = rec.nextAcquireIndex % count;
            for (uint32_t probe = 0; probe < count; ++probe) {
                const uint32_t idx = (rec.nextAcquireIndex + probe) % count;
                if (!rec.slots[idx].acquired) {
                    chosen = idx;
                    break;
                }
            }
            rec.slots[chosen].acquired = true;
            rec.nextAcquireIndex = (chosen + 1U) % count;
            *pImageIndex = chosen;
            gpuToSignal = rec.gpu;
        }
    }
    if (foundLocal) {
        if (gpuToSignal && (semaphore != VK_NULL_HANDLE || fence != VK_NULL_HANDLE)) {
            signal_acquire_sync(gpuToSignal, semaphore, fence);
        }
        return VK_SUCCESS;
    }
    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkAcquireNextImageKHR>(device, "vkAcquireNextImageKHR")) {
        return fn(device, swapchain, timeout, semaphore, fence, pImageIndex);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

VkResult vkAcquireNextImage2KHR(VkDevice device, const VkAcquireNextImageInfoKHR* pAcquireInfo,
                                uint32_t* pImageIndex) {
    if (!device || !pAcquireInfo ||
        pAcquireInfo->sType != VK_STRUCTURE_TYPE_ACQUIRE_NEXT_IMAGE_INFO_KHR || !pImageIndex) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    bool isLocal = false;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        isLocal = st.swapchains.find(pAcquireInfo->swapchain) != st.swapchains.end();
    }
    if (isLocal) {
        return vkAcquireNextImageKHR(device, pAcquireInfo->swapchain, pAcquireInfo->timeout,
                                     pAcquireInfo->semaphore, pAcquireInfo->fence, pImageIndex);
    }
    const auto& loader = host_loader();
    if (auto fn = loader.deviceProc<PFN_vkAcquireNextImage2KHR>(device, "vkAcquireNextImage2KHR")) {
        return fn(device, pAcquireInfo, pImageIndex);
    }
    return vkAcquireNextImageKHR(device, pAcquireInfo->swapchain, pAcquireInfo->timeout,
                                 pAcquireInfo->semaphore, pAcquireInfo->fence, pImageIndex);
}

VkResult vkQueuePresentKHR(VkQueue queue, const VkPresentInfoKHR* pPresentInfo) {
    if (!queue || !pPresentInfo || pPresentInfo->sType != VK_STRUCTURE_TYPE_PRESENT_INFO_KHR) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    if (pPresentInfo->swapchainCount == 0) {
        return VK_SUCCESS;
    }
    if (!pPresentInfo->pSwapchains || !pPresentInfo->pImageIndices) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }

    struct PendingPresent {
        uint32_t index = 0;
        VkSwapchainKHR swapchain = VK_NULL_HANDLE;
        uint32_t imageIndex = 0;
        ANativeWindow* window = nullptr;
        AHardwareBuffer* buffer = nullptr;
        std::shared_ptr<GpuSwapchainContext> gpu;
        VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
        uint32_t width = 0;
        uint32_t height = 0;
        VkResult preError = VK_SUCCESS;
    };

    std::vector<PendingPresent> localPresents;
    bool anyHostSwapchains = false;
    bool queueKnown = false;
    uint32_t queueFamilyIndex = 0;
    {
        auto& st = vk_state();
        std::lock_guard<std::mutex> lock(st.mu);
        auto qIt = st.queues.find(queue);
        if (qIt != st.queues.end()) {
            queueKnown = true;
            queueFamilyIndex = qIt->second.queueFamilyIndex;
        }
        for (uint32_t i = 0; i < pPresentInfo->swapchainCount; ++i) {
            const VkSwapchainKHR sc = pPresentInfo->pSwapchains[i];
            const uint32_t imgIdx = pPresentInfo->pImageIndices[i];
            auto it = st.swapchains.find(sc);
            if (it == st.swapchains.end()) {
                anyHostSwapchains = true;
                continue;
            }
            auto& rec = it->second;
            PendingPresent item{};
            item.index = i;
            item.swapchain = sc;
            item.imageIndex = imgIdx;
            item.format = rec.format;
            item.width = rec.width;
            item.height = rec.height;
            if (rec.retired || !rec.window) {
                item.preError = VK_ERROR_OUT_OF_DATE_KHR;
            } else if (imgIdx >= rec.slots.size() || (!rec.gpu && !rec.slots[imgIdx].buffer)) {
                item.preError = VK_ERROR_INITIALIZATION_FAILED;
            } else {
                item.window = rec.window;
                ANativeWindow_acquire(item.window);
                item.gpu = rec.gpu;
                if (!item.gpu && rec.slots[imgIdx].buffer) {
                    item.buffer = rec.slots[imgIdx].buffer;
                    AHardwareBuffer_acquire(item.buffer);
                }
                rec.slots[imgIdx].acquired = false;
                rec.presentCount++;
            }
            localPresents.push_back(std::move(item));
        }
    }

    if (!localPresents.empty() && !anyHostSwapchains) {
        VkResult overall = VK_SUCCESS;
        uint32_t remainingWaitSems = pPresentInfo->waitSemaphoreCount;
        const VkSemaphore* waitSemsPtr = pPresentInfo->pWaitSemaphores;
        for (auto& item : localPresents) {
            VkResult res = item.preError;
            if (res == VK_SUCCESS) {
                if (item.gpu) {
                    res = present_gpu_slot_to_window(
                        item.window, item.gpu, item.imageIndex, queueKnown ? queue : VK_NULL_HANDLE,
                        queueFamilyIndex, remainingWaitSems, waitSemsPtr);
                    remainingWaitSems = 0;
                    waitSemsPtr = nullptr;
                } else {
                    res = present_slot_to_window(item.window, item.buffer, item.format, item.width,
                                                 item.height);
                }
            }
            if (item.buffer) {
                AHardwareBuffer_release(item.buffer);
            }
            if (item.window) {
                ANativeWindow_release(item.window);
            }
            if (pPresentInfo->pResults) {
                pPresentInfo->pResults[item.index] = res;
            }
            if (res != VK_SUCCESS && overall == VK_SUCCESS) {
                overall = res;
            }
        }
        return overall;
    }

    for (auto& item : localPresents) {
        if (item.buffer) {
            AHardwareBuffer_release(item.buffer);
        }
        if (item.window) {
            ANativeWindow_release(item.window);
        }
    }

    const auto& loader = host_loader();
    if (auto fn = load_dlsym<PFN_vkQueuePresentKHR>(loader.handle, "vkQueuePresentKHR")) {
        return fn(queue, pPresentInfo);
    }
    return VK_ERROR_INCOMPATIBLE_DRIVER;
}

VkResult shiraz_vulkan_swapchain_image_buffer(VkSwapchainKHR swapchain, uint32_t imageIndex,
                                              AHardwareBuffer** pBuffer) {
    if (swapchain == VK_NULL_HANDLE || !pBuffer) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    *pBuffer = nullptr;
    auto& st = vk_state();
    std::lock_guard<std::mutex> lock(st.mu);
    auto it = st.swapchains.find(swapchain);
    if (it == st.swapchains.end() || imageIndex >= it->second.slots.size()) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }
    auto& slot = it->second.slots[imageIndex];
    if (!slot.buffer) {
        AHardwareBuffer_Desc ahbDesc{};
        ahbDesc.width = it->second.width;
        ahbDesc.height = it->second.height;
        ahbDesc.layers = 1;
        ahbDesc.format = kAhbFormatRgba8888;
        ahbDesc.usage = kAhbUsageCpuReadOften | kAhbUsageCpuWriteOften | kAhbUsageGpuSampledImage |
                        kAhbUsageGpuFramebuffer;
        if (AHardwareBuffer_allocate(&ahbDesc, &slot.buffer) != 0 || !slot.buffer) {
            return VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }
    }
    AHardwareBuffer_acquire(slot.buffer);
    *pBuffer = slot.buffer;
    return VK_SUCCESS;
}

// --- VK_ANDROID_external_memory_android_hardware_buffer ---

VkResult
vkGetAndroidHardwareBufferPropertiesANDROID(VkDevice device, const AHardwareBuffer* buffer,
                                            VkAndroidHardwareBufferPropertiesANDROID* pProperties) {
    (void)device;
    if (!buffer || !pProperties ||
        pProperties->sType != VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }
    AHardwareBuffer_Desc desc{};
    AHardwareBuffer_describe(buffer, &desc);
    if (desc.width == 0 || desc.height == 0) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }

    VkFormat vkFormat = VK_FORMAT_UNDEFINED;
    uint32_t bpp = 4;
    describe_ahb_format(desc.format, &vkFormat, &bpp);
    const uint64_t rowPixels = desc.stride >= desc.width ? desc.stride : desc.width;
    const uint64_t layers = desc.layers > 0 ? desc.layers : 1;
    pProperties->allocationSize = rowPixels * desc.height * layers * bpp;
    pProperties->memoryTypeBits = 0x1U;

    auto* next = static_cast<VkBaseOutStructure*>(pProperties->pNext);
    while (next) {
        if (next->sType == VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_FORMAT_PROPERTIES_ANDROID) {
            auto* fmtProps =
                reinterpret_cast<VkAndroidHardwareBufferFormatPropertiesANDROID*>(next);
            fmtProps->format = vkFormat;
            fmtProps->externalFormat = vkFormat == VK_FORMAT_UNDEFINED ? desc.format : 0;
            fmtProps->formatFeatures = 0x00000001U | 0x00000080U; // SAMPLED | COLOR_ATTACHMENT
            fmtProps->samplerYcbcrConversionComponents = {0, 0, 0, 0};
            fmtProps->suggestedYcbcrModel = 0;
            fmtProps->suggestedYcbcrRange = 0;
            fmtProps->suggestedXChromaOffset = 0;
            fmtProps->suggestedYChromaOffset = 0;
        }
        next = next->pNext;
    }
    return VK_SUCCESS;
}

VkResult
vkGetMemoryAndroidHardwareBufferANDROID(VkDevice device,
                                        const VkMemoryGetAndroidHardwareBufferInfoANDROID* pInfo,
                                        AHardwareBuffer** pBuffer) {
    (void)device;
    if (!pInfo || !pBuffer ||
        pInfo->sType != VK_STRUCTURE_TYPE_MEMORY_GET_ANDROID_HARDWARE_BUFFER_INFO_ANDROID) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }
    *pBuffer = nullptr;
    auto& st = vk_state();
    std::lock_guard<std::mutex> lock(st.mu);
    auto it = st.ahbMemories.find(pInfo->memory);
    if (it == st.ahbMemories.end() || !it->second.buffer) {
        return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    }
    AHardwareBuffer_acquire(it->second.buffer);
    *pBuffer = it->second.buffer;
    return VK_SUCCESS;
}

int32_t shiraz_vulkan_host_probe(uint32_t* pApiVersion, int32_t* pHardwareLevel) {
    if (pApiVersion) {
        *pApiVersion = 0;
    }
    if (pHardwareLevel) {
        *pHardwareLevel = -1;
    }
    if (!host_loader().available()) {
        return 0;
    }
    VkApplicationInfo appInfo{};
    appInfo.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    appInfo.pApplicationName = "shiraz-vulkan-probe";
    appInfo.apiVersion = VK_API_VERSION_1_0;

    VkInstanceCreateInfo createInfo{};
    createInfo.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    createInfo.pApplicationInfo = &appInfo;

    VkInstance instance = nullptr;
    if (vkCreateInstance(&createInfo, nullptr, &instance) != VK_SUCCESS || !instance) {
        return 0;
    }

    uint32_t deviceCount = 0;
    uint32_t bestApiVersion = 0;
    int32_t bestLevel = -1;
    if (vkEnumeratePhysicalDevices(instance, &deviceCount, nullptr) == VK_SUCCESS &&
        deviceCount > 0) {
        std::vector<VkPhysicalDevice> devices(deviceCount);
        if (vkEnumeratePhysicalDevices(instance, &deviceCount, devices.data()) == VK_SUCCESS) {
            devices.resize(deviceCount);
            for (VkPhysicalDevice dev : devices) {
                VkPhysicalDeviceProperties props{};
                vkGetPhysicalDeviceProperties(dev, &props);
                VkPhysicalDeviceFeatures feats{};
                vkGetPhysicalDeviceFeatures(dev, &feats);
                if (props.apiVersion > bestApiVersion) {
                    bestApiVersion = props.apiVersion;
                }
                int32_t level = 0;
                const bool hasCompressed =
                    feats.textureCompressionETC2 != 0 || feats.textureCompressionASTC_LDR != 0;
                if (hasCompressed && feats.fullDrawIndexUint32 && feats.imageCubeArray &&
                    feats.independentBlend && feats.sampleRateShading && feats.samplerAnisotropy &&
                    feats.fragmentStoresAndAtomics) {
                    level = 1;
                }
                if (level > bestLevel) {
                    bestLevel = level;
                }
            }
        }
    }
    vkDestroyInstance(instance, nullptr);

    if (bestApiVersion == 0 || bestLevel < 0) {
        return 0;
    }
    if (pApiVersion) {
        *pApiVersion = bestApiVersion;
    }
    if (pHardwareLevel) {
        *pHardwareLevel = bestLevel;
    }
    return 1;
}

} // extern "C"
