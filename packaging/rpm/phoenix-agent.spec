# RPM spec for the Phoenix agent.
#
# Built by scripts/build-rpm.sh:
#   rpmbuild -bb --define '_topdir /tmp/rpmbuild' phoenix-agent.spec
# with phoenix-agent-linux-x86_64 and phoenix-agent.service in SOURCES.

Name:           phoenix-agent
Version:        @VERSION@
Release:        1%{?dist}
Summary:        Phoenix telemetry and security agent
License:        MIT
URL:            https://github.com/phoenix-monitor
BuildArch:      x86_64
Requires:       ca-certificates
Recommends:     systemd

Source0:        phoenix-agent-linux-x86_64
Source1:        phoenix-agent.service
Source2:        agent.toml.example

%description
Collects hardware usage, temperatures, power draw, network throughput,
security and error logs, and optional gaming telemetry, then ships it to a
Phoenix server. The agent binary is statically linked against musl.

%prep

%build

%install
install -Dpm0755 %{SOURCE0} %{buildroot}%{_prefix}/local/bin/phoenix-agent
install -Dpm0644 %{SOURCE1} %{buildroot}%{_unitdir}/phoenix-agent.service
install -Dpm0644 %{SOURCE2} %{buildroot}%{_docdir}/phoenix-agent/agent.toml.example

%post
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
fi
cat <<'MSG'

Phoenix agent installed.

Enroll this machine:
  sudo phoenix-agent enroll --server https://your-phoenix-server --key phx_enroll_...

Then start it at boot:
  sudo phoenix-agent install-service
  # or: sudo systemctl enable --now phoenix-agent

MSG

%preun
if [ "$1" = 0 ] && command -v systemctl >/dev/null 2>&1; then
  systemctl disable --now phoenix-agent >/dev/null 2>&1 || true
fi

%files
%{_prefix}/local/bin/phoenix-agent
%{_unitdir}/phoenix-agent.service
%doc %{_docdir}/phoenix-agent/agent.toml.example

%changelog
* Sat Nov 07 2026 Phoenix <ops@phoenix-monitor.local> - @VERSION@-1
- Initial package.
