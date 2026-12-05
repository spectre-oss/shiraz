// SPDX-License-Identifier: GPL-3.0-only
#if !defined(__APPLE__)
#error "packaging/macos_app_run.cpp is macOS-only"
#endif

#include "version.hpp"

#include <CoreFoundation/CoreFoundation.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <jni.h>
#include <mach-o/dyld.h>
#include <pthread.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <map>
#include <optional>
#include <regex>
#include <stdexcept>
#include <string>
#include <vector>

extern "C" {
extern char** environ;
}

namespace fs = std::filesystem;

namespace {

[[noreturn]] void fail(const std::string& message) {
    throw std::runtime_error(message);
}

std::string errorMessage(const std::string& action) {
    return action + ": " + std::strerror(errno);
}

void ensureMainThread() {
    if (pthread_main_np() != 1)
        fail("Cocoa/SDL requires the process main thread (pthread_main_np != 1)");
}

void sanitizeEnvironment() {
    const char* injected = std::getenv("DYLD_INSERT_LIBRARIES");
    if (injected && *injected)
        fail("Refusing to start under DYLD_INSERT_LIBRARIES");

    static constexpr const char* kStrippedPrefixes[] = {
        "LD_", "DYLD_", "BIONIC_", "BERBERIS_", "FONTCONFIG_",
    };
    std::vector<std::string> toUnset;
    if (environ) {
        for (char** env = environ; *env; ++env) {
            const char* entry = *env;
            const char* eq = std::strchr(entry, '=');
            if (!eq)
                continue;
            std::string key(entry, static_cast<std::size_t>(eq - entry));
            for (const char* prefix : kStrippedPrefixes) {
                const std::size_t plen = std::strlen(prefix);
                if (key.size() >= plen && key.compare(0, plen, prefix) == 0) {
                    toUnset.push_back(key);
                    break;
                }
            }
        }
    }
    for (const std::string& key : toUnset)
        unsetenv(key.c_str());
    unsetenv("DISPLAY");
}

fs::path executablePath() {
    uint32_t size = 0;
    _NSGetExecutablePath(nullptr, &size);
    if (size == 0 || size > 65536)
        fail("Cannot size executable path buffer");
    std::vector<char> buffer(size, '\0');
    if (_NSGetExecutablePath(buffer.data(), &size) != 0)
        fail("Cannot resolve executable path");
    return fs::weakly_canonical(fs::path(buffer.data()));
}

std::string readFileLimited(const fs::path& path, std::size_t limit) {
    std::ifstream input(path, std::ios::binary);
    if (!input)
        fail("Cannot open " + path.string());
    std::string result;
    char buffer[4096];
    while (input.read(buffer, sizeof(buffer)) || input.gcount() > 0) {
        result.append(buffer, static_cast<std::size_t>(input.gcount()));
        if (result.size() > limit)
            fail("File exceeds launcher limit: " + path.string());
        if (!input)
            break;
    }
    if (!input.eof())
        fail("Cannot finish reading " + path.string());
    if (result.find('\0') != std::string::npos)
        fail("NUL byte in launcher metadata: " + path.string());
    return result;
}

std::map<std::string, std::string> loadLaunchProperties(const fs::path& file) {
    std::map<std::string, std::string> values;
    std::string text = readFileLimited(file, 16384);
    std::size_t begin = 0;
    while (begin < text.size()) {
        auto end = text.find('\n', begin);
        if (end == std::string::npos)
            end = text.size();
        std::string line = text.substr(begin, end - begin);
        begin = end + 1;
        if (!line.empty() && line.back() == '\r')
            line.pop_back();
        if (line.empty())
            continue;
        auto eq = line.find('=');
        if (eq == std::string::npos ||
            !values.emplace(line.substr(0, eq), line.substr(eq + 1)).second)
            fail("Malformed launch.properties");
    }
    for (const char* key : {"package", "application", "activity", "sha256", "version"}) {
        if (!values.count(key))
            fail(std::string("Missing launch property: ") + key);
    }
    const std::regex component("[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*");
    for (const char* key : {"package", "application", "activity"}) {
        if (values[key].size() > 1024 || !std::regex_match(values[key], component))
            fail("Invalid component metadata in launch.properties");
    }
    if (!std::regex_match(values["sha256"], std::regex("[0-9a-f]{64}")))
        fail("Invalid packaged APK fingerprint");
    if (!std::regex_match(values["version"], std::regex("[0-9]+\\.[0-9]+\\.[0-9]+")))
        fail("Invalid runtime version in launch.properties");
    return values;
}

int parseBoundedInt(const std::string& value, int low, int high, const char* name) {
    if (value.empty() || value.size() > 10)
        fail(std::string("Invalid ") + name);
    long long n = 0;
    for (char c : value) {
        if (c < '0' || c > '9')
            fail(std::string("Invalid ") + name);
        n = n * 10 + (c - '0');
        if (n > high)
            fail(std::string(name) + " exceeds limit");
    }
    if (n < low)
        fail(std::string(name) + " below minimum");
    return static_cast<int>(n);
}

void ensureDirectory(const fs::path& path) {
    fs::create_directories(path);
    if (!fs::is_directory(path))
        fail("Not a directory: " + path.string());
}

std::string escapeJavaProperty(const std::string& value) {
    std::string out;
    out.reserve(value.size());
    for (unsigned char c : value) {
        switch (c) {
        case '\\':
        case ' ':
        case '=':
        case ':':
        case '#':
        case '!':
            out += '\\';
            out += static_cast<char>(c);
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            out += static_cast<char>(c);
            break;
        }
    }
    return out;
}

void writeRuntimeApplicationProperties(const fs::path& dest,
                                       const std::optional<fs::path>& sourceProps,
                                       const std::string& packageName, const fs::path& apkPath,
                                       const fs::path& dataDir) {
    std::string content;
    if (sourceProps) {
        content = readFileLimited(*sourceProps, 262144);
        if (!content.empty() && content.back() != '\n')
            content += '\n';
    } else {
        content = "package=" + escapeJavaProperty(packageName) + "\n";
    }
    content += "sourceDir=" + escapeJavaProperty(apkPath.string()) + "\n";
    content += "dataDir=" + escapeJavaProperty(dataDir.string()) + "\n";

    fs::path tmp = dest;
    tmp += ".tmp";
    int fd = open(tmp.c_str(), O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0600);
    if (fd < 0)
        fail(errorMessage("create runtime application.properties"));
    std::size_t written = 0;
    while (written < content.size()) {
        ssize_t n = write(fd, content.data() + written, content.size() - written);
        if (n < 0) {
            if (errno == EINTR)
                continue;
            int saved = errno;
            close(fd);
            unlink(tmp.c_str());
            errno = saved;
            fail(errorMessage("write runtime application.properties"));
        }
        written += static_cast<std::size_t>(n);
    }
    close(fd);
    if (rename(tmp.c_str(), dest.c_str()) != 0) {
        int saved = errno;
        unlink(tmp.c_str());
        errno = saved;
        fail(errorMessage("install runtime application.properties"));
    }
}

std::optional<fs::path> findFirstRegularFile(const std::vector<fs::path>& candidates) {
    for (const fs::path& candidate : candidates) {
        if (fs::is_regular_file(candidate))
            return candidate;
    }
    return std::nullopt;
}

struct AppPayload {
    std::string mode;
    fs::path appDataDir;
    fs::path apkPath;
    fs::path launchProperties;
    std::optional<fs::path> applicationProperties;
};

AppPayload discoverPayload(const fs::path& resourcesDir, const fs::path& bundleDir,
                           const std::string& explicitApk) {
    auto loadFromDir = [](const fs::path& dir, const std::string& mode,
                          const fs::path& overrideApk) -> std::optional<AppPayload> {
        fs::path launch = dir / "launch.properties";
        fs::path apk = overrideApk.empty() ? (dir / "original.apk") : overrideApk;
        if (!fs::is_regular_file(launch) || !fs::is_regular_file(apk))
            return std::nullopt;
        AppPayload payload;
        payload.mode = mode;
        payload.appDataDir = dir;
        payload.apkPath = apk;
        payload.launchProperties = launch;
        fs::path appProps = dir / "application.properties";
        if (fs::is_regular_file(appProps))
            payload.applicationProperties = appProps;
        return payload;
    };

    if (!explicitApk.empty()) {
        fs::path target = fs::weakly_canonical(fs::path(explicitApk));
        if (fs::is_directory(target)) {
            if (auto found = loadFromDir(target, "explicit", fs::path()))
                return *found;
            fail("Explicit AppData directory is missing launch.properties or original.apk: " +
                 target.string());
        }
        if (fs::is_regular_file(target)) {
            if (auto found = loadFromDir(target.parent_path(), "explicit", target))
                return *found;
            fail("Missing launch.properties next to explicit APK: " + target.string());
        }
        fail("Explicit --apk path does not exist: " + explicitApk);
    }

    if (auto found = loadFromDir(resourcesDir / "AppData", "bundled", fs::path()))
        return *found;
    if (auto found = loadFromDir(bundleDir.parent_path() / "AppData", "sidecar", fs::path()))
        return *found;
    fail("Missing AppData (launch.properties and original.apk) in Contents/Resources/AppData or "
         "sidecar ../AppData");
}

void applyNoNetworkSandbox() {
    if (std::getenv("APP_SANDBOX_CONTAINER_ID"))
        return;
    void* lib = dlopen("/usr/lib/system/libsystem_sandbox.dylib", RTLD_NOW | RTLD_LOCAL);
    if (!lib)
        fail("--no-network: cannot load libsystem_sandbox.dylib");
    using InitFn = int (*)(const char*, uint64_t, char**);
    using FreeFn = void (*)(char*);
    auto initFn = reinterpret_cast<InitFn>(dlsym(lib, "sandbox_init"));
    auto freeFn = reinterpret_cast<FreeFn>(dlsym(lib, "sandbox_free_error"));
    if (!initFn)
        fail("--no-network: sandbox_init symbol unavailable");
    const char* profile = "(version 1) (allow default) (deny network*)";
    char* err = nullptr;
    if (initFn(profile, 0, &err) != 0) {
        std::string msg = err ? err : "unknown sandbox_init failure";
        if (err && freeFn)
            freeFn(err);
        fail("--no-network: Seatbelt sandbox failed: " + msg);
    }
}

void printUsage(const char* argv0) {
    std::cout << "Usage: " << (argv0 ? argv0 : "Shiraz")
              << " [--apk PATH] [--width PX] [--height PX] [--frames N]"
              << " [--data-dir PATH] [--snapshot PATH] [--headless]"
              << " [--guest-loader] [--no-sandbox] [--no-network]"
              << " [--diagnose] [--version] [--help]\n";
}

struct Options {
    std::string explicitApk;
    std::string explicitDataDir;
    std::string snapshot;
    std::string runnerClass;
    std::vector<std::string> runnerArgs;
    int width = 360;
    int height = 640;
    int frames = -1;
    bool diagnose = false;
    bool headless = false;
    bool guestLoader = false;
    bool noSandbox = false;
    bool noNetwork = false;
};

} // namespace

int main(int argc, char* argv[]) {
    try {
        ensureMainThread();
        sanitizeEnvironment();

        Options opts;
        for (int i = 1; i < argc; ++i) {
            std::string arg = argv[i];
            if (arg == "--version") {
                std::cout << "Shiraz " << SHIRAZ_VERSION << "\n";
                return 0;
            }
            if (arg == "--help" || arg == "-h") {
                printUsage(argc > 0 ? argv[0] : "Shiraz");
                return 0;
            }
            if (arg.rfind("-psn_", 0) == 0)
                continue;
            auto requireValue = [&](const char* flag) -> std::string {
                if (i + 1 >= argc)
                    fail(std::string("Missing value for ") + flag);
                return argv[++i];
            };
            if (arg == "--diagnose")
                opts.diagnose = true;
            else if (arg == "--headless")
                opts.headless = true;
            else if (arg == "--guest-loader")
                opts.guestLoader = true;
            else if (arg == "--no-sandbox")
                opts.noSandbox = true;
            else if (arg == "--no-network")
                opts.noNetwork = true;
            else if (arg == "--apk")
                opts.explicitApk = requireValue("--apk");
            else if (arg == "--data-dir")
                opts.explicitDataDir = requireValue("--data-dir");
            else if (arg == "--snapshot")
                opts.snapshot = requireValue("--snapshot");
            else if (arg == "--width")
                opts.width = parseBoundedInt(requireValue("--width"), 64, 4096, "width");
            else if (arg == "--height")
                opts.height = parseBoundedInt(requireValue("--height"), 64, 4096, "height");
            else if (arg == "--runner") {
                std::string target = requireValue("--runner");
                if (target != "shiraz.runtime.ServiceRunner" &&
                    target != "shiraz.runtime.ReceiverRunner" &&
                    target != "shiraz.runtime.JobRunner")
                    fail("Unsupported --runner target: " + target);
                opts.runnerClass = target;
                for (int j = i + 1; j < argc; ++j)
                    opts.runnerArgs.emplace_back(argv[j]);
                break;
            } else if (arg == "--frames") {
                std::string raw = requireValue("--frames");
                opts.frames = (raw == "-1") ? -1 : parseBoundedInt(raw, 1, 1000000, "frames");
            } else {
                fail("Unknown option: " + arg);
            }
        }

        const fs::path exe = executablePath();
        const fs::path exeDir = exe.parent_path();
        const fs::path contentsDir = exeDir.parent_path();
        const fs::path bundleDir = contentsDir.parent_path();
        const fs::path frameworksDir = contentsDir / "Frameworks";
        const fs::path resourcesDir = contentsDir / "Resources";

        if (!fs::is_directory(contentsDir) || !fs::is_directory(frameworksDir) ||
            !fs::is_directory(resourcesDir)) {
            fail("Shiraz macOS launcher must reside in a valid .app bundle "
                 "(Contents/MacOS, Contents/Frameworks, Contents/Resources): " +
                 exe.string());
        }

        const fs::path libartPath = frameworksDir / "libart.so";
        if (!fs::is_regular_file(libartPath))
            fail("Missing standalone ART runtime in Contents/Frameworks: " + libartPath.string());

        static constexpr const char* kBootJars[] = {
            "core-oj-hostdex.jar",      "core-libart-hostdex.jar", "okhttp-hostdex.jar",
            "bouncycastle-hostdex.jar", "wolfssljni-hostdex.jar",
        };
        std::string bootClasspath;
        for (const char* jar : kBootJars) {
            auto found = findFirstRegularFile(
                {resourcesDir / "boot" / jar, resourcesDir / jar, frameworksDir / jar});
            if (!found)
                fail(std::string("Missing ART boot jar in bundle Resources: ") + jar);
            if (!bootClasspath.empty())
                bootClasspath += ':';
            bootClasspath += found->string();
        }

        auto frameworkJar = findFirstRegularFile({resourcesDir / "shiraz-framework.jar",
                                                  resourcesDir / "boot" / "shiraz-framework.jar",
                                                  frameworksDir / "shiraz-framework.jar"});
        if (!frameworkJar)
            fail("Missing shiraz-framework.jar in bundle Resources");

        auto legacyHttpJar =
            findFirstRegularFile({resourcesDir / "shiraz-legacy-http.jar",
                                  resourcesDir / "boot" / "shiraz-legacy-http.jar"});
        auto frameworkRes =
            findFirstRegularFile({resourcesDir / "framework-res.apk",
                                  resourcesDir / "framework-res" / "framework-res.apk"});

        const AppPayload payload = discoverPayload(resourcesDir, bundleDir, opts.explicitApk);
        std::map<std::string, std::string> facts = loadLaunchProperties(payload.launchProperties);

        if (opts.diagnose) {
            std::cout << "SHIRAZ_MACOS_APP_LAUNCHER"
                      << " mode=" << payload.mode << " pthread_main_np=" << pthread_main_np()
                      << " bundle=" << bundleDir.string()
                      << " frameworks=" << frameworksDir.string()
                      << " resources=" << resourcesDir.string() << " libart=" << libartPath.string()
                      << " appdata=" << payload.appDataDir.string()
                      << " apk=" << payload.apkPath.string() << " package=" << facts["package"]
                      << " version=" << SHIRAZ_VERSION << "\n";
            return 0;
        }

        const char* homeEnv = std::getenv("HOME");
        if ((!homeEnv || !*homeEnv) && opts.explicitDataDir.empty())
            fail("HOME is unset and --data-dir was not provided");

        fs::path dataDir;
        fs::path workBase;
        if (!opts.explicitDataDir.empty()) {
            fs::path requested(opts.explicitDataDir);
            ensureDirectory(requested);
            dataDir = fs::weakly_canonical(requested);
            workBase = dataDir / ".shiraz-work";
        } else {
            fs::path homeDir = fs::weakly_canonical(fs::path(homeEnv));
            dataDir = homeDir / "Library" / "Application Support" / "Shiraz" / facts["package"];
            workBase = homeDir / "Library" / "Caches" / "Shiraz" / facts["package"];
        }

        const fs::path androidDataDir = workBase / "android-data";
        const fs::path cacheDir = workBase / "cache";
        const fs::path tmpDir = workBase / "tmp";
        const fs::path javaHomeDir = workBase / "home";
        ensureDirectory(dataDir);
        ensureDirectory(androidDataDir / "dalvik-cache");
        ensureDirectory(cacheDir);
        ensureDirectory(tmpDir);
        ensureDirectory(javaHomeDir);

        fs::path metadataFile = workBase / "application.properties";
        if (opts.runnerClass.empty()) {
            writeRuntimeApplicationProperties(metadataFile, payload.applicationProperties,
                                              facts["package"], payload.apkPath, dataDir);
        } else if (opts.runnerArgs.size() >= 9) {
            metadataFile = fs::path(opts.runnerArgs[8]);
        }

        std::string snapshotArg = "-";
        if (!opts.snapshot.empty()) {
            fs::path snapPath(opts.snapshot);
            if (snapPath.has_parent_path())
                ensureDirectory(snapPath.parent_path());
            snapshotArg = snapPath.is_absolute() ? snapPath.string()
                                                 : (fs::current_path() / snapPath).string();
        }

        setenv("ANDROID_ROOT", contentsDir.c_str(), 1);
        setenv("ANDROID_DATA", androidDataDir.c_str(), 1);
        setenv("XDG_CACHE_HOME", cacheDir.c_str(), 1);
        setenv("BOOTCLASSPATH", bootClasspath.c_str(), 1);
        setenv("SHIRAZ_LOCAL_SOCKET_DIR", tmpDir.c_str(), 0);

        const fs::path fontsDir = resourcesDir / "fonts";
        if (fs::is_directory(fontsDir)) {
            setenv("SHIRAZ_FONT_DIR", fontsDir.c_str(), 1);
            setenv("SHIRAZ_ANDROID_FONT_DIR", fontsDir.c_str(), 1);
        }
        const fs::path shareDir = resourcesDir / "share";
        if (fs::is_directory(shareDir))
            setenv("XDG_DATA_DIRS", shareDir.c_str(), 0);

        if (opts.headless) {
            setenv("SDL_VIDEODRIVER", "dummy", 1);
            setenv("SHIRAZ_RENDERER", "software", 1);
        } else if (fs::is_regular_file(frameworksDir / "libEGL.dylib") &&
                   fs::is_regular_file(frameworksDir / "libGLESv2.dylib")) {
            setenv("SDL_RENDER_DRIVER", "opengles2", 0);
            setenv("SDL_VIDEO_EGL_DRIVER", (frameworksDir / "libEGL.dylib").c_str(), 0);
            setenv("SDL_VIDEO_GL_DRIVER", (frameworksDir / "libGLESv2.dylib").c_str(), 0);
        }

        if (opts.guestLoader)
            setenv("SHIRAZ_GUEST_LOADER", "1", 1);
        if (opts.noNetwork) {
            setenv("SHIRAZ_OFFLINE", "1", 1);
            if (!opts.noSandbox)
                applyNoNetworkSandbox();
        }

        if (chdir(dataDir.c_str()) != 0)
            fail(errorMessage("enter app data directory"));

        void* libart = dlopen("@rpath/libart.so", RTLD_NOW | RTLD_NODELETE);
        if (!libart)
            libart = dlopen(libartPath.c_str(), RTLD_NOW | RTLD_NODELETE);
        if (!libart) {
            const char* dlErr = dlerror();
            fail(std::string("Cannot load standalone ART (libart.so): ") +
                 (dlErr ? dlErr : "unknown error"));
        }

        using CreateJavaVmFn = jint (*)(JavaVM**, JNIEnv**, void*);
        auto createJavaVm = reinterpret_cast<CreateJavaVmFn>(dlsym(libart, "JNI_CreateJavaVM"));
        if (!createJavaVm)
            fail("Cannot resolve JNI_CreateJavaVM in libart.so");

        std::string classPath = frameworkJar->string() + ":" + payload.apkPath.string();
        if (legacyHttpJar)
            classPath += ":" + legacyHttpJar->string();

        std::vector<std::string> optionStrings = {
            "-Xbootclasspath:" + bootClasspath,
            "-Xnoimage-dex2oat",
            "-Xint",
            "-Xusejit:false",
            "-Xcheck:jni",
            "-Dlog.tag=INFO",
            "-Djava.library.path=" + frameworksDir.string(),
            "-Djava.class.path=" + classPath,
            "-Dshiraz.speechData=" +
                (fs::is_directory(shareDir) ? shareDir : resourcesDir).string(),
            "-Djava.io.tmpdir=" + tmpDir.string(),
            "-Duser.home=" + javaHomeDir.string(),
            "-Dshiraz.host.os=darwin",
            std::string("-Dshiraz.runtime.version=") + SHIRAZ_VERSION,
            "-Dshiraz.app.apk=" + payload.apkPath.string(),
            "-Dshiraz.selfLauncher=" + exe.string(),
        };
        if (frameworkRes)
            optionStrings.push_back("-Dshiraz.frameworkResources=" + frameworkRes->string());
        if (opts.noNetwork)
            optionStrings.push_back("-Dshiraz.offline=true");

        std::vector<JavaVMOption> options;
        options.reserve(optionStrings.size());
        for (const std::string& text : optionStrings) {
            JavaVMOption opt{};
            opt.optionString = const_cast<char*>(text.c_str());
            opt.extraInfo = nullptr;
            options.push_back(opt);
        }

        JavaVMInitArgs vmArgs{};
        vmArgs.version = JNI_VERSION_1_6;
        vmArgs.nOptions = static_cast<jint>(options.size());
        vmArgs.options = options.data();
        vmArgs.ignoreUnrecognized = JNI_FALSE;

        JavaVM* vm = nullptr;
        JNIEnv* env = nullptr;
        const jint vmStatus = createJavaVm(&vm, &env, &vmArgs);
        if (vmStatus != JNI_OK || !vm || !env)
            fail("JNI_CreateJavaVM failed with code " + std::to_string(vmStatus));

        int exitCode = 0;
        std::string entryClassName = "shiraz/runtime/ActivityRunner";
        if (!opts.runnerClass.empty()) {
            entryClassName = opts.runnerClass;
            std::replace(entryClassName.begin(), entryClassName.end(), '.', '/');
        }
        jclass runnerClass = env->FindClass(entryClassName.c_str());
        jclass stringClass = env->FindClass("java/lang/String");
        if (!runnerClass || !stringClass) {
            if (env->ExceptionCheck()) {
                env->ExceptionDescribe();
                env->ExceptionClear();
            }
            vm->DestroyJavaVM();
            fail("Cannot locate entry class in bundle classpath: " + entryClassName);
        }
        jmethodID mainMethod =
            env->GetStaticMethodID(runnerClass, "main", "([Ljava/lang/String;)V");
        if (!mainMethod) {
            if (env->ExceptionCheck()) {
                env->ExceptionDescribe();
                env->ExceptionClear();
            }
            vm->DestroyJavaVM();
            fail("Cannot resolve main(String[]) on " + entryClassName);
        }

        const std::vector<std::string> appArgs =
            opts.runnerClass.empty()
                ? std::vector<std::string>{
                      facts["package"],
                      facts["application"],
                      facts["activity"],
                      std::to_string(opts.width),
                      std::to_string(opts.height),
                      std::to_string(opts.frames),
                      dataDir.string(),
                      snapshotArg,
                      metadataFile.string(),
                  }
                : opts.runnerArgs;
        jobjectArray jargs =
            env->NewObjectArray(static_cast<jsize>(appArgs.size()), stringClass, nullptr);
        if (!jargs) {
            vm->DestroyJavaVM();
            fail("Cannot allocate ActivityRunner argument array");
        }
        for (std::size_t idx = 0; idx < appArgs.size(); ++idx) {
            jstring s = env->NewStringUTF(appArgs[idx].c_str());
            if (!s) {
                vm->DestroyJavaVM();
                fail("Cannot allocate JNI argument string");
            }
            env->SetObjectArrayElement(jargs, static_cast<jsize>(idx), s);
            env->DeleteLocalRef(s);
        }

        env->CallStaticVoidMethod(runnerClass, mainMethod, jargs);
        if (env->ExceptionCheck()) {
            env->ExceptionDescribe();
            env->ExceptionClear();
            exitCode = 1;
        }
        env->DeleteLocalRef(jargs);
        vm->DestroyJavaVM();
        return exitCode;
    } catch (const std::exception& err) {
        std::cerr << "Shiraz macOS launcher: " << err.what() << "\n";
        return 1;
    }
}
