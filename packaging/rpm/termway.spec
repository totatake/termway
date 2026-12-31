Name:           termway
Version:        0.32.2
Release:        1%{?dist}
Summary:        In-terminal Wayland and X11 GUI bridge powered by Smithay

License:        MIT
URL:            https://github.com/totatake/termway
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo
BuildRequires:  rust >= 1.70
BuildRequires:  gcc
BuildRequires:  pkgconfig
BuildRequires:  pkgconfig(pixman-1)
BuildRequires:  pkgconfig(xkbcommon)

Requires:       pixman
Requires:       libxkbcommon
Recommends:     xorg-x11-server-Xwayland
Recommends:     dbus-daemon
Recommends:     polkit-gnome

%description
termway is a high-performance terminal GUI bridge that embeds and renders
Wayland and X11 GUI applications directly inside modern terminal emulators
using the Kitty Graphics Protocol or Sixel. It integrates a headless Smithay
Wayland compositor, XWayland support, hybrid D-Bus session routing,
SGR-Pixels 1px mouse tracking, and OSC 52 clipboard synchronization.

%prep
%autosetup -n termway-%{version}

%build
cargo build --release --locked

%install
install -Dm0755 target/release/termway %{buildroot}%{_bindir}/termway
install -Dm0644 README.md %{buildroot}%{_docdir}/%{name}/README.md
install -Dm0644 README.ja.md %{buildroot}%{_docdir}/%{name}/README.ja.md

%files
%license LICENSE
%doc %{_docdir}/%{name}/README.md
%doc %{_docdir}/%{name}/README.ja.md
%{_bindir}/termway

%changelog
* Thu Dec 31 2026 termway developers <noreply@github.com> - 0.32.2-1
- Drop Caps Lock (64) and Num Lock (128) modifier bits before matching CSI navigation/editing keys and map non-text Kitty keypad codes (57414, 57417-57426) to their main keys in KeyboardParser (v0.32.2)

* Tue Dec 29 2026 termway developers <noreply@github.com> - 0.32.1-1
- Fall back to SGR 1006 cell mouse coordinates inside Zellij panes (non-empty ZELLIJ / ZELLIJ_SESSION_NAME) instead of misinterpreting inherited outer-terminal DECSET 1016 env vars, keeping explicit overrides effective (v0.32.1)

* Fri Dec 25 2026 termway developers <noreply@github.com> - 0.32.0-1
- Add partial changed-area redraw with TileSet/RenderPacer and TERMWAY_RENDER=full (ADR-0011), AVX2+FMA/NEON SIMD alpha conversion for --transparent, skip empty mouse redraws while redrawing destroyed popups/surfaces, add terminal-profile benchmark suite and bench_terminals.sh, and fix profile max_write_ms JSON key (v0.32.0)

* Mon Dec 21 2026 termway developers <noreply@github.com> - 0.31.4-1
- Align resize frame height and cell mouse Y coordinates with TerminalBackend::image_rows under --virtual-size, and re-query terminal cell size (\x1b[16t) via TerminalControlSender after debounced SIGWINCH for host font changes (v0.31.4)

* Sat Dec 19 2026 termway developers <noreply@github.com> - 0.31.3-1
- Restore X11-first Polkit authentication agent under Xauthority protection (fixing gparted/pkexec dialog cancellation on Ubuntu), replace blocking startup sleeps with non-blocking 500ms event-loop dispatch, and match Wayland Polkit windows by client PID (v0.31.3)

* Sat Dec 19 2026 termway developers <noreply@github.com> - 0.31.2-1
- Route OSC 2/22/52 control sequences through backend queue and harden TerminalBackend shutdown (INV-1/INV-5), enforce --no-host-keyring isolation with secret_bridge allow-list/TTL/oversize drain, and harden --gpu linear dmabuf against SIGBUS with bounded LRU cache and DRM device validation (v0.31.2)

* Sat Dec 19 2026 termway developers <noreply@github.com> - 0.31.1-1
- Replace Xwayland -ac with per-session Xauthority MIT-MAGIC-COOKIE, fix public safe API UB in framebuffer/damage/JPEG, harden XDG_RUNTIME_DIR and 0600 private default outputs, eliminate multithreaded env mutations, fix TERMWAY_*=0 bool precedence, and update rustix to 1.1.6 (v0.31.1)

* Wed Dec 16 2026 termway developers <noreply@github.com> - 0.31.0-1
- Add --transparent Kitty background alpha with 16x4 cell-aligned tiled updates, auto-create /tmp/.X11-unix (01777), skip ELF binaries in is_snap_command, emit RFC 1952 GZIP traces without zlib-ng, add kitty_placement_id config, fix Perfetto 1-based tid, and tighten surface_for_x11 fallback (v0.31.0)

* Tue Dec 15 2026 termway developers <noreply@github.com> - 0.30.0-1
- Bound writev EAGAIN retries, account write errors, add D-Bus setup timeout, harden UTF-8/CSI/size-response parsers, and unify RAII XTVERSION probes (v0.30.0)

* Sun Dec 13 2026 termway developers <noreply@github.com> - 0.29.1-1
- Omit Kitty placement id (p=1) on WezTerm via XTVERSION/Secondary DA detection (v0.29.1)

* Sat Dec 12 2026 termway developers <noreply@github.com> - 0.29.0-1
- Add experimental opt-in --gpu / zwp_linux_dmabuf_v1 runtime EGL/GBM readback (v0.29.0)

* Sat Dec 12 2026 termway developers <noreply@github.com> - 0.28.0-1
- Initial RPM spec with minimal runtime dependencies (pixman, libxkbcommon)
