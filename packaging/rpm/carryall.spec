# Packages an already-built GUI binary (see packaging/rpm/build-rpm.sh).
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

Name:           carryall
Version:        %{?pkgversion}%{!?pkgversion:0.1.8}
Release:        1%{?dist}
Summary:        Carry your files and app list between Windows and Linux
License:        GPL-3.0-or-later
URL:            https://github.com/jvikramsrd/carryall
BuildArch:      x86_64
Recommends:     xdg-desktop-portal
# The window toolkit loads these when the program starts. They are named by library, not by package, because the
# package names differ between Fedora, RHEL and openSUSE. Wayland needs the first six, an X11 session the rest.
Recommends:     libxkbcommon.so.0()(64bit)
Recommends:     libwayland-client.so.0()(64bit)
Recommends:     libwayland-egl.so.1()(64bit)
Recommends:     libwayland-cursor.so.0()(64bit)
Recommends:     libEGL.so.1()(64bit)
Recommends:     libdbus-1.so.3()(64bit)
Recommends:     libX11.so.6()(64bit)
Recommends:     libxkbcommon-x11.so.0()(64bit)
Recommends:     libXcursor.so.1()(64bit)
Recommends:     libXi.so.6()(64bit)
Recommends:     libXrandr.so.2()(64bit)
Suggests:       zenity
Suggests:       /usr/bin/secret-tool
Suggests:       rclone

%description
Carryall backs up your files and the list of apps you use into one portable
archive (optional password encryption, SHA-256 checksums), and restores it on
Windows or Linux. Restore also saves a readable list of the apps from the old
computer. Helping you reinstall them on another system, with equivalents for
apps that don't exist there, is optional and never automatic.

The same binary is a command-line tool: run "carryall --help".

%prep

%build

%install
install -Dm755 %{_sourcedir}/carryall %{buildroot}%{_bindir}/carryall
install -Dm644 %{_sourcedir}/carryall.desktop %{buildroot}%{_datadir}/applications/carryall.desktop
install -Dm644 %{_sourcedir}/carryall.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/carryall.png
install -Dm644 %{_sourcedir}/carryall.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/carryall.svg
install -Dm644 %{_sourcedir}/README.md %{buildroot}%{_docdir}/%{name}/README.md
install -Dm644 %{_sourcedir}/LICENSE %{buildroot}%{_licensedir}/%{name}/LICENSE
install -Dm644 %{_sourcedir}/THIRD-PARTY-LICENSES.txt %{buildroot}%{_licensedir}/%{name}/THIRD-PARTY-LICENSES.txt

%files
%{_bindir}/carryall
%{_datadir}/applications/carryall.desktop
%{_datadir}/icons/hicolor/256x256/apps/carryall.png
%{_datadir}/icons/hicolor/scalable/apps/carryall.svg
%doc %{_docdir}/%{name}/README.md
%license %{_licensedir}/%{name}/LICENSE
%license %{_licensedir}/%{name}/THIRD-PARTY-LICENSES.txt

%changelog
* Fri Dec 25 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.8-1
- Carryall is also available as a Flatpak
- Two folders with the same name in one backup no longer make its check and restore fail
- Files that grow during a backup are saved whole; a copy with a read error is made again by the next backup
- Backups no longer contain the other backups in their folder
- An emptied folder (an unplugged drive) is reported, and the last backup with its files is kept

* Wed Dec 23 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.7-1
- History and Home list automatic backups too, and backups made on the command line
- A warning before the backup drive is full, in the app and after automatic backups

* Tue Dec 22 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.6-1
- Small icons for cards, folders and app groups, and a drawing on the first screen
- Narrow windows: buttons no longer cover text on the Home and Apps pages

* Tue Dec 22 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.5-1
- The licence is now GPL-3.0-or-later; the licences of the libraries inside are included
- App suggestions: PuTTY and Syncthing on RHEL relatives, EPEL setup on Oracle Linux
* Tue Dec 22 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.4-1
- Safe copies on other drives and online, with the 3-2-1 rule on the Home page; drives are detected
- Restore single files, preview a restore, remove old backups, text size setting
- Security fixes, see SECURITY.md
* Mon Dec 21 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.3-1
- Back up keys and app data (SSH, GPG, Claude and more), encrypted only
- Sage green theme, new headings, start screen on first launch, buttons always in reach
* Sun Dec 20 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.2-1
- Windows scheduled backups run on battery and catch up missed runs; failed automatic runs are logged and announced
- Post-restore checklist for this computer ("carryall checklist"); Ubuntu's Firefox, Chromium and Thunderbird
  snap wrappers fall back to Flatpak or Snap
* Sun Dec 20 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.1-1
- Fixes a path traversal in restore, adds incremental and scheduled backups, settings folders and same-name guesses
* Sun Dec 20 2026 Jyothi Vikrama Simha Reddy Dirisinapu <169219183+jvikramsrd@users.noreply.github.com> - 0.1.0-1
- First release
