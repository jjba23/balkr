;; balkr -- a bar surface for GTK4 Wayland shells
;;
;; SPDX-License-Identifier: MIT
;; Copyright © Josep Bigorra <jjbigorra@gmail.com>

(use-modules (guix packages)
             (guix gexp)
             (guix git-download)
             (guix import crate)
             (guix build-system cargo)
             ((guix licenses)
              #:prefix license:)
             (gnu packages freedesktop)
             (gnu packages gtk)
             (gnu packages guile)
             (gnu packages pkg-config))

(define %source-dir
  (dirname (current-filename)))

(define-public balkr
  (package
    (name "balkr")
    (version "0.14.0")
    (source
     (local-file %source-dir
                 #:recursive? #t
                 #:select? (git-predicate %source-dir)))
    (build-system cargo-build-system)
    (arguments
     '(#:cargo-package-crates '()
       #:install-source? #f
       #:tests? #t
       #:phases
       (modify-phases %standard-phases
         (replace 'check
           (lambda* (#:key tests? #:allow-other-keys)
             (when tests?
               (setenv "HOME" (getcwd))
               (setenv "XDG_RUNTIME_DIR" (getcwd))
               (invoke "cargo" "test" "--locked"))))
         (replace 'install
           (lambda* (#:key outputs #:allow-other-keys)
             (let ((out (assoc-ref outputs "out")))
               (install-file "target/release/balkr"
                             (string-append out "/bin"))
               (copy-recursively "scheme/balkr"
                                 (string-append out
                                                "/share/guile/site/3.0/balkr"))
               (install-file "README.org"
                             (string-append out "/share/doc/balkr"))
               (install-file "LICENSE"
                             (string-append out "/share/licenses/balkr"))))))))
    (native-inputs (list pkg-config))
    (inputs
     (append
      (cargo-inputs-from-lockfile "Cargo.lock")
      (list gtk gtk4-layer-shell guile-3.0 wayland)))
    (home-page "https://github.com/jjba23/balkr")
    (synopsis "GTK4 Wayland bar program")
    (description
     "Balkr is a GTK4 layer-shell bar program for Wayland, and the library behind
it.  It reads its own Scheme configuration, owns a bar's typed settings, monitor
placement, priority fold, auto-hide, keyboard path and module lifecycle, and
ships the global-menu corpus it uses.  Its built-in modules cover the global
menu, window and workspace tracking, the taskbar and the clock, including LabWC
through wlr-foreign-toplevel-management.  A host may add its own modules,
stylesheet and overflow state.")
    (license license:expat)))

balkr
