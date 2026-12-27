{
  description = "Development environment for the MESH shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }: {
    # Use the store path directly in mesh.readOnlyRoots. A symlink farm
    # would let a source escape its package root during discovery.
    lib.mkReadOnlyRoot = { pkgs, sources, name ? "mesh-module-root" }:
      assert builtins.isList sources && sources != [];
      assert builtins.all (src: builtins.isPath src || pkgs.lib.isDerivation src) sources;
      pkgs.runCommand name { inherit sources; } ''
        set -eu
        mkdir -p "$out/share/mesh"
        index=0
        for source in $sources; do
          if [[ ! -f "$source/module.json" && ! -f "$source/bundle.json" ]]; then
            echo "Missing module.json or bundle.json in $source" >&2
            exit 1
          fi
          if [[ -f "$source/module.json" && -f "$source/bundle.json" ]]; then
            echo "Both module.json and bundle.json present in $source" >&2
            exit 1
          fi
          invalid=$(find "$source" ! -type d ! -type f -print -quit)
          if [[ -n "$invalid" ]]; then
            echo "Unsupported link or special file in MESH package: $invalid" >&2
            exit 1
          fi
          cp -R -- "$source" "$out/share/mesh/$index"
          index=$((index + 1))
        done
      '';
  } // flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {
          inherit system;
        };

        runtimeLibs = with pkgs; [
          pipewire
          fontconfig
          freetype
          libglvnd
          libxkbcommon
          wayland
          wayland-protocols
        ];
      in
      {
        devShells.default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            rustfmt
            clippy
            pkg-config
            python3
            dbus
            clang
            rustPlatform.bindgenHook
          ] ++ lib.optionals stdenv.isLinux [
            cargo-flamegraph
            heaptrack
            hotspot
            perf
            tracy
          ] ++ runtimeLibs;

          # libglvnd dispatches EGL to the host's vendor drivers, which NixOS
          # installs outside the store.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs + ":/run/opengl-driver/lib";

          # Only the component test process uses this font inventory.
          MESH_TEST_FONTCONFIG_FILE = pkgs.writeText "mesh-test-fonts.conf" ''
            <?xml version="1.0"?>
            <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
            <fontconfig>
              <dir>${pkgs.dejavu_fonts}/share/fonts</dir>
              <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
              <cachedir prefix="xdg">fontconfig</cachedir>
            </fontconfig>
          '';

          shellHook = ''
            echo "MESH dev shell ready"
            echo "Run: cargo run --release -p mesh-tools-cli --bin mesh-shell -- start"
            echo "Debug: cargo run -p mesh-tools-cli --bin mesh-shell -- start"
            echo "Profile: ./tools/profile-shell live|cpu|memory"
          '';
        };
      });
}
