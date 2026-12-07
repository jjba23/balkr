;; balkr -- a bar surface for GTK4 Wayland shells
;;
;; SPDX-License-Identifier: MIT
;; Copyright © Josep Bigorra <jjbigorra@gmail.com>

;; The bar's own settings language.
;;
;; A bar program reads its own configuration; it does not ask a shell to
;; evaluate one for it.  A settings file is Scheme that imports this module and
;; says what the bars are:
;;
;;   (use-modules (balkr config))
;;
;;   (balkr!
;;    #:bars
;;    (list (bar #:name 'main
;;               #:edge 'top
;;               #:height 34
;;               #:left (list (clock #:format "%H:%M")
;;                            (battery #:format "{percent}%"))
;;               #:right (list (wifi)
;;                             (tray)))))
;;
;; Every constructor returns the plain alist the Rust side decodes, so this
;; module is the whole contract: no field is added in Rust that a settings file
;; cannot name, and an option this page does not know still reaches the module
;; that owns it.
(define-module (balkr config)
  #:export (balkr!
            balkr-bars->alists
            bar
            module
            action
            clock calendar tasks window workspaces menu start tray
            audio backlight battery bluetooth cava cffi cpu custom disk gamemode
            gps image inhibit jack keyboard kveld language media-controls memory mpd
            mpris night-light power-profile privacy sndio systemd-failed-units temperature
            upower wifi network wwan scheme))

;; The bars this configuration describes.  A settings file that says nothing
;; gets one bar with a clock, which is what `balkr' draws before it is told
;; anything else.
(define *bars* #f)

;; The keyword arguments a caller passed as a flat list become the alist the
;; module options use.  `#:format "%H:%M"' is `((format . "%H:%M"))'.
(define (options->alist options)
  (let loop ((rest options) (acc '()))
    (cond ((null? rest) (reverse acc))
          ((null? (cdr rest)) (reverse acc))
          (else
           (loop (cddr rest)
                 (cons (cons (key->symbol (car rest)) (cadr rest)) acc))))))

(define (key->symbol key)
  (cond ((keyword? key) (keyword->symbol key))
        ((symbol? key) key)
        ((string? key) (string->symbol key))
        (else (string->symbol (simple-format #f "~a" key)))))

;; One configured module: its kind and the options its own kind reads.
(define* (module kind #:rest options)
  (list (cons 'kind (if (symbol? kind) (symbol->string kind) kind))
        (cons 'options (options->alist options))))

;; A document's entry in a bar's context menu, from `(balkr actions ...)`.
;; The Rust side runs the command it names.
(define* (action label #:key (command #f))
  (list (cons 'label label) (cons 'command (or command ""))))

(define-syntax-rule (define-kind name kind)
  (define* (name #:rest options) (apply module kind options)))

;; The kinds this bar declares.  A kind with no constructor here is still
;; reachable through `(module 'kind #:option value ...)'; the list grows with
;; the factory table, not with this file's imagination.
(define-kind clock "clock")
(define-kind tasks "tasks")
(define-kind window "window")
(define-kind workspaces "workspaces")
(define-kind menu "menu")
(define-kind start "start")
(define-kind tray "tray")
(define-kind audio "audio")
(define-kind backlight "backlight")
(define-kind battery "battery")
(define-kind bluetooth "bluetooth")
(define-kind cpu "cpu")
(define-kind custom "custom")
(define-kind disk "disk")
(define-kind inhibit "inhibit")
(define-kind keyboard "keyboard")
(define-kind language "language")
(define-kind media-controls "media-controls")
(define-kind memory "memory")
(define-kind mpris "mpris")
(define-kind night-light "night-light")
(define-kind kveld "kveld")
(define-kind power-profile "power-profile")
(define-kind temperature "temperature")
(define-kind wifi "wifi")
(define-kind network "network")
(define-kind upower "upower")
(define-kind gps "gps")
(define-kind wwan "wwan")
(define-kind jack "jack")
(define-kind sndio "sndio")
(define-kind cava "cava")
(define-kind mpd "mpd")
(define-kind privacy "privacy")
(define-kind gamemode "gamemode")
(define-kind systemd-failed-units "systemd-failed-units")
(define-kind image "image")
(define-kind cffi "cffi")

;; One bar.  Every keyword has the same name and default the Rust type has, so
;; a field a settings file omits is the field `BarSettings::default` would have
;; produced.  `#f' means "unset" for a value the bar inherits.
(define* (bar #:key
              (name 'main)
              (theme #f)
              (edge 'top)
              (layer 'top)
              (monitor "all")
              (monitors '())
              (when 'always)
              (height 32)
              (margin-top 0)
              (margin-right 0)
              (margin-bottom 0)
              (margin-left 0)
              (exclusive? #t)
              (auto-hide? #f)
              (keyboard? #f)
              (auto-hide-delay 900)
              (spacing 6)
              (padding 12)
              (font #f)
              (font-size #f)
              (icon-font #f)
              (foreground #f)
              (background #f)
              (accent #f)
              (border-color #f)
              (radius 0)
              (module-radius 6)
              (menu-radius 12)
              (border-width 1)
              (opacity 1)
              (css #f)
              (left #f)
              (center #f)
              (right #f)
              (modules-left '())
              (modules-center '())
              (modules-right '())
              (overflow '())
              (overflow-expanded? #f)
              #:allow-other-keys)
  (list (cons 'name name)
        (cons 'theme theme)
        (cons 'edge edge)
        (cons 'layer layer)
        (cons 'monitor monitor)
        (cons 'monitors monitors)
        (cons 'when when)
        (cons 'height height)
        (cons 'margin-top margin-top)
        (cons 'margin-right margin-right)
        (cons 'margin-bottom margin-bottom)
        (cons 'margin-left margin-left)
        (cons 'exclusive? exclusive?)
        (cons 'auto-hide? auto-hide?)
        (cons 'keyboard? keyboard?)
        (cons 'auto-hide-delay auto-hide-delay)
        (cons 'spacing spacing)
        (cons 'padding padding)
        (cons 'font font)
        (cons 'font-size font-size)
        (cons 'icon-font icon-font)
        (cons 'foreground foreground)
        (cons 'background background)
        (cons 'accent accent)
        (cons 'border-color border-color)
        (cons 'radius radius)
        (cons 'module-radius module-radius)
        (cons 'menu-radius menu-radius)
        (cons 'border-width border-width)
        (cons 'opacity opacity)
        (cons 'css css)
        ;; `#:left' is the name a settings file is expected to use;
        ;; `#:modules-left' stays accepted so an old list still lands.
        (cons 'modules-left (if left left modules-left))
        (cons 'modules-center (if center center modules-center))
        (cons 'modules-right (if right right modules-right))
        (cons 'overflow overflow)
        (cons 'overflow-expanded? overflow-expanded?)))

;; The entry point: the bars this configuration asks for.
(define* (balkr!
          #:key (bars (list (bar #:right (list (clock)))))
          #:allow-other-keys)
  (set! *bars* bars)
  *bars*)

;; What the Rust reader asks for.
(define (balkr-bars->alists)
  (or *bars* (list (bar #:right (list (clock))))))
