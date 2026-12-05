// SPDX-License-Identifier: GPL-3.0-only
#if defined(__APPLE__)
#include "shiraz/darwin/guest/properties.hpp"
#include "shiraz/darwin/guest/admission_domain.hpp"
#include <algorithm>
#include <cerrno>
#include <cstddef>
#include <cstring>
#include <unordered_map>
namespace shiraz::guest {
namespace {
struct GuestPropInfo {
    uint32_t serial;
    char value[92];
    char name[128];
};
static_assert(offsetof(GuestPropInfo, serial) == 0, "Bionic prop_info serial offset");
static_assert(offsetof(GuestPropInfo, value) == 4, "Bionic prop_info value offset");
static_assert(offsetof(GuestPropInfo, name) == 96, "Bionic prop_info name offset");
struct GuestPropStore {
    std::vector<GuestPropInfo> infos;
    std::vector<std::string> names;
    std::vector<std::string> values;
    std::unordered_map<std::string, size_t> by_name;
    size_t index_of(const void* handle) const {
        if (!handle || infos.empty())
            return SIZE_MAX;
        const uintptr_t p = reinterpret_cast<uintptr_t>(handle);
        const uintptr_t base = reinterpret_cast<uintptr_t>(infos.data());
        const uintptr_t end = base + infos.size() * sizeof(GuestPropInfo);
        if (p < base || p >= end || ((p - base) % sizeof(GuestPropInfo)) != 0)
            return SIZE_MAX;
        return static_cast<size_t>((p - base) / sizeof(GuestPropInfo));
    }
};
} // namespace
PropertyMap api27_properties() {
    // Matches java/android/os/Build.java's nominal API-27 profile. This is
    // compatibility metadata, not a claim that all API-27 features exist.
    return {{"ro.build.version.sdk", "27"},
            {"ro.build.version.preview_sdk", "0"},
            {"ro.build.version.release", "8.1"},
            {"ro.build.version.codename", "REL"},
            {"ro.product.cpu.abi", "arm64-v8a"},
            {"ro.product.cpu.abilist", "arm64-v8a"},
            {"ro.product.cpu.abilist64", "arm64-v8a"},
            {"ro.product.cpu.abilist32", ""}};
}
std::vector<ProviderExport> property_exports(PropertyMap properties,
                                             std::function<bool(const void*)> validate) {
    if (properties.size() > 4096)
        throw ElfError("guest property count limit");
    for (const auto& entry : properties)
        if (entry.first.empty() || entry.first.size() >= 4096 ||
            entry.first.find('\0') != std::string::npos || entry.second.size() >= 92 ||
            entry.second.find('\0') != std::string::npos)
            throw ElfError("invalid guest property name/value");
    auto store = std::make_shared<GuestPropStore>();
    store->infos.reserve(properties.size());
    store->names.reserve(properties.size());
    store->values.reserve(properties.size());
    for (const auto& entry : properties) {
        GuestPropInfo info{};
        info.serial = (static_cast<uint32_t>(entry.second.size()) << 24) | 1u;
        std::memcpy(info.value, entry.second.data(), entry.second.size());
        const size_t nlen = std::min<size_t>(sizeof(info.name) - 1, entry.first.size());
        std::memcpy(info.name, entry.first.data(), nlen);
        const size_t idx = store->infos.size();
        store->infos.push_back(info);
        store->names.push_back(entry.first);
        store->values.push_back(entry.second);
        store->by_name.emplace(entry.first, idx);
    }
    auto const_store = std::shared_ptr<const GuestPropStore>(std::move(store));
    void* entry = closure([const_store](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const char* name = cursor.read<const char*>();
        char* output = cursor.read<char*>();
        HostErrno preserve;
        // Bionic requires a PROP_VALUE_MAX-byte output. Missing properties return
        // an empty string and zero; no host environment is consulted.
        if (!name || !output || strnlen(name, 4096) == 4096) {
            if (output)
                output[0] = 0;
            return_value(capture, -1);
            return;
        }
        auto found = const_store->by_name.find(name);
        if (found == const_store->by_name.end()) {
            output[0] = 0;
            return_value(capture, 0);
            return;
        }
        const std::string& val = const_store->values[found->second];
        std::memcpy(output, val.c_str(), val.size() + 1);
        return_value(capture, int(val.size()));
    });
    auto nth = closure([const_store](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        unsigned index = cursor.read<unsigned>();
        if (index >= const_store->infos.size()) {
            return_value(capture, uintptr_t(0));
            return;
        }
        return_value(capture, reinterpret_cast<uintptr_t>(&const_store->infos[index]));
    });
    auto read = closure([const_store](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const void* handle = cursor.read<const void*>();
        char* name = cursor.read<char*>();
        char* value = cursor.read<char*>();
        HostErrno preserve;
        const size_t idx = const_store->index_of(handle);
        if (idx == SIZE_MAX || !value) {
            *guest_errno_location() = errno_to_guest(EINVAL);
            return_value(capture, -1);
            return;
        }
        if (name) {
            const std::string& prop_name = const_store->names[idx];
            size_t length = std::min(size_t(31), prop_name.size());
            std::memcpy(name, prop_name.data(), length);
            name[length] = 0;
        }
        const std::string& val = const_store->values[idx];
        std::memcpy(value, val.c_str(), val.size() + 1);
        return_value(capture, int(val.size()));
    });
    auto foreach = closure([const_store, validate](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        void* callback = cursor.read<void*>();
        void* cookie = cursor.read<void*>();
        HostErrno preserve;
        if (!callback || !validate || !validate(callback)) {
            *guest_errno_location() = errno_to_guest(EINVAL);
            return_value(capture, -1);
            return;
        }
        try {
            auto domain = AdmissionDomain::current_invocation();
            for (const auto& item : const_store->infos) {
                std::vector<Argument> args{
                    Argument::integer(reinterpret_cast<uintptr_t>(&item), ArgumentType::Int64),
                    Argument::integer(reinterpret_cast<uintptr_t>(cookie), ArgumentType::Int64)};
                if (domain)
                    (void)invoke_admitted(domain, callback, args);
                else
                    (void)invoke(callback, args);
            }
            return_value(capture, 0);
        } catch (...) {
            *guest_errno_location() = errno_to_guest(EINVAL);
            return_value(capture, -1);
        }
    });
    auto read_callback = closure([const_store, validate = std::move(validate)](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const void* handle = cursor.read<const void*>();
        void* callback = cursor.read<void*>();
        void* cookie = cursor.read<void*>();
        HostErrno preserve;
        const size_t idx = const_store->index_of(handle);
        if (idx == SIZE_MAX || !callback || !validate || !validate(callback))
            return;
        try {
            auto domain = AdmissionDomain::current_invocation();
            std::vector<Argument> args{
                Argument::integer(reinterpret_cast<uintptr_t>(cookie), ArgumentType::Int64),
                Argument::integer(reinterpret_cast<uintptr_t>(const_store->names[idx].c_str()),
                                  ArgumentType::Int64),
                Argument::integer(reinterpret_cast<uintptr_t>(const_store->values[idx].c_str()),
                                  ArgumentType::Int64),
                Argument::integer(const_store->infos[idx].serial, ArgumentType::Int32)};
            if (domain)
                (void)invoke_admitted(domain, callback, args);
            else
                (void)invoke(callback, args);
        } catch (...) {
        }
    });
    auto init_fn = closure([](Capture& capture) { return_value(capture, 0); });
    auto find_fn = closure([const_store](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const char* name = cursor.read<const char*>();
        HostErrno preserve;
        if (!name || strnlen(name, 4096) == 4096) {
            return_value(capture, uintptr_t(0));
            return;
        }
        auto found = const_store->by_name.find(name);
        if (found == const_store->by_name.end()) {
            return_value(capture, uintptr_t(0));
            return;
        }
        return_value(capture, reinterpret_cast<uintptr_t>(&const_store->infos[found->second]));
    });
    auto serial_fn = closure([const_store](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const void* handle = cursor.read<const void*>();
        const size_t idx = const_store->index_of(handle);
        return_value(capture, idx == SIZE_MAX ? uint32_t(0) : const_store->infos[idx].serial);
    });
    auto area_serial_fn = closure([](Capture& capture) { return_value(capture, uint32_t(1)); });
    auto set_fn = closure([](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        (void)cursor.read<const char*>();
        (void)cursor.read<const char*>();
        *guest_errno_location() = errno_to_guest(EACCES);
        return_value(capture, -1);
    });
    return {{"__system_property_get", "LIBC", reinterpret_cast<uintptr_t>(entry),
             SymbolKind::Function, "properties/explicit-api-profile", false},
            {"__system_property_find_nth", "LIBC", reinterpret_cast<uintptr_t>(nth),
             SymbolKind::Function, "properties/opaque-index", false},
            {"__system_property_read", "LIBC", reinterpret_cast<uintptr_t>(read),
             SymbolKind::Function, "properties/opaque-read", false},
            {"__system_property_foreach", "LIBC", reinterpret_cast<uintptr_t>(foreach),
             SymbolKind::Function, "properties/validated-callback", false},
            {"__system_property_read_callback", "LIBC", reinterpret_cast<uintptr_t>(read_callback),
             SymbolKind::Function, "properties/validated-callback", false},
            {"__system_properties_init", "LIBC", reinterpret_cast<uintptr_t>(init_fn),
             SymbolKind::Function, "properties/init", false},
            {"__system_property_find", "LIBC", reinterpret_cast<uintptr_t>(find_fn),
             SymbolKind::Function, "properties/find", false},
            {"__system_property_serial", "LIBC", reinterpret_cast<uintptr_t>(serial_fn),
             SymbolKind::Function, "properties/serial", false},
            {"__system_property_area_serial", "LIBC", reinterpret_cast<uintptr_t>(area_serial_fn),
             SymbolKind::Function, "properties/area-serial", false},
            {"__system_property_set", "LIBC", reinterpret_cast<uintptr_t>(set_fn),
             SymbolKind::Function, "properties/read-only", false}};
}
} // namespace shiraz::guest
#else
#include "shiraz/darwin/guest/properties.hpp"
#include "shiraz/darwin/guest/admission_domain.hpp"
#include <algorithm>
namespace shiraz::guest {
PropertyMap api27_properties() {
    // Matches java/android/os/Build.java's nominal API-27 profile. This is
    // compatibility metadata, not a claim that all API-27 features exist.
    return {{"ro.build.version.sdk", "27"},
            {"ro.build.version.preview_sdk", "0"},
            {"ro.build.version.release", "8.1"},
            {"ro.build.version.codename", "REL"},
            {"ro.product.cpu.abi", "arm64-v8a"},
            {"ro.product.cpu.abilist", "arm64-v8a"},
            {"ro.product.cpu.abilist64", "arm64-v8a"},
            {"ro.product.cpu.abilist32", ""}};
}
std::vector<ProviderExport> property_exports(PropertyMap properties,
                                             std::function<bool(const void*)> validate) {
    if (properties.size() > 4096)
        throw ElfError("guest property count limit");
    for (const auto& entry : properties)
        if (entry.first.empty() || entry.first.size() >= 4096 ||
            entry.first.find('\0') != std::string::npos || entry.second.size() >= 92 ||
            entry.second.find('\0') != std::string::npos)
            throw ElfError("invalid guest property name/value");
    auto values = std::make_shared<const PropertyMap>(std::move(properties));
    void* entry = closure([values](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const char* name = cursor.read<const char*>();
        char* output = cursor.read<char*>();
        HostErrno preserve;
        // Bionic requires a PROP_VALUE_MAX-byte output. Missing properties return
        // an empty string and zero; no host environment is consulted.
        if (!name || !output || strnlen(name, 4096) == 4096) {
            if (output)
                output[0] = 0;
            return_value(capture, -1);
            return;
        }
        auto found = values->find(name);
        if (found == values->end()) {
            output[0] = 0;
            return_value(capture, 0);
            return;
        }
        std::memcpy(output, found->second.c_str(), found->second.size() + 1);
        return_value(capture, int(found->second.size()));
    });
    auto nth = closure([values](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        unsigned index = cursor.read<unsigned>();
        auto it = values->begin();
        if (index >= values->size()) {
            return_value(capture, uintptr_t(0));
            return;
        }
        std::advance(it, index);
        return_value(capture, reinterpret_cast<uintptr_t>(&*it));
    });
    auto read = closure([values](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const void* handle = cursor.read<const void*>();
        char* name = cursor.read<char*>();
        char* value = cursor.read<char*>();
        HostErrno preserve;
        auto it = std::find_if(values->begin(), values->end(),
                               [&](const auto& item) { return &item == handle; });
        if (it == values->end() || !value) {
            *guest_errno_location() = errno_to_guest(EINVAL);
            return_value(capture, -1);
            return;
        }
        if (name) {
            size_t length = std::min(size_t(31), it->first.size());
            std::memcpy(name, it->first.data(), length);
            name[length] = 0;
        }
        std::memcpy(value, it->second.c_str(), it->second.size() + 1);
        return_value(capture, int(it->second.size()));
    });
    auto foreach = closure([values, validate](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        void* callback = cursor.read<void*>();
        void* cookie = cursor.read<void*>();
        HostErrno preserve;
        if (!callback || !validate || !validate(callback)) {
            *guest_errno_location() = errno_to_guest(EINVAL);
            return_value(capture, -1);
            return;
        }
        try {
            auto domain = AdmissionDomain::current_invocation();
            for (const auto& item : *values) {
                std::vector<Argument> args{
                    Argument::integer(reinterpret_cast<uintptr_t>(&item), ArgumentType::Int64),
                    Argument::integer(reinterpret_cast<uintptr_t>(cookie), ArgumentType::Int64)};
                if (domain)
                    (void)invoke_admitted(domain, callback, args);
                else
                    (void)invoke(callback, args);
            }
            return_value(capture, 0);
        } catch (...) {
            *guest_errno_location() = errno_to_guest(EINVAL);
            return_value(capture, -1);
        }
    });
    auto read_callback = closure([values, validate = std::move(validate)](Capture& capture) {
        CallCursor cursor(capture, Convention::Aapcs64);
        const void* handle = cursor.read<const void*>();
        void* callback = cursor.read<void*>();
        void* cookie = cursor.read<void*>();
        HostErrno preserve;
        auto it = std::find_if(values->begin(), values->end(),
                               [&](const auto& item) { return &item == handle; });
        if (it == values->end() || !callback || !validate || !validate(callback))
            return;
        try {
            auto domain = AdmissionDomain::current_invocation();
            std::vector<Argument> args{
                Argument::integer(reinterpret_cast<uintptr_t>(cookie), ArgumentType::Int64),
                Argument::integer(reinterpret_cast<uintptr_t>(it->first.c_str()),
                                  ArgumentType::Int64),
                Argument::integer(reinterpret_cast<uintptr_t>(it->second.c_str()),
                                  ArgumentType::Int64),
                Argument::integer(0, ArgumentType::Int32)};
            if (domain)
                (void)invoke_admitted(domain, callback, args);
            else
                (void)invoke(callback, args);
        } catch (...) {
        }
    });
    return {{"__system_property_get", "LIBC", reinterpret_cast<uintptr_t>(entry),
             SymbolKind::Function, "properties/explicit-api-profile", false},
            {"__system_property_find_nth", "LIBC", reinterpret_cast<uintptr_t>(nth),
             SymbolKind::Function, "properties/opaque-index", false},
            {"__system_property_read", "LIBC", reinterpret_cast<uintptr_t>(read),
             SymbolKind::Function, "properties/opaque-read", false},
            {"__system_property_foreach", "LIBC", reinterpret_cast<uintptr_t>(foreach),
             SymbolKind::Function, "properties/validated-callback", false},
            {"__system_property_read_callback", "LIBC", reinterpret_cast<uintptr_t>(read_callback),
             SymbolKind::Function, "properties/validated-callback", false}};
}
} // namespace shiraz::guest
#endif
