// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/properties.hpp"
#include <cstdio>
#include <stdexcept>
using namespace shiraz::guest;
static void require(bool value, const char* message) {
    if (!value)
        throw std::runtime_error(message);
}
int main() {
    try {
        auto exports = property_exports(api27_properties());
        void* entry = reinterpret_cast<void*>(exports.at(0).address);
        char output[96];
        auto get = [&](const char* name) {
            std::memset(output, 0x7a, sizeof(output));
            return int(int32_t(invoke(entry, {Argument::integer(reinterpret_cast<uintptr_t>(name),
                                                                ArgumentType::Int64),
                                              Argument::integer(reinterpret_cast<uintptr_t>(output),
                                                                ArgumentType::Int64)})
                                   .result_integers[0]));
        };
        errno = EBUSY;
        *guest_errno_location() = 73;
        require(get("ro.build.version.sdk") == 2 && !std::strcmp(output, "27"),
                "nominal SDK profile");
        require(get("ro.product.cpu.abi") == 9 && !std::strcmp(output, "arm64-v8a"),
                "actual guest ABI");
        require(get("no.such.property") == 0 && output[0] == 0 && output[1] == 0x7a,
                "missing property semantics");
        require(errno == EBUSY && *guest_errno_location() == 73, "property lookup preserves errno");
        auto address = [&](const char* name) {
            for (const auto& item : exports)
                if (item.name == name)
                    return reinterpret_cast<void*>(item.address);
            throw std::runtime_error("missing property export");
        };
        auto number = [](uintptr_t value) { return Argument::integer(value, ArgumentType::Int64); };
        auto nth = address("__system_property_find_nth");
        auto read = address("__system_property_read");
        auto handle = invoke(nth, {Argument::integer(0)}).result_integers[0];
        require(handle && !invoke(nth, {Argument::integer(9999)}).result_integers[0],
                "bounded opaque enumeration");
        char name[32]{};
        auto length = invoke(read, {number(handle), number(reinterpret_cast<uintptr_t>(name)),
                                    number(reinterpret_cast<uintptr_t>(output))})
                          .result_integers[0];
        auto expected_values = api27_properties();
        auto expected = expected_values.begin();
        require(std::strcmp(name, expected->first.c_str()) == 0 &&
                    std::strcmp(output, expected->second.c_str()) == 0 &&
                    length == expected->second.size(),
                "opaque property read");
        auto invalid = invoke(read, {number(1), number(reinterpret_cast<uintptr_t>(name)),
                                     number(reinterpret_cast<uintptr_t>(output))})
                           .result_integers[0];
        require(int32_t(invalid) == -1 && *guest_errno_location() == 22,
                "foreign property handle rejected");
        void* callback = nullptr;
        unsigned visited = 0;
        void* cookie = &visited;
        callback = closure([&](Capture& capture) {
            CallCursor cursor(capture, Convention::Aapcs64);
            auto property = cursor.read<uintptr_t>();
            auto supplied = cursor.read<void*>();
            if (property && supplied == cookie)
                ++visited;
        });
        auto enumerable =
            property_exports(api27_properties(), [&](const void* p) { return p == callback; });
        void* foreach = reinterpret_cast<void*>(enumerable.at(3).address);
        require(!invoke(foreach, {number(reinterpret_cast<uintptr_t>(callback)),
                                  number(reinterpret_cast<uintptr_t>(cookie))})
                        .result_integers[0] &&
                    visited == api27_properties().size(),
                "validated callback visits every property");
        require(int32_t(invoke(foreach, {number(1), number(0)}).result_integers[0]) == -1 &&
                    *guest_errno_location() == 22 && visited == api27_properties().size(),
                "foreign callback rejected");
        void* read_cb = nullptr;
        std::string read_cb_name;
        std::string read_cb_value;
        uint32_t read_cb_serial = 99;
        unsigned read_cb_calls = 0;
        void* read_cb_cookie = &read_cb_calls;
        read_cb = closure([&](Capture& capture) {
            CallCursor cursor(capture, Convention::Aapcs64);
            auto* supplied = cursor.read<void*>();
            auto* prop_name = cursor.read<const char*>();
            auto* prop_val = cursor.read<const char*>();
            auto serial = cursor.read<uint32_t>();
            if (supplied == read_cb_cookie && prop_name && prop_val) {
                read_cb_name = prop_name;
                read_cb_value = prop_val;
                read_cb_serial = serial;
                ++read_cb_calls;
            }
        });
        auto readable =
            property_exports(api27_properties(), [&](const void* p) { return p == read_cb; });
        void* readable_nth = reinterpret_cast<void*>(readable.at(1).address);
        void* read_callback_fn = reinterpret_cast<void*>(readable.at(4).address);
        auto readable_handle = invoke(readable_nth, {Argument::integer(0)}).result_integers[0];
        errno = EBUSY;
        *guest_errno_location() = 73;
        invoke(read_callback_fn,
               {number(readable_handle), number(reinterpret_cast<uintptr_t>(read_cb)),
                number(reinterpret_cast<uintptr_t>(read_cb_cookie))});
#if defined(__APPLE__)
        const uint32_t expected_serial = (uint32_t(expected->second.size()) << 24) | 1u;
        require(read_cb_calls == 1 && read_cb_name == expected->first &&
                    read_cb_value == expected->second && read_cb_serial == expected_serial &&
                    errno == EBUSY && *guest_errno_location() == 73,
                "__system_property_read_callback delivers name/value/serial");
#else
        require(read_cb_calls == 1 && read_cb_name == expected->first &&
                    read_cb_value == expected->second && read_cb_serial == 0 && errno == EBUSY &&
                    *guest_errno_location() == 73,
                "__system_property_read_callback delivers name/value/serial");
#endif
        invoke(read_callback_fn, {number(1), number(reinterpret_cast<uintptr_t>(read_cb)),
                                  number(reinterpret_cast<uintptr_t>(read_cb_cookie))});
        invoke(read_callback_fn, {number(readable_handle), number(1),
                                  number(reinterpret_cast<uintptr_t>(read_cb_cookie))});
        require(read_cb_calls == 1,
                "__system_property_read_callback ignores invalid handle or unvalidated callback");
        auto long_name = property_exports({{std::string(50, 'n'), "value"}});
        auto long_handle =
            invoke(reinterpret_cast<void*>(long_name.at(1).address), {Argument::integer(0)})
                .result_integers[0];
        std::memset(name, '?', sizeof(name));
        require(invoke(reinterpret_cast<void*>(long_name.at(2).address),
                       {number(long_handle), number(reinterpret_cast<uintptr_t>(name)),
                        number(reinterpret_cast<uintptr_t>(output))})
                            .result_integers[0] == 5 &&
                    std::strlen(name) == 31 && name[31] == 0,
                "legacy property name truncation");
        auto custom = property_exports({{"bounded", std::string(91, 'a')}});
        auto result =
            invoke(reinterpret_cast<void*>(custom.at(0).address),
                   {Argument::integer(reinterpret_cast<uintptr_t>("bounded"), ArgumentType::Int64),
                    Argument::integer(reinterpret_cast<uintptr_t>(output), ArgumentType::Int64)});
        require(result.result_integers[0] == 91 && output[91] == 0 && output[92] == 0x7a,
                "PROP_VALUE_MAX boundary");
        unsigned rejected = 0;
        for (auto values : {PropertyMap{{"", "bad"}}, PropertyMap{{"x", std::string(92, 'x')}},
                            PropertyMap{{"x", std::string("a\0b", 3)}}}) {
            try {
                property_exports(std::move(values));
            } catch (const ElfError&) {
                ++rejected;
            }
        }
        require(rejected == 3, "invalid property namespaces rejected");
#if defined(__APPLE__)
        auto init_fn = address("__system_properties_init");
        auto find_fn = address("__system_property_find");
        auto serial_fn = address("__system_property_serial");
        auto area_serial_fn = address("__system_property_area_serial");
        auto set_fn = address("__system_property_set");
        require(exports.size() == 10, "all 10 __system_property_* symbols exported");
        require(invoke(init_fn, {}).result_integers[0] == 0, "__system_properties_init returns 0");
        auto pi_sdk = invoke(find_fn, {number(reinterpret_cast<uintptr_t>("ro.build.version.sdk"))})
                          .result_integers[0];
        require(pi_sdk != 0, "__system_property_find locates existing property");
        require(invoke(find_fn, {number(reinterpret_cast<uintptr_t>("no.such.property"))})
                        .result_integers[0] == 0,
                "__system_property_find returns null for missing property");
        require(invoke(find_fn, {number(0)}).result_integers[0] == 0,
                "__system_property_find returns null for null pointer");
        // Verify Bionic prop_info struct layout directly in guest-visible memory.
        const auto* pi_bytes = reinterpret_cast<const uint8_t*>(pi_sdk);
        uint32_t mem_serial = 0;
        std::memcpy(&mem_serial, pi_bytes, sizeof(mem_serial));
        require(mem_serial == ((uint32_t(2) << 24) | 1u), "Bionic prop_info serial at offset 0");
        require(std::strcmp(reinterpret_cast<const char*>(pi_bytes + 4), "27") == 0,
                "Bionic prop_info value at offset 4");
        require(std::strcmp(reinterpret_cast<const char*>(pi_bytes + 96), "ro.build.version.sdk") ==
                    0,
                "Bionic prop_info name at offset 96");
        require(uint32_t(invoke(serial_fn, {number(pi_sdk)}).result_integers[0]) == mem_serial,
                "__system_property_serial matches prop_info serial");
        require(uint32_t(invoke(serial_fn, {number(1)}).result_integers[0]) == 0,
                "__system_property_serial rejects invalid handle");
        require(uint32_t(invoke(area_serial_fn, {}).result_integers[0]) == 1u,
                "__system_property_area_serial returns monotonic nonzero serial");
        auto set_rc = invoke(set_fn, {number(reinterpret_cast<uintptr_t>("ro.test")),
                                      number(reinterpret_cast<uintptr_t>("val"))})
                          .result_integers[0];
        require(int32_t(set_rc) == -1 && *guest_errno_location() == errno_to_guest(EACCES),
                "__system_property_set denies writes with EACCES");
#endif
        std::puts("M5_PROPERTIES_PASS profile=27 guest_abi=arm64-v8a missing=empty length=91 "
                  "rejected=3 errno_preserved=1");
    } catch (const std::exception& error) {
        std::fprintf(stderr, "properties-probe: %s\n", error.what());
        return 1;
    }
}
