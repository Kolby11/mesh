# Builds against `hyprland`, which must be the package the session runs:
# Hyprland refuses a plugin compiled for another build.
{ lib, hyprlandPlugins, hyprland }:

hyprlandPlugins.mkHyprlandPlugin {
  pluginName = "mesh-titlebars";
  version = "1.0";
  inherit hyprland;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [ ./src ./Makefile ];
  };

  enableParallelBuilding = true;

  installPhase = ''
    runHook preInstall
    install -Dm755 build/mesh-titlebars.so $out/lib/mesh-titlebars.so
    runHook postInstall
  '';

  meta = {
    description = "Theme-skinned title bars for Hyprland windows, driven by MESH";
    platforms = lib.platforms.linux;
  };
}
