# RPM spec for the OpenEndpoint agent.
#
# Built by scripts/build-rpm.sh:
#   rpmbuild -bb --define '_topdir /tmp/rpmbuild' openendpoint-agent.spec
# with openendpoint-agent-linux-x86_64 and openendpoint-agent.service in SOURCES.

Name:           openendpoint-agent
Version:        @VERSION@
Release:        1%{?dist}
Summary:        OpenEndpoint IT security endpoint reporting agent
License:        MIT
URL:            https://github.com/openendpoint
BuildArch:      x86_64
Requires:       ca-certificates
Recommends:     systemd

Source0:        openendpoint-agent-linux-x86_64
Source1:        openendpoint-agent.service
Source2:        agent.toml.example

%description
Collects hardware usage, temperatures, power draw, network throughput,
and computer security/error logs, then ships them to an OpenEndpoint
server. The agent binary is statically linked against musl.

%prep

%build

%install
install -Dpm0755 %{SOURCE0} %{buildroot}%{_prefix}/local/bin/openendpoint-agent
install -Dpm0644 %{SOURCE1} %{buildroot}%{_unitdir}/openendpoint-agent.service
install -Dpm0644 %{SOURCE2} %{buildroot}%{_docdir}/openendpoint-agent/agent.toml.example

%post
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
fi
cat <<'MSG'

OpenEndpoint agent installed.

Enroll this machine:
  sudo openendpoint-agent enroll --server https://your-openendpoint-server --key oe_enroll_...

Then start it at boot:
  sudo openendpoint-agent install-service
  # or: sudo systemctl enable --now openendpoint-agent

MSG

%preun
if [ "$1" = 0 ] && command -v systemctl >/dev/null 2>&1; then
  systemctl disable --now openendpoint-agent >/dev/null 2>&1 || true
fi

%files
%{_prefix}/local/bin/openendpoint-agent
%{_unitdir}/openendpoint-agent.service
%doc %{_docdir}/openendpoint-agent/agent.toml.example

%changelog
* Mon Dec 28 2026 OpenEndpoint <ops@openendpoint.local> - @VERSION@-1
- Rebranded to OpenEndpoint.
