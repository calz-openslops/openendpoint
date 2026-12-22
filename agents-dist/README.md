# Agent artifacts

This directory is produced by `scripts/build-agents.sh` and served by the
Phoenix server at `/download/*`. It contains:

| File | Purpose |
| --- | --- |
| `phoenix-agent-linux-x86_64` | Static musl agent for Linux |
| `phoenix-agent-linux-x86_64-gnu` | glibc agent (debugging) |
| `phoenix-agent-windows-x86_64.exe` | Windows agent |
| `Phoenix-Agent-Setup.exe` | One-time Windows installer |
| `phoenix-agent.deb` | Debian/Ubuntu package |
| `phoenix-agent.rpm` | RHEL/Fedora/Rocky package |
| `phoenix-agent.pkg.tar.zst` | Arch package (optional) |
| `manifest.json` | Auto-registration manifest read by the server |

Run `./scripts/build-agents.sh` on a machine with the Rust toolchain before
building the Docker image if you want the Windows installer and packages to be
served from the container. The Docker image always builds its own Linux agent.
