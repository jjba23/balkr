;; balkr -- a bar surface for GTK4 Wayland shells
;;
;; SPDX-License-Identifier: MIT
;; Copyright © Josep Bigorra <jjbigorra@gmail.com>

;;; Commentary:
;;
;; The global-menu corpus, as this program's own Scheme.
;;
;; The bar can describe a focused application from what it publishes over
;; `org.gtk.Menus', DBusMenu or AT-SPI.  Most Wayland compositors do not offer
;; the GTK shell protocol, so for the applications that publish nothing the bar
;; falls back to two written corpora:
;;
;;   (balkr menudict)  the curated dictionary, keyed by the application's names;
;;   (balkr orbit)     the Orbit shortcut corpus, one (app ...) per program.
;;
;; Both are data.  This module is the one place the runtime looks, so the Rust
;; reader asks for `(balkr menu)' and gets the dictionary and the corpus without
;; knowing which file either lives in.  A settings file that wants to extend the
;; dictionary can still import `(balkr menudict)' directly.

;;; Code:

(define-module (balkr menu)
  #:use-module (balkr menudict)
  #:use-module (balkr orbit)
  #:re-export (menudict->alists orbit-apps))
