%global debug_package %{nil}

Name:           maxshot
Version:        %{maxshot_version}
Release:        1%{?dist}
Summary:        Wayland screenshot editor with multi-monitor selection
License:        LicenseRef-Unspecified
URL:            https://github.com/enstergard/MaxShot
Source0:        local.maxshot.Maxshot.desktop
Source1:        maxshot

BuildRequires:  desktop-file-utils
Requires:       gtk4 >= 4.10
Requires:       xdg-desktop-portal
Requires:       gstreamer1, gstreamer1-plugins-base, gstreamer1-plugins-good
Requires:       pipewire, pipewire-gstreamer
Recommends:     xdg-desktop-portal-gnome

%description
Capture a region across multiple monitors, add arrows or notes, and copy or save
the result as a PNG.

%install
install -Dm755 %{SOURCE1} %{buildroot}%{_bindir}/maxshot
install -Dm644 %{SOURCE0} %{buildroot}%{_datadir}/applications/local.maxshot.Maxshot.desktop
desktop-file-validate %{buildroot}%{_datadir}/applications/local.maxshot.Maxshot.desktop

%files
%{_bindir}/maxshot
%{_datadir}/applications/local.maxshot.Maxshot.desktop

%changelog
* Wed Dec 16 2026 MaxShot maintainers <enstergard@users.noreply.github.com> - 0.2.1-1
- Cancel capture on right-click throughout the editor.
- Mirror the pencil icon on the toolbar.

* Wed Dec 16 2026 MaxShot maintainers <enstergard@users.noreply.github.com> - 0.2.0-1
- Package MaxShot for Fedora 44.
