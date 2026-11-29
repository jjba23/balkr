;; balkr -- a bar surface for GTK4 Wayland shells
;;
;; SPDX-License-Identifier: MIT

(use-modules (guix packages)
             (gnu)
             (gnu packages)
             (gnu packages compression)
             (gnu packages freedesktop)
             (gnu packages glib)
             (gnu packages gnome)
             (gnu packages gtk)
             (gnu packages guile)
             (gnu packages linux)
             (gnu packages pkg-config)
             (gnu packages rust)
             (gnu packages commencement))

(packages->manifest
 (list (list rust "out")
       (list rust "cargo")
       (list rust "tools")
       (list rust "rust-src")
       gcc-toolchain
       pkg-config
       wayland
       gtk
       gtk4-layer-shell
       guile-3.0
       xz
       adwaita-icon-theme
       coreutils
       util-linux))
