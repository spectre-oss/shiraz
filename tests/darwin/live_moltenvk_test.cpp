// SPDX-License-Identifier: GPL-3.0-only
// Live Apple Silicon MoltenVK (Vulkan-over-Metal) end-to-end verification:
// exercises real VkInstance, VkPhysicalDevice (Apple GPU via Metal), VkDevice,
// queue synchronization, VK_KHR_android_surface + ANativeWindow swapchain
// present, and Darwin guest ELF64 AAPCS64 libvulkan.so thunks against MoltenVK.
#include "shiraz/darwin/guest/call.hpp"
#include "shiraz/darwin/guest/vulkan.hpp"
#include "shiraz/hardware_buffer.h"
#include "shiraz/native_window.h"
#include "shiraz/ndk/vulkan.h"

#include <cassert>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>

namespace {

void require(bool cond, const char* msg) {
    if (!cond) {
        throw std::runtime_error(msg);
    }
}

template <typename Fn> Fn load_sym(void* lib, const char* name) {
    void* raw = ::dlsym(lib, name);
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

constexpr uint32_t kVertSpv[170] = {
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

constexpr uint32_t kFragSpv[70] = {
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

bool argb_near(uint32_t actual, uint32_t expected) {
    for (int shift = 0; shift < 32; shift += 8) {
        int a = static_cast<int>((actual >> shift) & 0xFFu);
        int e = static_cast<int>((expected >> shift) & 0xFFu);
        if (std::abs(a - e) > 2) {
            return false;
        }
    }
    return true;
}

void verify_corner_and_center(ANativeWindow* win, int32_t width, int32_t height,
                              uint32_t expectedCornerArgb, uint32_t expectedCenterArgb,
                              const char* label) {
    std::vector<uint32_t> argb(static_cast<size_t>(width) * static_cast<size_t>(height), 0);
    require(shiraz_window_copy_argb(win, argb.data(), argb.size()) == 0,
            "shiraz_window_copy_argb failed");
    const uint32_t corner = argb[static_cast<size_t>(2) * static_cast<size_t>(width) + 2U];
    const uint32_t center = argb[static_cast<size_t>(height / 2) * static_cast<size_t>(width) +
                                 static_cast<size_t>(width / 2)];
    if (!argb_near(corner, expectedCornerArgb) || !argb_near(center, expectedCenterArgb)) {
        std::fprintf(stderr,
                     "pixel mismatch (%s): corner=0x%08x expected=0x%08x "
                     "center=0x%08x expected=0x%08x\n",
                     label, corner, expectedCornerArgb, center, expectedCenterArgb);
        throw std::runtime_error(std::string("GPU rendered pixel mismatch in ") + label);
    }
}

void render_triangle_frame(decltype(&::vkGetDeviceProcAddr) getDevProc,
                           decltype(&::vkGetSwapchainImagesKHR) getSwapImgs,
                           decltype(&::vkAcquireNextImageKHR) acquireImg,
                           decltype(&::vkQueueSubmit) queueSubmit,
                           decltype(&::vkQueuePresentKHR) queuePresent, VkDevice device,
                           VkQueue queue, uint32_t graphicsFamily, VkSwapchainKHR swapchain,
                           VkFormat format, uint32_t width, uint32_t height, float clearR,
                           float clearG, float clearB) {
    auto pCreateView =
        cast_pfn<VkResult (*)(VkDevice, const VkImageViewCreateInfo*, const VkAllocationCallbacks*,
                              VkImageView*)>(getDevProc(device, "vkCreateImageView"));
    auto pDestroyView = cast_pfn<void (*)(VkDevice, VkImageView, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyImageView"));
    auto pCreateShader = cast_pfn<VkResult (*)(VkDevice, const VkShaderModuleCreateInfo*,
                                               const VkAllocationCallbacks*, VkShaderModule*)>(
        getDevProc(device, "vkCreateShaderModule"));
    auto pDestroyShader =
        cast_pfn<void (*)(VkDevice, VkShaderModule, const VkAllocationCallbacks*)>(
            getDevProc(device, "vkDestroyShaderModule"));
    auto pCreateRP =
        cast_pfn<VkResult (*)(VkDevice, const VkRenderPassCreateInfo*, const VkAllocationCallbacks*,
                              VkRenderPass*)>(getDevProc(device, "vkCreateRenderPass"));
    auto pDestroyRP = cast_pfn<void (*)(VkDevice, VkRenderPass, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyRenderPass"));
    auto pCreateFB = cast_pfn<VkResult (*)(VkDevice, const VkFramebufferCreateInfo*,
                                           const VkAllocationCallbacks*, VkFramebuffer*)>(
        getDevProc(device, "vkCreateFramebuffer"));
    auto pDestroyFB = cast_pfn<void (*)(VkDevice, VkFramebuffer, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyFramebuffer"));
    auto pCreatePL = cast_pfn<VkResult (*)(VkDevice, const VkPipelineLayoutCreateInfo*,
                                           const VkAllocationCallbacks*, VkPipelineLayout*)>(
        getDevProc(device, "vkCreatePipelineLayout"));
    auto pDestroyPL = cast_pfn<void (*)(VkDevice, VkPipelineLayout, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyPipelineLayout"));
    auto pCreatePipe =
        cast_pfn<VkResult (*)(VkDevice, VkPipelineCache, uint32_t,
                              const VkGraphicsPipelineCreateInfo*, const VkAllocationCallbacks*,
                              VkPipeline*)>(getDevProc(device, "vkCreateGraphicsPipelines"));
    auto pDestroyPipe = cast_pfn<void (*)(VkDevice, VkPipeline, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyPipeline"));
    auto pCreatePool = cast_pfn<VkResult (*)(VkDevice, const VkCommandPoolCreateInfo*,
                                             const VkAllocationCallbacks*, VkCommandPool*)>(
        getDevProc(device, "vkCreateCommandPool"));
    auto pDestroyPool = cast_pfn<void (*)(VkDevice, VkCommandPool, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyCommandPool"));
    auto pAllocCmd =
        cast_pfn<VkResult (*)(VkDevice, const VkCommandBufferAllocateInfo*, VkCommandBuffer*)>(
            getDevProc(device, "vkAllocateCommandBuffers"));
    auto pBeginCmd = cast_pfn<VkResult (*)(VkCommandBuffer, const VkCommandBufferBeginInfo*)>(
        getDevProc(device, "vkBeginCommandBuffer"));
    auto pEndCmd =
        cast_pfn<VkResult (*)(VkCommandBuffer)>(getDevProc(device, "vkEndCommandBuffer"));
    auto pCmdBeginRP =
        cast_pfn<void (*)(VkCommandBuffer, const VkRenderPassBeginInfo*, VkSubpassContents)>(
            getDevProc(device, "vkCmdBeginRenderPass"));
    auto pCmdBindPipe = cast_pfn<void (*)(VkCommandBuffer, VkPipelineBindPoint, VkPipeline)>(
        getDevProc(device, "vkCmdBindPipeline"));
    auto pCmdDraw = cast_pfn<void (*)(VkCommandBuffer, uint32_t, uint32_t, uint32_t, uint32_t)>(
        getDevProc(device, "vkCmdDraw"));
    auto pCmdEndRP = cast_pfn<void (*)(VkCommandBuffer)>(getDevProc(device, "vkCmdEndRenderPass"));
    auto pCreateSem =
        cast_pfn<VkResult (*)(VkDevice, const VkSemaphoreCreateInfo*, const VkAllocationCallbacks*,
                              VkSemaphore*)>(getDevProc(device, "vkCreateSemaphore"));
    auto pDestroySem = cast_pfn<void (*)(VkDevice, VkSemaphore, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroySemaphore"));
    auto pCreateFence =
        cast_pfn<VkResult (*)(VkDevice, const VkFenceCreateInfo*, const VkAllocationCallbacks*,
                              VkFence*)>(getDevProc(device, "vkCreateFence"));
    auto pDestroyFence = cast_pfn<void (*)(VkDevice, VkFence, const VkAllocationCallbacks*)>(
        getDevProc(device, "vkDestroyFence"));
    auto pWaitFences =
        cast_pfn<VkResult (*)(VkDevice, uint32_t, const VkFence*, VkBool32, uint64_t)>(
            getDevProc(device, "vkWaitForFences"));
    auto pDevWait = cast_pfn<VkResult (*)(VkDevice)>(getDevProc(device, "vkDeviceWaitIdle"));

    require(pCreateView && pDestroyView && pCreateShader && pDestroyShader && pCreateRP &&
                pDestroyRP && pCreateFB && pDestroyFB && pCreatePL && pDestroyPL && pCreatePipe &&
                pDestroyPipe && pCreatePool && pDestroyPool && pAllocCmd && pBeginCmd && pEndCmd &&
                pCmdBeginRP && pCmdBindPipe && pCmdDraw && pCmdEndRP && pCreateSem && pDestroySem &&
                pCreateFence && pDestroyFence && pWaitFences && pDevWait,
            "missing Vulkan pipeline commands from vkGetDeviceProcAddr");

    uint32_t imgCount = 0;
    require(getSwapImgs(device, swapchain, &imgCount, nullptr) == VK_SUCCESS && imgCount >= 2,
            "swapchain image count unavailable");
    std::vector<VkImage> imgs(imgCount);
    require(getSwapImgs(device, swapchain, &imgCount, imgs.data()) == VK_SUCCESS,
            "vkGetSwapchainImagesKHR failed");

    VkShaderModuleCreateInfo vsCi{};
    vsCi.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    vsCi.codeSize = sizeof(kVertSpv);
    vsCi.pCode = kVertSpv;
    VkShaderModule vsMod = VK_NULL_HANDLE;
    require(pCreateShader(device, &vsCi, nullptr, &vsMod) == VK_SUCCESS,
            "create vertex shader module");

    VkShaderModuleCreateInfo fsCi{};
    fsCi.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    fsCi.codeSize = sizeof(kFragSpv);
    fsCi.pCode = kFragSpv;
    VkShaderModule fsMod = VK_NULL_HANDLE;
    require(pCreateShader(device, &fsCi, nullptr, &fsMod) == VK_SUCCESS,
            "create fragment shader module");

    VkAttachmentDescription colorAtt{};
    colorAtt.format = format;
    colorAtt.samples = VK_SAMPLE_COUNT_1_BIT;
    colorAtt.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    colorAtt.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    colorAtt.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    colorAtt.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    colorAtt.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    colorAtt.finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    VkAttachmentReference colorRef{0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription subpass{};
    subpass.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    subpass.colorAttachmentCount = 1;
    subpass.pColorAttachments = &colorRef;
    VkSubpassDependency dep{};
    dep.srcSubpass = VK_SUBPASS_EXTERNAL;
    dep.dstSubpass = 0;
    dep.srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    VkRenderPassCreateInfo rpCi{};
    rpCi.sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO;
    rpCi.attachmentCount = 1;
    rpCi.pAttachments = &colorAtt;
    rpCi.subpassCount = 1;
    rpCi.pSubpasses = &subpass;
    rpCi.dependencyCount = 1;
    rpCi.pDependencies = &dep;
    VkRenderPass renderPass = VK_NULL_HANDLE;
    require(pCreateRP(device, &rpCi, nullptr, &renderPass) == VK_SUCCESS, "create render pass");

    std::vector<VkImageView> views(imgCount, VK_NULL_HANDLE);
    std::vector<VkFramebuffer> fbs(imgCount, VK_NULL_HANDLE);
    for (uint32_t i = 0; i < imgCount; ++i) {
        VkImageViewCreateInfo ivCi{};
        ivCi.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        ivCi.image = imgs[i];
        ivCi.viewType = VK_IMAGE_VIEW_TYPE_2D;
        ivCi.format = format;
        ivCi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        require(pCreateView(device, &ivCi, nullptr, &views[i]) == VK_SUCCESS, "create image view");
        VkFramebufferCreateInfo fbCi{};
        fbCi.sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO;
        fbCi.renderPass = renderPass;
        fbCi.attachmentCount = 1;
        fbCi.pAttachments = &views[i];
        fbCi.width = width;
        fbCi.height = height;
        fbCi.layers = 1;
        require(pCreateFB(device, &fbCi, nullptr, &fbs[i]) == VK_SUCCESS, "create framebuffer");
    }

    VkPipelineLayoutCreateInfo plCi{};
    plCi.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    VkPipelineLayout pipeLayout = VK_NULL_HANDLE;
    require(pCreatePL(device, &plCi, nullptr, &pipeLayout) == VK_SUCCESS, "create pipeline layout");

    VkPipelineShaderStageCreateInfo stages[2]{};
    stages[0].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
    stages[0].module = vsMod;
    stages[0].pName = "main";
    stages[1].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
    stages[1].module = fsMod;
    stages[1].pName = "main";

    VkPipelineVertexInputStateCreateInfo viState{};
    viState.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;
    VkPipelineInputAssemblyStateCreateInfo iaState{};
    iaState.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
    iaState.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    VkViewport vp{0.0f, 0.0f, static_cast<float>(width), static_cast<float>(height), 0.0f, 1.0f};
    VkRect2D sc{{0, 0}, {width, height}};
    VkPipelineViewportStateCreateInfo vpState{};
    vpState.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
    vpState.viewportCount = 1;
    vpState.pViewports = &vp;
    vpState.scissorCount = 1;
    vpState.pScissors = &sc;
    VkPipelineRasterizationStateCreateInfo rsState{};
    rsState.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
    rsState.polygonMode = VK_POLYGON_MODE_FILL;
    rsState.cullMode = VK_CULL_MODE_NONE;
    rsState.frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE;
    rsState.lineWidth = 1.0f;
    VkPipelineMultisampleStateCreateInfo msState{};
    msState.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
    msState.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
    VkPipelineColorBlendAttachmentState cbAtt{};
    cbAtt.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
                           VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;
    VkPipelineColorBlendStateCreateInfo cbState{};
    cbState.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
    cbState.attachmentCount = 1;
    cbState.pAttachments = &cbAtt;

    VkGraphicsPipelineCreateInfo gpCi{};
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
    VkPipeline pipeline = VK_NULL_HANDLE;
    require(pCreatePipe(device, VK_NULL_HANDLE, 1, &gpCi, nullptr, &pipeline) == VK_SUCCESS,
            "create graphics pipeline");

    VkCommandPoolCreateInfo cpCi{};
    cpCi.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    cpCi.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    cpCi.queueFamilyIndex = graphicsFamily;
    VkCommandPool cmdPool = VK_NULL_HANDLE;
    require(pCreatePool(device, &cpCi, nullptr, &cmdPool) == VK_SUCCESS, "create command pool");

    VkCommandBufferAllocateInfo cbAi{};
    cbAi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    cbAi.commandPool = cmdPool;
    cbAi.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cbAi.commandBufferCount = 1;
    VkCommandBuffer cmd = nullptr;
    require(pAllocCmd(device, &cbAi, &cmd) == VK_SUCCESS, "allocate command buffer");

    VkSemaphoreCreateInfo semCi{};
    semCi.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
    VkSemaphore acquireSem = VK_NULL_HANDLE, renderSem = VK_NULL_HANDLE;
    require(pCreateSem(device, &semCi, nullptr, &acquireSem) == VK_SUCCESS &&
                pCreateSem(device, &semCi, nullptr, &renderSem) == VK_SUCCESS,
            "create semaphores");

    VkFenceCreateInfo fenceCi{};
    fenceCi.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
    VkFence acquireFence = VK_NULL_HANDLE, renderFence = VK_NULL_HANDLE;
    require(pCreateFence(device, &fenceCi, nullptr, &acquireFence) == VK_SUCCESS &&
                pCreateFence(device, &fenceCi, nullptr, &renderFence) == VK_SUCCESS,
            "create fences");

    uint32_t imgIndex = UINT32_MAX;
    require(acquireImg(device, swapchain, UINT64_MAX, acquireSem, acquireFence, &imgIndex) ==
                    VK_SUCCESS &&
                imgIndex < imgCount,
            "vkAcquireNextImageKHR failed");
    require(pWaitFences(device, 1, &acquireFence, VK_TRUE, 5000000000ULL) == VK_SUCCESS,
            "acquire fence wait failed");

    VkCommandBufferBeginInfo cbi{};
    cbi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    cbi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    require(pBeginCmd(cmd, &cbi) == VK_SUCCESS, "begin command buffer");

    VkClearValue clearVal{};
    clearVal.color.float32[0] = clearR;
    clearVal.color.float32[1] = clearG;
    clearVal.color.float32[2] = clearB;
    clearVal.color.float32[3] = 1.0f;
    VkRenderPassBeginInfo rbi{};
    rbi.sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO;
    rbi.renderPass = renderPass;
    rbi.framebuffer = fbs[imgIndex];
    rbi.renderArea = sc;
    rbi.clearValueCount = 1;
    rbi.pClearValues = &clearVal;
    pCmdBeginRP(cmd, &rbi, VK_SUBPASS_CONTENTS_INLINE);
    pCmdBindPipe(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
    pCmdDraw(cmd, 3, 1, 0, 0);
    pCmdEndRP(cmd);
    require(pEndCmd(cmd) == VK_SUCCESS, "end command buffer");

    VkPipelineStageFlags waitStage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSubmitInfo sub{};
    sub.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    sub.waitSemaphoreCount = 1;
    sub.pWaitSemaphores = &acquireSem;
    sub.pWaitDstStageMask = &waitStage;
    sub.commandBufferCount = 1;
    sub.pCommandBuffers = &cmd;
    sub.signalSemaphoreCount = 1;
    sub.pSignalSemaphores = &renderSem;
    require(queueSubmit(queue, 1, &sub, renderFence) == VK_SUCCESS, "vkQueueSubmit failed");
    require(pWaitFences(device, 1, &renderFence, VK_TRUE, 5000000000ULL) == VK_SUCCESS,
            "render fence wait failed");

    VkPresentInfoKHR presentInfo{};
    presentInfo.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
    presentInfo.waitSemaphoreCount = 1;
    presentInfo.pWaitSemaphores = &renderSem;
    presentInfo.swapchainCount = 1;
    presentInfo.pSwapchains = &swapchain;
    presentInfo.pImageIndices = &imgIndex;
    require(queuePresent(queue, &presentInfo) == VK_SUCCESS, "vkQueuePresentKHR failed");

    pDevWait(device);
    pDestroyFence(device, renderFence, nullptr);
    pDestroyFence(device, acquireFence, nullptr);
    pDestroySem(device, renderSem, nullptr);
    pDestroySem(device, acquireSem, nullptr);
    pDestroyPool(device, cmdPool, nullptr);
    pDestroyPipe(device, pipeline, nullptr);
    pDestroyPL(device, pipeLayout, nullptr);
    for (uint32_t i = 0; i < imgCount; ++i) {
        pDestroyFB(device, fbs[i], nullptr);
        pDestroyView(device, views[i], nullptr);
    }
    pDestroyRP(device, renderPass, nullptr);
    pDestroyShader(device, fsMod, nullptr);
    pDestroyShader(device, vsMod, nullptr);
}

} // namespace

int main(int argc, char** argv) {
    try {
        require(argc == 3, "usage: live-moltenvk-test <abs-libvulkan.so> <guest-fixture-dir>");
        const std::filesystem::path vk_path = std::filesystem::canonical(argv[1]);
        const std::filesystem::path guest_dir = std::filesystem::canonical(argv[2]);

        void* vk = ::dlopen(vk_path.c_str(), RTLD_NOW | RTLD_LOCAL);
        require(vk != nullptr, "dlopen(libvulkan.so) failed");

        auto pGetInstProc =
            load_sym<decltype(&::vkGetInstanceProcAddr)>(vk, "vkGetInstanceProcAddr");
        auto pGetDevProc = load_sym<decltype(&::vkGetDeviceProcAddr)>(vk, "vkGetDeviceProcAddr");
        auto pEnumVersion =
            load_sym<decltype(&::vkEnumerateInstanceVersion)>(vk, "vkEnumerateInstanceVersion");
        auto pEnumInstExt = load_sym<decltype(&::vkEnumerateInstanceExtensionProperties)>(
            vk, "vkEnumerateInstanceExtensionProperties");
        auto pCreateInst = load_sym<decltype(&::vkCreateInstance)>(vk, "vkCreateInstance");
        auto pDestroyInst = load_sym<decltype(&::vkDestroyInstance)>(vk, "vkDestroyInstance");
        auto pEnumPhys =
            load_sym<decltype(&::vkEnumeratePhysicalDevices)>(vk, "vkEnumeratePhysicalDevices");
        auto pGetProps = load_sym<decltype(&::vkGetPhysicalDeviceProperties)>(
            vk, "vkGetPhysicalDeviceProperties");
        auto pGetFeats =
            load_sym<decltype(&::vkGetPhysicalDeviceFeatures)>(vk, "vkGetPhysicalDeviceFeatures");
        auto pGetQueues = load_sym<decltype(&::vkGetPhysicalDeviceQueueFamilyProperties)>(
            vk, "vkGetPhysicalDeviceQueueFamilyProperties");
        auto pCreateDev = load_sym<decltype(&::vkCreateDevice)>(vk, "vkCreateDevice");
        auto pDestroyDev = load_sym<decltype(&::vkDestroyDevice)>(vk, "vkDestroyDevice");
        auto pGetQueue = load_sym<decltype(&::vkGetDeviceQueue)>(vk, "vkGetDeviceQueue");
        auto pQueueSubmit = load_sym<decltype(&::vkQueueSubmit)>(vk, "vkQueueSubmit");
        auto pQueueWait = load_sym<decltype(&::vkQueueWaitIdle)>(vk, "vkQueueWaitIdle");
        auto pDevWait = load_sym<decltype(&::vkDeviceWaitIdle)>(vk, "vkDeviceWaitIdle");
        auto pCreateSurf =
            load_sym<decltype(&::vkCreateAndroidSurfaceKHR)>(vk, "vkCreateAndroidSurfaceKHR");
        auto pDestroySurf = load_sym<decltype(&::vkDestroySurfaceKHR)>(vk, "vkDestroySurfaceKHR");
        auto pGetSurfCaps = load_sym<decltype(&::vkGetPhysicalDeviceSurfaceCapabilitiesKHR)>(
            vk, "vkGetPhysicalDeviceSurfaceCapabilitiesKHR");
        auto pCreateSwap = load_sym<decltype(&::vkCreateSwapchainKHR)>(vk, "vkCreateSwapchainKHR");
        auto pDestroySwap =
            load_sym<decltype(&::vkDestroySwapchainKHR)>(vk, "vkDestroySwapchainKHR");
        auto pGetSwapImgs =
            load_sym<decltype(&::vkGetSwapchainImagesKHR)>(vk, "vkGetSwapchainImagesKHR");
        auto pAcquire = load_sym<decltype(&::vkAcquireNextImageKHR)>(vk, "vkAcquireNextImageKHR");
        auto pPresent = load_sym<decltype(&::vkQueuePresentKHR)>(vk, "vkQueuePresentKHR");
        require(pGetInstProc && pGetDevProc && pEnumVersion && pEnumInstExt && pCreateInst &&
                    pDestroyInst && pEnumPhys && pGetProps && pGetFeats && pGetQueues &&
                    pCreateDev && pDestroyDev && pGetQueue && pQueueSubmit && pQueueWait &&
                    pDevWait && pCreateSurf && pDestroySurf && pGetSurfCaps && pCreateSwap &&
                    pDestroySwap && pGetSwapImgs && pAcquire && pPresent,
                "missing required libvulkan.so exports");

        uint32_t apiVersion = 0;
        require(pEnumVersion(&apiVersion) == VK_SUCCESS && apiVersion >= VK_API_VERSION_1_1,
                "MoltenVK instance version must be >= 1.1");

        uint32_t extCount = 0;
        require(pEnumInstExt(nullptr, &extCount, nullptr) == VK_SUCCESS && extCount > 0,
                "instance extensions unavailable");
        std::vector<VkExtensionProperties> exts(extCount);
        require(pEnumInstExt(nullptr, &extCount, exts.data()) == VK_SUCCESS,
                "enumerate instance extensions failed");
        bool hasAndroidSurface = false;
        bool hasSurfCaps2 = false;
        for (const auto& e : exts) {
            if (std::strcmp(e.extensionName, VK_KHR_ANDROID_SURFACE_EXTENSION_NAME) == 0) {
                hasAndroidSurface = true;
            } else if (std::strcmp(e.extensionName,
                                   VK_KHR_GET_SURFACE_CAPABILITIES_2_EXTENSION_NAME) == 0) {
                hasSurfCaps2 = true;
            }
        }
        require(hasAndroidSurface && hasSurfCaps2,
                "VK_KHR_android_surface and VK_KHR_get_surface_capabilities2 must be advertised");

        const char* enabledExts[] = {
            VK_KHR_SURFACE_EXTENSION_NAME,
            VK_KHR_ANDROID_SURFACE_EXTENSION_NAME,
            VK_KHR_GET_SURFACE_CAPABILITIES_2_EXTENSION_NAME,
        };
        VkApplicationInfo appInfo{};
        appInfo.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
        appInfo.pApplicationName = "shiraz-live-moltenvk-test";
        appInfo.apiVersion = VK_API_VERSION_1_1;
        VkInstanceCreateInfo instInfo{};
        instInfo.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
        instInfo.pApplicationInfo = &appInfo;
        instInfo.enabledExtensionCount = 3;
        instInfo.ppEnabledExtensionNames = enabledExts;

        VkInstance instance = nullptr;
        require(pCreateInst(&instInfo, nullptr, &instance) == VK_SUCCESS && instance != nullptr,
                "vkCreateInstance against live MoltenVK failed");

        uint32_t physCount = 0;
        require(pEnumPhys(instance, &physCount, nullptr) == VK_SUCCESS && physCount > 0,
                "MoltenVK reported zero physical devices");
        std::vector<VkPhysicalDevice> devices(physCount);
        require(pEnumPhys(instance, &physCount, devices.data()) == VK_SUCCESS,
                "vkEnumeratePhysicalDevices failed");

        VkPhysicalDevice gpu = devices[0];
        VkPhysicalDeviceProperties props{};
        pGetProps(gpu, &props);
        VkPhysicalDeviceFeatures feats{};
        pGetFeats(gpu, &feats);
        require(props.deviceName[0] != '\0', "physical device name empty");
        require(props.apiVersion >= VK_API_VERSION_1_1, "physical device apiVersion < 1.1");

        uint32_t qCount = 0;
        pGetQueues(gpu, &qCount, nullptr);
        require(qCount > 0, "physical device reported zero queue families");
        std::vector<VkQueueFamilyProperties> qProps(qCount);
        pGetQueues(gpu, &qCount, qProps.data());
        constexpr uint32_t kVkQueueGraphicsBit = 0x00000001u;
        uint32_t graphicsFamily = UINT32_MAX;
        for (uint32_t i = 0; i < qCount; ++i) {
            if ((qProps[i].queueFlags & kVkQueueGraphicsBit) != 0) {
                graphicsFamily = i;
                break;
            }
        }
        require(graphicsFamily != UINT32_MAX, "no graphics queue family");

        float prio = 1.0f;
        VkDeviceQueueCreateInfo qInfo{};
        qInfo.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
        qInfo.queueFamilyIndex = graphicsFamily;
        qInfo.queueCount = 1;
        qInfo.pQueuePriorities = &prio;

        const char* devExts[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
        VkDeviceCreateInfo devInfo{};
        devInfo.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
        devInfo.queueCreateInfoCount = 1;
        devInfo.pQueueCreateInfos = &qInfo;
        devInfo.enabledExtensionCount = 1;
        devInfo.ppEnabledExtensionNames = devExts;

        VkDevice device = nullptr;
        require(pCreateDev(gpu, &devInfo, nullptr, &device) == VK_SUCCESS && device != nullptr,
                "vkCreateDevice on Apple Silicon Metal failed");

        VkQueue queue = nullptr;
        pGetQueue(device, graphicsFamily, 0, &queue);
        require(queue != nullptr, "vkGetDeviceQueue returned null");
        require(pQueueWait(queue) == VK_SUCCESS, "vkQueueWaitIdle failed");
        require(pDevWait(device) == VK_SUCCESS, "vkDeviceWaitIdle failed");

        // Exercise real Apple Silicon GPU rendering onto ANativeWindow + resize swapchain.
        ANativeWindow* win = shiraz_window_create(160, 120);
        require(win != nullptr, "create ANativeWindow failed");
        VkAndroidSurfaceCreateInfoKHR surfInfo{};
        surfInfo.sType = VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR;
        surfInfo.window = win;
        VkSurfaceKHR surface = VK_NULL_HANDLE;
        require(pCreateSurf(instance, &surfInfo, nullptr, &surface) == VK_SUCCESS &&
                    surface != VK_NULL_HANDLE,
                "vkCreateAndroidSurfaceKHR failed");
        VkSurfaceCapabilitiesKHR caps{};
        require(pGetSurfCaps(gpu, surface, &caps) == VK_SUCCESS &&
                    caps.currentExtent.width == 160 && caps.currentExtent.height == 120,
                "surface capabilities extent mismatch");

        VkSwapchainCreateInfoKHR swapInfo{};
        swapInfo.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
        swapInfo.surface = surface;
        swapInfo.minImageCount = 2;
        swapInfo.imageFormat = VK_FORMAT_R8G8B8A8_UNORM;
        swapInfo.imageExtent = caps.currentExtent;
        swapInfo.imageArrayLayers = 1;
        swapInfo.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        VkSwapchainKHR swapchain = VK_NULL_HANDLE;
        require(pCreateSwap(device, &swapInfo, nullptr, &swapchain) == VK_SUCCESS &&
                    swapchain != VK_NULL_HANDLE,
                "vkCreateSwapchainKHR failed");

        const uint64_t revBefore = shiraz_window_revision(win);
        render_triangle_frame(pGetDevProc, pGetSwapImgs, pAcquire, pQueueSubmit, pPresent, device,
                              queue, graphicsFamily, swapchain, VK_FORMAT_R8G8B8A8_UNORM, 160, 120,
                              1.0f, 0.0f, 0.0f);
        require(shiraz_window_revision(win) > revBefore, "present did not advance window revision");
        verify_corner_and_center(win, 160, 120, 0xFFFF0000u, 0xFF00FF00u, "host-160x120-red-tri");

        // Resize ANativeWindow and verify OUT_OF_DATE_KHR + clean swapchain recreation render.
        require(shiraz_window_resize(win, 200, 100) == 0, "shiraz_window_resize failed");
        uint32_t staleIdx = 0;
        require(pAcquire(device, swapchain, UINT64_MAX, VK_NULL_HANDLE, VK_NULL_HANDLE,
                         &staleIdx) == VK_ERROR_OUT_OF_DATE_KHR,
                "resized swapchain must report VK_ERROR_OUT_OF_DATE_KHR");

        VkSwapchainCreateInfoKHR swap2Info = swapInfo;
        swap2Info.imageExtent = {200, 100};
        swap2Info.oldSwapchain = swapchain;
        VkSwapchainKHR swapchain2 = VK_NULL_HANDLE;
        require(pCreateSwap(device, &swap2Info, nullptr, &swapchain2) == VK_SUCCESS &&
                    swapchain2 != VK_NULL_HANDLE,
                "recreate swapchain failed");
        pDestroySwap(device, swapchain, nullptr);
        render_triangle_frame(pGetDevProc, pGetSwapImgs, pAcquire, pQueueSubmit, pPresent, device,
                              queue, graphicsFamily, swapchain2, VK_FORMAT_R8G8B8A8_UNORM, 200, 100,
                              0.0f, 0.0f, 1.0f);
        verify_corner_and_center(win, 200, 100, 0xFF0000FFu, 0xFF00FF00u, "host-200x100-blue-tri");

        pDestroySwap(device, swapchain2, nullptr);
        pDestroySurf(instance, surface, nullptr);
        ANativeWindow_release(win);
        pDestroyDev(device, nullptr);
        pDestroyInst(instance, nullptr);
        ::dlclose(vk);

        // Second phase: verify Darwin guest ELF64 AAPCS64 libvulkan.so thunks and live GPU triangle
        // rendering from ARM64 guest ELF code!
        using namespace shiraz::guest;
        Providers providers;
        auto core = core_personality();
        for (const auto& entry : core.modules()) {
            providers.add(entry.second);
        }
        providers.add(guest_vulkan_provider(vk_path));
        Loader loader({guest_dir}, std::move(providers));
        auto* mod = loader.open("libguestvulkan.so");

        ANativeWindow* gwin = shiraz_window_create(128, 64);
        AHardwareBuffer_Desc ahb_desc{};
        ahb_desc.width = 32;
        ahb_desc.height = 16;
        ahb_desc.layers = 1;
        ahb_desc.format = 1;
        ahb_desc.usage = 0x33ULL;
        AHardwareBuffer* ahb = nullptr;
        require(AHardwareBuffer_allocate(&ahb_desc, &ahb) == 0 && ahb != nullptr,
                "AHardwareBuffer_allocate failed");
        uintptr_t procs[3]{};
        const uint64_t gRevBefore = shiraz_window_revision(gwin);
        auto res = invoke(
            reinterpret_cast<void*>(loader.symbol(mod, "run_guestvulkan").address),
            {Argument::integer(int64_t(reinterpret_cast<uintptr_t>(gwin)), ArgumentType::Int64),
             Argument::integer(int64_t(reinterpret_cast<uintptr_t>(ahb)), ArgumentType::Int64),
             Argument::integer(int64_t(reinterpret_cast<uintptr_t>(procs)), ArgumentType::Int64)});
        require(int(res.result_integers[0]) == 77, "guest Vulkan ELF failed under live MoltenVK");
        require(shiraz_window_revision(gwin) > gRevBefore, "guest Vulkan did not present");
        AHardwareBuffer_release(ahb);
        AHardwareBuffer_release(ahb);
        ANativeWindow_release(gwin);

        ANativeWindow* gwin2 = shiraz_window_create(128, 64);
        require(gwin2 != nullptr, "create second guest ANativeWindow failed");
        const uint64_t gRevBefore2 = shiraz_window_revision(gwin2);
        auto res2 = invoke(
            reinterpret_cast<void*>(loader.symbol(mod, "run_guestvulkan_gpu_render").address),
            {Argument::integer(int64_t(reinterpret_cast<uintptr_t>(gwin2)), ArgumentType::Int64)});
        if (int(res2.result_integers[0]) != 78) {
            throw std::runtime_error("guest Vulkan GPU render failed at guestvulkan.c line " +
                                     std::to_string(res2.result_integers[0]));
        }
        require(shiraz_window_revision(gwin2) > gRevBefore2,
                "guest GPU render did not present frame");
        verify_corner_and_center(gwin2, 128, 64, 0xFFFF0000u, 0xFF00FF00u, "guest-128x64-red-tri");
        ANativeWindow_release(gwin2);

        const uint32_t major = (props.apiVersion >> 22) & 0x7fu;
        const uint32_t minor = (props.apiVersion >> 12) & 0x3ffu;
        const uint32_t patch = props.apiVersion & 0xfffu;
        std::printf("DARWIN_LIVE_MOLTENVK_PASS gpu=\"%s\" api=%u.%u.%u vendor=0x%x "
                    "device_present=1 gpu_triangle=1 resize_recreate=1 "
                    "guest_elf_thunks=1 guest_elf_gpu_render=1\n",
                    props.deviceName, major, minor, patch, props.vendorID);
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "live-moltenvk-test: " << e.what() << '\n';
        return 1;
    }
}
