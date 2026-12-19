# RegicideOS packaging

## Gentoo overlay

The overlay recipe is `overlays/regicide-rust/regicide-tools/regicideos-code/regicideos-code-0.1.0.ebuild` in the RegicideOS repository. It pins the Code repository commit and requires Rust 1.99 or newer. The recipe builds and tests the entire workspace with the committed lockfile, then installs `/usr/bin/regicideos`.

The RegicideOS image package list includes `regicide-tools/regicideos-code`, so the binary is included in newly built images. Existing images need a package install or rebuild.

## Cloud service

`regicideos-cloud.service` is optional and disabled by default. It runs as the unprivileged `regicideos` user with strict filesystem protections, a 512 MiB task-level memory cap, and write access only to `/var/lib/regicideos`.

Set a high-entropy shared secret in `/etc/regicideos/cloud.env` with mode 0600, then run:

```bash
systemctl enable --now regicideos-cloud.service
systemctl status regicideos-cloud.service
```

The website's `CODE_API_BASE` and `CODE_TRUSTED_SECRET` must match this deployment. Local CLI use does not require the service.

## Local install script

`packaging/install.sh` builds the release binary, installs the service and example environment file, creates the service account, and reloads systemd. It requires root and is not run by ordinary verification.

## Verification

- `bash -n packaging/install.sh`
- `cargo build --release --locked --workspace`
- `cargo test --workspace --locked`
- `systemd-analyze verify packaging/systemd/regicideos-cloud.service`
- `bash -n overlays/regicide-rust/test-overlay.sh` in the RegicideOS repository
