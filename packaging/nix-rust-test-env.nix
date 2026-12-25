# SPDX-License-Identifier: GPL-3.0-only
# Several Linux fixtures spawn /usr/bin/python3 and /bin utilities with
# a deliberately empty environment. Supply those paths only inside tests.
{ pkgs }:
let
  # bash in nixpkgs defaults to /no-such-path under env -i. The mock
  # interpreters deliberately clear their environment before running.
  sh = pkgs.writeShellScript "shiraz-test-sh" ''
    if [ -z "''${PATH:-}" ] || [ "$PATH" = /no-such-path ]; then
      export PATH=/usr/bin:/bin
    fi
    exec ${pkgs.bash}/bin/sh "$@"
  '';
  tools = pkgs.buildEnv {
    name = "shiraz-linux-test-tools";
    paths = with pkgs; [
      binutils coreutils diffutils findutils gawk gnugrep gnused python3 which
    ];
    pathsToLink = [ "/bin" ];
    postBuild = ''
      ln -s ${sh} "$out/bin/sh"
      ln -s ${pkgs.bash}/bin/bash "$out/bin/bash"
    '' + pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isAarch64 ''
      # Use the native ARM64 compiler for the ARM64 ELF and glibc probes.
      ln -s ${pkgs.stdenv.cc}/bin/cc "$out/bin/aarch64-linux-gnu-gcc"
    '';
  };
in pkgs.writeShellScriptBin "shiraz-test-env" ''
  set -euo pipefail
  if [ ! -f rust/Cargo.lock ] || [ "$#" -eq 0 ]; then
    echo "Run shiraz-test-env COMMAND from the Shiraz source root" >&2
    exit 2
  fi
  root=$(pwd -P)
  cache=''${CARGO_HOME:-$HOME/.cargo}
  target=''${CARGO_TARGET_DIR:-$root/rust/target}
  mkdir -p "$target" "$root/build"
  target=$(realpath "$target")
  cache=$(realpath "$cache")
  # Keep a visible session leader and process group inside the PID namespace.
  # Otherwise getsid(0) and getpgid(0) can return zero to the worker tests.
  # GLVND normally discovers Mesa under /run/opengl-driver on NixOS.
  # Use the pinned surfaceless driver here without exposing host GPU devices.
  exec ${pkgs.bubblewrap}/bin/bwrap --die-with-parent --unshare-all --new-session \
    --ro-bind /nix/store /nix/store --proc /proc --dev /dev --tmpfs /tmp \
    --ro-bind ${tools}/bin /bin --symlink /bin /usr/bin \
    --ro-bind /etc/passwd /etc/passwd --ro-bind /etc/group /etc/group \
    --ro-bind "$root" "$root" --chdir "$root" --tmpfs "$root/build" \
    --bind "$target" "$target" \
    --ro-bind "$cache/registry" "$cache/registry" \
    --setenv PATH "$PATH:/bin" --setenv CARGO_HOME "$cache" --setenv CARGO_NET_OFFLINE true \
    --setenv CARGO_TARGET_DIR "$target" --setenv HOME /tmp/home --dir /tmp/home \
    --setenv TMPDIR /tmp --setenv TEMP /tmp --setenv TMP /tmp \
    --setenv __EGL_VENDOR_LIBRARY_FILENAMES ${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json \
    --setenv LIBGL_ALWAYS_SOFTWARE true \
    --unsetenv XDG_RUNTIME_DIR --unsetenv DBUS_SESSION_BUS_ADDRESS \
    --unsetenv WAYLAND_DISPLAY --unsetenv DISPLAY -- "$@"
''
