SHELL := /bin/sh
.DEFAULT_GOAL := all
CXX ?= c++
JAVA ?= java
JAVA_HOME ?= $(shell javac_path=$$(command -v javac) && dirname "$$(dirname "$$(readlink -f "$$javac_path")")")
JNI_CFLAGS = -I$(JAVA_HOME)/include -I$(JAVA_HOME)/include/linux
CPPFLAGS += -Iinclude -Ibuild
CXXFLAGS ?= -O2 -g
CXXFLAGS += -std=c++17 -Wall -Wextra -Wpedantic -Werror
export MSG
export PYTHONPATH := $(CURDIR)/src
export PKG_CONFIG_PATH := $(CURDIR)/.local/lib/pkgconfig:$(CURDIR)/.local/lib64/pkgconfig:$(PKG_CONFIG_PATH)
SDL_LOCAL_LIBRARY := $(wildcard .local/lib/libSDL2.a) build/libshiraz-gpu.so
SDL_CFLAGS = $(shell .local/bin/sdl2-config --cflags 2>/dev/null || pkg-config --cflags sdl2 2>/dev/null)
SDL_LIBS = $(shell .local/bin/sdl2-config --libs 2>/dev/null || pkg-config --static --libs sdl2 2>/dev/null) -Lbuild -lshiraz-gpu -Wl,-rpath,'$$ORIGIN'

.PHONY: framework apk-fixture apk-smoke runtime-aot-smoke runtime-jni-smoke jni-smoke runtime-smoke runtime-sources runtime-bridges runtime-art commit all build test check hooks version inspect plan run preview smoke clean deps context
commit:
	python3 scripts/commit.py

all: build
build: build/libshiraz-host.so build/libshiraz-warm-pool.so build/shiraz-preview build/libandroid.so build/libandroid.so.0 build/libnativewindow.so build/libEGL.so.1 build/libEGL.so build/libGLESv3.so build/libvulkan.so build/libshiraz-jni.so build/shiraz-framework.jar
build/libandroid.so.0: build/libandroid.so
	ln -sfn libandroid.so $@
build/libnativewindow.so: build/libandroid.so
	ln -sfn libandroid.so $@
build/libEGL.so.1: build/libEGL_shim.so
	ln -sfn libEGL_shim.so $@
build/libEGL.so: build/libEGL_shim.so
	ln -sfn libEGL_shim.so $@
build/libGLESv3.so:
	@mkdir -p build
	@target=""; \
	for d in .local/lib .local/lib-nix "$$(pkg-config --variable=libdir glesv2 2>/dev/null)" /usr/lib /usr/lib64 /usr/lib/x86_64-linux-gnu /usr/lib/aarch64-linux-gnu; do \
		if [ -n "$$d" ] && [ -e "$$d/libGLESv2.so.2" ]; then target="$$(cd "$$d" && pwd)/libGLESv2.so.2"; break; fi; \
	done; \
	if [ -z "$$target" ]; then \
		p="$$($(CXX) -print-file-name=libGLESv2.so.2 2>/dev/null)"; \
		if [ -n "$$p" ] && [ "$$p" != "libGLESv2.so.2" ] && [ -e "$$p" ]; then target="$$p"; fi; \
	fi; \
	test -n "$$target" && test -e "$$target" || { echo 'libGLESv2.so.2 not found for build/libGLESv3.so'; exit 1; }; \
	ln -sfn "$$target" $@
build/version.hpp: VERSION
	@mkdir -p build
	@python3 -c 'from pathlib import Path; import json; v=Path("VERSION").read_text().strip(); Path("build/version.hpp").write_text("#define SHIRAZ_VERSION " + json.dumps(v) + "\n")'
build/shiraz-preview: native/main.cpp native/presentation.cpp native/linux/osk_dbus.inc include/shiraz/presentation.hpp include/shiraz/gamepad.hpp include/shiraz/keyboard.hpp include/shiraz/sdl_keyboard.hpp include/shiraz/live_input.hpp include/shiraz/pointer.hpp include/shiraz/compositor.hpp include/shiraz/native_window.h build/version.hpp build/libandroid.so $(SDL_LOCAL_LIBRARY)
	@pkg-config --exists sdl2 || { echo 'SDL2 missing. Run make deps (local source build), or install SDL2 development files.'; exit 1; }
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) native/main.cpp native/presentation.cpp -o $@ -Lbuild -landroid -Wl,-rpath,'$$ORIGIN' $(SDL_LIBS)
build/test-compositor: tests/compositor.cpp include/shiraz/compositor.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/compositor.cpp -o $@
build/libEGL_shim.so: native/egl_shim.cpp native/linux/egl_shim_dmabuf.inc include/shiraz/linux/window_queue.h include/shiraz/native_window.h include/shiraz/hardware_buffer.h build/libandroid.so
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -fPIC -shared -Wl,-z,defs native/egl_shim.cpp -o $@ -Lbuild -landroid -lGLESv2 -ldl -Wl,-rpath,'$$ORIGIN'
build/test-egl-window: tests/egl_window.cpp build/libandroid.so build/libEGL_shim.so include/shiraz/native_window.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/egl_window.cpp -o $@ -Lbuild -landroid -lEGL_shim -lGLESv2 -Wl,-rpath,'$$ORIGIN' -pthread
build/test-linux-zero-copy: tests/native/linux_zero_copy.cpp build/libandroid.so build/libEGL_shim.so include/shiraz/linux/window_queue.h include/shiraz/native_window.h include/shiraz/hardware_buffer.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) tests/native/linux_zero_copy.cpp -o $@ -Lbuild -landroid -lEGL_shim -lGLESv2 -Wl,-rpath,'$$ORIGIN' -pthread
.PHONY: linux-zero-copy-smoke
linux-zero-copy-smoke: build/test-linux-zero-copy
	SHIRAZ_EGL_ZERO_COPY=require ./build/test-linux-zero-copy
build/libandroid.so: native/native_window.cpp native/linux/window_queue.inc include/shiraz/linux/window_queue.h include/shiraz/window_queue_common.hpp include/shiraz/vsync_phase.hpp native/shared_frame.cpp native/from_surface.cpp native/surface_texture.cpp native/shared_memory.cpp native/hardware_buffer.cpp native/sync_fence.cpp native/image_reader.cpp native/media_crypto.cpp native/media_ndk.cpp native/system_fonts.cpp native/font_config.hpp native/looper.cpp native/choreographer.cpp native/sensors.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp native/trace.cpp native/ndk_configuration.cpp native/ndk_input.cpp native/ndk_native_activity.cpp native/ndk_assets.cpp native/ndk_surface_control.cpp native/ndk_imagedecoder.cpp native/ndk_system_services.cpp include/shiraz/shared_frame.hpp include/shiraz/native_window.h include/shiraz/hardware_buffer.h include/shiraz/window_frames.hpp include/shiraz/image_reader.h include/shiraz/media_crypto.h include/shiraz/ndk/configuration.h include/shiraz/ndk/input.h include/shiraz/ndk/native_activity.h include/shiraz/ndk/asset_manager.h include/shiraz/ndk/surface_control.h include/shiraz/ndk/imagedecoder.h include/shiraz/ndk/system_services.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(IMAGE_CFLAGS) -fPIC -shared -Wl,-z,defs native/native_window.cpp native/shared_frame.cpp native/from_surface.cpp native/surface_texture.cpp native/shared_memory.cpp native/hardware_buffer.cpp native/sync_fence.cpp native/image_reader.cpp native/media_crypto.cpp native/media_ndk.cpp native/system_fonts.cpp native/looper.cpp native/choreographer.cpp native/sensors.cpp native/backends/common/resource_lease.cpp native/trace.cpp native/ndk_configuration.cpp native/ndk_input.cpp native/ndk_native_activity.cpp native/ndk_assets.cpp native/ndk_surface_control.cpp native/ndk_imagedecoder.cpp native/ndk_system_services.cpp -o $@ -pthread -ldl -lgbm -lGLESv2 $(IMAGE_LIBS) $(shell pkg-config --cflags --libs fontconfig)

build/test-surface-lifetime: tests/native/surface_lifetime.cpp native/from_surface.cpp native/native_window.cpp native/shared_frame.cpp include/shiraz/native_window.h include/shiraz/shared_frame.hpp include/shiraz/window_frames.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) tests/native/surface_lifetime.cpp native/from_surface.cpp native/native_window.cpp native/shared_frame.cpp -o $@ -pthread -ldl -Wl,--wrap=dlopen,--wrap=dlsym,--wrap=dlclose

build/test-native-window: tests/native_window.cpp native/native_window.cpp native/shared_frame.cpp include/shiraz/shared_frame.hpp include/shiraz/window_frames.hpp include/shiraz/native_window.h include/shiraz/window_snapshot.hpp include/shiraz/compositor.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/native_window.cpp native/native_window.cpp native/shared_frame.cpp -o $@ -pthread

build/test-archive-path: tests/native/archive_path.cpp include/shiraz/archive_path.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/native/archive_path.cpp -o $@

test: build/test-surface-lifetime build/test-archive-path build/test-shared-memory build/test-compositor build/test-native-window build/test-pointer build/test-audio build/test-egl-window build/shiraz-app build/libshiraz-android-process.so build/libshiraz-android-fonts.so gles-smoke
	./build/test-surface-lifetime
	./build/test-archive-path
	./build/test-shared-memory
	./build/test-compositor
	./build/test-native-window
	./build/test-pointer
	./build/test-keyboard
	./build/test-audio
	./build/test-egl-window
	python3 -m unittest discover -s tests -v
check: test
	python3 scripts/version.py --check
	python3 scripts/commit_guard.py
hooks:
	git config --local core.hooksPath .githooks
.PHONY: init lint-tools lint lint-staged lint-ci lint-cpp
init: lint-tools
	$(MAKE) hooks
lint-tools:
	python3 scripts/init_lint.py
lint:
	python3 scripts/lint.py
lint-staged:
	python3 scripts/lint.py --staged
lint-ci:
	@test -n "$(BASE)" || { echo 'Usage: make lint-ci BASE=<comparison-commit>'; exit 1; }
	python3 scripts/lint.py --base "$(BASE)"
# Generate real compile_commands.json for the host build before running this.
COMPILE_DB ?= build
lint-cpp:
	@test -f "$(COMPILE_DB)/compile_commands.json" || { echo 'Missing compile_commands.json'; exit 1; }
	.local/lint/venv/bin/python .local/lint/venv/bin/run-clang-tidy.py -clang-tidy-binary "$(CURDIR)/.local/lint/venv/bin/clang-tidy" -p "$(COMPILE_DB)" '$(CURDIR)/(native|src|tests)/'
version:
	python3 -m shiraz --version
inspect:
	python3 -m shiraz inspect "$(APK)"
plan:
	python3 -m shiraz plan "$(APK)" --output build/app-plan.json
run:
	python3 -m shiraz run "$(APK)"
preview: build
	./build/shiraz-preview
smoke: build
	SDL_VIDEODRIVER=dummy SDL_RENDER_DRIVER=software ./build/shiraz-preview --frames 2 --snapshot build/preview.ppm
	./build/shiraz-preview --version
deps:
	python3 scripts/bootstrap_sdl.py
context:
	@test -d context/osmand/.git || git clone --depth 1 --filter=blob:none https://github.com/osmandapp/OsmAnd.git context/osmand
clean:
	rm -rf build

runtime-sources:
	python3 scripts/bootstrap_runtime.py sources
runtime-bridges:
	python3 scripts/bootstrap_runtime.py bridges
runtime-art:
	python3 scripts/bootstrap_runtime.py art

runtime-smoke:
	python3 scripts/art_smoke.py

.PHONY: interpreter-smoke
interpreter-smoke:
	python3 scripts/interpreter_smoke.py

.PHONY: interpreter-bench
interpreter-bench:
	python3 scripts/interpreter_bench.py --runs 5

build/libshiraz-jni.so: include/shiraz/window_snapshot.hpp native/jni_surface.cpp native/presentation.cpp native/linux/osk_dbus.inc include/shiraz/presentation.hpp include/shiraz/gamepad.hpp include/shiraz/keyboard.hpp include/shiraz/sdl_keyboard.hpp include/shiraz/live_input.hpp include/shiraz/pointer.hpp include/shiraz/compositor.hpp include/shiraz/native_window.h build/version.hpp build/libandroid.so $(SDL_LOCAL_LIBRARY)
	@pkg-config --exists sdl2
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/jni_surface.cpp native/presentation.cpp -o $@ -Lbuild -landroid -Wl,-rpath,'$$ORIGIN' $(SDL_LIBS)
jni-smoke: framework build/libshiraz-jni.so build/libshiraz-test-input.so
	mkdir -p build/jni-smoke/classes
	javac --release 8 -cp build/framework/classes -d build/jni-smoke/classes java/shiraz/runtime/NativeSurface.java tests/java/shiraz/NativeSurfaceSmoke.java
	SDL_VIDEODRIVER=dummy SDL_RENDER_DRIVER=software java -Xcheck:jni -Djava.library.path=build -cp build/jni-smoke/classes:build/framework/classes shiraz.NativeSurfaceSmoke

runtime-jni-smoke: framework build/libshiraz-jni.so build/libshiraz-test-input.so
	python3 scripts/art_smoke.py --program surface

.PHONY: runtime-relocation-smoke
runtime-relocation-smoke: build/runtime-network.stamp
	python3 scripts/art_relocation_smoke.py

runtime-aot-smoke: framework build/libshiraz-jni.so build/libshiraz-test-input.so
	python3 scripts/art_smoke.py --aot
	python3 scripts/art_smoke.py --program surface --aot

framework: build/shiraz-framework.jar
build/shiraz-framework.jar: $(shell rg --files java optional-java/icu-inner-overlay -g '*.java') src/shiraz/android_attributes.py scripts/build_framework.py scripts/bootstrap_maps.py scripts/bootstrap_zxing.py scripts/pinned_source.py rust/crates/services/shiraz-play-services/services.json VERSION
	python3 scripts/build_framework.py

.PHONY: map-deps zxing-deps
map-deps:
	python3 scripts/bootstrap_maps.py

zxing-deps:
	python3 scripts/bootstrap_zxing.py
apk-fixture: build/apk-fixture/fixture.apk
build/apk-fixture/fixture.apk: $(shell rg --files tests/apk) scripts/build_apk_fixture.py scripts/fixture_images.py
	python3 scripts/build_apk_fixture.py
apk-smoke: build framework apk-fixture
	python3 scripts/apk_smoke.py

.PHONY: presentation-smoke
build/test-presentation: tests/presentation.cpp native/presentation.cpp native/linux/osk_dbus.inc include/shiraz/presentation.hpp include/shiraz/gamepad.hpp include/shiraz/keyboard.hpp include/shiraz/sdl_keyboard.hpp include/shiraz/live_input.hpp include/shiraz/pointer.hpp include/shiraz/compositor.hpp $(SDL_LOCAL_LIBRARY)
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/presentation.cpp native/presentation.cpp -o $@ $(SDL_LIBS)
build/test-gamepad: tests/gamepad.cpp native/presentation.cpp native/linux/osk_dbus.inc include/shiraz/presentation.hpp include/shiraz/gamepad.hpp include/shiraz/keyboard.hpp include/shiraz/sdl_keyboard.hpp include/shiraz/live_input.hpp include/shiraz/pointer.hpp include/shiraz/compositor.hpp $(SDL_LOCAL_LIBRARY)
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/gamepad.cpp native/presentation.cpp -o $@ $(SDL_LIBS)
.PHONY: gamepad-check
ifeq ($(shell uname -s),Darwin)
gamepad-check: macos-gamepad-check
else
gamepad-check: build/test-gamepad
	SDL_VIDEODRIVER=dummy SDL_RENDER_DRIVER=software timeout 10 ./build/test-gamepad
endif
check: gamepad-check
build/test-linux-osk-dbus: tests/native/linux_osk_dbus.cpp native/linux/osk_dbus.inc
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/native/linux_osk_dbus.cpp -o $@ -pthread -ldl
presentation-smoke: build/test-presentation
	SDL_VIDEODRIVER=dummy SDL_RENDER_DRIVER=software timeout 10 ./build/test-presentation
	env -u SDL_VIDEODRIVER -u SDL_RENDER_DRIVER SHIRAZ_HOST_SDL_VIDEODRIVER=dummy SHIRAZ_HOST_SDL_RENDER_DRIVER=software timeout 10 ./build/test-presentation

build/libshiraz-host.so: native/host_process.cpp native/fds.cpp native/file_observer.cpp native/gles_version.cpp native/ipc_channel.cpp native/ipc_jni.cpp native/ipc_spawn.cpp include/shiraz/ipc_channel.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/host_process.cpp native/fds.cpp native/file_observer.cpp native/gles_version.cpp native/ipc_channel.cpp native/ipc_jni.cpp native/ipc_spawn.cpp -o $@ -lEGL -ldl

build/libshiraz-warm-pool.so: native/warm_pool.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/warm_pool.cpp -o $@ -ldl

build/test-gles-probe: tests/native/gles_probe.cpp native/gles_version.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) tests/native/gles_probe.cpp native/gles_version.cpp -o $@ -lEGL
.PHONY: gles-probe-smoke
gles-probe-smoke: build/test-gles-probe
	$(ASSET_STREAM_RUNNER) ./build/test-gles-probe
check: gles-probe-smoke

build/libshiraz-egl-resize-test.so: tests/native/egl_surface_resize.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared tests/native/egl_surface_resize.cpp -o $@ -ldl
build/libEGL_shiraz.so.1: build/libEGL_shim.so
	ln -sfn libEGL_shim.so $@
.PHONY: egl-surface-resize-smoke
egl-surface-resize-smoke: framework build/libandroid.so build/libEGL_shiraz.so.1 build/libshiraz-egl-resize-test.so
	mkdir -p build/egl-surface-resize-smoke
	javac --release 8 -cp build/framework/classes -d build/egl-surface-resize-smoke tests/java/EglSurfaceResizeSmoke.java
	LD_LIBRARY_PATH="$(CURDIR)/build:$${LD_LIBRARY_PATH}" $(JAVA) -Djava.library.path=build -cp build/egl-surface-resize-smoke:build/framework/classes EglSurfaceResizeSmoke

.PHONY: runtime-resources
runtime-resources:
	python3 scripts/bootstrap_runtime.py resources

ART_HOST := context/art_standalone/out/host/linux-x86
build/libshiraz-resources.so: native/resources.cpp native/resource_colors.hpp include/shiraz/archive_path.hpp $(ART_HOST)/lib64/libandroidfw.so
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -isystem context/art_standalone/libandroidfw/include -fPIC -shared -Wl,-z,defs native/resources.cpp -o $@ -L$(ART_HOST)/lib64 -landroidfw -pthread
build/runtime-resources.stamp: scripts/bootstrap_runtime.py patches/art-resource-lifetime.patch patches/art-resource-size-configurations.patch patches/art-resource-identifier-status.patch patches/art-resource-private-attribute-io.patch
	@mkdir -p build
	$(MAKE) runtime-resources
	@test -f $(ART_HOST)/lib64/libandroidfw.so
	@touch $@
$(ART_HOST)/lib64/libandroidfw.so: | build/runtime-resources.stamp
	@test -f $@ || $(MAKE) runtime-resources
build: build/libshiraz-resources.so

.PHONY: resource-smoke
resource-smoke: build framework apk-fixture
	python3 scripts/resource_smoke.py

build/test-pointer: tests/pointer.cpp include/shiraz/pointer.hpp include/shiraz/compositor.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/pointer.cpp -o $@

build/libshiraz-test-input.so: tests/native/input_injector.cpp build/libshiraz-jni.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(SDL_CFLAGS) -fPIC -shared -Wl,-z,defs $< -o $@ -Lbuild -lshiraz-jni -Wl,-rpath,'$$ORIGIN' $(SDL_LIBS)
apk-smoke: build/libshiraz-test-input.so

TEXT_CFLAGS = $(shell pkg-config --cflags freetype2 harfbuzz fontconfig icu-uc 2>/dev/null)
TEXT_LIBS = $(shell pkg-config --libs freetype2 harfbuzz fontconfig icu-uc 2>/dev/null)
.PHONY: fonts
fonts: scripts/bootstrap_fonts.py
	python3 scripts/bootstrap_fonts.py
	@mkdir -p build

build/libshiraz-text.so: native/text.cpp native/font_config.hpp include/shiraz/compositor.hpp | fonts
	@pkg-config --exists freetype2 harfbuzz fontconfig icu-uc || { echo 'Text rendering requires FreeType, HarfBuzz and Fontconfig development files.'; exit 1; }
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(TEXT_CFLAGS) -DSHIRAZ_FONT_DIR='"$(CURDIR)/.local/share/shiraz/fonts"' -fPIC -shared -Wl,-z,defs native/text.cpp -o $@ $(TEXT_LIBS) -pthread
build: build/libshiraz-text.so

.PHONY: text-smoke
text-smoke: build framework
	python3 scripts/text_smoke.py

.PHONY: preferences-smoke
preferences-smoke: build framework
	mkdir -p build/preferences-smoke
	javac --release 8 -cp build/framework/classes -d build/preferences-smoke tests/java/PreferencesSmoke.java
	java -Xcheck:jni -Djava.library.path=build -cp build/preferences-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar PreferencesSmoke

.PHONY: storage-smoke
gles-smoke: framework build/libshiraz-host.so
	mkdir -p build/gles-smoke
	javac --release 8 -cp build/framework/classes -d build/gles-smoke tests/java/GlesSmoke.java
	java -Xcheck:jni -Djava.library.path=build -cp build/gles-smoke:build/framework/classes GlesSmoke
storage-smoke: framework build/libshiraz-host.so
	mkdir -p build/storage-smoke
	javac --release 8 -cp build/framework/classes -d build/storage-smoke tests/java/StorageSmoke.java
	java -Xcheck:jni -Djava.library.path=build -cp build/storage-smoke:build/framework/classes StorageSmoke
check: storage-smoke

.PHONY: context-file-smoke
context-file-smoke: framework
	python3 scripts/java_framework_smoke.py ContextFileSmoke --marker CONTEXT_FILE_OK
check: context-file-smoke

.PHONY: alert-dialog-builder-smoke
alert-dialog-builder-smoke: framework build/libshiraz-host.so build/libshiraz-image.so
	mkdir -p build/alert-dialog-builder-smoke
	javac --release 8 -cp build/framework/classes -d build/alert-dialog-builder-smoke tests/java/AlertDialogBuilderSmoke.java
	$(JAVA) -Djava.library.path=build -Dshiraz.frameworkResources=build/framework-res/framework-res.apk -cp build/alert-dialog-builder-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar AlertDialogBuilderSmoke
check: alert-dialog-builder-smoke

.PHONY: guest-pthread-attributes-smoke
.PHONY: guest-thread-names-smoke
build/test-guest-thread-names: tests/native/guest_thread_names.cpp native/digitalis_guest_tls.cpp native/guest_stack_environment.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -Inative tests/native/guest_thread_names.cpp native/digitalis_guest_tls.cpp -o $@ -pthread
guest-thread-names-smoke: build/test-guest-thread-names
	./build/test-guest-thread-names
check: guest-thread-names-smoke

build/test-guest-pthread-attributes: tests/native/guest_pthread_attributes.cpp native/guest_pthread_attributes.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -Inative $< -o $@ -pthread
guest-pthread-attributes-smoke: build/test-guest-pthread-attributes
	./build/test-guest-pthread-attributes
check: guest-pthread-attributes-smoke

.PHONY: digitalis-thread-smoke
digitalis-thread-smoke:
	python3 scripts/digitalis/thread_smoke.py $(DIGITALIS_THREAD_OPTIONS)

.PHONY: framework-resources
framework-resources: build/framework-res/framework-res.apk
build/framework-res/framework-res.apk: scripts/bootstrap_framework_resources.py config/framework-api31-colors.xml src/shiraz/framework_resources.py scripts/build_apk_fixture.py
	python3 scripts/bootstrap_framework_resources.py
build: build/framework-res/framework-res.apk

AUDIO_CFLAGS = $(shell pkg-config --cflags sndfile 2>/dev/null)
AUDIO_LIBS = $(shell pkg-config --libs sndfile 2>/dev/null)
build/test-audio: tests/audio.cpp native/audio.cpp include/shiraz/audio.hpp
	@pkg-config --exists sndfile || { echo 'Sound decoding requires libsndfile development files.'; exit 1; }
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(AUDIO_CFLAGS) tests/audio.cpp native/audio.cpp -o $@ $(AUDIO_LIBS)

.PHONY: audio-mpeg-smoke
# Optional integration check: requires ffmpeg with the libmp3lame encoder.
audio-mpeg-smoke: build/test-audio
	python3 scripts/audio_mpeg_smoke.py

AUDIO_OUTPUT_CFLAGS = $(shell pkg-config --cflags alsa sndfile 2>/dev/null)
AUDIO_OUTPUT_LIBS = $(shell pkg-config --libs alsa sndfile 2>/dev/null)
build/libshiraz-audio.so: native/audio.cpp native/audio_output.cpp native/audio_jni.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp include/shiraz/audio.hpp include/shiraz/audio_output.hpp
	@pkg-config --exists alsa sndfile || { echo 'Audio requires ALSA and libsndfile development files.'; exit 1; }
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(AUDIO_OUTPUT_CFLAGS) -fPIC -shared -Wl,-z,defs native/audio.cpp native/audio_output.cpp native/audio_jni.cpp native/backends/common/resource_lease.cpp -o $@ $(AUDIO_OUTPUT_LIBS) -pthread
build: build/libshiraz-audio.so

.PHONY: audio-output-smoke
build/test-audio-output: tests/audio_output.cpp native/audio.cpp native/audio_output.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp include/shiraz/audio.hpp include/shiraz/audio_output.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(AUDIO_OUTPUT_CFLAGS) tests/audio_output.cpp native/audio.cpp native/audio_output.cpp native/backends/common/resource_lease.cpp -o $@ $(AUDIO_OUTPUT_LIBS) -pthread
audio-output-smoke: build/test-audio-output
	python3 scripts/audio_output_smoke.py

.PHONY: sensor-smoke
sensor-smoke: framework
	python3 scripts/sensor_smoke.py

.PHONY: runtime-xml
runtime-xml:
	python3 scripts/bootstrap_runtime.py xml
build/runtime-xml.stamp: scripts/bootstrap_runtime.py scripts/bootstrap_boot.py patches/art-xml-entity-limits.patch patches/art-icu-list-formatter.patch build/runtime-resources.stamp
	@mkdir -p build
	$(MAKE) runtime-xml
	@touch $@
build: build/runtime-xml.stamp
build/shiraz-framework.jar: build/runtime-xml.stamp

.PHONY: xml-smoke
xml-smoke: framework
	python3 scripts/xml_smoke.py

SQLITE_CFLAGS = $(shell pkg-config --cflags sqlite3 2>/dev/null)
SQLITE_LIBS = $(shell pkg-config --libs sqlite3 2>/dev/null)
build/libshiraz-sqlite.so: native/sqlite.cpp
	@pkg-config --exists sqlite3 || { echo 'Database support requires SQLite development files.'; exit 1; }
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(SQLITE_CFLAGS) -fPIC -shared -Wl,-z,defs $< -o $@ $(SQLITE_LIBS) -pthread
build: build/libshiraz-sqlite.so

.PHONY: sqlite-smoke
sqlite-smoke: build framework
	python3 scripts/sqlite_smoke.py

.PHONY: sensor-math-smoke
sensor-math-smoke: build framework
	python3 scripts/java_framework_smoke.py SensorMathSmoke --marker SENSOR_MATH_OK

.PHONY: database-utils-smoke
database-utils-smoke: build framework
	python3 scripts/java_framework_smoke.py DatabaseUtilsSmoke --marker DATABASE_UTILS_OK

.PHONY: sqlite-lifetime-smoke
sqlite-lifetime-smoke: build framework
	python3 scripts/sqlite_lifetime_smoke.py

.PHONY: boot-smoke
boot-smoke: framework
	python3 scripts/boot_smoke.py

NOTIFICATION_CFLAGS = $(shell pkg-config --cflags dbus-1 2>/dev/null)
NOTIFICATION_LIBS = $(shell pkg-config --libs dbus-1 2>/dev/null)
build/libshiraz-notifications.so: native/notifications.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp
	@pkg-config --exists dbus-1 || { echo 'Desktop notifications require libdbus development files.'; exit 1; }
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(NOTIFICATION_CFLAGS) -fPIC -shared -Wl,-z,defs native/notifications.cpp native/backends/common/resource_lease.cpp -o $@ $(NOTIFICATION_LIBS) -pthread
build: build/libshiraz-notifications.so

.PHONY: notification-smoke
notification-smoke: build framework
	python3 scripts/notification_smoke.py

.PHONY: notification-policy-smoke
notification-policy-smoke: build framework
	python3 scripts/notification_policy_smoke.py

.PHONY: broadcast-smoke
ifeq ($(shell uname -s),Darwin)
broadcast-smoke: macos-framework build/macos/libshiraz-host.so
else
broadcast-smoke: framework build/libshiraz-host.so
endif
broadcast-smoke:
ifeq ($(shell uname -s),Darwin)
	mkdir -p build/macos/jvm-native
	ln -sfn ../libshiraz-host.so build/macos/jvm-native/libshiraz-host.dylib
endif
	uv run --no-project python scripts/broadcast_smoke.py

build/libshiraz-bitmap.so: native/bitmap.cpp include/shiraz/color_filter.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/bitmap.cpp -o $@
build: build/libshiraz-bitmap.so

.PHONY: bitmap-smoke
bitmap-smoke: build framework
	python3 scripts/bitmap_smoke.py

build/test-keyboard: tests/keyboard.cpp include/shiraz/keyboard.hpp include/shiraz/sdl_keyboard.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/keyboard.cpp -o $@
test: build/test-keyboard

.PHONY: keyboard-smoke
keyboard-smoke: build framework framework-resources
	python3 scripts/keyboard_smoke.py

.PHONY: lru-smoke
lru-smoke: build framework
	python3 scripts/lru_smoke.py

.PHONY: drawable-smoke
drawable-smoke: build framework
	python3 scripts/drawable_smoke.py

.PHONY: imageview-smoke
imageview-smoke: build framework
	python3 scripts/imageview_smoke.py

.PHONY: framelayout-smoke
framelayout-smoke: build framework
	python3 scripts/framelayout_smoke.py

.PHONY: color-filter-smoke
color-filter-smoke: build framework
	python3 scripts/color_filter_smoke.py

.PHONY: typed-resource-smoke
typed-resource-smoke: build framework apk-fixture framework-resources
	python3 scripts/typed_resource_smoke.py

IMAGE_CFLAGS = $(shell pkg-config --cflags libpng zlib libwebp libjpeg 2>/dev/null)
IMAGE_LIBS = $(shell pkg-config --libs libpng zlib libwebp libjpeg 2>/dev/null)
build/libshiraz-image.so: native/image.cpp
	@mkdir -p build
	@pkg-config --exists libpng zlib libwebp libjpeg || { echo 'libpng/zlib/libwebp/libjpeg development files are required'; exit 1; }
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(IMAGE_CFLAGS) -fPIC -shared -Wl,-z,defs $< -o $@ $(IMAGE_LIBS)
build: build/libshiraz-image.so

.PHONY: png-smoke
png-smoke: build framework apk-fixture framework-resources
	python3 scripts/png_smoke.py

PATH_CFLAGS = $(shell pkg-config --cflags cairo 2>/dev/null)
PATH_LIBS = $(shell pkg-config --libs cairo 2>/dev/null)
build/libshiraz-path.so: native/path.cpp native/ripple.cpp include/shiraz/compositor.hpp
	@mkdir -p build
	@pkg-config --exists cairo || { echo 'Cairo development files are required'; exit 1; }
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(PATH_CFLAGS) -fPIC -shared -Wl,-z,defs native/path.cpp native/ripple.cpp -o $@ $(PATH_LIBS)
build: build/libshiraz-path.so

.PHONY: path-smoke
path-smoke: build framework
	python3 scripts/path_smoke.py
check: path-smoke

.PHONY: vector-smoke
vector-smoke: build framework apk-fixture framework-resources
	python3 scripts/vector_smoke.py

.PHONY: layer-smoke
layer-smoke: build framework apk-fixture framework-resources
	python3 scripts/layer_smoke.py

.PHONY: dash-smoke
dash-smoke: build framework
	python3 scripts/dash_smoke.py

.PHONY: rounded-smoke
rounded-smoke: build framework
	python3 scripts/rounded_smoke.py

.PHONY: pathmeasure-smoke
pathmeasure-smoke: build framework
	python3 scripts/pathmeasure_smoke.py

.PHONY: colormatrix-smoke
colormatrix-smoke: build framework
	python3 scripts/colormatrix_smoke.py

.PHONY: layout-listener-smoke
layout-listener-smoke: build framework
	python3 scripts/layout_listener_smoke.py

.PHONY: system-resources-smoke
system-resources-smoke: build framework apk-fixture framework-resources
	python3 scripts/system_resources_smoke.py

.PHONY: ble-values-smoke
ble-values-smoke: build framework
	python3 scripts/ble_values_smoke.py

.PHONY: tree-observer-smoke
tree-observer-smoke: build framework
	python3 scripts/tree_observer_smoke.py

.PHONY: compiled-xml-smoke
compiled-xml-smoke: build framework apk-fixture framework-resources
	python3 scripts/compiled_xml_smoke.py

.PHONY: inflater-smoke
inflater-smoke: build framework apk-fixture framework-resources
	python3 scripts/inflater_smoke.py

.PHONY: component-smoke
component-smoke: build framework framework-resources
	python3 scripts/component_smoke.py

.PHONY: menu-smoke
menu-smoke: build framework framework-resources
	python3 scripts/menu_smoke.py

.PHONY: build-identity-smoke
build-identity-smoke: framework
	python3 scripts/build_identity_smoke.py

.PHONY: dialog-smoke
dialog-smoke: build framework framework-resources build/libshiraz-test-input.so
	python3 scripts/dialog_smoke.py

.PHONY: service-smoke
ifeq ($(shell uname -s),Darwin)
service-smoke: macos-framework macos-framework-resources build/macos/libshiraz-host.so
else
service-smoke: build framework framework-resources
endif
service-smoke:
ifeq ($(shell uname -s),Darwin)
	mkdir -p build/macos/jvm-native
	ln -sfn ../libshiraz-host.so build/macos/jvm-native/libshiraz-host.dylib
endif
	uv run --no-project python scripts/service_smoke.py

.PHONY: service-metadata-smoke
service-metadata-smoke: build framework apk-fixture framework-resources
	python3 scripts/service_metadata_smoke.py

.PHONY: configuration-context-smoke
configuration-context-smoke: build framework apk-fixture framework-resources
	python3 scripts/configuration_context_smoke.py

.PHONY: resource-resize-smoke
resource-resize-smoke: build framework apk-fixture framework-resources
	python3 scripts/resource_resize_smoke.py

.PHONY: activity-policy-smoke
activity-policy-smoke: framework
	python3 scripts/activity_policy_smoke.py

.PHONY: saved-state-smoke
saved-state-smoke: build framework apk-fixture framework-resources
	python3 scripts/saved_state_smoke.py

.PHONY: activity-lifecycle-smoke
activity-lifecycle-smoke: framework apk-fixture
	python3 scripts/activity_lifecycle_smoke.py

.PHONY: activity-visibility-smoke
activity-visibility-smoke: framework apk-fixture
	python3 scripts/java_framework_smoke.py ActivityVisibilitySmoke --marker ACTIVITY_VISIBILITY_OK
check: activity-visibility-smoke

.PHONY: explicit-attribute-lookup-smoke
explicit-attribute-lookup-smoke: framework apk-fixture build/libshiraz-resources.so
	python3 scripts/java_framework_smoke.py ExplicitAttributeLookupSmoke --marker EXPLICIT_ATTRIBUTE_LOOKUP_OK
check: explicit-attribute-lookup-smoke

.PHONY: activity-resize-smoke
activity-resize-smoke: build framework apk-fixture framework-resources build/libshiraz-test-input.so
	python3 scripts/activity_resize_smoke.py

.PHONY: orientation-smoke
orientation-smoke: framework
	python3 scripts/orientation_smoke.py

.PHONY: window-smoke
window-smoke: build framework apk-fixture framework-resources
	python3 scripts/window_smoke.py

.PHONY: system-ui-smoke
system-ui-smoke: build framework apk-fixture framework-resources
	python3 scripts/system_ui_smoke.py

.PHONY: options-menu-smoke
options-menu-smoke: framework apk-fixture
	python3 scripts/options_menu_smoke.py

.PHONY: styled-attributes-smoke
styled-attributes-smoke: service-metadata-smoke

.PHONY: fragment-smoke
fragment-smoke: activity-policy-smoke activity-resize-smoke

.PHONY: linearlayout-smoke
linearlayout-smoke: build framework
	python3 scripts/linearlayout_smoke.py

.PHONY: attach-smoke
attach-smoke: build framework
	python3 scripts/attach_smoke.py

.PHONY: insets-smoke
insets-smoke: build framework
	python3 scripts/insets_smoke.py

.PHONY: textview-smoke
textview-smoke: build framework
	python3 scripts/textview_smoke.py

.PHONY: textview-bullet-smoke
ifeq ($(shell uname -s),Darwin)
textview-bullet-smoke: macos-framework macos-framework-resources
else
textview-bullet-smoke: framework framework-resources
endif
textview-bullet-smoke:
	uv run --no-project python scripts/java_framework_smoke.py TextViewBulletSmoke --marker TEXTVIEW_BULLET_PIXELS_WRAP_HIT_OK --framework-res build/framework-res/framework-res.apk

.PHONY: dialog-pointer-bounds-smoke
ifeq ($(shell uname -s),Darwin)
dialog-pointer-bounds-smoke: macos-framework macos-framework-resources
else
dialog-pointer-bounds-smoke: framework framework-resources
endif
dialog-pointer-bounds-smoke:
	uv run --no-project python scripts/java_framework_smoke.py DialogPointerBoundsSmoke --marker DIALOG_POINTER_BOUNDS_OK --framework-res build/framework-res/framework-res.apk

.PHONY: title-smoke
title-smoke: build framework build/libshiraz-test-input.so
	python3 scripts/title_smoke.py

.PHONY: animation-smoke
animation-smoke: build framework
	python3 scripts/animation_smoke.py

.PHONY: accessibility-smoke
accessibility-smoke: build framework
	python3 scripts/accessibility_smoke.py

.PHONY: interpolator-smoke
interpolator-smoke: build framework apk-fixture framework-resources
	python3 scripts/interpolator_smoke.py

.PHONY: view-configuration-smoke
view-configuration-smoke: build framework apk-fixture framework-resources
	python3 scripts/view_configuration_smoke.py

.PHONY: scroller-smoke
scroller-smoke: build framework apk-fixture framework-resources
	python3 scripts/scroller_smoke.py

.PHONY: multitouch-smoke
multitouch-smoke: build framework apk-fixture framework-resources
	python3 scripts/multitouch_smoke.py

.PHONY: gesture-smoke
gesture-smoke: build framework apk-fixture framework-resources
	python3 scripts/gesture_smoke.py

.PHONY: surface-smoke
surface-smoke: build framework apk-fixture framework-resources build/libtest-surface-wrapper.so
	python3 scripts/surface_smoke.py

.PHONY: transformation-smoke
transformation-smoke: build framework apk-fixture framework-resources
	python3 scripts/transformation_smoke.py

.PHONY: editable-smoke
editable-smoke: build framework apk-fixture framework-resources
	python3 scripts/editable_smoke.py

.PHONY: edittext-smoke
edittext-smoke: build framework apk-fixture framework-resources
	python3 scripts/edittext_smoke.py

.PHONY: ripple-smoke
ripple-smoke: build framework apk-fixture framework-resources
	python3 scripts/ripple_smoke.py

.PHONY: ellipsis-smoke
ellipsis-smoke: build framework apk-fixture framework-resources
	python3 scripts/ellipsis_smoke.py

.PHONY: break-strategy-smoke
break-strategy-smoke: build framework apk-fixture framework-resources
	python3 scripts/break_strategy_smoke.py

.PHONY: compound-button-smoke
compound-button-smoke: build framework apk-fixture framework-resources
	python3 scripts/compound_button_smoke.py

.PHONY: property-smoke
property-smoke: build framework apk-fixture framework-resources
	python3 scripts/property_smoke.py

.PHONY: selector-smoke
selector-smoke: build framework apk-fixture framework-resources
	python3 scripts/selector_smoke.py

.PHONY: nine-patch-smoke
nine-patch-smoke: build framework apk-fixture framework-resources
	python3 scripts/nine_patch_smoke.py

.PHONY: alpha-smoke
alpha-smoke: build framework apk-fixture framework-resources
	python3 scripts/alpha_smoke.py

.PHONY: value-animator-smoke
value-animator-smoke: build framework
	python3 scripts/value_animator_smoke.py

.PHONY: view-transition-smoke
view-transition-smoke: build framework apk-fixture framework-resources
	python3 scripts/view_transition_smoke.py

.PHONY: object-animator-smoke
object-animator-smoke: build framework
	python3 scripts/object_animator_smoke.py

.PHONY: property-values-holder-smoke
property-values-holder-smoke: build framework
	python3 scripts/property_values_holder_smoke.py

.PHONY: layout-transition-smoke
layout-transition-smoke: build framework
	python3 scripts/layout_transition_smoke.py

.PHONY: outline-smoke
outline-smoke: build framework
	python3 scripts/outline_smoke.py

.PHONY: elevation-smoke
elevation-smoke: build framework
	python3 scripts/elevation_smoke.py

.PHONY: corner-smoke
corner-smoke: build framework
	python3 scripts/corner_smoke.py

.PHONY: scroll-smoke
scroll-smoke: build framework
	python3 scripts/scroll_smoke.py

.PHONY: autofill-metadata-smoke
autofill-metadata-smoke: build framework
	python3 scripts/autofill_metadata_smoke.py

.PHONY: accessibility-manager-smoke
accessibility-manager-smoke: build framework
	python3 scripts/accessibility_manager_smoke.py

.PHONY: parent-attachment-smoke
parent-attachment-smoke: build framework
	python3 scripts/parent_attachment_smoke.py

.PHONY: gradient-smoke
gradient-smoke: build framework apk-fixture
	python3 scripts/gradient_smoke.py

.PHONY: translation-smoke
translation-smoke: build framework
	python3 scripts/translation_smoke.py

.PHONY: matrix-smoke
matrix-smoke: build framework
	python3 scripts/matrix_smoke.py

.PHONY: xfermode-smoke
xfermode-smoke: build framework
	python3 scripts/xfermode_smoke.py

.PHONY: wrapper-smoke
wrapper-smoke: build framework
	python3 scripts/wrapper_smoke.py

.PHONY: region-smoke
region-smoke: build framework
	python3 scripts/region_smoke.py

.PHONY: variation-smoke
variation-smoke: build framework
	python3 scripts/variation_smoke.py

.PHONY: spacing-smoke
spacing-smoke: build framework
	python3 scripts/spacing_smoke.py

.PHONY: shadow-smoke
shadow-smoke: build framework
	python3 scripts/shadow_smoke.py

.PHONY: progress-smoke
progress-smoke: build framework
	python3 scripts/progress_smoke.py

.PHONY: adapter-smoke
adapter-smoke: build framework
	python3 scripts/adapter_smoke.py

.PHONY: list-smoke
list-smoke: build framework
	python3 scripts/list_smoke.py

.PHONY: sparse-int-smoke
sparse-int-smoke: build framework
	python3 scripts/sparse_int_smoke.py

.PHONY: relative-smoke
relative-smoke: build framework
	python3 scripts/relative_smoke.py

.PHONY: long-click-smoke
long-click-smoke: build framework
	python3 scripts/long_click_smoke.py

.PHONY: trace-smoke
trace-smoke: build framework
	python3 scripts/trace_smoke.py

.PHONY: frame-animation-smoke
frame-animation-smoke: build framework apk-fixture framework-resources
	python3 scripts/frame_animation_smoke.py

.PHONY: table-smoke
table-smoke: build framework
	python3 scripts/table_smoke.py

.PHONY: break-text-smoke
break-text-smoke: build framework
	python3 scripts/break_text_smoke.py

.PHONY: overlay-smoke
overlay-smoke: build framework
	python3 scripts/overlay_smoke.py

.PHONY: shape-drawable-smoke
shape-drawable-smoke: build framework
	python3 scripts/shape_drawable_smoke.py

.PHONY: focus-highlight-smoke
focus-highlight-smoke: build framework apk-fixture framework-resources
	python3 scripts/focus_highlight_smoke.py

.PHONY: array-adapter-smoke
array-adapter-smoke: build framework apk-fixture framework-resources
	python3 scripts/array_adapter_smoke.py

.PHONY: ui-thread-smoke
ui-thread-smoke: build framework
	python3 scripts/ui_thread_smoke.py

.PHONY: icon-smoke
icon-smoke: build framework framework-resources
	python3 scripts/icon_smoke.py

.PHONY: shortcut-smoke
shortcut-smoke: build framework framework-resources
	python3 scripts/shortcut_smoke.py

.PHONY: webp-smoke
webp-smoke: build framework framework-resources
	python3 scripts/webp_smoke.py

.PHONY: spannable-smoke
spannable-smoke: build framework framework-resources
	python3 scripts/spannable_smoke.py

.PHONY: color-span-smoke
color-span-smoke: build framework framework-resources
	python3 scripts/color_span_smoke.py

.PHONY: location-smoke
location-smoke: build framework framework-resources
	python3 scripts/location_smoke.py

.PHONY: atomic-file-smoke
atomic-file-smoke: build framework
	python3 scripts/atomic_file_smoke.py

.PHONY: runtime-network network-smoke
runtime-network:
	python3 scripts/bootstrap_runtime.py network
build/runtime-network.stamp: scripts/bootstrap_runtime.py scripts/bootstrap_boot.py patches/art-host-trust-store.patch patches/art-tls-stream-lifetime.patch patches/art-tls-cache-lifetime.patch patches/art-tls-alpn-api.patch patches/art-tls-peer-chain-order.patch build/runtime-xml.stamp
	$(MAKE) runtime-network
	touch $@
build runtime-smoke runtime-aot-smoke runtime-jni-smoke: build/runtime-network.stamp
network-smoke: build framework
	python3 scripts/network_smoke.py

.PHONY: fill-benchmark
fill-benchmark: build framework
	python3 scripts/fill_benchmark.py

.PHONY: runtime-speech speech-smoke
runtime-speech:
	python3 scripts/bootstrap_runtime.py speech
build/runtime-speech.stamp: scripts/bootstrap_runtime.py
	$(MAKE) runtime-speech
	touch $@
build/libshiraz-speech.so: native/speech.cpp native/speech_output.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp build/runtime-speech.stamp
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -I$(CURDIR)/.local/include -fPIC -shared -Wl,-z,defs native/speech.cpp native/speech_output.cpp native/backends/common/resource_lease.cpp -o $@ -L$(CURDIR)/.local/lib -lespeak-ng -lasound -Wl,-rpath,'$$ORIGIN/../.local/lib' -pthread
speech-smoke: build/libshiraz-speech.so framework
	python3 scripts/speech_smoke.py

.PHONY: speech-playback-smoke
speech-playback-smoke: build/libshiraz-speech.so framework
	python3 scripts/speech_playback_smoke.py

.PHONY: tts-smoke
build: build/libshiraz-speech.so
tts-smoke: build/libshiraz-speech.so framework
	python3 scripts/tts_smoke.py

.PHONY: drag-smoke
drag-smoke: build framework
	python3 scripts/drag_smoke.py

.PHONY: sparse-long-smoke
sparse-long-smoke: build framework
	python3 scripts/sparse_long_smoke.py

.PHONY: sparse-boolean-smoke
sparse-boolean-smoke: build framework
	python3 scripts/sparse_boolean_smoke.py

.PHONY: size-smoke
size-smoke: build framework
	python3 scripts/size_smoke.py

.PHONY: binder-smoke
binder-smoke: build framework
	python3 scripts/binder_smoke.py

.PHONY: cursor-anchor-smoke
cursor-anchor-smoke: build framework
	python3 scripts/cursor_anchor_smoke.py

.PHONY: live-input-smoke
build/test-live-input: tests/live_input.cpp native/presentation.cpp include/shiraz/live_input.hpp include/shiraz/presentation.hpp include/shiraz/gamepad.hpp include/shiraz/keyboard.hpp include/shiraz/sdl_keyboard.hpp include/shiraz/pointer.hpp include/shiraz/compositor.hpp $(SDL_LOCAL_LIBRARY)
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/live_input.cpp native/presentation.cpp -o $@ $(SDL_LIBS)
live-input-smoke: build/test-live-input
	SDL_VIDEODRIVER=dummy ./build/test-live-input

.PHONY: layout-smoke
layout-smoke: build framework framework-resources
	python3 scripts/layout_smoke.py

.PHONY: grid-smoke
grid-smoke: build framework framework-resources
	python3 scripts/grid_smoke.py

.PHONY: view-property-animator-smoke
view-property-animator-smoke: build framework
	python3 scripts/view_property_animator_smoke.py

.PHONY: android-tls-smoke
android-tls-smoke: build framework
	python3 scripts/android_tls_smoke.py

.PHONY: apk-tls-smoke
apk-tls-smoke: build framework
	python3 scripts/android_tls_smoke.py --apk context/apks/net.osmand.plus_541002.apk

.PHONY: patterns-smoke
patterns-smoke: build framework
	python3 scripts/patterns_smoke.py

.PHONY: bidi-text-smoke
bidi-text-smoke: build framework
	python3 scripts/bidi_text_smoke.py

.PHONY: text-path-smoke
text-path-smoke: build framework
	python3 scripts/text_path_smoke.py

.PHONY: statfs-smoke
statfs-smoke: build framework
	python3 scripts/statfs_smoke.py

.PHONY: content-resolver-smoke
content-resolver-smoke: build framework apk-fixture framework-resources
	python3 scripts/content_resolver_smoke.py

.PHONY: uri-matcher-smoke
uri-matcher-smoke: build framework
	python3 scripts/uri_matcher_smoke.py

.PHONY: line-smoke
line-smoke: build framework
	python3 scripts/line_smoke.py

.PHONY: appimage osmand-appimage appimage-launcher flatpak flatpak-smoke packaging-tools
packaging-tools:
	python3 scripts/bootstrap_patchelf.py
appimage osmand-appimage flatpak: packaging-tools
HOST_ARCH := $(shell uname -m)
OSMAND_APK := context/apks/net.osmand.plus_$(if $(filter aarch64,$(HOST_ARCH)),541003,541002).apk
build/shiraz-app: packaging/app_run.cpp packaging/desktop_install.h packaging/offline.h native/sandbox_linux.cpp include/shiraz/sandbox.hpp include/shiraz/pipewire_socket.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) packaging/app_run.cpp native/sandbox_linux.cpp -o $@
# Resolve the whole locked workspace on each invocation so a framework or
# launcher change cannot silently reuse the old C++ executable. Only discard
# the scratch target created here. Respect an explicit shared Cargo cache.
appimage-launcher:
	@mkdir -p build
	@set -eu; target="$(CARGO_TARGET_DIR)"; \
	if test -z "$$target"; then \
		target=$$(mktemp -d "$$PWD/build/appimage-cargo.XXXXXXXX"); \
		trap 'rm -rf -- "$$target"' EXIT; \
	fi; \
	$(CARGO) build --release --locked --manifest-path "$(RUST_MANIFEST)" \
		--target-dir "$$target" -p shiraz-appimage-run -p shiraz-art \
		--bin shiraz-appimage-run --bin shiraz-appimage-framework; \
	install -m755 "$$target/release/shiraz-appimage-framework" build/shiraz-appimage-framework; \
	install -m755 "$$target/release/shiraz-appimage-run" build/shiraz-appimage-run
appimage: build framework appimage-launcher build/libEGL_shim.so
	@test -n "$(APK)" || { echo 'Usage: make appimage APK=/absolute/path/app.apk [NAME=Title] [AOT=0]'; exit 1; }
	python3 scripts/build_appimage.py --apk "$(APK)" $(if $(NAME),--name "$(NAME)",) $(if $(filter 0,$(AOT)),--no-aot,)
flatpak: build framework appimage-launcher build/libEGL_shim.so
	@test -n "$(APK)" || { echo 'Usage: make flatpak APK=/absolute/path/app.apk [NAME=Title] [APP_ID=id] [AOT=0] [NO_INTERNET=1]'; exit 1; }
	python3 scripts/build_flatpak.py --apk "$(APK)" $(if $(NAME),--name "$(NAME)",) $(if $(APP_ID),--app-id "$(APP_ID)",) $(if $(filter 0,$(AOT)),--no-aot,) $(if $(filter 1,$(NO_INTERNET)),--no-internet,)
osmand-appimage: build framework appimage-launcher build/libEGL_shim.so
	python3 scripts/build_appimage.py --apk "$(if $(APK),$(APK),$(OSMAND_APK))" $(if $(filter 0,$(AOT)),--no-aot,)

test: build/shiraz-app
.PHONY: appimage-smoke
appimage-smoke:
	python3 scripts/appimage_smoke.py "$(if $(IMAGE),$(IMAGE),dist/OsmAnd-Shiraz-$(shell cat VERSION)-$(HOST_ARCH).AppImage)" $(if $(filter 1,$(AOT)),--require-aot,)
flatpak-smoke:
	@test -n "$(BUNDLE)" || { echo 'Usage: make flatpak-smoke BUNDLE=dist/App.flatpak [REQUIRE_RUN=1]'; exit 1; }
	python3 scripts/flatpak_smoke.py "$(BUNDLE)" $(if $(filter 1,$(REQUIRE_RUN)),--require-install --require-run,)

.PHONY: asset-list-smoke
asset-list-smoke: build framework apk-fixture
	python3 scripts/asset_list_smoke.py

.PHONY: legacy-animation-smoke
legacy-animation-smoke: build framework apk-fixture framework-resources
	python3 scripts/legacy_animation_smoke.py

.PHONY: connectivity-smoke
connectivity-smoke: build framework
	python3 scripts/connectivity_smoke.py

.PHONY: permission-smoke
permission-smoke: build framework
	python3 scripts/permission_smoke.py

.PHONY: circular-reveal-smoke
circular-reveal-smoke: build framework framework-resources
	python3 scripts/circular_reveal_smoke.py

.PHONY: large-bitmap-smoke
large-bitmap-smoke: build framework
	python3 scripts/large_bitmap_smoke.py

.PHONY: runtime-memory art-low4g-smoke
runtime-memory:
	python3 scripts/bootstrap_runtime.py memory
build/runtime-memory.stamp: scripts/bootstrap_runtime.py patches/art-low4g-fallback.patch
	$(MAKE) runtime-memory
	@touch $@
build appimage flatpak: build/runtime-memory.stamp
art-low4g-smoke: build/runtime-memory.stamp
	python3 scripts/art_low4g_smoke.py

.PHONY: osmand-transition-smoke
osmand-transition-smoke: build framework framework-resources
	python3 scripts/androidx_transition_smoke.py --apk "$(if $(APK),$(APK),$(OSMAND_APK))"

.PHONY: bucket-resize-smoke
bucket-resize-smoke: build framework apk-fixture framework-resources build/libshiraz-test-input.so
	python3 scripts/bucket_resize_smoke.py

.PHONY: theme-smoke
theme-smoke: build framework apk-fixture framework-resources
	python3 scripts/theme_smoke.py

.PHONY: activity-navigation-smoke
activity-navigation-smoke: build framework apk-fixture framework-resources build/libshiraz-test-input.so
	python3 scripts/activity_navigation_smoke.py

.PHONY: audio-focus-smoke
audio-focus-smoke: build framework framework-resources
	python3 scripts/audio_focus_smoke.py

.PHONY: subpixel-text-smoke
subpixel-text-smoke: build framework
	python3 scripts/subpixel_text_smoke.py

.PHONY: child-drawable-state-smoke
child-drawable-state-smoke: build framework apk-fixture framework-resources
	python3 scripts/child_drawable_state_smoke.py

.PHONY: progress-dialog-smoke
progress-dialog-smoke: build framework framework-resources
	python3 scripts/progress_dialog_smoke.py

.PHONY: autocomplete-text-smoke
autocomplete-text-smoke: build framework apk-fixture framework-resources
	python3 scripts/autocomplete_text_smoke.py

.PHONY: popup-placement-smoke
popup-placement-smoke: build framework
	python3 scripts/popup_placement_smoke.py

.PHONY: popup-window-smoke
popup-window-smoke: build framework framework-resources
	python3 scripts/popup_window_smoke.py

.PHONY: animated-selector-smoke
animated-selector-smoke: build framework framework-resources apk-fixture
	python3 scripts/animated_selector_smoke.py

.PHONY: dedicated-process-smoke
dedicated-process-smoke: build framework
	python3 scripts/dedicated_process_smoke.py

.PHONY: process-apk-smoke
process-apk-smoke: build framework framework-resources
	python3 scripts/process_apk_smoke.py

.PHONY: runtime-bionic-smoke
runtime-bionic-smoke:
	python3 scripts/bionic_smoke.py

build/libjnigraphics.so: native/android_bitmap.cpp include/shiraz/android_bitmap.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(IMAGE_CFLAGS) -fPIC -shared -Wl,-z,defs native/android_bitmap.cpp -o $@ $(IMAGE_LIBS) -pthread
build: build/libjnigraphics.so

build/libshiraz-test-android-bitmap.so: tests/android_bitmap.cpp include/shiraz/android_bitmap.h build/libjnigraphics.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs tests/android_bitmap.cpp -o $@ -Lbuild -ljnigraphics -Wl,-rpath,'$$ORIGIN'
.PHONY: android-bitmap-smoke
android-bitmap-smoke: framework build/libshiraz-test-android-bitmap.so
	python3 scripts/android_bitmap_smoke.py

.PHONY: png-encoder-smoke
png-encoder-smoke: framework build/libshiraz-image.so
	python3 scripts/png_encoder_smoke.py

build/libshiraz-android-fonts.so: native/android_font_files.c
	@mkdir -p build
	$(CC) -std=c11 -O2 -Wall -Wextra -Werror -fPIC -shared -Wl,-z,defs $< -o $@ -ldl -pthread
build: build/libshiraz-android-fonts.so

build/libshiraz-android-process.so: native/android_process_compat.c native/android_profile_properties.h native/virtual_file_metadata.h
	@mkdir -p build
	$(CC) -std=c11 -O2 -Wall -Wextra -Werror -fPIC -shared -Wl,-z,defs $< -o $@ -ldl
build: build/libshiraz-android-process.so

build/test-android-font-files: tests/android_font_files.c
	@mkdir -p build
	$(CC) -std=c11 -O2 -Wall -Wextra -Werror $< -o $@
.PHONY: android-fonts-smoke
android-fonts-smoke: build/libshiraz-android-fonts.so build/test-android-font-files
	python3 scripts/android_fonts_smoke.py

build/test-presentation-damage: tests/presentation_damage.cpp native/presentation.cpp include/shiraz/presentation.hpp include/shiraz/gamepad.hpp $(SDL_LOCAL_LIBRARY)
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/presentation_damage.cpp native/presentation.cpp -o $@ -Wl,--wrap=SDL_RenderPresent $(SDL_LIBS)
.PHONY: presentation-damage-smoke
presentation-damage-smoke: build/test-presentation-damage
	python3 scripts/presentation_damage_smoke.py

.PHONY: media-session-smoke
media-session-smoke: build framework
	python3 scripts/media_session_smoke.py

.PHONY: popup-anchor-smoke
popup-anchor-smoke: build framework framework-resources
	python3 scripts/popup_anchor_smoke.py

.PHONY: capture-codec
capture-codec:
	python3 scripts/bootstrap_capture_codec.py

# The desktop build can negotiate virtual and shared cameras via PipeWire.
# Keep the direct V4L2 backend usable on minimal Linux build hosts as well.
CAMERA_PW_LIBS := $(shell pkg-config --libs libpipewire-0.3 2>/dev/null)
ifneq ($(strip $(CAMERA_PW_LIBS)),)
CAMERA_PW_FLAGS := -DSHIRAZ_HAVE_PIPEWIRE $(subst -I,-isystem ,$(shell pkg-config --cflags libpipewire-0.3))
endif
CAPTURE_SOURCES := native/capture.cpp native/backends/common/resource_lease.cpp \
	native/backends/common/ogg_opus_muxer.cpp native/backends/common/ogg_vorbis_muxer.cpp \
	native/backends/common/webm_opus_muxer.cpp native/backends/common/amr_encoder.cpp \
	native/backends/linux_common/pipewire_capture.cpp native/backends/linux_common/pipewire_camera.cpp \
	native/backends/linux_common/camera_frame.cpp native/backends/linux_common/camera_channel.cpp \
	native/backends/linux_common/microphone_channel.cpp native/backends/linux_common/v4l2_camera.cpp
build/libshiraz-capture.so: $(CAPTURE_SOURCES) $(patsubst %.cpp,%.hpp,$(filter-out native/capture.cpp,$(CAPTURE_SOURCES))) native/backends/linux_common/media_channel.hpp include/shiraz/pipewire_socket.hpp | capture-codec
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(CAMERA_PW_FLAGS) -I$(CURDIR)/.local/include -fPIC -shared -Wl,-z,defs $(CAPTURE_SOURCES) -o $@ -L$(CURDIR)/.local/lib -Wl,-rpath,'$$ORIGIN:$(CURDIR)/.local/lib' -lvo-aacenc -lasound -ljpeg -pthread -ldl $(CAMERA_PW_LIBS)
build: build/libshiraz-capture.so

build/test-camera-frame: tests/native/camera_frame.cpp native/backends/linux_common/camera_frame.cpp native/backends/linux_common/camera_frame.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(IMAGE_CFLAGS) $(filter %.cpp,$^) -o $@ -ljpeg
.PHONY: capture-smoke camera-frame-smoke
camera-frame-smoke: build/test-camera-frame
	./build/test-camera-frame
check: camera-frame-smoke
ifeq ($(shell uname -s),Linux)
CAPTURE_TEST_BACKENDS := $(addprefix native/backends/linux_common/,camera_channel camera_frame microphone_channel v4l2_camera)
build/test-media-channels: tests/native/media_channels.cpp $(addsuffix .cpp,$(CAPTURE_TEST_BACKENDS)) $(addsuffix .hpp,$(CAPTURE_TEST_BACKENDS)) native/backends/linux_common/media_channel.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(IMAGE_CFLAGS) $(filter %.cpp,$^) -o $@ -pthread -Wl,--wrap=ioctl -ljpeg
.PHONY: capture-device-smoke camera-device-smoke
capture-device-smoke: build/test-media-channels
	./build/test-media-channels
camera-device-smoke check capture-smoke: capture-device-smoke
endif
capture-smoke: build framework framework-resources camera-frame-smoke
	python3 scripts/capture_smoke.py

.PHONY: activity-transition-smoke
activity-transition-smoke: build framework framework-resources
	python3 scripts/activity_transition_smoke.py

.PHONY: motion-reference-apk
motion-reference-apk:
	python3 scripts/build_motion_reference.py

.PHONY: child-clipping-smoke
child-clipping-smoke: build framework apk-fixture
	python3 scripts/child_clipping_smoke.py

.PHONY: playback-codec
playback-codec:
	python3 scripts/bootstrap_playback_codec.py
build/libshiraz-playback.so: native/playback.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp | playback-codec
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -I$(CURDIR)/.local/include -fPIC -shared -Wl,-z,defs native/playback.cpp native/backends/common/resource_lease.cpp -o $@ -L$(CURDIR)/.local/lib -Wl,-rpath,'$$ORIGIN:$(CURDIR)/.local/lib' -lfaad -lsndfile -lasound -pthread
build: build/libshiraz-playback.so

.PHONY: audio-playback-smoke
audio-playback-smoke: build framework framework-resources
	python3 scripts/audio_playback_smoke.py

.PHONY: media-player-smoke
media-player-smoke: build framework framework-resources
	python3 scripts/media_player_smoke.py

.PHONY: installer-smoke
installer-smoke: build framework
	python3 scripts/installer_smoke.py

.PHONY: gpu-presentation-smoke
build/test-presentation-gpu: tests/presentation_gpu.cpp native/presentation.cpp include/shiraz/presentation.hpp include/shiraz/gamepad.hpp $(SDL_LOCAL_LIBRARY)
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/presentation_gpu.cpp native/presentation.cpp -o $@ $(SDL_LIBS)
gpu-presentation-smoke: build/test-presentation-gpu
	SDL_VIDEODRIVER=offscreen SHIRAZ_RENDERER=gpu timeout 20 ./build/test-presentation-gpu
	SDL_VIDEODRIVER=dummy SHIRAZ_RENDERER=auto timeout 20 ./build/test-presentation-gpu
	SDL_VIDEODRIVER=dummy SHIRAZ_RENDERER=software timeout 20 ./build/test-presentation-gpu
	LIBGL_ALWAYS_SOFTWARE=1 SDL_VIDEODRIVER=offscreen SHIRAZ_RENDERER=auto timeout 20 ./build/test-presentation-gpu

# Display scale and presentation input helpers affect every presentation entry point.
build/shiraz-preview build/libshiraz-jni.so build/test-presentation build/test-presentation-gpu build/test-presentation-damage build/test-live-input build/test-color-cursor: include/shiraz/display_geometry.hpp include/shiraz/presentation_input.hpp
build/shiraz-preview build/libshiraz-jni.so build/test-presentation build/test-presentation-gpu build/test-presentation-damage build/test-live-input build/test-color-cursor build/test-gamepad: include/shiraz/linux/presentation_pacing.hpp include/shiraz/linux/input_boost.hpp

# Skia Ganesh is shared by presentation and Java Canvas JNI; one context per UI thread.
.deps/skia/out/shiraz/libskia.a .deps/skia/out/shiraz/libpathkit.a &: scripts/bootstrap_skia.py
	python3 scripts/bootstrap_skia.py
build/libshiraz-gpu.so: native/ripple_gpu.inc native/linux/gpu_dmabuf.inc include/shiraz/linux/window_queue.h native/gpu.exports native/gpu.cpp include/shiraz/gpu.hpp .deps/skia/out/shiraz/libskia.a .deps/skia/out/shiraz/libpathkit.a
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -isystem .deps/skia -DSK_GANESH -DSK_GL -DSK_R32_SHIFT=16 -fPIC -shared -Wl,-z,defs -Wl,--version-script=native/gpu.exports native/gpu.cpp .deps/skia/out/shiraz/libpathkit.a .deps/skia/out/shiraz/libskia.a -o $@ -lfreetype -lfontconfig -lGL -ldl -pthread
build: build/libshiraz-gpu.so

.PHONY: canvas-color-mode-smoke
canvas-color-mode-smoke: framework build/libshiraz-bitmap.so build/libshiraz-path.so
	python3 scripts/java_framework_smoke.py CanvasColorModeSmoke --marker CANVAS_COLOR_MODE_OK
check: canvas-color-mode-smoke

.PHONY: blur-rendering-smoke
blur-rendering-smoke: framework build/libshiraz-bitmap.so build/libshiraz-path.so
	python3 scripts/java_framework_smoke.py BlurRenderingSmoke --marker BLUR_RENDERING_OK
check: blur-rendering-smoke

.PHONY: gpu-canvas-smoke
gpu-canvas-smoke: build framework
	python3 scripts/gpu_canvas_smoke.py
.PHONY: gpu-animation-benchmark
gpu-animation-benchmark: build framework
	python3 scripts/gpu_animation_benchmark.py

.PHONY: bionic-fortify-smoke
bionic-fortify-smoke:
	$(CC) -Wall -Wextra -Werror tests/bionic_fortify.c -o build/test-bionic-fortify -L.local/lib -lc_bio -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH="$(CURDIR)/.local/lib" build/test-bionic-fortify

build/test-shared-memory: tests/shared_memory.cpp build/libandroid.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/shared_memory.cpp -o $@ -Lbuild -landroid -Wl,-rpath,'$$ORIGIN'

build/test-hardware-buffer: tests/hardware_buffer.cpp include/shiraz/hardware_buffer.h build/libandroid.so build/libEGL_shim.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/hardware_buffer.cpp -o $@ -Lbuild -landroid -lEGL_shim -lGLESv2 -Wl,-rpath,'$$ORIGIN'
.PHONY: hardware-buffer-smoke
hardware-buffer-smoke: build/test-hardware-buffer
	./build/test-hardware-buffer

build/test-image-reader: tests/image_reader.cpp include/shiraz/image_reader.h build/libandroid.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/image_reader.cpp -o $@ -Lbuild -landroid -pthread -Wl,-rpath,'$$ORIGIN'
.PHONY: image-reader-smoke
image-reader-smoke: build/test-image-reader
	./build/test-image-reader

build/libtest-surface-wrapper.so: tests/surface_wrapper.cpp build/libandroid.so build/libEGL_shim.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -shared -fPIC tests/surface_wrapper.cpp -o $@ -Lbuild -landroid -lEGL_shim -lGLESv2 -Wl,-rpath,'$$ORIGIN'

build/test-media-crypto: tests/media_crypto.cpp include/shiraz/media_crypto.h build/libandroid.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/media_crypto.cpp -o $@ -Lbuild -landroid -Wl,-rpath,'$$ORIGIN'
.PHONY: media-crypto-smoke
media-crypto-smoke: build/test-media-crypto
	./build/test-media-crypto

.PHONY: bionic-environment-smoke
bionic-environment-smoke:
	$(CC) -Wall -Wextra -Werror tests/bionic_environment.c -o build/test-bionic-environment -L.local/lib -lc_bio -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH="$(CURDIR)/.local/lib" build/test-bionic-environment

build/test-ipc-channel: tests/ipc_channel.cpp native/ipc_channel.cpp include/shiraz/ipc_channel.hpp
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/ipc_channel.cpp native/ipc_channel.cpp -o $@
.PHONY: ipc-channel-smoke
ipc-channel-smoke: build/test-ipc-channel
	./build/test-ipc-channel

build/test-system-fonts: tests/system_fonts.cpp build/libandroid.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/system_fonts.cpp -o $@ -Lbuild -landroid -Wl,-rpath,'$$ORIGIN'
.PHONY: system-fonts-smoke
system-fonts-smoke: build/test-system-fonts
	./build/test-system-fonts

.PHONY: frame-metrics-smoke
frame-metrics-smoke: build framework
	python3 scripts/frame_metrics_smoke.py

.PHONY: webp-encoder-smoke
webp-encoder-smoke: framework build/libshiraz-image.so
	python3 scripts/webp_encoder_smoke.py

.PHONY: core-abi-smoke
core-abi-smoke: build framework
	python3 scripts/core_abi_smoke.py

.PHONY: bionic-dirent-smoke
bionic-dirent-smoke:
	$(CC) -Wall -Wextra -Werror tests/bionic_dirent.c -o build/test-bionic-dirent -L.local/lib -lc_bio -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH="$(CURDIR)/.local/lib" build/test-bionic-dirent

.PHONY: bionic-system-properties-smoke
BIONIC_PROPS_RUNNER ?=
bionic-system-properties-smoke:
	$(CC) -Wall -Wextra -Werror -pthread tests/bionic_system_properties.c -o build/test-bionic-system-properties -L.local/lib -lc_bio -lpthread_bio -ldl -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH="$(CURDIR)/.local/lib" SHIRAZ_ANDROID_MODEL="Shiraz Pixel" SHIRAZ_ANDROID_RELEASE="8.1.0" SHIRAZ_ANDROID_DISPLAY_ID="Shiraz Test" SHIRAZ_ANDROID_SECURITY_PATCH="2026-01-01" $(BIONIC_PROPS_RUNNER) build/test-bionic-system-properties "$(CURDIR)/.local/lib/libc_bio.so.0"

.PHONY: bionic-sigchain-smoke
.PHONY: bionic-static-sync-smoke
BIONIC_SYNC_RUNNER ?=
BIONIC_SYNC_LIBRARY ?= $(CURDIR)/.local/lib/libpthread_bio.so.0
bionic-static-sync-smoke:
	$(CXX) -std=c++17 -Wall -Wextra -Werror -pthread -rdynamic tests/bionic_static_sync.cpp -o build/test-bionic-static-sync -ldl
	$(BIONIC_SYNC_RUNNER) build/test-bionic-static-sync "$(BIONIC_SYNC_LIBRARY)"

BIONIC_SIGCHAIN_RUNNER ?=
bionic-sigchain-smoke:
	$(CXX) -std=c++17 -Wall -Wextra -Werror tests/bionic_sigchain.cpp -o build/test-bionic-sigchain -L.local/lib -lc_bio -ldl -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH="$(CURDIR)/.local/lib:$(CURDIR)/context/art_standalone/out/host/linux-x86/lib64" $(BIONIC_SIGCHAIN_RUNNER) build/test-bionic-sigchain "$(CURDIR)/context/art_standalone/out/host/linux-x86/lib64/libsigchain.so"

.PHONY: shared-frame-smoke
shared-frame-smoke:
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) native/shared_frame.cpp tests/shared_frame.cpp -pthread -o build/test-shared-frame
	build/test-shared-frame

.PHONY: host-downloads-smoke
host-downloads-smoke: framework
	python3 scripts/host_downloads_smoke.py

.PHONY: download-manager-smoke
download-manager-smoke: framework
	python3 scripts/download_manager_smoke.py

# Optional OS codec adapter. GStreamer plugins remain OS-managed at runtime.
.PHONY: system-video
system-video:
	@if pkg-config --exists gstreamer-app-1.0 gstreamer-video-1.0 opus; then $(MAKE) build/libshiraz-video.so; else rm -f build/libshiraz-video.so; echo 'OS video adapter unavailable: GStreamer/Opus development files missing'; fi
build/libshiraz-video.so: native/video_codec.cpp native/opus_codec.cpp build/libandroid.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -shared -fPIC native/video_codec.cpp native/opus_codec.cpp -o $@ -Lbuild -landroid $$(pkg-config --cflags --libs gstreamer-app-1.0 gstreamer-video-1.0) -Wl,-rpath,'$$ORIGIN'
appimage flatpak: system-video
.PHONY: system-video-smoke
system-video-smoke: build framework system-video
	@test -n "$(VIDEO_SAMPLE)" || { echo 'Set VIDEO_SAMPLE to a local Annex-B H.264 clip with AUDs'; exit 1; }
	mkdir -p build/system-video-smoke
	javac --release 8 -cp build/framework/classes -d build/system-video-smoke tests/java/SystemVideoSmoke.java
	java -Xcheck:jni -Djava.library.path=build -cp build/system-video-smoke:build/framework/classes SystemVideoSmoke "$(VIDEO_SAMPLE)"

build/libOpenSLES.so.1: native/opensles.cpp third_party/opensles/SLES/OpenSLES.h third_party/opensles/SLES/OpenSLES_Android.h
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -isystem third_party/opensles -shared -fPIC -Wl,-z,defs -Wl,-soname,libOpenSLES.so.1 native/opensles.cpp -o $@ -lasound -pthread

build/test-opensles: tests/opensles.cpp build/libOpenSLES.so.1
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -isystem third_party/opensles tests/opensles.cpp -o $@ -Lbuild -l:libOpenSLES.so.1 -Wl,-rpath,'$$ORIGIN' -pthread
.PHONY: opensles-smoke
opensles-smoke: build/test-opensles
	mkdir -p build/opensles-smoke
	printf 'pcm.null { type null }\npcm.shiraz_test { type file slave.pcm "null" file "$(CURDIR)/build/opensles-smoke/output.pcm" format "raw" }\n' > build/opensles-smoke/alsa.conf
	ALSA_CONFIG_PATH=$(CURDIR)/build/opensles-smoke/alsa.conf SHIRAZ_AUDIO_DEVICE=shiraz_test build/test-opensles
	python3 -c 'import array,pathlib; a=array.array("h",pathlib.Path("build/opensles-smoke/output.pcm").read_bytes()); assert len(a)==3840 and max(a)>11000 and min(a)<-11000; print("OPENSL_PCM_SIGNAL_OK samples="+str(len(a)))'
appimage flatpak: build/libOpenSLES.so.1
.PHONY: opus-codec-smoke
opus-codec-smoke: framework system-video
	mkdir -p build/opus-smoke
	javac --release 8 -cp build/framework/classes -d build/opus-smoke tests/java/OpusCodecSmoke.java
	java -Xcheck:jni -Djava.library.path=build -cp build/framework/classes:build/opus-smoke OpusCodecSmoke

.PHONY: bionic-allocator-smoke
BIONIC_ALLOCATOR_CFLAGS := -Wall -Wextra -Werror -fno-builtin -fPIC -shared -nostdlib
bionic-allocator-smoke:
	@mkdir -p build/bionic-allocator
	$(CC) $(BIONIC_ALLOCATOR_CFLAGS) -DALLOCATOR_LIBRARY tests/bionic_allocator.c -o build/bionic-allocator/liballocator.so
	$(CC) $(BIONIC_ALLOCATOR_CFLAGS) -DMIDDLE_LIBRARY tests/bionic_allocator.c -o build/bionic-allocator/libmiddle.so -Lbuild/bionic-allocator -lallocator
	$(CC) $(BIONIC_ALLOCATOR_CFLAGS) -DDEPENDENT_LIBRARY tests/bionic_allocator.c -o build/bionic-allocator/libdependent.so -Lbuild/bionic-allocator -lmiddle -Wl,-rpath-link,build/bionic-allocator -Wl,--allow-shlib-undefined
	$(CC) -Wall -Wextra -Werror -rdynamic tests/bionic_allocator.c -o build/test-bionic-allocator -L.local/lib -ldl_bio -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH=$(CURDIR)/.local/lib BIONIC_LD_LIBRARY_PATH=$(CURDIR)/build/bionic-allocator build/test-bionic-allocator libdependent.so

.PHONY: bionic-dladdr-smoke
bionic-dladdr-smoke: runtime-bionic-smoke
	$(CC) -Wall -Wextra -Werror tests/bionic_dladdr.c -o build/test-bionic-dladdr -L.local/lib -ldl_bio -Wl,-rpath-link,.local/lib -Wl,-rpath,'$$ORIGIN/../.local/lib'
	LD_LIBRARY_PATH=$(CURDIR)/.local/lib BIONIC_LD_LIBRARY_PATH=$(CURDIR)/build/bionic-smoke/libs build/test-bionic-dladdr $(CURDIR)/build/bionic-smoke/libs/libshiraz-bionic-probe.so > build/bionic-dladdr.log 2>&1
	@tail -1 build/bionic-dladdr.log

.PHONY: media-ndk-smoke
build/test-media-ndk: tests/media_ndk.cpp build/libandroid.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $< -o $@ -Lbuild -landroid -ldl -Wl,-rpath,'$$ORIGIN'
media-ndk-smoke: build/test-media-ndk
	./build/test-media-ndk

# Optional experimental ARM64 translation. Requires pinned Digitalis sources,
# standalone ART libraries and compiler headers; never runs guest APKs locally.
.PHONY: runtime-digitalis
runtime-digitalis:
	python3 scripts/digitalis/build.py

.PHONY: test-software-keystore
test-software-keystore: framework
	mkdir -p build/keystore-smoke/classes
	javac --release 8 -cp build/framework/classes -d build/keystore-smoke/classes tests/java/KeyStoreSmoke.java
	java -cp build/keystore-smoke/classes:build/framework/classes KeyStoreSmoke build/keystore-smoke/data
	java -cp build/keystore-smoke/classes:build/framework/classes KeyStoreSmoke build/keystore-smoke/data reopen

.PHONY: digitalis-nativewindow-proxy
build/libshiraz-gles1.so: native/gles1_jni.cpp
	mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs $< -o $@ -lGLESv1_CM
build: build/libshiraz-gles1.so

digitalis-nativewindow-proxy:
	python3 scripts/digitalis/build_nativewindow_proxy.py $(DIGITALIS_PROXY_OPTIONS)

.PHONY: provider-metadata-smoke
ifeq ($(shell uname -s),Darwin)
provider-metadata-smoke: macos-framework build/macos/libshiraz-host.so
else
provider-metadata-smoke: framework build/libshiraz-host.so
endif
provider-metadata-smoke:
	uv run --no-project python scripts/java_framework_smoke.py shiraz.runtime.ProviderMetadataSmoke --marker PROVIDER_METADATA_OK

.PHONY: telephony-listener-smoke
telephony-listener-smoke: framework build/libshiraz-host.so
	mkdir -p build/telephony-listener-smoke
	javac --release 8 -cp build/framework/classes -d build/telephony-listener-smoke tests/java/TelephonyListenerSmoke.java
	java -Djava.library.path=build -cp build/telephony-listener-smoke:build/framework/classes TelephonyListenerSmoke

.PHONY: generic-motion-listener-smoke
generic-motion-listener-smoke: framework build/libshiraz-host.so
	mkdir -p build/generic-motion-listener-smoke
	javac --release 8 -cp build/framework/classes -d build/generic-motion-listener-smoke tests/java/GenericMotionListenerSmoke.java
	java -Djava.library.path=build -cp build/generic-motion-listener-smoke:build/framework/classes GenericMotionListenerSmoke

build/test-asset-stream: tests/native/asset_stream.cpp build/libshiraz-resources.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -isystem context/art_standalone/libandroidfw/include $< -o $@ -Lbuild -lshiraz-resources -L$(ART_HOST)/lib64 -landroidfw -Wl,--allow-shlib-undefined -Wl,-rpath,'$$ORIGIN'

build/asset-stream-fixture.apk: scripts/build_asset_stream_fixture.py
	python3 $<
.PHONY: asset-stream-smoke
ASSET_STREAM_RUNNER ?=
asset-stream-smoke: build/test-asset-stream build/asset-stream-fixture.apk
	LD_LIBRARY_PATH="$(ART_HOST)/lib64:$(CURDIR)/build:$${LD_LIBRARY_PATH}" $(ASSET_STREAM_RUNNER) ./build/test-asset-stream build/asset-stream-fixture.apk
check: asset-stream-smoke

build/test-choreographer: tests/native/choreographer.cpp native/choreographer.cpp native/looper.cpp include/shiraz/vsync_phase.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/native/choreographer.cpp native/choreographer.cpp native/looper.cpp -o $@ -pthread
.PHONY: choreographer-smoke
choreographer-smoke: build/test-choreographer
	./build/test-choreographer
check: choreographer-smoke provider-metadata-smoke telephony-listener-smoke generic-motion-listener-smoke

build/test-sensors: tests/native/sensors.cpp native/sensors.cpp native/looper.cpp native/backends/common/resource_lease.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $^ -o $@ -pthread
.PHONY: sensors-smoke
sensors-smoke: build/test-sensors
	./build/test-sensors
check: sensors-smoke

.PHONY: uri-permission-smoke
uri-permission-smoke: framework
	python3 scripts/java_framework_smoke.py UriPermissionSmoke --marker URI_PERMISSION_VALUE_OK
check: uri-permission-smoke

.PHONY: browser-messaging-smoke
browser-messaging-smoke: framework build/libandroid.so build/libshiraz-bitmap.so build/libshiraz-path.so
	mkdir -p build/browser-messaging-smoke
	javac --release 8 -cp build/framework/classes -d build/browser-messaging-smoke tests/java/BrowserMessagingSmoke.java
	java -Djava.library.path=build -cp build/browser-messaging-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar android.view.BrowserMessagingSmoke
check: browser-messaging-smoke

.PHONY: configuration-diff-smoke
configuration-diff-smoke: framework
	mkdir -p build/configuration-diff-smoke
	javac --release 8 -cp build/framework/classes -d build/configuration-diff-smoke tests/java/ConfigurationDiffSmoke.java
	java -Djava.library.path=build -cp build/configuration-diff-smoke:build/framework/classes ConfigurationDiffSmoke
check: configuration-diff-smoke

.PHONY: window-focus-callback-smoke
window-focus-callback-smoke: framework
	mkdir -p build/window-focus-callback-smoke
	javac --release 8 -cp build/framework/classes -d build/window-focus-callback-smoke tests/java/WindowFocusCallbackSmoke.java
	java -Djava.library.path=build -cp build/window-focus-callback-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar WindowFocusCallbackSmoke
check: window-focus-callback-smoke

.PHONY: icon-value-smoke
icon-value-smoke: framework
	mkdir -p build/icon-value-smoke
	javac --release 8 -cp build/framework/classes -d build/icon-value-smoke tests/java/IconValueSmoke.java
	java -Djava.library.path=build -cp build/icon-value-smoke:build/framework/classes IconValueSmoke
check: icon-value-smoke

build/libshiraz-gles2.so: native/gles2_jni.cpp build/libEGL_shim.so
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/gles2_jni.cpp -o $@ -Lbuild -lEGL_shim -lGLESv2 -Wl,-rpath,'$$ORIGIN'
build: build/libshiraz-gles2.so

.PHONY: descendant-rect-smoke
descendant-rect-smoke: framework
	mkdir -p build/descendant-rect-smoke
	javac --release 8 -cp build/framework/classes -d build/descendant-rect-smoke tests/java/DescendantRectSmoke.java
	java -Djava.library.path=build -cp build/descendant-rect-smoke:build/framework/classes DescendantRectSmoke
check: descendant-rect-smoke

.PHONY: gles20-smoke
gles20-smoke: framework build/libshiraz-gles2.so build/libshiraz-gles1.so build/libEGL.so.1
	mkdir -p build/gles20-smoke
	javac --release 8 -cp build/framework/classes -d build/gles20-smoke tests/java/GLES20Smoke.java
	LD_LIBRARY_PATH="$(CURDIR)/build:$${LD_LIBRARY_PATH}" java -Xcheck:jni -Djava.library.path=build -cp build/gles20-smoke:build/framework/classes GLES20Smoke
check: gles20-smoke

.PHONY: color-value-smoke
color-value-smoke: framework
	mkdir -p build/color-value-smoke
	javac --release 8 -cp build/framework/classes -d build/color-value-smoke tests/java/ColorValueSmoke.java
	java -Djava.library.path=build -cp build/color-value-smoke:build/framework/classes ColorValueSmoke
check: color-value-smoke

.PHONY: pixel-copy-smoke
pixel-copy-smoke: framework build/libshiraz-gles2.so build/libshiraz-gles1.so build/libEGL.so.1 build/libshiraz-bitmap.so build/libshiraz-path.so
	mkdir -p build/pixel-copy-smoke
	javac --release 8 -cp build/framework/classes -d build/pixel-copy-smoke tests/java/PixelCopySmoke.java
	LD_LIBRARY_PATH="$(CURDIR)/build:$${LD_LIBRARY_PATH}" java -Xcheck:jni -Djava.library.path=build -cp build/pixel-copy-smoke:build/framework/classes PixelCopySmoke
check: pixel-copy-smoke

build/libshiraz-test-alt-stack.so: tests/native/alt_signal_stack.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -pthread $< -o $@

.PHONY: view-rotation-smoke
view-rotation-smoke: framework build/libshiraz-bitmap.so build/libshiraz-path.so
	mkdir -p build/view-rotation-smoke
	javac --release 8 -cp build/framework/classes -d build/view-rotation-smoke tests/java/ViewRotationSmoke.java
	java -Djava.library.path=build -cp build/view-rotation-smoke:build/framework/classes ViewRotationSmoke
check: view-rotation-smoke

.PHONY: qwerty-key-smoke
qwerty-key-smoke: framework
	mkdir -p build/qwerty-key-smoke
	javac --release 8 -cp build/framework/classes -d build/qwerty-key-smoke tests/java/QwertyKeySmoke.java
	java -cp build/qwerty-key-smoke:build/framework/classes QwertyKeySmoke
check: qwerty-key-smoke

.PHONY: textview-lineheight-smoke
textview-lineheight-smoke: framework build/libshiraz-text.so build/libshiraz-bitmap.so build/libshiraz-path.so build/libshiraz-resources.so
	mkdir -p build/textview-lineheight-smoke
	javac --release 8 -cp build/framework/classes -d build/textview-lineheight-smoke tests/java/TextViewLineHeightSmoke.java
	LD_LIBRARY_PATH="$(CURDIR)/context/art_standalone/out/host/linux-x86/lib64:$(CURDIR)/.local/lib:$(CURDIR)/build:$${LD_LIBRARY_PATH}" $(JAVA) -Xcheck:jni -Dshiraz.frameworkResources=build/framework-res/framework-res.apk -Djava.library.path=build -cp build/textview-lineheight-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar TextViewLineHeightSmoke
check: textview-lineheight-smoke

.PHONY: art-alt-stack-smoke
art-alt-stack-smoke: build/libshiraz-test-alt-stack.so
	python3 scripts/art_alt_stack_smoke.py


.PHONY: bitmap-colors-smoke
bitmap-colors-smoke: framework
	mkdir -p build/bitmap-colors-smoke
	javac --release 8 -cp build/framework/classes -d build/bitmap-colors-smoke tests/java/BitmapColorsSmoke.java
	java -cp build/bitmap-colors-smoke:build/framework/classes BitmapColorsSmoke
check: bitmap-colors-smoke


.PHONY: pointer-icon-smoke color-cursor-smoke
pointer-icon-smoke: framework
	mkdir -p build/pointer-icon-smoke
	javac --release 8 -cp build/framework/classes -d build/pointer-icon-smoke tests/java/PointerIconSmoke.java
	java -cp build/pointer-icon-smoke:build/framework/classes PointerIconSmoke
check: pointer-icon-smoke

.PHONY: media-metrics-service-smoke
media-metrics-service-smoke: framework build/libshiraz-host.so
	mkdir -p build/media-metrics-service-smoke/data
	javac --release 8 -cp build/framework/classes -d build/media-metrics-service-smoke tests/java/MediaMetricsServiceSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/media-metrics-service-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar shiraz.runtime.MediaMetricsServiceSmoke build/media-metrics-service-smoke/data
check: media-metrics-service-smoke

build/test-color-cursor: tests/color_cursor.cpp native/presentation.cpp include/shiraz/presentation.hpp include/shiraz/gamepad.hpp $(SDL_LOCAL_LIBRARY)
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(SDL_CFLAGS) tests/color_cursor.cpp native/presentation.cpp -o $@ $(SDL_LIBS)
color-cursor-smoke: build/test-color-cursor
	SDL_VIDEODRIVER=dummy SDL_RENDER_DRIVER=software timeout 10 ./build/test-color-cursor


.PHONY: guest-resolver-smoke
build/test-guest-resolver: tests/native/guest_resolver.cpp native/guest_resolver.h
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -Inative $< -o $@
guest-resolver-smoke: build/test-guest-resolver
	./build/test-guest-resolver
check: guest-resolver-smoke

.PHONY: webview-progress-smoke
webview-progress-smoke: framework build/libshiraz-host.so build/libshiraz-image.so
	mkdir -p build/webview-progress-smoke
	javac --release 8 -cp build/framework/classes -d build/webview-progress-smoke tests/java/WebViewProgressSmoke.java
	$(JAVA) -Djava.library.path=build -Dshiraz.frameworkResources=build/framework-res/framework-res.apk -cp build/webview-progress-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar WebViewProgressSmoke
check: webview-progress-smoke

.PHONY: webview-dom-js-smoke
webview-dom-js-smoke: framework build/libshiraz-host.so build/libshiraz-image.so
	mkdir -p build/webview-dom-js-smoke
	javac --release 8 -cp build/framework/classes -d build/webview-dom-js-smoke tests/java/WebViewDomJsSmoke.java
	$(JAVA) -Djava.library.path=build -Dshiraz.frameworkResources=build/framework-res/framework-res.apk -cp build/webview-dom-js-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar WebViewDomJsSmoke
check: webview-dom-js-smoke

.PHONY: signing-metadata-smoke
signing-metadata-smoke: framework build/libshiraz-host.so
	mkdir -p build/signing-metadata-smoke
	javac --release 8 -cp build/framework/classes -d build/signing-metadata-smoke tests/java/InstallerSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/signing-metadata-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar InstallerSmoke build/signing-metadata-smoke --certificates
check: signing-metadata-smoke

.PHONY: resolver-properties-smoke
resolver-properties-smoke: framework build/libshiraz-host.so
	mkdir -p build/resolver-properties-smoke
	javac --release 8 -cp build/framework/classes -d build/resolver-properties-smoke tests/java/ResolverPropertiesSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/resolver-properties-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar shiraz.runtime.ResolverPropertiesSmoke
check: resolver-properties-smoke

.PHONY: play-services-smoke
play-services-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=0 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayServicesSmoke --marker PLAY_SERVICES_OFF_OK
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayServicesSmoke --marker PLAY_SERVICES_LOCAL_OK
check: play-services-smoke

.PHONY: play-location-smoke
play-location-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.LocationServicesSmoke --support PlayServicesSmoke --marker PLAY_LOCATION_OK
check: play-location-smoke

.PHONY: play-maps-smoke
play-maps-smoke: framework framework-resources build/libshiraz-host.so build/libshiraz-text.so build/libshiraz-path.so build/libshiraz-bitmap.so build/libshiraz-resources.so build/libshiraz-image.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayMapsSmoke --support PlayServicesSmoke --marker PLAY_MAPS_OK --framework-res build/framework-res/framework-res.apk
check: play-maps-smoke

.PHONY: play-privacy-smoke
play-privacy-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayPrivacySmoke --support PlayServicesSmoke --marker PLAY_PRIVACY_OK
check: play-privacy-smoke

.PHONY: play-configuration-smoke
play-configuration-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayConfigurationSmoke --support PlayServicesSmoke --marker PLAY_CONFIGURATION_OK
check: play-configuration-smoke

.PHONY: play-barcode-smoke
play-barcode-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayBarcodeSmoke --support PlayServicesSmoke --marker PLAY_BARCODE_OK
check: play-barcode-smoke

.PHONY: play-fonts-smoke
play-fonts-smoke: framework build/libshiraz-text.so build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 SHIRAZ_FONT_DIR="$(CURDIR)/.local/share/shiraz/fonts" python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayFontsSmoke --support PlayServicesSmoke --marker PLAY_FONTS_OK
check: play-fonts-smoke

.PHONY: play-accounts-smoke
play-accounts-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayAccountsSmoke --support PlayServicesSmoke --marker PLAY_ACCOUNTS_OK
check: play-accounts-smoke

.PHONY: play-client-smoke
play-client-smoke: framework build/libshiraz-host.so build/libshiraz-resources.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayClientSmoke --support PlayServicesSmoke --marker PLAY_CLIENT_OK
check: play-client-smoke

.PHONY: play-wearable-smoke
play-wearable-smoke: framework build/libshiraz-host.so
	SHIRAZ_INTERNAL_GOOGLE_SERVICES=1 python3 scripts/java_framework_smoke.py shiraz.runtime.gms.PlayWearableSmoke --support PlayServicesSmoke --marker PLAY_WEARABLE_OK
check: play-wearable-smoke

.PHONY: preference-encoding-smoke
preference-encoding-smoke: framework build/libshiraz-host.so
	python3 scripts/java_framework_smoke.py PreferenceEncodingSmoke --marker PREFERENCE_ENCODING_OK
check: preference-encoding-smoke

.PHONY: parcel-map-smoke
parcel-map-smoke: framework
	python3 scripts/java_framework_smoke.py ParcelMapSmoke --marker PARCEL_MAP_OK
check: parcel-map-smoke

.PHONY: service-parcel-smoke
service-parcel-smoke: framework
	python3 scripts/java_framework_smoke.py ServiceParcelSmoke --marker SERVICE_PARCEL_OK
check: service-parcel-smoke

# Independent AIDL proxies from the pinned microG sources. Optional, offline and test-only.
AIDL ?= aidl
KOTLINC ?= kotlinc
GMSCORE ?= context/GmsCore
.PHONY: play-interop-smoke
play-interop-smoke: framework framework-resources build/libshiraz-host.so build/libshiraz-text.so build/libshiraz-path.so build/libshiraz-bitmap.so build/libshiraz-resources.so build/libshiraz-image.so
	python3 scripts/play_services_interop.py --gmscore "$(GMSCORE)" --aidl "$(AIDL)" --kotlinc "$(KOTLINC)"

.PHONY: archive-package-smoke
archive-package-smoke: framework apk-fixture framework-resources build/libshiraz-host.so build/libshiraz-resources.so build/libshiraz-image.so
	mkdir -p build/archive-package-smoke
	javac --release 8 -cp build/framework/classes -d build/archive-package-smoke tests/java/ArchivePackageSmoke.java
	$(JAVA) -Djava.library.path=build -Dshiraz.frameworkResources=build/framework-res/framework-res.apk -cp build/archive-package-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar ArchivePackageSmoke build/apk-fixture/fixture.apk
check: archive-package-smoke

.PHONY: content-file-smoke
content-file-smoke: framework build/libshiraz-host.so
	mkdir -p build/content-file-smoke
	javac --release 8 -cp build/framework/classes -d build/content-file-smoke tests/java/ContentFileSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/content-file-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar ContentFileSmoke
check: content-file-smoke

.PHONY: documents-uri-smoke
documents-uri-smoke: framework
	mkdir -p build/documents-uri-smoke
	javac --release 8 -cp build/framework/classes -d build/documents-uri-smoke tests/java/DocumentsUriSmoke.java
	$(JAVA) -cp build/documents-uri-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar DocumentsUriSmoke
check: documents-uri-smoke

.PHONY: documents-provider-smoke
documents-provider-smoke: framework build/libshiraz-host.so
	mkdir -p build/documents-provider-smoke
	javac --release 8 -cp build/framework/classes -d build/documents-provider-smoke tests/java/DocumentsProviderCallSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/documents-provider-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar DocumentsProviderCallSmoke
check: documents-provider-smoke

.PHONY: host-documents-smoke
host-documents-smoke: framework build/libshiraz-host.so
	mkdir -p build/host-documents-smoke
	javac --release 8 -cp build/framework/classes -d build/host-documents-smoke tests/java/HostDocumentsSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/host-documents-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar HostDocumentsSmoke
check: host-documents-smoke

.PHONY: media-file-smoke
media-file-smoke: framework build/libshiraz-playback.so audio-mpeg-smoke
	mkdir -p build/media-file-smoke
	javac --release 8 -cp build/framework/classes -d build/media-file-smoke tests/java/MediaFileDecodeSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/media-file-smoke:build/framework/classes MediaFileDecodeSmoke build/audio-mpeg-smoke

.PHONY: font-features-smoke
font-features-smoke: framework build/libshiraz-text.so build/libshiraz-bitmap.so build/libshiraz-path.so
	mkdir -p build/font-features-smoke
	javac --release 8 -cp build/framework/classes -d build/font-features-smoke tests/java/FontFeaturesSmoke.java
	$(JAVA) -Xcheck:jni -Djava.library.path=build -cp build/font-features-smoke:build/framework/classes FontFeaturesSmoke
check: font-features-smoke

.PHONY: numeric-input-smoke
numeric-input-smoke: framework build/libshiraz-text.so build/libshiraz-resources.so
	mkdir -p build/numeric-input-smoke
	javac --release 8 -cp build/framework/classes -d build/numeric-input-smoke tests/java/NumericInputSmoke.java
	$(JAVA) -Xcheck:jni -Dshiraz.frameworkResources=build/framework-res/framework-res.apk -Djava.library.path=build -cp build/numeric-input-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar NumericInputSmoke
check: numeric-input-smoke

.PHONY: gles30-smoke
gles30-smoke: framework build/libshiraz-gles2.so build/libshiraz-gles1.so build/libEGL.so.1
	mkdir -p build/gles30-smoke
	javac --release 8 -cp build/framework/classes -d build/gles30-smoke tests/java/GLES30Smoke.java
	LD_LIBRARY_PATH="$(CURDIR)/build:$${LD_LIBRARY_PATH}" $(JAVA) -Xcheck:jni -Djava.library.path=build -cp build/gles30-smoke:build/framework/classes GLES30Smoke
check: gles30-smoke

.PHONY: gles-window-smoke
gles-window-smoke: framework build/libshiraz-gles2.so build/libshiraz-gles1.so build/libEGL.so.1 build/libshiraz-bitmap.so
	mkdir -p build/gles-window-smoke
	javac --release 8 -cp build/framework/classes -d build/gles-window-smoke tests/java/GlesWindowFramebufferSmoke.java
	LD_LIBRARY_PATH="$(CURDIR)/build:$${LD_LIBRARY_PATH}" LD_PRELOAD="libGLESv2.so.2$${LD_PRELOAD:+:$$LD_PRELOAD}" $(JAVA) -Xcheck:jni -Djava.library.path=build -cp build/gles-window-smoke:build/framework/classes GlesWindowFramebufferSmoke
check: gles-window-smoke

.PHONY: locale-defaults-smoke
locale-defaults-smoke: framework
	mkdir -p build/locale-defaults-smoke
	javac --release 8 -cp build/framework/classes -d build/locale-defaults-smoke tests/java/LocaleDefaultsSmoke.java
	$(JAVA) -cp build/locale-defaults-smoke:build/framework/classes LocaleDefaultsSmoke
check: locale-defaults-smoke

.PHONY: game-input-smoke
ifeq ($(shell uname -s),Darwin)
game-input-smoke: macos-game-input-smoke
else
game-input-smoke: framework build/libshiraz-host.so
	mkdir -p build/game-input-smoke
	javac --release 8 -cp build/framework/classes -d build/game-input-smoke tests/java/GameInputSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/game-input-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar GameInputSmoke
endif
check: game-input-smoke

.PHONY: file-observer-smoke
ifeq ($(shell uname -s),Darwin)
file-observer-smoke: macos-framework build/macos/libshiraz-host.so
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py FileObserverSmoke --marker FILE_OBSERVER_EVENTS_OK
else
file-observer-smoke: framework build/libshiraz-host.so
	mkdir -p build/file-observer-smoke
	javac --release 8 -cp build/framework/classes -d build/file-observer-smoke tests/java/FileObserverSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/file-observer-smoke:build/framework/classes FileObserverSmoke
endif
check: file-observer-smoke

.PHONY: split-resources-smoke
split-resources-smoke: framework apk-fixture framework-resources build/libshiraz-resources.so build/libshiraz-host.so
	SHIRAZ_TEST_JAVA="$(JAVA)" python3 scripts/split_resources_smoke.py
check: split-resources-smoke

.PHONY: modern-font-smoke
modern-font-smoke: framework build/libshiraz-text.so build/libshiraz-host.so
	mkdir -p build/modern-font-smoke
	javac --release 8 -cp build/framework/classes -d build/modern-font-smoke tests/java/ModernFontSmoke.java
	$(JAVA) -Djava.library.path=build -cp build/modern-font-smoke:build/framework/classes:context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar ModernFontSmoke .local/share/shiraz/fonts/NotoSerif-Regular.ttf
check: modern-font-smoke

.PHONY: bionic-elf-exports-smoke
bionic-elf-exports-smoke:
	@mkdir -p build
	$(CC) -Wall -Wextra -Werror tests/bionic_elf_exports.c -o build/test-bionic-elf-exports -ldl
	LD_LIBRARY_PATH="$(CURDIR)/.local/lib" build/test-bionic-elf-exports "$(CURDIR)/.local/lib/libc_bio.so.0"

# Static SvelteKit site and integrated browser builder; Go/WASM output stays local.
.PHONY: landing-dev landing-build landing-check
landing-dev:
	npm --prefix landing run dev
landing-build:
	npm --prefix landing run build
landing-check:
	npm --prefix landing run check

# Optional ARM64 platform proxies; build the pinned bridge first.
.PHONY: digitalis-platform-proxies digitalis-platform-smoke
digitalis-platform-proxies: build/libandroid.so build/libEGL_shiraz.so.1 build/libOpenSLES.so.1
	@test -f build/digitalis-host/libberberis_arm64.so || { echo 'Run make runtime-digitalis first'; exit 1; }
	@set -e; for kind in nativewindow egl gles2 gles3 android_runtime android opensles mediandk; do python3 scripts/digitalis/build_nativewindow_proxy.py --kind $$kind; done

digitalis-platform-smoke:
	@test -n "$(DIGITALIS_GUEST_SYSTEM)" || { echo 'Set DIGITALIS_GUEST_SYSTEM to the pinned guest-support system directory'; exit 1; }
	python3 scripts/digitalis/platform_smoke.py --guest-system "$(DIGITALIS_GUEST_SYSTEM)"

ifeq ($(shell uname -s),Darwin)
include mk/darwin.mk
endif

.PHONY: api-probe-apk
api-probe-apk:
	uv run --no-project python scripts/build_api_probe.py

.PHONY: api-probe-check
api-probe-check: api-probe-apk
	uv run --no-project python -m unittest discover -s tests -p test_api_probe.py -v

include mk/api-probe.mk

.PHONY: bitmap-clear-smoke
ifeq ($(shell uname -s),Darwin)
bitmap-clear-smoke: macos-framework build/macos/libshiraz-bitmap.so
else
bitmap-clear-smoke: framework build/libshiraz-bitmap.so
endif
bitmap-clear-smoke:
	uv run --no-project python scripts/bitmap_clear_smoke.py

.PHONY: ui-performance-smoke
ifeq ($(shell uname -s),Darwin)
ui-performance-smoke: macos-framework macos-runtime-libs macos-graphics-libs macos-framework-resources
else
ui-performance-smoke: build framework framework-resources
endif
ui-performance-smoke:
	uv run --no-project python scripts/ui_performance_smoke.py

.PHONY: compatibility-apks
compatibility-apks:
	uv run --no-project python scripts/fetch_compatibility_apks.py

.PHONY: probe-interaction-benchmark
probe-interaction-benchmark: api-probe-ready
	uv run --no-project python scripts/benchmark_probe_interaction.py

.PHONY: launcher
launcher:
	cd go-server && task run

include mk/network.mk

# Regenerate measured inventories after rebuilding the local framework. No app data is imported.
.PHONY: landing-compatibility-data
ifeq ($(shell uname -s),Darwin)
landing-compatibility-data: $(if $(wildcard mk/darwin.mk),macos-framework,framework)
else
landing-compatibility-data: framework
endif
	uv run --no-project python scripts/update_compatibility_tracker.py

# Functional concurrency regression for the pinned host DX dependency.
DX_JAR ?= $(ART_HOST)/framework/dx.jar
.PHONY: dx-method-handles-check
dx-method-handles-check:
	uv run --no-project python scripts/check_dx_method_handles.py --dx-jar "$(DX_JAR)"

# Check every recorded postimage from the pin, even when a cache already looks final.
BOOTSTRAP_PATCH_HOST ?= $(shell uname -s)
.PHONY: bootstrap-patch-check
bootstrap-patch-check:
	uv run --no-project python scripts/check_bootstrap_patches.py --host "$(BOOTSTRAP_PATCH_HOST)"

include mk/launcher.mk

include mk/pending-intent.mk
include mk/ndk.mk
include mk/windows.mk

# Optional upstream Apache HTTP compatibility; inputs and notices stay local.
.PHONY: legacy-http
legacy-http:
	@test -n "$(LEGACY_HTTP_JARS)" -a -n "$(LEGACY_HTTP_NOTICES)" || { echo 'Set LEGACY_HTTP_JARS and LEGACY_HTTP_NOTICES to local upstream files'; exit 1; }
	uv run --no-project python scripts/build_legacy_http.py $(foreach jar,$(LEGACY_HTTP_JARS),--jar $(jar)) $(foreach notice,$(LEGACY_HTTP_NOTICES),--notice $(notice)) $(LEGACY_HTTP_OPTIONS)

.PHONY: authenticator-metadata-smoke
authenticator-metadata-smoke: macos-framework
	uv run --no-project python scripts/bootstrap_apksig.py
	uv run --no-project python scripts/build_macos_fixture.py --fixture background
	uv run --no-project python scripts/build_macos_fixture.py --fixture authenticator
	SHIRAZ_TEST_AUTHENTICATOR=1 uv run --no-project python -m unittest discover -s tests -p test_apk_verifier.py -v

.PHONY: explicit-activity-smoke
explicit-activity-smoke: macos-framework
	uv run --no-project python scripts/bootstrap_apksig.py
	uv run --no-project python scripts/build_macos_fixture.py --fixture background
	uv run --no-project python scripts/build_macos_fixture.py --fixture authenticator
	uv run --no-project python scripts/build_macos_fixture.py --fixture activity-caller
	SHIRAZ_TEST_EXPLICIT_ACTIVITY=1 uv run --no-project python -m unittest discover -s tests -p test_apk_verifier.py -v

# Passive native host observation; independent of the ART/JNI library.
.PHONY: macos-job-network
macos-job-network: build/macos/libshiraz-job-network.dylib
build/macos/libshiraz-job-network.dylib: native/darwin/job_network.cpp
	@mkdir -p build/macos
	xcrun clang++ -std=c++17 -O2 -Wall -Wextra -Werror -fblocks -dynamiclib $< -framework Network -o $@

# Optional logind backend, loaded dynamically without desktop-shell dependencies.
build: build/libshiraz-power.so build/libshiraz-location.so build/libshiraz-trust.so
build/libshiraz-power.so: native/power.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp include/shiraz/logind_power.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/power.cpp native/backends/common/resource_lease.cpp -o $@ -pthread -ldl

# Linux host location bridge (GeoClue2 + XDG Desktop Portal via dlopen libdbus-1).
build/libshiraz-location.so: native/linux/location.cpp native/backends/common/resource_lease.cpp native/backends/common/resource_lease.hpp
	@mkdir -p build
	@pkg-config --exists dbus-1 || { echo 'Linux location bridge requires libdbus-1 headers.'; exit 1; }
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) $(NOTIFICATION_CFLAGS) -fPIC -shared -Wl,-z,defs native/linux/location.cpp native/backends/common/resource_lease.cpp -o $@ -pthread -ldl

build/libshiraz-mock-location-dbus.so: tests/native/linux_location_dbus_fixture.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(NOTIFICATION_CFLAGS) -fPIC -shared tests/native/linux_location_dbus_fixture.cpp -o $@ -pthread
build/test-linux-location: tests/native/linux_location.cpp build/libshiraz-location.so build/libshiraz-mock-location-dbus.so
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) tests/native/linux_location.cpp -o $@ -pthread -ldl
.PHONY: linux-location-smoke
linux-location-smoke: build/test-linux-location build/libshiraz-location.so build/libshiraz-mock-location-dbus.so
	./build/test-linux-location "$(CURDIR)/build/libshiraz-location.so" "$(CURDIR)/build/libshiraz-mock-location-dbus.so"
check: linux-location-smoke

# Linux host TLS CA trust store bridge (reads system PEM CA bundles).
build/libshiraz-trust.so: native/linux/trust.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) -fPIC -shared -Wl,-z,defs native/linux/trust.cpp -o $@

build/test-linux-trust: tests/native/linux_trust.cpp build/libshiraz-trust.so
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(JNI_CFLAGS) tests/native/linux_trust.cpp -o $@ -ldl
.PHONY: linux-trust-smoke
linux-trust-smoke: build/test-linux-trust build/libshiraz-trust.so
	./build/test-linux-trust "$(CURDIR)/build/libshiraz-trust.so"
check: linux-trust-smoke

build/test-window-queue-common: tests/native/window_queue_common.cpp include/shiraz/window_queue_common.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) tests/native/window_queue_common.cpp -o $@ -pthread
.PHONY: window-queue-common-smoke
window-queue-common-smoke: build/test-window-queue-common
	./build/test-window-queue-common
check: window-queue-common-smoke

.PHONY: host-location-manager-smoke
host-location-manager-smoke: framework
	mkdir -p build/host-location-manager-smoke
	javac --release 8 -cp build/framework/classes -d build/host-location-manager-smoke tests/java/HostLocationManagerSmoke.java
	$(JAVA) -cp build/host-location-manager-smoke:build/framework/classes HostLocationManagerSmoke
check: host-location-manager-smoke

.PHONY: native-power-smoke
native-power-smoke: build/shiraz-framework.jar build/libshiraz-power.so build/libshiraz-host.so
	uv run --no-project python scripts/java_framework_smoke.py NativePowerSmoke --marker NATIVE_POWER_ASSERTIONS_OK --keep-framework

build/power-bus-fixture.so: tests/native/power_bus_fixture.cpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -fPIC -shared $< -o $@
build/test-logind-power: tests/native/logind_power.cpp include/shiraz/logind_power.hpp
	@mkdir -p build
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $< -o $@ -ldl
.PHONY: logind-power-protocol-test
logind-power-protocol-test: build/power-bus-fixture.so build/test-logind-power
	build/test-logind-power $(CURDIR)/build/power-bus-fixture.so

.PHONY: date-picker-smoke
date-picker-smoke:
	python3 scripts/java_framework_smoke.py DatePickerSmoke --marker DATE_PICKER_OK --framework-res build/framework-res/framework-res.apk

.PHONY: device-policy-smoke
device-policy-smoke:
	python3 scripts/java_framework_smoke.py DevicePolicySmoke --marker DEVICE_POLICY_OK

.PHONY: stable-density-smoke
stable-density-smoke:
	python3 scripts/java_framework_smoke.py StableDensitySmoke --marker STABLE_DENSITY_OK --framework-res build/framework-res/framework-res.apk

.PHONY: job-work-item-smoke
job-work-item-smoke:
	python3 scripts/java_framework_smoke.py JobWorkItemSmoke --marker JOB_WORK_ITEM_OK

.PHONY: job-work-channel-smoke
job-work-channel-smoke:
	python3 scripts/java_framework_smoke.py shiraz.runtime.JobWorkChannelSmoke --marker JOB_WORK_CHANNEL_OK

.PHONY: job-work-apk-fixture job-work-apk-smoke
job-work-apk-fixture:
	python3 scripts/build_macos_fixture.py --fixture job-work
job-work-apk-smoke: macos-framework apksig-deps job-work-apk-fixture
	PYTHONPATH=src uv run --no-project python tests/job_work_apk_probe.py

.PHONY: secure-long-setting-smoke
secure-long-setting-smoke:
	python3 scripts/java_framework_smoke.py SecureLongSettingSmoke --marker SECURE_LONG_SETTING_OK

.PHONY: add-account-endpoint-smoke
add-account-endpoint-smoke: macos-framework
	uv run --no-project python scripts/java_framework_smoke.py shiraz.runtime.AddAccountEndpointSmoke --marker ADD_ACCOUNT_ENDPOINT_OK

.PHONY: cross-signer-add-account-smoke
cross-signer-add-account-smoke: macos-framework apksig-deps
	uv run --no-project python scripts/build_macos_fixture.py --fixture authenticator
	uv run --no-project python scripts/build_macos_fixture.py --fixture activity-caller
	PYTHONPATH=src uv run --no-project python tests/cross_signer_add_account_probe.py

.PHONY: delete-preferences-smoke
delete-preferences-smoke: macos-framework
	uv run --no-project python scripts/java_framework_smoke.py DeletePreferencesSmoke --marker DELETE_PREFERENCES_OK

.PHONY: protected-storage-smoke
protected-storage-smoke: macos-framework
	uv run --no-project python scripts/java_framework_smoke.py shiraz.runtime.ProtectedStorageSmoke --marker PROTECTED_STORAGE_OK

.PHONY: uri-absolute-path-smoke
uri-absolute-path-smoke: macos-framework
	uv run --no-project python scripts/java_framework_smoke.py UriAbsolutePathSmoke --marker URI_ABSOLUTE_PATH_OK

.PHONY: multiprocess-preferences-smoke
multiprocess-preferences-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py MultiProcessPreferencesSmoke --marker MULTIPROCESS_PREFERENCES_OK

.PHONY: persistent-data-block-smoke
persistent-data-block-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py PersistentDataBlockSmoke --marker PERSISTENT_DATA_BLOCK_ABSENT_OK

.PHONY: sqlite-idle-timeout-smoke
sqlite-idle-timeout-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py SQLiteIdleTimeoutSmoke --marker SQLITE_IDLE_TIMEOUT_OK

.PHONY: service-binding-flags-smoke
service-binding-flags-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py ServiceBindingFlagsSmoke --marker SERVICE_BINDING_FLAGS_OK

.PHONY: intent-extras-loader-smoke
intent-extras-loader-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py IntentExtrasLoaderSmoke --marker INTENT_EXTRAS_LOADER_OK

.PHONY: package-metadata-stream-smoke
package-metadata-stream-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py PackageMetadataStreamSmoke --runtime art --marker PACKAGE_METADATA_STREAM_OK

.PHONY: pending-intent-authority-test
pending-intent-authority-test:
	PYTHONPATH=src:tests uv run --no-project --python 3.12 python -m unittest test_pending_intent_store

.PHONY: pending-intent-wire-smoke
pending-intent-wire-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py shiraz.runtime.PendingIntentWireSmoke --marker PENDING_INTENT_WIRE_OK

.PHONY: pending-intent-dispatch-test
pending-intent-dispatch-test:
	PYTHONPATH=src:tests uv run --no-project --python 3.12 python -m unittest test_pending_intent_dispatch

.PHONY: pending-intent-delivery-smoke
pending-intent-delivery-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py shiraz.runtime.PendingIntentDeliverySmoke --marker PENDING_INTENT_DELIVERY_OK

.PHONY: parcel-byte-array-slice-smoke
parcel-byte-array-slice-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py ParcelByteArraySliceSmoke --marker PARCEL_BYTE_ARRAY_SLICE_OK

.PHONY: pending-intent-snapshot-smoke
pending-intent-snapshot-smoke: macos-framework
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py shiraz.runtime.PendingIntentSnapshotSmoke --marker PENDING_INTENT_SNAPSHOT_OK
	uv run --no-project --python 3.12 python scripts/java_framework_smoke.py shiraz.runtime.ParcelOwnedCopySmoke --marker PARCEL_OWNED_COPY_OK --runtime art

CARGO ?= cargo
RUST_MANIFEST ?= rust/Cargo.toml

# The Python development launcher uses the same fail-closed Linux helper
# as the standalone CLI, including its private mount namespace.
ifeq ($(shell uname -s),Linux)
build: build/shiraz-sandbox-exec
build/shiraz-sandbox-exec: $(shell rg --files rust/apps/shiraz-sandbox-exec rust/crates/host/shiraz-sandbox rust/crates/host/shiraz-platform rust/crates/core/shiraz-types) rust/Cargo.toml rust/Cargo.lock
	@mkdir -p build
	$(CARGO) build --manifest-path $(RUST_MANIFEST) --locked -p shiraz-sandbox-exec --target-dir "$(RUST_STANDALONE_DIR)"
	install -m 755 "$(RUST_STANDALONE_DIR)/debug/shiraz-sandbox-exec" $@
endif
RUST_NDK_LIBS := -p shiraz-binder -p shiraz-elf-loader -p shiraz-icu -p shiraz-media -p shiraz-window
RUST_NDK_PACKAGES := -p shiraz-ndk $(RUST_NDK_LIBS)

.PHONY: rust-cmd rust-cmd-check
rust-cmd:
	python3 scripts/generate_rust_cmd.py
rust-cmd-check:
	python3 scripts/generate_rust_cmd.py --check
	python3 rust/tests/test_generate_cmd.py
	$(CARGO) test --locked --manifest-path $(RUST_MANIFEST) -p shiraz-cli --test cmd_catalog

.PHONY: rust-ndk-test rust-ndk-audit rust-ndk-check
rust-ndk-test:
	$(CARGO) test --locked --manifest-path $(RUST_MANIFEST) $(RUST_NDK_PACKAGES)
rust-ndk-audit:
	# Rustdoc resolves links to other crates only once their HTML is available.
	RUSTDOCFLAGS="$(RUSTDOCFLAGS) -Dwarnings" $(CARGO) doc --locked --no-deps --manifest-path $(RUST_MANIFEST) $(RUST_NDK_LIBS)
	RUSTDOCFLAGS="$(RUSTDOCFLAGS) -Dwarnings" $(CARGO) doc --locked --no-deps --manifest-path $(RUST_MANIFEST) -p shiraz-ndk
	python3 scripts/check_rust_ndk.py --cargo "$(CARGO)" --manifest "$(RUST_MANIFEST)" --docs
rust-ndk-check: rust-ndk-test rust-ndk-audit
	$(CARGO) fmt --manifest-path $(RUST_MANIFEST) $(RUST_NDK_PACKAGES) -- --check
	$(CARGO) clippy --locked --manifest-path $(RUST_MANIFEST) $(RUST_NDK_PACKAGES) --all-targets -- -D warnings

.PHONY: rust-build rust-release rust-check rust-clippy rust-fmt rust-test rust-wasm-check rust-parity rust-e2e rust-warm-pool rust-android-fonts rust-android-process
rust-build:
	$(CARGO) build --manifest-path $(RUST_MANIFEST) --workspace
rust-release:
	$(CARGO) build --manifest-path $(RUST_MANIFEST) --workspace --release

# Use Cargo's separate build directory so cleanup never touches final outputs,
# the developer's incremental cache, or another concurrent build.
.PHONY: rust-build-clean rust-release-clean
rust-build-clean rust-release-clean:
	@set -eu; mkdir -p build; \
	scratch=$$(mktemp -d "$$PWD/build/rust-cargo.XXXXXXXX"); \
	trap 'rm -rf -- "$$scratch"' EXIT; \
	trap 'exit 1' HUP INT TERM; \
	CARGO_BUILD_BUILD_DIR="$$scratch" $(MAKE) $(@:-clean=)

# Copyable Linux CLI. Keep the Cargo-only developer build independent of ART.
RUST_STANDALONE_TARGET := $(HOST_ARCH)-unknown-linux-musl
RUST_MUSL_CC := CC_$(subst -,_,$(RUST_STANDALONE_TARGET))
RUST_MUSL_LINKER := CARGO_TARGET_$(shell echo $(RUST_STANDALONE_TARGET) | tr 'a-z-' 'A-Z_')_LINKER
RUST_STANDALONE_DIR := $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR),rust/target)
.PHONY: rust-launch-bridges rust-standalone rust-standalone-bins rust-standalone-package rust-standalone-smoke rust-standalone-release
# ART is a host glibc process even when its launcher is a static musl binary.
# Keep the Rust libraries separate from the legacy launcher's native targets.
rust-launch-bridges:
	$(CARGO) build --manifest-path $(RUST_MANIFEST) --locked --release --target-dir "$(RUST_STANDALONE_DIR)" \
		-p shiraz-android-process -p shiraz-warm-pool-jni
	install -Dm755 "$(RUST_STANDALONE_DIR)/release/libshiraz_android_process.so" build/libshiraz_android_process.so
	install -Dm755 "$(RUST_STANDALONE_DIR)/release/libshiraz_warm_pool_jni.so" build/libshiraz_warm_pool_jni.so

rust-standalone:
	$(MAKE) runtime-art
	$(MAKE) build framework ndk-build system-video build/libEGL_shiraz.so.1
	$(MAKE) rust-standalone-package

rust-standalone-bins:
	@set -e; \
	compiler=$$(command -v musl-gcc || true); \
	if [ -z "$$compiler" ] && command -v zig >/dev/null; then \
		compiler="$(CURDIR)/scripts/zig_musl_cc.sh"; \
		export SHIRAZ_MUSL_ARCH="$(HOST_ARCH)"; \
		if [ "$(HOST_ARCH)" = aarch64 ]; then \
			export $(RUST_MUSL_LINKER)="$${$(RUST_MUSL_LINKER):-rust-lld}"; \
		fi; \
		export ZIG_GLOBAL_CACHE_DIR="$${ZIG_GLOBAL_CACHE_DIR:-$(abspath $(RUST_STANDALONE_DIR))/zig-cache}"; \
	fi; \
	if [ -n "$$compiler" ]; then \
		export $(RUST_MUSL_CC)="$${$(RUST_MUSL_CC):-$$compiler}"; \
		export $(RUST_MUSL_LINKER)="$${$(RUST_MUSL_LINKER):-$$compiler}"; \
	fi; \
	$(CARGO) build --manifest-path $(RUST_MANIFEST) --locked --release --bins \
		--target $(RUST_STANDALONE_TARGET) --target-dir "$(RUST_STANDALONE_DIR)" \
		-p shiraz-cli -p shiraz-daemon -p shiraz-sandbox-exec -p shiraz-standalone

rust-standalone-package: rust-standalone-bins rust-launch-bridges
	python3 scripts/build_standalone_cli.py --bin-dir "$(RUST_STANDALONE_DIR)/$(RUST_STANDALONE_TARGET)/release" \
		$(if $(filter yes,$(RUST_STANDALONE_RELEASE)),--release-manifest "$(RUST_MANIFEST)")

rust-standalone-release:
	$(MAKE) rust-standalone RUST_STANDALONE_RELEASE=yes
	$(MAKE) rust-standalone-smoke
	cd dist/rust-cli/bin && sha256sum --check shiraz.sha256

build/test-pipewire-capture: tests/native/pipewire_capture.cpp build/libshiraz-capture.so
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $< -o $@ -Lbuild -lshiraz-capture

rust-standalone-smoke: $(if $(filter yes,$(TEST_PIPEWIRE)),build/test-pipewire-capture)
	python3 scripts/build_macos_fixture.py --fixture standalone
	$(CC) -shared -fPIC -nostdlib -Wl,-z,defs $(JNI_CFLAGS) tests/bionic_load.c -o build/standalone-apk/libshiraz-bionic-probe.so
	# Require Android libc so a host dlopen fallback cannot mask a broken guest loader.
	$(if $(wildcard .local/bin/patchelf),.local/bin/patchelf,patchelf) --add-needed libc.so build/standalone-apk/libshiraz-bionic-probe.so
	python3 scripts/standalone_smoke.py $(if $(filter yes,$(TEST_PIPEWIRE)),--pipewire-probe build/test-pipewire-capture) \
		$(if $(filter yes,$(TEST_HOSTED_USERNS)),--github-hosted-userns)

rust-check:
	$(CARGO) check --manifest-path $(RUST_MANIFEST) --workspace --all-targets
rust-clippy:
	$(CARGO) clippy --manifest-path $(RUST_MANIFEST) --workspace --all-targets -- -D warnings
rust-fmt:
	$(CARGO) fmt --manifest-path $(RUST_MANIFEST) --all -- --check
rust-test:
	$(CARGO) test --manifest-path $(RUST_MANIFEST) --workspace
rust-wasm-check:
	$(CARGO) check --manifest-path $(RUST_MANIFEST) --target wasm32-unknown-unknown -p shiraz-types -p shiraz-wire -p shiraz-apk -p shiraz-verify -p shiraz-ostree -p shiraz-ndk
	$(CARGO) check --manifest-path $(RUST_MANIFEST) --target wasm32-unknown-unknown --no-default-features -p shiraz-pkg
	$(CARGO) check --manifest-path $(RUST_MANIFEST) --target wasm32-unknown-unknown --no-default-features -p shiraz-fdroid
rust-parity:
	@for s in rust/tests/parity/part*.py; do \
		echo "==> $$s"; \
		python3 "$$s" || exit 1; \
	done
rust-e2e:
	python3 rust/tests/e2e/runner.py --tier all --mode rust
rust-warm-pool:
	$(CARGO) build --manifest-path $(RUST_MANIFEST) -p shiraz-warm-pool-jni
rust-android-fonts:
	$(CARGO) build --manifest-path $(RUST_MANIFEST) -p shiraz-android-fonts
rust-android-process:
	$(CARGO) build --manifest-path $(RUST_MANIFEST) -p shiraz-android-process

ifeq ($(shell uname -s),Linux)
.PHONY: installed-launcher-smoke
installed-launcher-smoke: framework build/libshiraz-host.so
	python3 scripts/java_framework_smoke.py shiraz.runtime.InstalledLauncherSmoke --runtime art --marker INSTALLED_LAUNCHER_OK
check: installed-launcher-smoke
endif
