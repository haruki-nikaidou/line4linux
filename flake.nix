{
  description = "line4linux: an unofficial LINE client for Linux";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, rust-overlay, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (
            import nixpkgs {
              inherit system;
              overlays = [ rust-overlay.overlays.default ];
            }
          )
        );
    in
    {
      devShells = forAllSystems (
        pkgs:
        let
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          # gpui-ce dlopens Wayland, xkbcommon, Vulkan and EGL at run time
          # (docs/src/prepare/gpui-ce.md §3.3-§3.4), so they go on LD_LIBRARY_PATH too.
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            libx11
            libxcb
            libxcursor
            libxi
            libxrandr
            vulkan-loader
            libGL
            mesa
            libdrm
            fontconfig
            freetype
          ];
        in
        {
          default = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              toolchain
              pkg-config
              cmake
              rustPlatform.bindgenHook
              # SQLite only; nixpkgs builds Postgres and MySQL support too.
              (sqlx-cli.overrideAttrs {
                buildFeatures = [
                  "native-tls"
                  "sqlite"
                  "completions"
                  "sqlx-toml"
                ];
              })
              mdbook
              dbus
              # Secret Service provider for the keyring tests (crates/line-service/tests/keyring.rs).
              gnome-keyring
            ];
            # openssl: reqwest native-tls and SQLCipher's libcrypto.
            buildInputs = [
              pkgs.openssl
              pkgs.zlib
            ]
            ++ runtimeLibs;
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
            SQLX_OFFLINE = "true";
          };
        }
      );
    };
}
