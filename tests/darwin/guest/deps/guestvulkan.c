// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/ndk/vulkan.h"
#include <stdint.h>

_Static_assert(sizeof(VkResult) == 4 && sizeof(VkBool32) == 4 && sizeof(VkSurfaceKHR) == 8 &&
                   sizeof(VkSwapchainKHR) == 8 && sizeof(VkImage) == 8 &&
                   sizeof(VkDeviceMemory) == 8,
               "Android arm64 Vulkan ABI");

typedef VkResult (*PFN_EnumVer)(uint32_t*);
typedef VkResult (*PFN_EnumExt)(const char*, uint32_t*, VkExtensionProperties*);
typedef VkResult (*PFN_CreateAndroidSurface)(VkInstance, const VkAndroidSurfaceCreateInfoKHR*,
                                             const VkAllocationCallbacks*, VkSurfaceKHR*);
typedef void (*PFN_DestroySurface)(VkInstance, VkSurfaceKHR, const VkAllocationCallbacks*);
typedef VkResult (*PFN_GetCaps)(VkPhysicalDevice, VkSurfaceKHR, VkSurfaceCapabilitiesKHR*);
typedef VkResult (*PFN_CreateSwapchain)(VkDevice, const VkSwapchainCreateInfoKHR*,
                                        const VkAllocationCallbacks*, VkSwapchainKHR*);
typedef void (*PFN_DestroySwapchain)(VkDevice, VkSwapchainKHR, const VkAllocationCallbacks*);
typedef VkResult (*PFN_GetImages)(VkDevice, VkSwapchainKHR, uint32_t*, VkImage*);
typedef VkResult (*PFN_AcquireNext)(VkDevice, VkSwapchainKHR, uint64_t, VkSemaphore, VkFence,
                                    uint32_t*);
typedef VkResult (*PFN_QueuePresent)(VkQueue, const VkPresentInfoKHR*);
typedef VkResult (*PFN_GetAhbProps)(VkDevice, const struct AHardwareBuffer*,
                                    VkAndroidHardwareBufferPropertiesANDROID*);
typedef VkResult (*PFN_AllocMem)(VkDevice, const VkMemoryAllocateInfo*,
                                 const VkAllocationCallbacks*, VkDeviceMemory*);
typedef void (*PFN_FreeMem)(VkDevice, VkDeviceMemory, const VkAllocationCallbacks*);
typedef VkResult (*PFN_GetMemAhb)(VkDevice, const VkMemoryGetAndroidHardwareBufferInfoANDROID*,
                                  struct AHardwareBuffer**);

int run_guestvulkan(struct ANativeWindow* window, struct AHardwareBuffer* ahb,
                    uintptr_t* procedures) {
    // Global vkGetInstanceProcAddr rules: global procs succeed, instance-only & unknown fail.
    PFN_EnumVer enum_ver = (PFN_EnumVer)vkGetInstanceProcAddr(0, "vkEnumerateInstanceVersion");
    PFN_EnumExt enum_ext =
        (PFN_EnumExt)vkGetInstanceProcAddr(0, "vkEnumerateInstanceExtensionProperties");
    if (!enum_ver || !enum_ext)
        return __LINE__;
    if (vkGetInstanceProcAddr(0, "vkDestroyInstance") != 0)
        return __LINE__;
    if (vkGetInstanceProcAddr(0, "system") != 0)
        return __LINE__;

    VkInstance fake_instance = (VkInstance)(uintptr_t)0x1000;
    VkDevice fake_device = (VkDevice)(uintptr_t)0x2000;
    VkQueue fake_queue = (VkQueue)(uintptr_t)0x3000;

    if (vkGetInstanceProcAddr(fake_instance, "system") != 0)
        return __LINE__;
    if (vkGetDeviceProcAddr(0, "vkCreateSwapchainKHR") != 0)
        return __LINE__;
    if (vkGetDeviceProcAddr(fake_device, "vkCreateInstance") != 0)
        return __LINE__;

    PFN_CreateAndroidSurface create_surface =
        (PFN_CreateAndroidSurface)vkGetInstanceProcAddr(fake_instance, "vkCreateAndroidSurfaceKHR");
    PFN_DestroySurface destroy_surface =
        (PFN_DestroySurface)vkGetInstanceProcAddr(fake_instance, "vkDestroySurfaceKHR");
    PFN_GetCaps get_caps = (PFN_GetCaps)vkGetInstanceProcAddr(
        fake_instance, "vkGetPhysicalDeviceSurfaceCapabilitiesKHR");
    PFN_CreateSwapchain create_sc =
        (PFN_CreateSwapchain)vkGetDeviceProcAddr(fake_device, "vkCreateSwapchainKHR");
    PFN_DestroySwapchain destroy_sc =
        (PFN_DestroySwapchain)vkGetDeviceProcAddr(fake_device, "vkDestroySwapchainKHR");
    PFN_GetImages get_images =
        (PFN_GetImages)vkGetDeviceProcAddr(fake_device, "vkGetSwapchainImagesKHR");
    PFN_AcquireNext acquire_next =
        (PFN_AcquireNext)vkGetDeviceProcAddr(fake_device, "vkAcquireNextImageKHR");
    PFN_QueuePresent queue_present =
        (PFN_QueuePresent)vkGetDeviceProcAddr(fake_device, "vkQueuePresentKHR");
    PFN_GetAhbProps get_ahb_props = (PFN_GetAhbProps)vkGetDeviceProcAddr(
        fake_device, "vkGetAndroidHardwareBufferPropertiesANDROID");
    PFN_AllocMem alloc_mem = (PFN_AllocMem)vkGetDeviceProcAddr(fake_device, "vkAllocateMemory");
    PFN_FreeMem free_mem = (PFN_FreeMem)vkGetDeviceProcAddr(fake_device, "vkFreeMemory");
    PFN_GetMemAhb get_mem_ahb =
        (PFN_GetMemAhb)vkGetDeviceProcAddr(fake_device, "vkGetMemoryAndroidHardwareBufferANDROID");

    if (!create_surface || !destroy_surface || !get_caps || !create_sc || !destroy_sc ||
        !get_images || !acquire_next || !queue_present || !get_ahb_props || !alloc_mem ||
        !free_mem || !get_mem_ahb)
        return __LINE__;

    procedures[0] = (uintptr_t)enum_ver;
    procedures[1] = (uintptr_t)create_surface;
    procedures[2] = (uintptr_t)create_sc;

    uint32_t version = 0;
    if (enum_ver(&version) != VK_SUCCESS || version < VK_API_VERSION_1_0)
        return __LINE__;

    uint32_t ext_count = 0;
    if (enum_ext(0, &ext_count, 0) != VK_SUCCESS || ext_count < 2)
        return __LINE__;

    // Exercise VK_KHR_android_surface + swapchain backed by real ANativeWindow.
    VkAndroidSurfaceCreateInfoKHR surf_info = {0};
    surf_info.sType = VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR;
    surf_info.window = window;
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    if (create_surface(fake_instance, &surf_info, 0, &surface) != VK_SUCCESS ||
        surface == VK_NULL_HANDLE)
        return __LINE__;

    VkSurfaceCapabilitiesKHR caps = {0};
    if (get_caps(0, surface, &caps) != VK_SUCCESS)
        return __LINE__;
    if (caps.currentExtent.width != 128 || caps.currentExtent.height != 64)
        return __LINE__;

    VkSwapchainCreateInfoKHR sc_info = {0};
    sc_info.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
    sc_info.surface = surface;
    sc_info.minImageCount = 2;
    sc_info.imageFormat = VK_FORMAT_R8G8B8A8_UNORM;
    sc_info.imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    sc_info.imageExtent.width = 128;
    sc_info.imageExtent.height = 64;
    sc_info.imageArrayLayers = 1;
    sc_info.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    sc_info.presentMode = VK_PRESENT_MODE_FIFO_KHR;

    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    if (create_sc(fake_device, &sc_info, 0, &swapchain) != VK_SUCCESS ||
        swapchain == VK_NULL_HANDLE) {
        destroy_surface(fake_instance, surface, 0);
        return __LINE__;
    }

    uint32_t img_count = 0;
    if (get_images(fake_device, swapchain, &img_count, 0) != VK_SUCCESS || img_count < 2) {
        destroy_sc(fake_device, swapchain, 0);
        destroy_surface(fake_instance, surface, 0);
        return __LINE__;
    }

    uint32_t acquired = 99;
    if (acquire_next(fake_device, swapchain, ~0ULL, VK_NULL_HANDLE, VK_NULL_HANDLE, &acquired) !=
            VK_SUCCESS ||
        acquired >= img_count) {
        destroy_sc(fake_device, swapchain, 0);
        destroy_surface(fake_instance, surface, 0);
        return __LINE__;
    }

    VkResult present_res = VK_ERROR_UNKNOWN;
    VkPresentInfoKHR present_info = {0};
    present_info.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
    present_info.swapchainCount = 1;
    present_info.pSwapchains = &swapchain;
    present_info.pImageIndices = &acquired;
    present_info.pResults = &present_res;
    if (queue_present(fake_queue, &present_info) != VK_SUCCESS || present_res != VK_SUCCESS) {
        destroy_sc(fake_device, swapchain, 0);
        destroy_surface(fake_instance, surface, 0);
        return __LINE__;
    }

    destroy_sc(fake_device, swapchain, 0);
    destroy_surface(fake_instance, surface, 0);

    // Exercise VK_ANDROID_external_memory_android_hardware_buffer from guest code.
    VkAndroidHardwareBufferPropertiesANDROID ahb_props = {0};
    ahb_props.sType = VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID;
    if (get_ahb_props(fake_device, ahb, &ahb_props) != VK_SUCCESS ||
        ahb_props.allocationSize < 32ULL * 16ULL * 4ULL)
        return __LINE__;

    VkImportAndroidHardwareBufferInfoANDROID import_info = {0};
    import_info.sType = VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID;
    import_info.buffer = ahb;
    VkMemoryAllocateInfo alloc_info = {0};
    alloc_info.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
    alloc_info.pNext = &import_info;
    alloc_info.allocationSize = ahb_props.allocationSize;
    VkDeviceMemory mem = VK_NULL_HANDLE;
    if (alloc_mem(fake_device, &alloc_info, 0, &mem) != VK_SUCCESS || mem == VK_NULL_HANDLE)
        return __LINE__;

    VkMemoryGetAndroidHardwareBufferInfoANDROID get_info = {0};
    get_info.sType = VK_STRUCTURE_TYPE_MEMORY_GET_ANDROID_HARDWARE_BUFFER_INFO_ANDROID;
    get_info.memory = mem;
    struct AHardwareBuffer* fetched = 0;
    if (get_mem_ahb(fake_device, &get_info, &fetched) != VK_SUCCESS || fetched != ahb) {
        free_mem(fake_device, mem, 0);
        return __LINE__;
    }
    free_mem(fake_device, mem, 0);

    return 77;
}

static void zero_bytes(void* ptr, size_t bytes) {
    uint8_t* p = (uint8_t*)ptr;
    for (size_t i = 0; i < bytes; ++i)
        p[i] = 0;
}

static const uint32_t kGuestVertSpv[170] = {
    0x07230203u, 0x00010000u, 0x00080000u, 0x00000021u, 0x00000000u, 0x00020011u, 0x00000001u,
    0x0003000eu, 0x00000000u, 0x00000001u, 0x0007000fu, 0x00000000u, 0x00000003u, 0x6e69616du,
    0x00000000u, 0x00000008u, 0x0000000bu, 0x00040047u, 0x00000008u, 0x0000000bu, 0x0000002au,
    0x00050048u, 0x00000009u, 0x00000000u, 0x0000000bu, 0x00000000u, 0x00030047u, 0x00000009u,
    0x00000002u, 0x00020013u, 0x00000001u, 0x00030021u, 0x00000002u, 0x00000001u, 0x00030016u,
    0x00000004u, 0x00000020u, 0x00040017u, 0x00000005u, 0x00000004u, 0x00000004u, 0x00040015u,
    0x00000006u, 0x00000020u, 0x00000001u, 0x00040020u, 0x00000007u, 0x00000001u, 0x00000006u,
    0x0003001eu, 0x00000009u, 0x00000005u, 0x00040020u, 0x0000000au, 0x00000003u, 0x00000009u,
    0x00040020u, 0x0000000cu, 0x00000003u, 0x00000005u, 0x00040015u, 0x0000000du, 0x00000020u,
    0x00000000u, 0x0004002bu, 0x0000000du, 0x0000000eu, 0x00000003u, 0x0004001cu, 0x0000000fu,
    0x00000005u, 0x0000000eu, 0x0004002bu, 0x00000004u, 0x00000010u, 0x00000000u, 0x0004002bu,
    0x00000004u, 0x00000011u, 0x3f000000u, 0x0004002bu, 0x00000004u, 0x00000012u, 0xbf000000u,
    0x0004002bu, 0x00000004u, 0x00000013u, 0x3f800000u, 0x0007002cu, 0x00000005u, 0x00000014u,
    0x00000010u, 0x00000012u, 0x00000010u, 0x00000013u, 0x0007002cu, 0x00000005u, 0x00000015u,
    0x00000011u, 0x00000011u, 0x00000010u, 0x00000013u, 0x0007002cu, 0x00000005u, 0x00000016u,
    0x00000012u, 0x00000011u, 0x00000010u, 0x00000013u, 0x0006002cu, 0x0000000fu, 0x00000017u,
    0x00000014u, 0x00000015u, 0x00000016u, 0x00040020u, 0x00000018u, 0x00000007u, 0x0000000fu,
    0x00040020u, 0x00000019u, 0x00000007u, 0x00000005u, 0x0004002bu, 0x00000006u, 0x0000001au,
    0x00000000u, 0x0004003bu, 0x00000007u, 0x00000008u, 0x00000001u, 0x0004003bu, 0x0000000au,
    0x0000000bu, 0x00000003u, 0x00050036u, 0x00000001u, 0x00000003u, 0x00000000u, 0x00000002u,
    0x000200f8u, 0x0000001bu, 0x0005003bu, 0x00000018u, 0x0000001cu, 0x00000007u, 0x00000017u,
    0x0004003du, 0x00000006u, 0x0000001du, 0x00000008u, 0x00050041u, 0x00000019u, 0x0000001eu,
    0x0000001cu, 0x0000001du, 0x0004003du, 0x00000005u, 0x0000001fu, 0x0000001eu, 0x00050041u,
    0x0000000cu, 0x00000020u, 0x0000000bu, 0x0000001au, 0x0003003eu, 0x00000020u, 0x0000001fu,
    0x000100fdu, 0x00010038u,
};

static const uint32_t kGuestFragSpv[70] = {
    0x07230203u, 0x00010000u, 0x00080000u, 0x0000000du, 0x00000000u, 0x00020011u, 0x00000001u,
    0x0003000eu, 0x00000000u, 0x00000001u, 0x0006000fu, 0x00000004u, 0x00000003u, 0x6e69616du,
    0x00000000u, 0x00000008u, 0x00030010u, 0x00000003u, 0x00000007u, 0x00040047u, 0x00000008u,
    0x0000001eu, 0x00000000u, 0x00020013u, 0x00000001u, 0x00030021u, 0x00000002u, 0x00000001u,
    0x00030016u, 0x00000004u, 0x00000020u, 0x00040017u, 0x00000005u, 0x00000004u, 0x00000004u,
    0x00040020u, 0x00000006u, 0x00000003u, 0x00000005u, 0x0004002bu, 0x00000004u, 0x00000009u,
    0x00000000u, 0x0004002bu, 0x00000004u, 0x0000000au, 0x3f800000u, 0x0007002cu, 0x00000005u,
    0x0000000bu, 0x00000009u, 0x0000000au, 0x00000009u, 0x0000000au, 0x0004003bu, 0x00000006u,
    0x00000008u, 0x00000003u, 0x00050036u, 0x00000001u, 0x00000003u, 0x00000000u, 0x00000002u,
    0x000200f8u, 0x0000000cu, 0x0003003eu, 0x00000008u, 0x0000000bu, 0x000100fdu, 0x00010038u,
};

int run_guestvulkan_gpu_render(struct ANativeWindow* window) {
    typedef VkResult (*PFN_CreateInst)(const VkInstanceCreateInfo*, const VkAllocationCallbacks*,
                                       VkInstance*);
    typedef void (*PFN_DestroyInst)(VkInstance, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_EnumPhys)(VkInstance, uint32_t*, VkPhysicalDevice*);
    typedef void (*PFN_GetQueues)(VkPhysicalDevice, uint32_t*, VkQueueFamilyProperties*);
    typedef VkResult (*PFN_CreateDev)(VkPhysicalDevice, const VkDeviceCreateInfo*,
                                      const VkAllocationCallbacks*, VkDevice*);
    typedef void (*PFN_DestroyDev)(VkDevice, const VkAllocationCallbacks*);
    typedef void (*PFN_GetQueue)(VkDevice, uint32_t, uint32_t, VkQueue*);
    typedef VkResult (*PFN_DevWait)(VkDevice);
    typedef VkResult (*PFN_CreateImageView)(VkDevice, const VkImageViewCreateInfo*,
                                            const VkAllocationCallbacks*, VkImageView*);
    typedef void (*PFN_DestroyImageView)(VkDevice, VkImageView, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreateShader)(VkDevice, const VkShaderModuleCreateInfo*,
                                         const VkAllocationCallbacks*, VkShaderModule*);
    typedef void (*PFN_DestroyShader)(VkDevice, VkShaderModule, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreateRenderPass)(VkDevice, const VkRenderPassCreateInfo*,
                                             const VkAllocationCallbacks*, VkRenderPass*);
    typedef void (*PFN_DestroyRenderPass)(VkDevice, VkRenderPass, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreateFramebuffer)(VkDevice, const VkFramebufferCreateInfo*,
                                              const VkAllocationCallbacks*, VkFramebuffer*);
    typedef void (*PFN_DestroyFramebuffer)(VkDevice, VkFramebuffer, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreatePipeLayout)(VkDevice, const VkPipelineLayoutCreateInfo*,
                                             const VkAllocationCallbacks*, VkPipelineLayout*);
    typedef void (*PFN_DestroyPipeLayout)(VkDevice, VkPipelineLayout, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreateGraphicsPipes)(VkDevice, VkPipelineCache, uint32_t,
                                                const VkGraphicsPipelineCreateInfo*,
                                                const VkAllocationCallbacks*, VkPipeline*);
    typedef void (*PFN_DestroyPipeline)(VkDevice, VkPipeline, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreateCmdPool)(VkDevice, const VkCommandPoolCreateInfo*,
                                          const VkAllocationCallbacks*, VkCommandPool*);
    typedef void (*PFN_DestroyCmdPool)(VkDevice, VkCommandPool, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_AllocCmd)(VkDevice, const VkCommandBufferAllocateInfo*,
                                     VkCommandBuffer*);
    typedef VkResult (*PFN_BeginCmd)(VkCommandBuffer, const VkCommandBufferBeginInfo*);
    typedef VkResult (*PFN_EndCmd)(VkCommandBuffer);
    typedef void (*PFN_CmdBeginRP)(VkCommandBuffer, const VkRenderPassBeginInfo*,
                                   VkSubpassContents);
    typedef void (*PFN_CmdBindPipe)(VkCommandBuffer, VkPipelineBindPoint, VkPipeline);
    typedef void (*PFN_CmdDraw)(VkCommandBuffer, uint32_t, uint32_t, uint32_t, uint32_t);
    typedef void (*PFN_CmdEndRP)(VkCommandBuffer);
    typedef VkResult (*PFN_CreateSem)(VkDevice, const VkSemaphoreCreateInfo*,
                                      const VkAllocationCallbacks*, VkSemaphore*);
    typedef void (*PFN_DestroySem)(VkDevice, VkSemaphore, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_CreateFence)(VkDevice, const VkFenceCreateInfo*,
                                        const VkAllocationCallbacks*, VkFence*);
    typedef void (*PFN_DestroyFence)(VkDevice, VkFence, const VkAllocationCallbacks*);
    typedef VkResult (*PFN_WaitFences)(VkDevice, uint32_t, const VkFence*, VkBool32, uint64_t);
    typedef VkResult (*PFN_QueueSubmit)(VkQueue, uint32_t, const VkSubmitInfo*, VkFence);

    PFN_CreateInst pCreateInst = (PFN_CreateInst)vkGetInstanceProcAddr(0, "vkCreateInstance");
    if (!pCreateInst)
        return __LINE__;

    const char* exts[] = {VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_ANDROID_SURFACE_EXTENSION_NAME};
    VkApplicationInfo app;
    zero_bytes(&app, sizeof(app));
    app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    app.pApplicationName = "guest-gpu-render";
    app.apiVersion = VK_API_VERSION_1_1;
    VkInstanceCreateInfo ici;
    zero_bytes(&ici, sizeof(ici));
    ici.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    ici.pApplicationInfo = &app;
    ici.enabledExtensionCount = 2;
    ici.ppEnabledExtensionNames = exts;

    VkInstance instance = 0;
    if (pCreateInst(&ici, 0, &instance) != VK_SUCCESS || !instance)
        return __LINE__;

    PFN_DestroyInst pDestroyInst =
        (PFN_DestroyInst)vkGetInstanceProcAddr(instance, "vkDestroyInstance");
    PFN_EnumPhys pEnumPhys =
        (PFN_EnumPhys)vkGetInstanceProcAddr(instance, "vkEnumeratePhysicalDevices");
    PFN_GetQueues pGetQueues =
        (PFN_GetQueues)vkGetInstanceProcAddr(instance, "vkGetPhysicalDeviceQueueFamilyProperties");
    PFN_CreateDev pCreateDev = (PFN_CreateDev)vkGetInstanceProcAddr(instance, "vkCreateDevice");
    PFN_CreateAndroidSurface pCreateSurf =
        (PFN_CreateAndroidSurface)vkGetInstanceProcAddr(instance, "vkCreateAndroidSurfaceKHR");
    PFN_DestroySurface pDestroySurf =
        (PFN_DestroySurface)vkGetInstanceProcAddr(instance, "vkDestroySurfaceKHR");
    PFN_GetCaps pGetCaps =
        (PFN_GetCaps)vkGetInstanceProcAddr(instance, "vkGetPhysicalDeviceSurfaceCapabilitiesKHR");
    // Host debug callback APIs must remain unexposed to guest code.
    if (vkGetInstanceProcAddr(instance, "vkCreateDebugUtilsMessengerEXT") != 0 ||
        vkGetInstanceProcAddr(instance, "vkCmdDraw") == 0) {
        if (pDestroyInst)
            pDestroyInst(instance, 0);
        return __LINE__;
    }
    if (!pDestroyInst || !pEnumPhys || !pGetQueues || !pCreateDev || !pCreateSurf ||
        !pDestroySurf || !pGetCaps)
        return __LINE__;

    VkPhysicalDevice gpu = 0;
    uint32_t physCount = 1;
    VkResult physRes = pEnumPhys(instance, &physCount, &gpu);
    if ((physRes != VK_SUCCESS && physRes != VK_INCOMPLETE) || !gpu) {
        pDestroyInst(instance, 0);
        return __LINE__;
    }
    uint32_t qCount = 0;
    pGetQueues(gpu, &qCount, 0);
    if (qCount == 0 || qCount > 16) {
        pDestroyInst(instance, 0);
        return __LINE__;
    }
    VkQueueFamilyProperties qProps[16];
    zero_bytes(qProps, sizeof(qProps));
    pGetQueues(gpu, &qCount, qProps);
    uint32_t gfxFamily = 0;
    for (uint32_t i = 0; i < qCount; ++i) {
        if (qProps[i].queueFlags & 1U) {
            gfxFamily = i;
            break;
        }
    }

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci;
    zero_bytes(&qci, sizeof(qci));
    qci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    qci.queueFamilyIndex = gfxFamily;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;

    const char* devExts[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    VkDeviceCreateInfo dci;
    zero_bytes(&dci, sizeof(dci));
    dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = 1;
    dci.ppEnabledExtensionNames = devExts;

    VkDevice device = 0;
    if (pCreateDev(gpu, &dci, 0, &device) != VK_SUCCESS || !device) {
        pDestroyInst(instance, 0);
        return __LINE__;
    }

    // Instance-scoped queries must return NULL from vkGetDeviceProcAddr.
    if (vkGetDeviceProcAddr(device, "vkGetPhysicalDeviceProperties") != 0) {
        return __LINE__;
    }

    PFN_DestroyDev pDestroyDev = (PFN_DestroyDev)vkGetDeviceProcAddr(device, "vkDestroyDevice");
    PFN_GetQueue pGetQueue = (PFN_GetQueue)vkGetDeviceProcAddr(device, "vkGetDeviceQueue");
    PFN_DevWait pDevWait = (PFN_DevWait)vkGetDeviceProcAddr(device, "vkDeviceWaitIdle");
    PFN_CreateSwapchain pCreateSc =
        (PFN_CreateSwapchain)vkGetDeviceProcAddr(device, "vkCreateSwapchainKHR");
    PFN_DestroySwapchain pDestroySc =
        (PFN_DestroySwapchain)vkGetDeviceProcAddr(device, "vkDestroySwapchainKHR");
    PFN_GetImages pGetImgs = (PFN_GetImages)vkGetDeviceProcAddr(device, "vkGetSwapchainImagesKHR");
    PFN_AcquireNext pAcquire =
        (PFN_AcquireNext)vkGetDeviceProcAddr(device, "vkAcquireNextImageKHR");
    PFN_QueuePresent pPresent = (PFN_QueuePresent)vkGetDeviceProcAddr(device, "vkQueuePresentKHR");
    PFN_CreateImageView pCreateView =
        (PFN_CreateImageView)vkGetDeviceProcAddr(device, "vkCreateImageView");
    PFN_DestroyImageView pDestroyView =
        (PFN_DestroyImageView)vkGetDeviceProcAddr(device, "vkDestroyImageView");
    PFN_CreateShader pCreateShader =
        (PFN_CreateShader)vkGetDeviceProcAddr(device, "vkCreateShaderModule");
    PFN_DestroyShader pDestroyShader =
        (PFN_DestroyShader)vkGetDeviceProcAddr(device, "vkDestroyShaderModule");
    PFN_CreateRenderPass pCreateRP =
        (PFN_CreateRenderPass)vkGetDeviceProcAddr(device, "vkCreateRenderPass");
    PFN_DestroyRenderPass pDestroyRP =
        (PFN_DestroyRenderPass)vkGetDeviceProcAddr(device, "vkDestroyRenderPass");
    PFN_CreateFramebuffer pCreateFB =
        (PFN_CreateFramebuffer)vkGetDeviceProcAddr(device, "vkCreateFramebuffer");
    PFN_DestroyFramebuffer pDestroyFB =
        (PFN_DestroyFramebuffer)vkGetDeviceProcAddr(device, "vkDestroyFramebuffer");
    PFN_CreatePipeLayout pCreatePL =
        (PFN_CreatePipeLayout)vkGetDeviceProcAddr(device, "vkCreatePipelineLayout");
    PFN_DestroyPipeLayout pDestroyPL =
        (PFN_DestroyPipeLayout)vkGetDeviceProcAddr(device, "vkDestroyPipelineLayout");
    PFN_CreateGraphicsPipes pCreatePipe =
        (PFN_CreateGraphicsPipes)vkGetDeviceProcAddr(device, "vkCreateGraphicsPipelines");
    PFN_DestroyPipeline pDestroyPipe =
        (PFN_DestroyPipeline)vkGetDeviceProcAddr(device, "vkDestroyPipeline");
    PFN_CreateCmdPool pCreatePool =
        (PFN_CreateCmdPool)vkGetDeviceProcAddr(device, "vkCreateCommandPool");
    PFN_DestroyCmdPool pDestroyPool =
        (PFN_DestroyCmdPool)vkGetDeviceProcAddr(device, "vkDestroyCommandPool");
    PFN_AllocCmd pAllocCmd = (PFN_AllocCmd)vkGetDeviceProcAddr(device, "vkAllocateCommandBuffers");
    PFN_BeginCmd pBeginCmd = (PFN_BeginCmd)vkGetDeviceProcAddr(device, "vkBeginCommandBuffer");
    PFN_EndCmd pEndCmd = (PFN_EndCmd)vkGetDeviceProcAddr(device, "vkEndCommandBuffer");
    PFN_CmdBeginRP pCmdBeginRP =
        (PFN_CmdBeginRP)vkGetDeviceProcAddr(device, "vkCmdBeginRenderPass");
    PFN_CmdBindPipe pCmdBindPipe =
        (PFN_CmdBindPipe)vkGetDeviceProcAddr(device, "vkCmdBindPipeline");
    PFN_CmdDraw pCmdDraw = (PFN_CmdDraw)vkGetDeviceProcAddr(device, "vkCmdDraw");
    PFN_CmdEndRP pCmdEndRP = (PFN_CmdEndRP)vkGetDeviceProcAddr(device, "vkCmdEndRenderPass");
    PFN_CreateSem pCreateSem = (PFN_CreateSem)vkGetDeviceProcAddr(device, "vkCreateSemaphore");
    PFN_DestroySem pDestroySem = (PFN_DestroySem)vkGetDeviceProcAddr(device, "vkDestroySemaphore");
    PFN_CreateFence pCreateFence = (PFN_CreateFence)vkGetDeviceProcAddr(device, "vkCreateFence");
    PFN_DestroyFence pDestroyFence =
        (PFN_DestroyFence)vkGetDeviceProcAddr(device, "vkDestroyFence");
    PFN_WaitFences pWaitFences = (PFN_WaitFences)vkGetDeviceProcAddr(device, "vkWaitForFences");
    PFN_QueueSubmit pSubmit = (PFN_QueueSubmit)vkGetDeviceProcAddr(device, "vkQueueSubmit");

    if (!pDestroyDev || !pGetQueue || !pDevWait || !pCreateSc || !pDestroySc || !pGetImgs ||
        !pAcquire || !pPresent || !pCreateView || !pDestroyView || !pCreateShader ||
        !pDestroyShader || !pCreateRP || !pDestroyRP || !pCreateFB || !pDestroyFB || !pCreatePL ||
        !pDestroyPL || !pCreatePipe || !pDestroyPipe || !pCreatePool || !pDestroyPool ||
        !pAllocCmd || !pBeginCmd || !pEndCmd || !pCmdBeginRP || !pCmdBindPipe || !pCmdDraw ||
        !pCmdEndRP || !pCreateSem || !pDestroySem || !pCreateFence || !pDestroyFence ||
        !pWaitFences || !pSubmit)
        return __LINE__;

    VkQueue queue = 0;
    pGetQueue(device, gfxFamily, 0, &queue);
    if (!queue)
        return __LINE__;

    VkAndroidSurfaceCreateInfoKHR sci;
    zero_bytes(&sci, sizeof(sci));
    sci.sType = VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR;
    sci.window = window;
    VkSurfaceKHR surface = 0;
    if (pCreateSurf(instance, &sci, 0, &surface) != VK_SUCCESS || !surface)
        return __LINE__;

    VkSurfaceCapabilitiesKHR caps;
    zero_bytes(&caps, sizeof(caps));
    if (pGetCaps(gpu, surface, &caps) != VK_SUCCESS)
        return __LINE__;

    VkSwapchainCreateInfoKHR swci;
    zero_bytes(&swci, sizeof(swci));
    swci.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
    swci.surface = surface;
    swci.minImageCount = 2;
    swci.imageFormat = VK_FORMAT_R8G8B8A8_UNORM;
    swci.imageExtent = caps.currentExtent;
    swci.imageArrayLayers = 1;
    swci.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    swci.presentMode = VK_PRESENT_MODE_FIFO_KHR;
    VkSwapchainKHR swapchain = 0;
    if (pCreateSc(device, &swci, 0, &swapchain) != VK_SUCCESS || !swapchain)
        return __LINE__;

    uint32_t imgCount = 4;
    VkImage imgs[4] = {0, 0, 0, 0};
    if (pGetImgs(device, swapchain, &imgCount, imgs) != VK_SUCCESS || imgCount < 2)
        return __LINE__;

    VkShaderModuleCreateInfo vsCi;
    zero_bytes(&vsCi, sizeof(vsCi));
    vsCi.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    vsCi.codeSize = sizeof(kGuestVertSpv);
    vsCi.pCode = kGuestVertSpv;
    VkShaderModule vsMod = 0;
    if (pCreateShader(device, &vsCi, 0, &vsMod) != VK_SUCCESS)
        return __LINE__;

    VkShaderModuleCreateInfo fsCi;
    zero_bytes(&fsCi, sizeof(fsCi));
    fsCi.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    fsCi.codeSize = sizeof(kGuestFragSpv);
    fsCi.pCode = kGuestFragSpv;
    VkShaderModule fsMod = 0;
    if (pCreateShader(device, &fsCi, 0, &fsMod) != VK_SUCCESS)
        return __LINE__;

    VkAttachmentDescription colorAtt;
    zero_bytes(&colorAtt, sizeof(colorAtt));
    colorAtt.format = VK_FORMAT_R8G8B8A8_UNORM;
    colorAtt.samples = VK_SAMPLE_COUNT_1_BIT;
    colorAtt.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    colorAtt.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    colorAtt.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    colorAtt.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    colorAtt.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    colorAtt.finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;

    VkAttachmentReference colorRef = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription subpass;
    zero_bytes(&subpass, sizeof(subpass));
    subpass.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    subpass.colorAttachmentCount = 1;
    subpass.pColorAttachments = &colorRef;

    VkSubpassDependency dep;
    zero_bytes(&dep, sizeof(dep));
    dep.srcSubpass = VK_SUBPASS_EXTERNAL;
    dep.dstSubpass = 0;
    dep.srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;

    VkRenderPassCreateInfo rpCi;
    zero_bytes(&rpCi, sizeof(rpCi));
    rpCi.sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO;
    rpCi.attachmentCount = 1;
    rpCi.pAttachments = &colorAtt;
    rpCi.subpassCount = 1;
    rpCi.pSubpasses = &subpass;
    rpCi.dependencyCount = 1;
    rpCi.pDependencies = &dep;
    VkRenderPass renderPass = 0;
    if (pCreateRP(device, &rpCi, 0, &renderPass) != VK_SUCCESS)
        return __LINE__;

    VkImageView views[4] = {0, 0, 0, 0};
    VkFramebuffer fbs[4] = {0, 0, 0, 0};
    for (uint32_t i = 0; i < imgCount; ++i) {
        VkImageViewCreateInfo ivCi;
        zero_bytes(&ivCi, sizeof(ivCi));
        ivCi.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        ivCi.image = imgs[i];
        ivCi.viewType = VK_IMAGE_VIEW_TYPE_2D;
        ivCi.format = VK_FORMAT_R8G8B8A8_UNORM;
        ivCi.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        ivCi.subresourceRange.levelCount = 1;
        ivCi.subresourceRange.layerCount = 1;
        if (pCreateView(device, &ivCi, 0, &views[i]) != VK_SUCCESS)
            return __LINE__;

        VkFramebufferCreateInfo fbCi;
        zero_bytes(&fbCi, sizeof(fbCi));
        fbCi.sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO;
        fbCi.renderPass = renderPass;
        fbCi.attachmentCount = 1;
        fbCi.pAttachments = &views[i];
        fbCi.width = caps.currentExtent.width;
        fbCi.height = caps.currentExtent.height;
        fbCi.layers = 1;
        if (pCreateFB(device, &fbCi, 0, &fbs[i]) != VK_SUCCESS)
            return __LINE__;
    }

    VkPipelineLayoutCreateInfo plCi;
    zero_bytes(&plCi, sizeof(plCi));
    plCi.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    VkPipelineLayout pipeLayout = 0;
    if (pCreatePL(device, &plCi, 0, &pipeLayout) != VK_SUCCESS)
        return __LINE__;

    VkPipelineShaderStageCreateInfo stages[2];
    zero_bytes(stages, sizeof(stages));
    stages[0].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
    stages[0].module = vsMod;
    stages[0].pName = "main";
    stages[1].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
    stages[1].module = fsMod;
    stages[1].pName = "main";

    VkPipelineVertexInputStateCreateInfo viState;
    zero_bytes(&viState, sizeof(viState));
    viState.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;

    VkPipelineInputAssemblyStateCreateInfo iaState;
    zero_bytes(&iaState, sizeof(iaState));
    iaState.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
    iaState.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;

    VkViewport vp = {0.0f, 0.0f, (float)caps.currentExtent.width, (float)caps.currentExtent.height,
                     0.0f, 1.0f};
    VkRect2D sc = {{0, 0}, caps.currentExtent};
    VkPipelineViewportStateCreateInfo vpState;
    zero_bytes(&vpState, sizeof(vpState));
    vpState.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
    vpState.viewportCount = 1;
    vpState.pViewports = &vp;
    vpState.scissorCount = 1;
    vpState.pScissors = &sc;

    VkPipelineRasterizationStateCreateInfo rsState;
    zero_bytes(&rsState, sizeof(rsState));
    rsState.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
    rsState.polygonMode = VK_POLYGON_MODE_FILL;
    rsState.cullMode = VK_CULL_MODE_NONE;
    rsState.frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE;
    rsState.lineWidth = 1.0f;

    VkPipelineMultisampleStateCreateInfo msState;
    zero_bytes(&msState, sizeof(msState));
    msState.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
    msState.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;

    VkPipelineColorBlendAttachmentState cbAtt;
    zero_bytes(&cbAtt, sizeof(cbAtt));
    cbAtt.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
                           VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;

    VkPipelineColorBlendStateCreateInfo cbState;
    zero_bytes(&cbState, sizeof(cbState));
    cbState.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
    cbState.attachmentCount = 1;
    cbState.pAttachments = &cbAtt;

    VkGraphicsPipelineCreateInfo gpCi;
    zero_bytes(&gpCi, sizeof(gpCi));
    gpCi.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO;
    gpCi.stageCount = 2;
    gpCi.pStages = stages;
    gpCi.pVertexInputState = &viState;
    gpCi.pInputAssemblyState = &iaState;
    gpCi.pViewportState = &vpState;
    gpCi.pRasterizationState = &rsState;
    gpCi.pMultisampleState = &msState;
    gpCi.pColorBlendState = &cbState;
    gpCi.layout = pipeLayout;
    gpCi.renderPass = renderPass;
    VkPipeline pipeline = 0;
    if (pCreatePipe(device, 0, 1, &gpCi, 0, &pipeline) != VK_SUCCESS)
        return __LINE__;

    VkCommandPoolCreateInfo cpCi;
    zero_bytes(&cpCi, sizeof(cpCi));
    cpCi.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    cpCi.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    cpCi.queueFamilyIndex = gfxFamily;
    VkCommandPool cmdPool = 0;
    if (pCreatePool(device, &cpCi, 0, &cmdPool) != VK_SUCCESS)
        return __LINE__;

    VkCommandBufferAllocateInfo cbAi;
    zero_bytes(&cbAi, sizeof(cbAi));
    cbAi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    cbAi.commandPool = cmdPool;
    cbAi.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cbAi.commandBufferCount = 1;
    VkCommandBuffer cmd = 0;
    if (pAllocCmd(device, &cbAi, &cmd) != VK_SUCCESS)
        return __LINE__;

    VkSemaphoreCreateInfo semCi;
    zero_bytes(&semCi, sizeof(semCi));
    semCi.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
    VkSemaphore acquireSem = 0, renderSem = 0;
    if (pCreateSem(device, &semCi, 0, &acquireSem) != VK_SUCCESS ||
        pCreateSem(device, &semCi, 0, &renderSem) != VK_SUCCESS)
        return __LINE__;

    VkFenceCreateInfo fenceCi;
    zero_bytes(&fenceCi, sizeof(fenceCi));
    fenceCi.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
    VkFence acquireFence = 0, renderFence = 0;
    if (pCreateFence(device, &fenceCi, 0, &acquireFence) != VK_SUCCESS ||
        pCreateFence(device, &fenceCi, 0, &renderFence) != VK_SUCCESS)
        return __LINE__;

    uint32_t idx = 0;
    if (pAcquire(device, swapchain, ~0ULL, acquireSem, acquireFence, &idx) != VK_SUCCESS ||
        idx >= imgCount)
        return __LINE__;
    if (pWaitFences(device, 1, &acquireFence, VK_TRUE, 5000000000ULL) != VK_SUCCESS)
        return __LINE__;

    VkCommandBufferBeginInfo cbi;
    zero_bytes(&cbi, sizeof(cbi));
    cbi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    cbi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (pBeginCmd(cmd, &cbi) != VK_SUCCESS)
        return __LINE__;

    VkClearValue clearVal;
    zero_bytes(&clearVal, sizeof(clearVal));
    clearVal.color.float32[0] = 1.0f;
    clearVal.color.float32[3] = 1.0f;

    VkRenderPassBeginInfo rbi;
    zero_bytes(&rbi, sizeof(rbi));
    rbi.sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO;
    rbi.renderPass = renderPass;
    rbi.framebuffer = fbs[idx];
    rbi.renderArea = sc;
    rbi.clearValueCount = 1;
    rbi.pClearValues = &clearVal;
    pCmdBeginRP(cmd, &rbi, VK_SUBPASS_CONTENTS_INLINE);
    pCmdBindPipe(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
    pCmdDraw(cmd, 3, 1, 0, 0);
    pCmdEndRP(cmd);
    if (pEndCmd(cmd) != VK_SUCCESS)
        return __LINE__;

    VkPipelineStageFlags waitStage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSubmitInfo sub;
    zero_bytes(&sub, sizeof(sub));
    sub.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    sub.waitSemaphoreCount = 1;
    sub.pWaitSemaphores = &acquireSem;
    sub.pWaitDstStageMask = &waitStage;
    sub.commandBufferCount = 1;
    sub.pCommandBuffers = &cmd;
    sub.signalSemaphoreCount = 1;
    sub.pSignalSemaphores = &renderSem;
    if (pSubmit(queue, 1, &sub, renderFence) != VK_SUCCESS)
        return __LINE__;
    if (pWaitFences(device, 1, &renderFence, VK_TRUE, 5000000000ULL) != VK_SUCCESS)
        return __LINE__;

    VkPresentInfoKHR pi;
    zero_bytes(&pi, sizeof(pi));
    pi.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
    pi.waitSemaphoreCount = 1;
    pi.pWaitSemaphores = &renderSem;
    pi.swapchainCount = 1;
    pi.pSwapchains = &swapchain;
    pi.pImageIndices = &idx;
    if (pPresent(queue, &pi) != VK_SUCCESS)
        return __LINE__;

    pDevWait(device);
    pDestroyFence(device, renderFence, 0);
    pDestroyFence(device, acquireFence, 0);
    pDestroySem(device, renderSem, 0);
    pDestroySem(device, acquireSem, 0);
    pDestroyPool(device, cmdPool, 0);
    pDestroyPipe(device, pipeline, 0);
    pDestroyPL(device, pipeLayout, 0);
    for (uint32_t i = 0; i < imgCount; ++i) {
        pDestroyFB(device, fbs[i], 0);
        pDestroyView(device, views[i], 0);
    }
    pDestroyRP(device, renderPass, 0);
    pDestroyShader(device, fsMod, 0);
    pDestroyShader(device, vsMod, 0);
    pDestroySc(device, swapchain, 0);
    pDestroySurf(instance, surface, 0);
    pDestroyDev(device, 0);
    pDestroyInst(instance, 0);
    return 78;
}
