# line4linux: `line-daemon` and `line-gui` with the systemd user units, the desktop entry and
# the icon (docs/src/prepare/linux-platform.md §9.4). `rustPlatform` must carry the toolchain
# pinned by rust-toolchain.toml; flake.nix passes it in.
{
  lib,
  rustPlatform,
  pkg-config,
  desktop-file-utils,
  openssl,
  zlib,
  wayland,
  libxkbcommon,
  libx11,
  libxcb,
  libxcursor,
  libxi,
  libxrandr,
  vulkan-loader,
  libGL,
  mesa,
  libdrm,
  fontconfig,
  freetype,
}:

let
  appId = "io.github.haruki_nikaidou.Line4Linux";
  daemonUnit = "${appId}.Daemon";
  # gpui-ce dlopens Wayland, xkbcommon, Vulkan and EGL at run time
  # (docs/src/prepare/gpui-ce.md §3.3-§3.4), so linking alone does not make them findable.
  runtimeLibs = [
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
rustPlatform.buildRustPackage {
  pname = "line4linux";
  # From Cargo.lock: Cargo.toml uses TOML 1.1 inline tables, which `fromTOML` cannot parse.
  inherit (lib.findFirst (p: p.name == "line-gui") null (lib.importTOML ../Cargo.lock).package)
    version
    ;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../.sqlx
      ../app
      ../crates
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;
  cargoBuildFlags = [
    "--package=line-daemon"
    "--package=line-gui"
  ];
  # The test suite needs a session bus, a Secret Service provider and loopback sockets; it runs
  # in the dev shell (scripts/check.sh), not in the build sandbox.
  doCheck = false;
  # nixpkgs' cargoSetupHook would export LIBSQLITE3_SYS_USE_PKG_CONFIG=1 and
  # AWS_LC_SYS_USE_SYSTEM=1. The first links the system SQLite instead of the bundled SQLCipher,
  # so the database would silently stay unencrypted; the second links an unprefixed AWS-LC
  # libcrypto next to OpenSSL's. Build the vendored copies the workspace selects.
  dontCargoUseSystemLibs = true;

  nativeBuildInputs = [
    pkg-config
    rustPlatform.bindgenHook
    desktop-file-utils
  ];
  # openssl: reqwest native-tls and SQLCipher's libcrypto.
  buildInputs = [
    openssl
    zlib
  ]
  ++ runtimeLibs;

  # The build has no database; the macros read the committed .sqlx/.
  env.SQLX_OFFLINE = "true";

  postInstall = ''
    install -Dm644 -t $out/lib/systemd/user app/line-daemon/systemd/${daemonUnit}.{socket,service}
    substituteInPlace $out/lib/systemd/user/${daemonUnit}.service \
      --replace-fail '%h/.cargo/bin/line-daemon' "$out/bin/line-daemon"
    # The fixup phase moves these to share/systemd/user (read by Home-Manager's
    # systemd.user.packages) and leaves lib/systemd/user (read by NixOS's systemd.packages) as a
    # symlink to it.

    desktop-file-validate app/line-gui/assets/${appId}.desktop
    install -Dm644 -t $out/share/applications app/line-gui/assets/${appId}.desktop
    install -Dm644 -t $out/share/icons/hicolor/scalable/apps app/line-gui/assets/${appId}.svg
  '';

  # A RUNPATH rather than an LD_LIBRARY_PATH wrapper, so programs the GUI starts (xdg-open, the
  # browser) do not inherit our library path. It goes in after fixupPhase, whose shrink-rpath
  # would drop the entries no DT_NEEDED refers to.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibs} $out/bin/line-gui
  '';

  passthru = { inherit runtimeLibs; };

  meta = {
    description = "Unofficial LINE messenger client for Linux";
    homepage = "https://github.com/haruki-nikaidou/line4linux";
    license = lib.licenses.agpl3Only;
    mainProgram = "line-gui";
    platforms = lib.platforms.linux;
  };
}
