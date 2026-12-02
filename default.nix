# balkr -- a bar surface for GTK4 Wayland shells
#
# SPDX-License-Identifier: MIT
# Copyright © Josep Bigorra <jjbigorra@gmail.com>

{
  lib,
  rustPlatform,
  pkg-config,
  gtk4,
  gtk4-layer-shell,
  guile,
  wayland,
}:

rustPlatform.buildRustPackage (finalAttrs: {
  pname = "balkr";
  version = "0.12.1";

  src = lib.cleanSourceWith {
    src = ./.;
    filter =
      path: type:
      let
        base = baseNameOf (toString path);
      in
      !(builtins.elem (toString path) [ (toString ./target) ])
      && !(builtins.elem base [ "result" "dist" ".direnv" ])
      && lib.cleanSourceFilter path type;
  };

  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [ pkg-config ];
  buildInputs = [
    gtk4
    gtk4-layer-shell
    guile
    wayland
  ];

  doCheck = true;

  checkPhase = ''
    runHook preCheck

    export HOME=$TMPDIR
    export XDG_RUNTIME_DIR=$TMPDIR

    cargo test --locked

    runHook postCheck
  '';

  installPhase = ''
    runHook preInstall

    install -Dm755 target/release/balkr $out/bin/balkr
    install -d $out/share/guile/site/3.0
    cp -R scheme/balkr $out/share/guile/site/3.0/balkr
    install -Dm644 README.org $out/share/doc/balkr/README.org
    install -Dm644 LICENSE $out/share/licenses/balkr/LICENSE

    runHook postInstall
  '';

  meta = with lib; {
    description = "A GTK4 Wayland bar program, split out of WheLK";
    homepage = "https://github.com/jjba23/balkr";
    license = licenses.mit;
    platforms = platforms.linux;
  };
})
