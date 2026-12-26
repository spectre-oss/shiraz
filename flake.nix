{
  description = "Shiraz Rust development and AppImage build tools";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/b6018f87da91d19d0ab4cf979885689b469cdd41";
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forSystems = f: nixpkgs.lib.genAttrs systems (system: f system);
      rustToolchain = system: rust-overlay.packages.${system}.rust.minimal.override {
        extensions = [ "clippy" "rustfmt" ];
      };
    in {
      packages = forSystems (system:
        let
          pkgs = import nixpkgs { inherit system; };
          toolchain = rustToolchain system;
          platform = pkgs.makeRustPlatform { cargo = toolchain; rustc = toolchain; };
        in {
          rust = platform.buildRustPackage {
            pname = "shiraz-rust";
            version = pkgs.lib.removeSuffix "\n" (builtins.readFile ./VERSION);
            # Keep app data, native artifacts and the cross-linker config out
            # of the native Cargo build.
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                ./VERSION ./LICENSES ./rust/Cargo.toml ./rust/Cargo.lock
                ./rust/apps ./rust/crates ./rust/third_party
              ];
            };
            cargoRoot = "rust";
            buildAndTestSubdir = "rust";
            cargoLock.lockFile = ./rust/Cargo.lock;
            cargoBuildFlags = [ "--workspace" ];
            cargoTestFlags = [ "-p" "shiraz-cli" "--test" "cli_tests" ];
            checkFlags = [ "cli_version_help_and_error_exit_codes" ];
            preBuild = ''
              export CARGO_BUILD_BUILD_DIR="$NIX_BUILD_TOP/cargo-build"
            '';
            postFixup = ''
              # The GPU backend loads EGL dynamically via dlopen.
              for file in "$out/bin/shiraz-gpu-bench" "$out/lib/libshiraz_gpu.so"; do
                patchelf --add-rpath "${pkgs.libglvnd}/lib" "$file"
              done
            '';
            meta.mainProgram = "shiraz-cli";
          };
        } // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isAarch64 {
          aapt2 = import ./packaging/nix-aapt2-arm64.nix { inherit pkgs; };
        });

      devShells = forSystems (system:
        let pkgs = import nixpkgs { inherit system; };
        in {
          native = import ./packaging/nix-shell.nix { inherit pkgs; rust = rustToolchain system; };
          rust = pkgs.mkShell {
            packages = [
              (rustToolchain system)
              pkgs.gnumake
              pkgs.python3
            ] ++ pkgs.lib.optionals pkgs.stdenv.isLinux [
              (import ./packaging/nix-rust-test-env.nix { inherit pkgs; })
            ];
            buildInputs = [ pkgs.libogg pkgs.libopus ];
            shellHook = ''
              export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.libglvnd pkgs.libogg pkgs.libopus ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            '' + pkgs.lib.optionalString (system == "aarch64-linux") ''
              # Override rust/.cargo's cross compiler when building on ARM64.
              export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$CC"
              export CC_aarch64_unknown_linux_gnu="$CC"
              export AR_aarch64_unknown_linux_gnu="$AR"
            '';
          };

          default = pkgs.mkShellNoCC {
            packages = with pkgs; [
              autoconf automake bison cargo clippy cmake curl erofs-utils file flex
              gettext git go gnumake gzip jdk17_headless libtool libunwind meson ninja
              nodejs_22 patchelf python3 ripgrep rustc rustfmt unzip uv xz zip zstd
            ];
            shellHook = ''
              export PKG_CONFIG_PATH="${pkgs.libunwind.dev}/lib/pkgconfig''${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
              export LD_LIBRARY_PATH="${pkgs.libunwind}/lib''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
              export SHIRAZ_LIBUNWIND_SO8="${pkgs.libunwind}/lib/libunwind.so.8"
            '';
          };
        });
    };
}
