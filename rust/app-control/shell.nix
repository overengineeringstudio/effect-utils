{
  pkgs ? import (builtins.getFlake "git+file://${toString ../..}").inputs.nixpkgs {
    system = builtins.currentSystem;
  },
}:
pkgs.mkShell {
  nativeBuildInputs = [
    pkgs.cargo
    pkgs.rustc
    pkgs.rustfmt
    pkgs.pkg-config
  ];
  # GTK/WebKit are needed by Tauri's real Linux IPC types even with MockRuntime.
  # mkShell propagates the full pkg-config/native dependency closure.
  buildInputs = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
    pkgs.glib
    pkgs.gtk3
    pkgs.webkitgtk_4_1
    pkgs.libsoup_3
    pkgs.openssl
  ];
}
