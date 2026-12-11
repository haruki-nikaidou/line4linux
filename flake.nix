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
    {
      self,
      nixpkgs,
      rust-overlay,
      ...
    }:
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
      packages = forAllSystems (pkgs: {
        default =
          let
            # The rust-toolchain.toml channel without the dev-only components.
            toolchain = pkgs.rust-bin.fromRustupToolchain {
              inherit ((nixpkgs.lib.importTOML ./rust-toolchain.toml).toolchain) channel;
              profile = "minimal";
            };
          in
          pkgs.callPackage ./nix/package.nix {
            rustPlatform = pkgs.makeRustPlatform {
              cargo = toolchain;
              rustc = toolchain;
            };
          };
      });

      nixosModules.default = import ./nix/nixos-module.nix self;
      homeManagerModules.default = import ./nix/home-manager-module.nix self;

      devShells = forAllSystems (
        pkgs:
        let
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          inherit (self.packages.${pkgs.stdenv.hostPlatform.system}.default) runtimeLibs;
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
