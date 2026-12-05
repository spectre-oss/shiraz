// SPDX-License-Identifier: GPL-3.0-only
// Verifies macOS AHardwareBuffer Mach-port export, real Mach IPC port-right
// message passing (mach_msg), Mach-port import, CPU pixel readback, and direct
// Metal MTLTexture (newTextureWithDescriptor:iosurface:plane:) sampling.
#import "shiraz/hardware_buffer.h"

#import <CoreFoundation/CoreFoundation.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>

#import <cassert>
#import <cerrno>
#import <cstdint>
#import <cstdio>
#import <cstring>
#import <mach/mach.h>

namespace {

struct MachPortSendMsg {
    mach_msg_header_t header;
    mach_msg_body_t body;
    mach_msg_port_descriptor_t port;
};

struct MachPortRecvMsg {
    mach_msg_header_t header;
    mach_msg_body_t body;
    mach_msg_port_descriptor_t port;
    mach_msg_trailer_t trailer;
};

} // namespace

int main() {
    AHardwareBuffer_Desc desc{64, 48, 1, 1, 0x333, 0, 0, 0};
    AHardwareBuffer* src = nullptr;
    assert(AHardwareBuffer_allocate(&desc, &src) == 0 && src != nullptr);
    AHardwareBuffer_describe(src, &desc);

    void* mapped = nullptr;
    assert(AHardwareBuffer_lock(src, 0x30, -1, nullptr, &mapped) == 0 && mapped != nullptr);
    auto* srcBytes = static_cast<std::uint8_t*>(mapped);
    for (std::uint32_t y = 0; y < desc.height; ++y) {
        for (std::uint32_t x = 0; x < desc.width; ++x) {
            std::uint8_t* px = srcBytes + (static_cast<std::size_t>(y) * desc.stride + x) * 4U;
            px[0] = 0x33;
            px[1] = 0x66;
            px[2] = 0x99;
            px[3] = 0xFF;
        }
    }
    assert(AHardwareBuffer_unlock(src, nullptr) == 0);

    // Null/invalid argument checks on Mach port helpers.
    std::uint32_t badPort = 0;
    assert(shiraz_hardware_buffer_export_mach_port(nullptr, &badPort) == -EINVAL);
    assert(shiraz_hardware_buffer_export_mach_port(src, nullptr) == -EINVAL);
    AHardwareBuffer* badImported = reinterpret_cast<AHardwareBuffer*>(1);
    assert(shiraz_hardware_buffer_import_mach_port(MACH_PORT_NULL, &desc, &badImported) ==
               -EINVAL &&
           badImported == nullptr);

    // Export IOSurface Mach port and send the right across a real Mach message port.
    std::uint32_t exportedPortRaw = MACH_PORT_NULL;
    assert(shiraz_hardware_buffer_export_mach_port(src, &exportedPortRaw) == 0);
    mach_port_t exportedPort = static_cast<mach_port_t>(exportedPortRaw);
    assert(exportedPort != MACH_PORT_NULL);

    mach_port_t ipcPort = MACH_PORT_NULL;
    assert(mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &ipcPort) == KERN_SUCCESS);
    assert(mach_port_insert_right(mach_task_self(), ipcPort, ipcPort, MACH_MSG_TYPE_MAKE_SEND) ==
           KERN_SUCCESS);

    MachPortSendMsg sendMsg{};
    sendMsg.header.msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0) | MACH_MSGH_BITS_COMPLEX;
    sendMsg.header.msgh_size = sizeof(sendMsg);
    sendMsg.header.msgh_remote_port = ipcPort;
    sendMsg.header.msgh_local_port = MACH_PORT_NULL;
    sendMsg.header.msgh_id = 0x41484231;
    sendMsg.body.msgh_descriptor_count = 1;
    sendMsg.port.name = exportedPort;
    sendMsg.port.disposition = MACH_MSG_TYPE_COPY_SEND;
    sendMsg.port.type = MACH_MSG_PORT_DESCRIPTOR;
    assert(mach_msg(&sendMsg.header, MACH_SEND_MSG, sizeof(sendMsg), 0, MACH_PORT_NULL,
                    MACH_MSG_TIMEOUT_NONE, MACH_PORT_NULL) == MACH_MSG_SUCCESS);

    MachPortRecvMsg recvMsg{};
    assert(mach_msg(&recvMsg.header, MACH_RCV_MSG, 0, sizeof(recvMsg), ipcPort,
                    MACH_MSG_TIMEOUT_NONE, MACH_PORT_NULL) == MACH_MSG_SUCCESS);
    assert((recvMsg.header.msgh_bits & MACH_MSGH_BITS_COMPLEX) != 0);
    mach_port_t receivedPort = recvMsg.port.name;
    assert(receivedPort != MACH_PORT_NULL);

    AHardwareBuffer* imported = nullptr;
    assert(shiraz_hardware_buffer_import_mach_port(static_cast<std::uint32_t>(receivedPort), &desc,
                                                   &imported) == 0 &&
           imported != nullptr);

    // Mismatched descriptor dimensions must fail explicitly.
    AHardwareBuffer_Desc wrongDesc = desc;
    wrongDesc.width = 32;
    AHardwareBuffer* mismatch = reinterpret_cast<AHardwareBuffer*>(1);
    assert(shiraz_hardware_buffer_import_mach_port(static_cast<std::uint32_t>(receivedPort),
                                                   &wrongDesc, &mismatch) == -EINVAL &&
           mismatch == nullptr);

    mach_port_deallocate(mach_task_self(), receivedPort);
    mach_port_deallocate(mach_task_self(), exportedPort);
    mach_port_deallocate(mach_task_self(), ipcPort);
    mach_port_mod_refs(mach_task_self(), ipcPort, MACH_PORT_RIGHT_RECEIVE, -1);

    // Verify CPU readback matches on the imported buffer.
    void* impMap = nullptr;
    assert(AHardwareBuffer_lock(imported, 0x03, -1, nullptr, &impMap) == 0 && impMap != nullptr);
    const auto* impBytes = static_cast<const std::uint8_t*>(impMap);
    assert(impBytes[0] == 0x33 && impBytes[1] == 0x66 && impBytes[2] == 0x99 &&
           impBytes[3] == 0xFF);
    assert(AHardwareBuffer_unlock(imported, nullptr) == 0);

    // Verify zero-copy Metal MTLTexture import from the Mach-port-imported IOSurface.
    @autoreleasepool {
        IOSurfaceRef surface =
            static_cast<IOSurfaceRef>(shiraz_hardware_buffer_iosurface(imported));
        assert(surface != nullptr);

        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        assert(device != nil);
        MTLTextureDescriptor* texDesc =
            [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                               width:desc.width
                                                              height:desc.height
                                                           mipmapped:NO];
        texDesc.usage = MTLTextureUsageShaderRead;
        texDesc.storageMode = MTLStorageModeShared;

        id<MTLTexture> texture = [device newTextureWithDescriptor:texDesc
                                                        iosurface:surface
                                                            plane:0];
        assert(texture != nil);
        assert(texture.width == desc.width && texture.height == desc.height);

        std::uint8_t mtlPixel[4] = {};
        [texture getBytes:mtlPixel
              bytesPerRow:4
               fromRegion:MTLRegionMake2D(10, 12, 1, 1)
              mipmapLevel:0];
        assert(mtlPixel[0] == 0x33 && mtlPixel[1] == 0x66 && mtlPixel[2] == 0x99 &&
               mtlPixel[3] == 0xFF);
        CFRelease(surface);
    }

    AHardwareBuffer_release(imported);
    AHardwareBuffer_release(src);
    std::puts("AHB_MACH_PORT_METAL_PASS");
    return 0;
}
