# SPDX-License-Identifier: GPL-3.0-only
# Google's Maven build is x86_64-only on Linux. Use the ARM64 aapt2 and
# matching Android libraries from Debian trixie, extracted without running
# package scripts. Hashes from main/binary-arm64/Packages, 2026-11-21.
{ pkgs }:
let
  inherit (pkgs) lib;
  deb = file: sha256: pkgs.fetchurl {
    url = "https://deb.debian.org/debian/pool/main/${file}";
    inherit sha256;
  };
  deps = [
    (deb "7/7zip/7zip_25.01+dfsg-1~deb13u2_arm64.deb"
      "1cee2b61a2107fedd3d8c31265171ef6fbfb86a0a995df98a6066dfca66b1982")
    (deb "a/android-platform-frameworks-base/aapt_14~beta1-3_arm64.deb"
      "e5b7af14be126c7c9ea17fb98ea7575f2b9b86d56034711f7582d6afbbd5e6ee")
    (deb "a/android-platform-frameworks-base/android-libaapt_14~beta1-3_arm64.deb"
      "cc3e226dddaa2286fe13b3d3e0421b665a87169a1864493107abb29e54bf7321")
    (deb "a/android-platform-frameworks-base/android-libandroidfw_14~beta1-3_arm64.deb"
      "10761936b069e907ad88889ee359fcebf2b3ebe56e78416e08019a5a9d00c489")
    (deb "a/android-platform-tools/android-libbacktrace_34.0.5-12_arm64.deb"
      "04c1dac957f1c8ddd4226517ae08cab061b9e9f788857babdcb5493f43215483")
    (deb "a/android-platform-tools/android-libbase_34.0.5-12_arm64.deb"
      "1b1460faa12cf04611cb58ff02808608fd2e3be642b72752a189c4ab84112a20")
    (deb "a/android-platform-tools/android-libcutils_34.0.5-12_arm64.deb"
      "683ec66783e0d54e91bee661af7f758528b2c85163d585ae936d1cfd5bf8d661")
    (deb "a/android-platform-tools/android-liblog_34.0.5-12_arm64.deb"
      "7ce80b00c4592d0021ce2973d922f1c014fbbe33a289690732dfb556bfbbec96")
    (deb "a/android-platform-tools/android-libutils_34.0.5-12_arm64.deb"
      "c397f2a00a5ecdd7c59bb49b22bd97729a416cdd37616e99a410f31e47f809c0")
    (deb "a/android-platform-tools/android-libziparchive_34.0.5-12_arm64.deb"
      "fe92ec46af11b26bcb51d107d7e016fdaa9fa60186bcda7289ada0be05e67b11")
    (deb "p/protobuf/libprotobuf32t64_3.21.12-11+deb13u1_arm64.deb"
      "51bf38fcca667be0deef732a903563ee6ffa9bfc04433310c2c49e4c92d06b09")
  ];
in
assert pkgs.stdenv.hostPlatform.system == "aarch64-linux";
pkgs.stdenvNoCC.mkDerivation {
  pname = "aapt2-arm64";
  version = "14-beta1-3";
  nativeBuildInputs = [ pkgs.binutils pkgs.xz pkgs.patchelf ];
  dontPatchELF = true;
  dontStrip = true;
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    mkdir unpacked
    for package in ${lib.escapeShellArgs deps}; do
      ar p "$package" data.tar.xz | tar -xJ -C unpacked
    done
    install -Dm755 unpacked/usr/bin/aapt2 "$out/bin/aapt2"
    mkdir -p "$out/lib"
    cp -a unpacked/usr/lib/aarch64-linux-gnu/android/*.so* "$out/lib/"
    cp -a unpacked/usr/lib/aarch64-linux-gnu/libprotobuf.so* "$out/lib/"
    install -m755 "$(find unpacked/usr/lib -name 7z.so -print -quit)" "$out/lib/7z.so"
    mkdir -p "$out/share"
    cp -a unpacked/usr/share/doc "$out/share/doc"
    # Clear Debian's RUNPATH so the executable's RPATH also supplies indirect
    # dependencies after the fixture builder copies it to the build directory.
    for file in "$out"/lib/*.so.0; do
      patchelf --remove-rpath "$file"
    done
    patchelf --set-interpreter "$(cat ${pkgs.stdenv.cc}/nix-support/dynamic-linker)" \
      --force-rpath --set-rpath "$out/lib:${lib.makeLibraryPath (with pkgs; [ stdenv.cc.cc.lib libbsd libpng expat zlib ])}" \
      "$out/bin/aapt2"
    runHook postInstall
  '';
  doInstallCheck = true;
  installCheckPhase = ''
    "$out/bin/aapt2" version 2>&1 | grep -F 'Android Asset Packaging Tool (aapt)'
  '';
}
