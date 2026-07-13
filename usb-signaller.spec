%bcond check 1

# Post-0.3.0 snapshot used by the sargo USB-lab rollout. Keeping the source
# commit immutable makes conventional and Packit SRPM builds reproducible.
%global commit 69e38807bbf5be98cc15480ed514a2629071bd92

Name:           usb-signaller
Version:        0.3.0^git20260713
Release:        %autorelease
Summary:        USB mode daemon for mainline Linux mobile devices

SourceLicense:  GPL-3.0-or-later
# From %%cargo_license_summary:
#   (3): Apache-2.0 OR MIT
#   (1): GPL-3.0-or-later
License:        GPL-3.0-or-later AND (Apache-2.0 OR MIT)
URL:            https://github.com/samcday/usb-signaller
Source:         %{url}/archive/%{commit}/%{name}-%{commit}.tar.gz

BuildRequires:  cargo-rpm-macros >= 24
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  systemd-rpm-macros

Requires:       dbus
Requires:       dnsmasq
Requires:       kmod
Requires:       NetworkManager
Requires:       iproute
%{?systemd_requires}

%description
usb-signaller is a replacement USB mode daemon for mainline Linux mobile
devices. It provides a legacy-compatible D-Bus interface and manages USB gadget
modes for mainline kernels.

%prep
%autosetup -n %{name}-%{commit} -p1
%cargo_prep

%generate_buildrequires
%cargo_generate_buildrequires -t

%build
%cargo_build
%{cargo_license_summary}
%{cargo_license} > LICENSE.dependencies

%install
install -Dpm 0755 target/rpm/%{name} -t %{buildroot}%{_bindir}
install -Dpm 0755 distro/scripts/usb-moded-developer-mode.sh \
    %{buildroot}%{_bindir}/usb-moded-developer-mode
install -Dpm 0755 distro/scripts/usb-moded-mtp-mode.sh \
    %{buildroot}%{_bindir}/usb-moded-mtp-mode
install -Dpm 0755 distro/scripts/usb-moded-tethering-mode.sh \
    %{buildroot}%{_bindir}/usb-moded-tethering-mode
install -Dpm 0644 usb-signaller.service -t %{buildroot}%{_unitdir}
install -Dpm 0644 distro/systemd/*.service -t %{buildroot}%{_unitdir}
install -Dpm 0644 com.meego.usb_moded.conf \
    -t %{buildroot}%{_datadir}/dbus-1/system.d
install -Dpm 0644 distro/usb-signaller-auto-developer.conf \
    %{buildroot}%{_docdir}/%{name}/examples/usb-signaller-auto-developer.conf
install -Dpm 0644 distro/usb-signaller-auto-tethering.conf \
    %{buildroot}%{_docdir}/%{name}/examples/usb-signaller-auto-tethering.conf

%if %{with check}
%check
%cargo_test
sh tests/test-network-helpers.sh
%endif

%post
%systemd_post usb-signaller.service usb-moded-developer-mode.service usb-moded-mtp-mode.service usb-moded-tethering-mode.service

%preun
%systemd_preun usb-signaller.service usb-moded-developer-mode.service usb-moded-mtp-mode.service usb-moded-tethering-mode.service

%postun
%systemd_postun_with_restart usb-signaller.service usb-moded-developer-mode.service usb-moded-mtp-mode.service usb-moded-tethering-mode.service

%files
%license LICENSE
%license LICENSE.dependencies
%doc CHANGELOG.md README.md RELEASE.md
%{_bindir}/usb-signaller
%{_bindir}/usb-moded-developer-mode
%{_bindir}/usb-moded-mtp-mode
%{_bindir}/usb-moded-tethering-mode
%{_unitdir}/usb-signaller.service
%{_unitdir}/usb-moded-developer-mode.service
%{_unitdir}/usb-moded-mtp-mode.service
%{_unitdir}/usb-moded-tethering-mode.service
%{_datadir}/dbus-1/system.d/com.meego.usb_moded.conf
%{_docdir}/%{name}/examples/usb-signaller-auto-developer.conf
%{_docdir}/%{name}/examples/usb-signaller-auto-tethering.conf

%changelog
%autochangelog
