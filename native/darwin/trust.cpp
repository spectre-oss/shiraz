// SPDX-License-Identifier: GPL-3.0-only
#include <Security/Security.h>
#include <jni.h>
#include <cstdint>
#include <string>
#include <vector>

namespace {
void throwSecurityError(JNIEnv* env, const char* type, const char* fallback, CFErrorRef err) {
    std::string message = fallback;
    if (err != nullptr) {
        CFStringRef desc = CFErrorCopyDescription(err);
        if (desc != nullptr) {
            char buffer[256] = {};
            if (CFStringGetCString(desc, buffer, sizeof(buffer), kCFStringEncodingUTF8) &&
                buffer[0] != '\0') {
                message.append(": ").append(buffer);
            }
            CFRelease(desc);
        }
    }
    if (!env->ExceptionCheck()) {
        if (jclass cls = env->FindClass(type)) {
            env->ThrowNew(cls, message.c_str());
            env->DeleteLocalRef(cls);
        }
    }
}

void appendDerLength(std::vector<uint8_t>& out, size_t len) {
    if (len < 128) {
        out.push_back(static_cast<uint8_t>(len));
    } else if (len <= 0xff) {
        out.push_back(0x81);
        out.push_back(static_cast<uint8_t>(len));
    } else if (len <= 0xffff) {
        out.push_back(0x82);
        out.push_back(static_cast<uint8_t>(len >> 8));
        out.push_back(static_cast<uint8_t>(len & 0xff));
    } else {
        out.push_back(0x83);
        out.push_back(static_cast<uint8_t>(len >> 16));
        out.push_back(static_cast<uint8_t>((len >> 8) & 0xff));
        out.push_back(static_cast<uint8_t>(len & 0xff));
    }
}
} // namespace

// Read public system anchors only. Never enumerate private keys or identities.
extern "C" JNIEXPORT jobjectArray JNICALL Java_shiraz_runtime_HostTrustProvider_anchors(JNIEnv* env,
                                                                                        jclass) {
    CFArrayRef roots = nullptr;
    const OSStatus status = SecTrustCopyAnchorCertificates(&roots);
    if (status != errSecSuccess || roots == nullptr) {
        if (roots != nullptr)
            CFRelease(roots);
        env->ThrowNew(env->FindClass("java/security/cert/CertificateException"),
                      "Cannot read macOS system certificate anchors");
        return nullptr;
    }
    const CFIndex count = CFArrayGetCount(roots);
    if (count <= 0 || count > 4096) {
        CFRelease(roots);
        env->ThrowNew(env->FindClass("java/security/cert/CertificateException"),
                      "Invalid macOS system anchor count");
        return nullptr;
    }
    jclass bytes = env->FindClass("[B");
    jobjectArray result =
        bytes == nullptr ? nullptr : env->NewObjectArray(static_cast<jsize>(count), bytes, nullptr);
    if (bytes != nullptr)
        env->DeleteLocalRef(bytes);
    for (CFIndex i = 0; result != nullptr && i < count && !env->ExceptionCheck(); ++i) {
        auto certificate =
            static_cast<SecCertificateRef>(const_cast<void*>(CFArrayGetValueAtIndex(roots, i)));
        CFDataRef data = SecCertificateCopyData(certificate);
        const CFIndex length = data == nullptr ? 0 : CFDataGetLength(data);
        if (length <= 0 || length > 1024 * 1024) {
            if (data != nullptr)
                CFRelease(data);
            env->ThrowNew(env->FindClass("java/security/cert/CertificateException"),
                          "Invalid system certificate data");
            break;
        }
        jbyteArray encoded = env->NewByteArray(static_cast<jsize>(length));
        if (encoded != nullptr) {
            env->SetByteArrayRegion(encoded, 0, static_cast<jsize>(length),
                                    reinterpret_cast<const jbyte*>(CFDataGetBytePtr(data)));
            env->SetObjectArrayElement(result, static_cast<jsize>(i), encoded);
            env->DeleteLocalRef(encoded);
        }
        CFRelease(data);
    }
    CFRelease(roots);
    return env->ExceptionCheck() ? nullptr : result;
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_HostTrustProvider_generateRsaPrivateKeyPkcs8(JNIEnv* env, jclass, jint bits) {
    if (bits < 512 || bits > 4096 || (bits % 8) != 0) {
        throwSecurityError(env, "java/security/InvalidParameterException",
                           "RSA key size must be 512..4096 bits in multiples of eight", nullptr);
        return nullptr;
    }
    CFMutableDictionaryRef attrs = CFDictionaryCreateMutable(
        kCFAllocatorDefault, 3, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFNumberRef sizeNum = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &bits);
    if (attrs == nullptr || sizeNum == nullptr) {
        if (sizeNum != nullptr)
            CFRelease(sizeNum);
        if (attrs != nullptr)
            CFRelease(attrs);
        throwSecurityError(env, "java/security/GeneralSecurityException",
                           "Out of memory allocating Security attributes", nullptr);
        return nullptr;
    }
    CFDictionarySetValue(attrs, kSecAttrKeyType, kSecAttrKeyTypeRSA);
    CFDictionarySetValue(attrs, kSecAttrKeySizeInBits, sizeNum);
    CFDictionarySetValue(attrs, kSecAttrIsPermanent, kCFBooleanFalse);
    CFRelease(sizeNum);

    CFErrorRef err = nullptr;
    SecKeyRef key = SecKeyCreateRandomKey(attrs, &err);
    CFRelease(attrs);
    if (key == nullptr) {
        throwSecurityError(env, "java/security/GeneralSecurityException",
                           "SecKeyCreateRandomKey failed", err);
        if (err != nullptr)
            CFRelease(err);
        return nullptr;
    }

    CFDataRef pkcs1 = SecKeyCopyExternalRepresentation(key, &err);
    CFRelease(key);
    if (pkcs1 == nullptr) {
        throwSecurityError(env, "java/security/GeneralSecurityException",
                           "SecKeyCopyExternalRepresentation failed", err);
        if (err != nullptr)
            CFRelease(err);
        return nullptr;
    }
    const CFIndex rawLen = CFDataGetLength(pkcs1);
    if (rawLen <= 0 || rawLen > 1024 * 1024) {
        CFRelease(pkcs1);
        throwSecurityError(env, "java/security/GeneralSecurityException",
                           "Unexpected RSA key external size", nullptr);
        return nullptr;
    }

    // Wrap PKCS#1 RSAPrivateKey DER inside PKCS#8 PrivateKeyInfo DER.
    static constexpr uint8_t kPkcs8RsaPrefix[] = {0x02, 0x01, 0x00, 0x30, 0x0d, 0x06,
                                                  0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7,
                                                  0x0d, 0x01, 0x01, 0x01, 0x05, 0x00};
    std::vector<uint8_t> octetLen;
    appendDerLength(octetLen, static_cast<size_t>(rawLen));
    const size_t innerSize =
        sizeof(kPkcs8RsaPrefix) + 1 + octetLen.size() + static_cast<size_t>(rawLen);
    std::vector<uint8_t> pkcs8;
    pkcs8.reserve(4 + innerSize);
    pkcs8.push_back(0x30);
    appendDerLength(pkcs8, innerSize);
    pkcs8.insert(pkcs8.end(), kPkcs8RsaPrefix, kPkcs8RsaPrefix + sizeof(kPkcs8RsaPrefix));
    pkcs8.push_back(0x04);
    pkcs8.insert(pkcs8.end(), octetLen.begin(), octetLen.end());
    const uint8_t* rawPtr = CFDataGetBytePtr(pkcs1);
    pkcs8.insert(pkcs8.end(), rawPtr, rawPtr + rawLen);
    CFRelease(pkcs1);

    jbyteArray out = env->NewByteArray(static_cast<jsize>(pkcs8.size()));
    if (out != nullptr) {
        env->SetByteArrayRegion(out, 0, static_cast<jsize>(pkcs8.size()),
                                reinterpret_cast<const jbyte*>(pkcs8.data()));
    }
    return out;
}
