/* balkr -- the C ABI of a cffi module
 *
 * SPDX-License-Identifier: MIT
 * Copyright © Josep Bigorra <jjbigorra@gmail.com>
 *
 * A cffi module is a shared library that hands Bálkr a GTK 4 widget.  Bálkr
 * loads it with dlopen(3), checks the ABI below before calling anything, packs
 * the widget into the reading, and calls update() on the module's interval.
 *
 * Build the library against the same GTK 4 the bar links:
 *
 *     cc -shared -fPIC $(pkg-config --cflags gtk4) -o my-module.so my-module.c
 *
 * and point the bar at it:
 *
 *     (module 'cffi
 *             #:module-path "/home/me/.config/balkr/my-module.so"
 *             #:interval 1)
 *
 * The library is never unloaded: a GTK object can outlive the tree that held
 * it, and unloading the code behind a live object is not recoverable.  Bálkr
 * only calls into a library whose ABI version it has verified.
 */

#ifndef BALKR_MODULE_H
#define BALKR_MODULE_H

#include <gtk/gtk.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The only ABI this header describes. */
#define BALKR_MODULE_ABI 1

/* Required.  Must return BALKR_MODULE_ABI; any other value makes Bálkr leave
 * the module out without calling create(). */
guint32 balkr_module_abi(void);

/* Required.  Returns a new GTK 4 widget.  The bar takes a reference when it
 * packs it, so the library may return a floating reference as usual. */
GtkWidget *balkr_module_create(void);

/* Optional.  Called on the module's interval, on the GTK main thread. */
void balkr_module_update(GtkWidget *widget);

/* Optional.  Called once before the bar drops the widget; the library may
 * release whatever the widget was using here. */
void balkr_module_destroy(GtkWidget *widget);

#ifdef __cplusplus
}
#endif

#endif /* BALKR_MODULE_H */
