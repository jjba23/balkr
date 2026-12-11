#
# spec file for package balkr
#
# Copyright (c) 2026 SUSE LLC and contributors
#
# All modifications and additions to the file contributed by third parties
# remain the property of their copyright owners, unless otherwise agreed
# upon. The license for this file, and modifications and additions to the
# file, is the same license as for the pristine package itself (unless the
# license for the pristine package is not an Open Source License, in which
# case the license is the MIT License). An "Open Source License" is a
# license that conforms to the Open Source Definition (Version 1.9)
# published by the Open Source Initiative.

# Please submit bugfixes or comments via http://bugs.opensuse.org/
#

Name:           balkr
Version:        1.2.0
Release:        0
Summary:        Status bar for Wayland, written in Rust, GTK4 and GNU Guile Scheme
License:        MIT
URL:            https://github.com/jjba23/balkr
Source0:        %{name}-%{version}.tar.gz
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  pkgconfig
BuildRequires:  pkgconfig(glib-2.0)
BuildRequires:  pkgconfig(gtk4)
BuildRequires:  pkgconfig(gtk4-layer-shell-0)
BuildRequires:  pkgconfig(guile-3.0)
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  rust
# The shared libraries are rpm's to name: its ELF dependency generator
# writes the soname requires, and the package that provides one is called
# libgtk-4-1 on openSUSE and gtk4 on Fedora.  The two here are the
# runtime pieces that carry no soname.
Requires:       guile
Requires:       hicolor-icon-theme

%description
Balkr draws one or more GTK4 layer-shell bars on a Wayland session: a clock,
a battery, a Wi-Fi reading, a taskbar, a global menu and a tray, laid out by a
settings file that Balkr evaluates itself with libguile.

Every reading is a Scheme form, the row folds by priority into a +N shelf when
the monitor runs out of room, and the bar is styled with GTK CSS.  It is a
program with nothing behind it: no desktop shell, no daemon and no control
socket.  The readings that ask the session a question -- Wi-Fi, Bluetooth,
audio, idle inhibitors -- go quiet when the program that answers them is not
installed.

%prep
%autosetup

%build
# rpm 4.20 and later extract into a per-package build directory and leave
# the working directory there; older versions leave it one level above.
[ -d %{name}-%{version} ] && cd %{name}-%{version} || true

# `cargo build' fetches crates.io, which an OBS build cannot reach: vendor the
# registry (the cargo_vendor service, or cargo vendor plus a .cargo/config.toml
# source replacement) and add --offline to this command and to %check.
cargo build --release --locked --bin balkr

%check
# rpm 4.20 and later extract into a per-package build directory and leave
# the working directory there; older versions leave it one level above.
[ -d %{name}-%{version} ] && cd %{name}-%{version} || true

# The tests find the source tree's scheme/ through the debug build's
# manifest directory; spell the path out for Guile as well, so the check
# does not depend on which profile the test binary was built with.
export GUILE_LOAD_PATH="$PWD/scheme${GUILE_LOAD_PATH:+:$GUILE_LOAD_PATH}"
cargo test --locked

%install
# rpm 4.20 and later extract into a per-package build directory and leave
# the working directory there; older versions leave it one level above.
[ -d %{name}-%{version} ] && cd %{name}-%{version} || true

# One installer for every recipe: scripts/install.sh stages the binary, the
# (balkr config) settings language, the (balkr menu) corpus, the README and the
# licence -- the same tree the Guix, Nix, Debian, Void and Arch recipes install.
scripts/install.sh --prefix /usr --destdir %{buildroot} --no-build

%files
%license %{_datadir}/licenses/%{name}/LICENSE
%{_datadir}/doc/%{name}
%{_bindir}/balkr
%dir %{_datadir}/guile
%dir %{_datadir}/guile/site
%dir %{_datadir}/guile/site/3.0
%{_datadir}/guile/site/3.0/balkr

%changelog
* Tue Dec 08 2026 Josep Bigorra <jjbigorra@gmail.com> - 1.1.1
- A deadline now takes down the whole pipeline, not just the shell. Every command the bar runs is a sh -c line, so the program the line names is a grandchild of the process the bar spawns, and a timeout used to kill only the shell: a program that waits on something that never answers (bluetoothctl with no bluetoothd on the bus) was left behind with its pipes and its system-bus connection, one more on every refresh of the Bluetooth reading. Once the user's connections passed the per-uid limit, nmcli could no longer create its NMClient, the Wi-Fi reading lost its radio line, and the bar showed no adapter at all. Commands now lead their own session, and a cancel or a deadline kills their process group.
* Mon Dec 07 2026 Josep Bigorra <jjbigorra@gmail.com> - 1.1.0
- Add MPRIS media-controls popover with seek, transport, player switcher, and Open Orpheus option; add native night-light (kveld) module with enable checkbox and temperature slider popover
* Sat Dec 05 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.13.0
- New upstream release: the 69 marks are redrawn on one 16x16 grid with one weight and one optical centre, after known ones -- the speaker's waves open to the right of the cone, the muted speaker wears the cross, the thermometer is a hollow tube over a bulb, the idle inhibitor is a cup of coffee, a shared screen carries the cast mark, the disabled marks cut a gap around their slash, and GameMode is a filled controller; a level family shares one centre, so the bar does not shift when a number changes.  The bar is one row of 22 px rounded keys on a menu-bar font stack at 13 px when no #:font is named, with a module padding that keeps a mark closer to its own label, three 20 px transport keys, a 600-weight clock, and no second highlight around a key that paints its own hover; a bar down a side takes #:padding along the bar and a bar without layer shell spans the output.  The README's screenshots and a new contact sheet of the set are rendered from this build.
* Fri Dec 04 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.12.2
- *A bar on labwc no longer aborts when a window appears.*  The foreign-toplevel tracker never answered wayland-client's question about the object a `toplevel` event creates, so the dispatcher's default raised inside the poll source -- a GLib callback, which cannot unwind -- and the whole bar aborted the moment the first window appeared after it started.  On labwc, where that protocol is the window list, the first window of a session is enough, which is why it read as a crash at login and as one after a display change.  The event is answered now, and a test dispatches the compositor's own message so it stays answered.
* Wed Dec 02 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.12.1
- Builds against Guix master at ecbebf72; nothing else changed.
* Tue Dec 01 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.12.0
- New upstream release: the menu bar carries the application's name, File,
  Edit, View, Window and Help, with View and Help available without a typing
  tool; the menus paint the bar's own paper on the rounded popover contents, so
  the dropdown's square corners and doubled edge are gone; an installer's id
  suffix no longer hides an application's dictionary entry.
* Tue Dec 01 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.11.2
- New upstream release: a custom reading wears the mark its configuration or
  its command names, and the icon set gains the palette, night-light,
  clipboard and capture marks
* Tue Dec 01 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.11.1
- New upstream release: refresh the README screenshots from the current
  build, add the start-menu image, and refold a layer surface on resize.
* Tue Dec 01 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.11.0
- New upstream release: quick Wi-Fi and Bluetooth panels, configurable bar,
  module and menu radii with a square flush default, a working opacity knob,
  and session fallbacks that do not require systemd.
* Tue Dec 01 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.10.0
- New upstream release: twelve sensor readings, a search-first system menu with
  built-in desktop actions and an About page, a larger curated global-menu
  corpus, and a redrawn icon set whose charging mark is a plug rather than a
  second lightning bolt.
* Mon Nov 30 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.9.1
- Keep the bundled marks portable and the chrome legible: icon extraction falls back to the cache or a temporary directory, a missing mark no longer paints GTK's broken-image glyph, the start key and overflow controls take the bar's palette, the confirmation button keeps its contrast, five weak marks were redrawn, and the README now shows the bar and menu as they render.
* Mon Nov 30 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.9.0
- Bundled vector icons for every reading, a macOS-style start menu with search and session verbs, and the clicks open the family's own programs: hittir, loka, gna, kveld, gagn and skyla.
* Mon Nov 30 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.7
- The release logic is one ritual, the same in every project: `maak release' writes the copies, the notes, the commit, the tag, the push and the release on the forge.
* Mon Nov 30 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.6
- Continuous integration: every pull request now runs the suite on Byggsteg

* Mon Nov 30 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.5
- New upstream release: the badges are the crystal-glass set of ggg 2.4.0, a
  plate lit from behind, rounded into a capsule and rimmed with a bright hairline
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.4
- New upstream release: the Nix and Guix expressions pass guile to pkg-config, so
  build.rs finds guile-3.0.pc and the build script no longer stops
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.3
- New upstream release: the container harness builds and installs the package
  on Void Linux with xbps-src, and checks the Debian package harder
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.2
- New upstream release: the packaging fixes the container runs turned up
- Find the source directory on rpm 4.20 and later, and give %check the source
  tree's scheme/ directory
- Name no libraries here: rpm's ELF generator writes the soname requires
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.1
- New upstream release: packaging for six distributions
- packaging/ carries the debhelper source package, the xbps-src template, the
  PKGBUILD and this spec, and all four stage the tree scripts/install.sh
  produces
- scripts/distro-build.sh builds each recipe in its distribution's container
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.0
- Initial package: the bar, the (balkr config) settings language and the
  (balkr menu) corpus, staged by scripts/install.sh
