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
Version:        0.8.1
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
Requires:       gtk4
Requires:       gtk4-layer-shell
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
cd %{name}-%{version}

# `cargo build' fetches crates.io, which an OBS build cannot reach: vendor the
# registry (the cargo_vendor service, or cargo vendor plus a .cargo/config.toml
# source replacement) and add --offline to this command and to %check.
cargo build --release --locked --bin balkr

%check
cd %{name}-%{version}

cargo test --locked

%install
cd %{name}-%{version}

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
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.1
- New upstream release: packaging for six distributions
- packaging/ carries the debhelper source package, the xbps-src template, the
  PKGBUILD and this spec, and all four stage the tree scripts/install.sh
  produces
- scripts/distro-build.sh builds each recipe in its distribution's container
* Sun Nov 29 2026 Josep Bigorra <jjbigorra@gmail.com> - 0.8.0
- Initial package: the bar, the (balkr config) settings language and the
  (balkr menu) corpus, staged by scripts/install.sh
