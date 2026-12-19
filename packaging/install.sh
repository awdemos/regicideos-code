#!/bin/bash
set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
    echo "Run as root to install RegicideOS Code system files." >&2
    exit 1
fi

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "${repo_root}"
cargo build --release --locked --workspace

install -D -m 0755 target/release/regicideos /usr/bin/regicideos
install -D -m 0644 packaging/systemd/regicideos-cloud.service /etc/systemd/system/regicideos-cloud.service
install -d -m 0750 /etc/regicideos /var/lib/regicideos
if [[ ! -f /etc/regicideos/cloud.env ]]; then
    install -m 0600 packaging/config/cloud.env.example /etc/regicideos/cloud.env
fi
if ! id regicideos >/dev/null 2>&1; then
    useradd --system --home-dir /var/lib/regicideos --shell /sbin/nologin regicideos
fi
chown -R regicideos:regicideos /var/lib/regicideos /etc/regicideos
systemctl daemon-reload

printf '%s\n' 'Set CODE_TRUSTED_SECRET in /etc/regicideos/cloud.env, then enable regicideos-cloud.service if cloud execution is wanted.'
