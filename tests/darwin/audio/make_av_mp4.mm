// SPDX-License-Identifier: GPL-3.0-only
// Generates an in-memory synthetic H.264 + AAC MP4 fixture via AVAssetWriter.
#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>

namespace {

bool waitForReady(AVAssetWriterInput* input) {
    NSDate* deadline = [NSDate dateWithTimeIntervalSinceNow:5.0];
    while (!input.readyForMoreMediaData) {
        if ([deadline timeIntervalSinceNow] <= 0) {
            return false;
        }
        [NSThread sleepForTimeInterval:0.002];
    }
    return true;
}

CVPixelBufferRef makeSolidPixelBuffer(AVAssetWriterInputPixelBufferAdaptor* adaptor, int width,
                                      int height, uint8_t r, uint8_t g, uint8_t b) {
    CVPixelBufferRef px = nullptr;
    CVPixelBufferPoolRef pool = adaptor.pixelBufferPool;
    if (pool) {
        if (CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, pool, &px) !=
            kCVReturnSuccess) {
            px = nullptr;
        }
    }
    if (!px) {
        NSDictionary* attrs = @{
            (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA),
            (id)kCVPixelBufferWidthKey : @(width),
            (id)kCVPixelBufferHeightKey : @(height),
        };
        if (CVPixelBufferCreate(kCFAllocatorDefault, width, height, kCVPixelFormatType_32BGRA,
                                (__bridge CFDictionaryRef)attrs, &px) != kCVReturnSuccess) {
            return nullptr;
        }
    }
    if (CVPixelBufferLockBaseAddress(px, 0) != kCVReturnSuccess) {
        CVPixelBufferRelease(px);
        return nullptr;
    }
    uint8_t* base = static_cast<uint8_t*>(CVPixelBufferGetBaseAddress(px));
    size_t stride = CVPixelBufferGetBytesPerRow(px);
    for (int y = 0; y < height; ++y) {
        uint8_t* row = base + static_cast<size_t>(y) * stride;
        for (int x = 0; x < width; ++x) {
            row[x * 4 + 0] = b;
            row[x * 4 + 1] = g;
            row[x * 4 + 2] = r;
            row[x * 4 + 3] = 255;
        }
    }
    CVPixelBufferUnlockBaseAddress(px, 0);
    return px;
}

} // namespace

int main(int argc, char** argv) {
    @autoreleasepool {
        if (argc < 2 || argc > 3) {
            std::fprintf(stderr, "Usage: %s <output.mp4> [--video-only]\n", argv[0]);
            return 2;
        }
        bool videoOnly = false;
        if (argc == 3) {
            if (std::strcmp(argv[2], "--video-only") != 0) {
                std::fprintf(stderr, "Unknown option: %s\n", argv[2]);
                return 2;
            }
            videoOnly = true;
        }

        NSString* outPath = [NSString stringWithUTF8String:argv[1]];
        [[NSFileManager defaultManager] removeItemAtPath:outPath error:nil];
        NSURL* outUrl = [NSURL fileURLWithPath:outPath];

        NSError* error = nil;
        AVAssetWriter* writer = [AVAssetWriter assetWriterWithURL:outUrl
                                                         fileType:AVFileTypeMPEG4
                                                            error:&error];
        if (!writer || error) {
            std::fprintf(stderr, "AVAssetWriter init failed: %s\n",
                         error ? error.localizedDescription.UTF8String : "unknown");
            return 1;
        }

        const int width = 160;
        const int height = 120;
        NSDictionary* videoSettings = @{
            AVVideoCodecKey : AVVideoCodecTypeH264,
            AVVideoWidthKey : @(width),
            AVVideoHeightKey : @(height),
            AVVideoCompressionPropertiesKey : @{
                AVVideoProfileLevelKey : AVVideoProfileLevelH264BaselineAutoLevel,
                AVVideoMaxKeyFrameIntervalKey : @4,
                AVVideoAllowFrameReorderingKey : @NO,
                AVVideoAverageBitRateKey : @256000,
            },
        };
        AVAssetWriterInput* videoInput =
            [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo
                                               outputSettings:videoSettings];
        videoInput.expectsMediaDataInRealTime = NO;

        NSDictionary* bufAttrs = @{
            (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA),
            (id)kCVPixelBufferWidthKey : @(width),
            (id)kCVPixelBufferHeightKey : @(height),
        };
        AVAssetWriterInputPixelBufferAdaptor* adaptor = [AVAssetWriterInputPixelBufferAdaptor
            assetWriterInputPixelBufferAdaptorWithAssetWriterInput:videoInput
                                       sourcePixelBufferAttributes:bufAttrs];
        if (![writer canAddInput:videoInput]) {
            std::fprintf(stderr, "Cannot add H.264 video input\n");
            return 1;
        }
        [writer addInput:videoInput];

        AVAssetWriterInput* audioInput = nil;
        if (!videoOnly) {
            NSDictionary* audioSettings = @{
                AVFormatIDKey : @(kAudioFormatMPEG4AAC),
                AVSampleRateKey : @44100,
                AVNumberOfChannelsKey : @1,
                AVEncoderBitRateKey : @64000,
            };
            audioInput = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio
                                                            outputSettings:audioSettings];
            audioInput.expectsMediaDataInRealTime = NO;
            if (![writer canAddInput:audioInput]) {
                std::fprintf(stderr, "Cannot add AAC audio input\n");
                return 1;
            }
            [writer addInput:audioInput];
        }

        if (![writer startWriting]) {
            std::fprintf(stderr, "startWriting failed: %s\n",
                         writer.error.localizedDescription.UTF8String);
            return 1;
        }
        [writer startSessionAtSourceTime:kCMTimeZero];

        // 12 frames at 20 fps (600 ms): Red (0..3), Green (4..7), Blue (8..11).
        for (int i = 0; i < 12; ++i) {
            if (!waitForReady(videoInput)) {
                std::fprintf(stderr, "Video input readiness timeout at frame %d\n", i);
                return 1;
            }
            uint8_t r = (i < 4) ? 255 : 0;
            uint8_t g = (i >= 4 && i < 8) ? 255 : 0;
            uint8_t b = (i >= 8) ? 255 : 0;
            CVPixelBufferRef px = makeSolidPixelBuffer(adaptor, width, height, r, g, b);
            if (!px) {
                std::fprintf(stderr, "Failed to allocate pixel buffer\n");
                return 1;
            }
            BOOL ok = [adaptor appendPixelBuffer:px withPresentationTime:CMTimeMake(i, 20)];
            CVPixelBufferRelease(px);
            if (!ok) {
                std::fprintf(stderr, "appendPixelBuffer failed at %d: %s\n", i,
                             writer.error.localizedDescription.UTF8String);
                return 1;
            }
        }
        [videoInput markAsFinished];

        if (audioInput) {
            AudioStreamBasicDescription pcmDesc{};
            pcmDesc.mSampleRate = 44100.0;
            pcmDesc.mFormatID = kAudioFormatLinearPCM;
            pcmDesc.mFormatFlags =
                kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked;
            pcmDesc.mBytesPerPacket = 2;
            pcmDesc.mFramesPerPacket = 1;
            pcmDesc.mBytesPerFrame = 2;
            pcmDesc.mChannelsPerFrame = 1;
            pcmDesc.mBitsPerChannel = 16;
            CMAudioFormatDescriptionRef audioFmt = nullptr;
            OSStatus st = CMAudioFormatDescriptionCreate(kCFAllocatorDefault, &pcmDesc, 0, nullptr,
                                                         0, nullptr, nullptr, &audioFmt);
            if (st != noErr || !audioFmt) {
                std::fprintf(stderr, "CMAudioFormatDescriptionCreate failed (%d)\n", int(st));
                return 1;
            }

            constexpr int kFramesPerChunk = 1024;
            constexpr int kChunks = 26; // ~603 ms at 44100 Hz
            std::vector<int16_t> samples(kFramesPerChunk);
            int sampleOffset = 0;
            for (int c = 0; c < kChunks; ++c) {
                if (!waitForReady(audioInput)) {
                    CFRelease(audioFmt);
                    std::fprintf(stderr, "Audio input readiness timeout at chunk %d\n", c);
                    return 1;
                }
                for (int j = 0; j < kFramesPerChunk; ++j) {
                    double t = static_cast<double>(sampleOffset + j) / 44100.0;
                    samples[j] = static_cast<int16_t>(8000.0 * std::sin(2.0 * M_PI * 440.0 * t));
                }
                size_t byteLen = samples.size() * sizeof(int16_t);
                CMBlockBufferRef block = nullptr;
                st = CMBlockBufferCreateWithMemoryBlock(kCFAllocatorDefault, nullptr, byteLen,
                                                        kCFAllocatorDefault, nullptr, 0, byteLen,
                                                        kCMBlockBufferAssureMemoryNowFlag, &block);
                if (st != noErr || !block) {
                    CFRelease(audioFmt);
                    std::fprintf(stderr, "CMBlockBufferCreate failed (%d)\n", int(st));
                    return 1;
                }
                st = CMBlockBufferReplaceDataBytes(samples.data(), block, 0, byteLen);
                CMSampleBufferRef sbuf = nullptr;
                if (st == noErr) {
                    st = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                        kCFAllocatorDefault, block, audioFmt, kFramesPerChunk,
                        CMTimeMake(sampleOffset, 44100), nullptr, &sbuf);
                }
                CFRelease(block);
                if (st != noErr || !sbuf) {
                    if (sbuf)
                        CFRelease(sbuf);
                    CFRelease(audioFmt);
                    std::fprintf(stderr, "CMAudioSampleBufferCreate failed (%d)\n", int(st));
                    return 1;
                }
                BOOL ok = [audioInput appendSampleBuffer:sbuf];
                CFRelease(sbuf);
                if (!ok) {
                    CFRelease(audioFmt);
                    std::fprintf(stderr, "appendSampleBuffer(audio) failed: %s\n",
                                 writer.error.localizedDescription.UTF8String);
                    return 1;
                }
                sampleOffset += kFramesPerChunk;
            }
            CFRelease(audioFmt);
            [audioInput markAsFinished];
        }

        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [writer finishWritingWithCompletionHandler:^{
          dispatch_semaphore_signal(done);
        }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) !=
            0) {
            std::fprintf(stderr, "AVAssetWriter finishWriting timed out\n");
            return 1;
        }
        if (writer.status != AVAssetWriterStatusCompleted) {
            std::fprintf(stderr, "AVAssetWriter status=%ld error=%s\n", long(writer.status),
                         writer.error ? writer.error.localizedDescription.UTF8String : "unknown");
            return 1;
        }
        std::printf("MAKE_AV_MP4_OK %s\n", argv[1]);
        return 0;
    }
}
