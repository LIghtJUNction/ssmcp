# Android updates without a device reboot

The manager APK, an ordinary application publisher, and a root module are
separate update targets. This distinction matters when maintaining a remote
phone: stopping its only publisher can disconnect the very client performing
maintenance.

* **Manager APK:** install the official newer same-package, same-signer APK
  using Android's normal package installer or the manager's App updates page.
  Android checks the package signature and version; do not uninstall the
  previous app or clear its data. This updates the manager, not the Magisk
  publisher. A successful update does not require a device reboot.
* **Ordinary companion publisher:** in ordinary mode the manager offers the
  signed APK for the separate publisher. Updating that package and starting its
  service does not require a device reboot. It uses the ordinary app's own
  identity and configuration, not root-module state. Switching modes is not a
  migration of protected root mounts.
* **Root publisher:** the installed module's existing Action/Start/Stop
  controls restart the **currently installed** publisher, with existing
  persistent state. They cannot activate a staged module ZIP. A normal module
  manager installation stages the module for activation according to that
  manager; follow its reboot requirement. Never force a copy onto a running
  module or replace the only control connection.
* **Independent Unix runtime:** the updated main module validates an active
  runtime add-on at service startup, otherwise choosing the bundled runtime.
  An add-on staged but not activated is not the active add-on. Existing
  customized runtime bytes need their own recovery backup.

## Read-only publisher update preparation

The offline diagnostic compares two **core-only** official release ZIPs against
actual runtime hashes. It reads archives in place, checks their expected SHA-256,
CRC, module identity, increasing version code, safe paths and bounded entries.
It never extracts onto a device, launches a binary, modifies a module, downloads
anything or authorizes an operation. It refuses a manager-with-APK bundle; use
the separate manager update. Supply the expected SHA-256 from independently
trusted official release metadata/checksums; simply computing a candidate ZIP's
own hash does not authenticate its origin.

On an existing root-mode publisher, if the exposed normal shell can read its
managed runtime files, obtain SHA-256 for just these five paths. Do not invoke
the `sudo` binary. It is the installed SSMCP executable copy and supplies the
core comparison key:

```sh
sha256sum /data/local/ssmcp/bin/sudo /data/local/ssmcp/bin/bash \
  /data/local/ssmcp/bin/busybox /data/local/ssmcp/bin/jq \
  /data/local/ssmcp/bin/rg
```

Save these actual hashes as a local JSON object of five lowercase SHA-256 strings
with keys `ssmcp` (the sudo copy), `bash`, `busybox`, `jq` and `rg`.
If these paths are inaccessible, stop; do not change permissions or invent their
values. The diagnostic refuses mismatched core versions rather than treating
the wrong release as a rollback.

```sh
python3 scripts/android-update-plan.py \
  --rollback-zip old-core-only.zip --rollback-sha256 VERIFIED_OLD_SHA \
  --candidate-zip new-core-only.zip --candidate-sha256 VERIFIED_NEW_SHA \
  --runtime-json actual-runtime.json
```

An exact matching core and a differing jq/rg hash are significant: the old
official ZIP may restore the core, but cannot reconstruct those customized bytes.
The diagnostic reports each mismatch and candidate difference. Preserve actual
private configuration, trusted server identities, login records, mount fragments,
paused state, and the exact custom runtime bytes through an authorized recovery
channel before installing any replacement. Keep the exact rollback package.
No archive comparison verifies persistent state, proves the live daemon process
matches its copied binary, or confirms that remote relays reconnect.

A successful diagnostic is not an installation authorization or activation
certificate. It always reports `activation_supported=false`. A report can only
identify boot-only payloads and mentions of a hot-install request/hook; it does
not execute or trust an installer.

## Why there is no automatic root hot install yet

[KernelSU's documented hot install interface](https://kernelsu.org/guide/module.html#hot-install)
allows a module installer to request immediate activation and a post-activation
script on supported managers. It does not stop an old daemon automatically.
The hook runs after the module directory has been replaced, and a failure or
timeout does not automatically roll the module directory back. Files that depend
on boot stages still require those stages. The current SSMCP installer prepares
runtime and configuration during installation, before the new service has been
validated. Opting in solely by setting the hot-install variables could mix old
and new state, or leave the new module active with the old service stopped.

A safe future design would require a separately versioned publisher runtime
under a private, owner-only state directory, complete verified candidate and
prior immutable payloads, a preflight of all managed paths and configuration
migration without touching live state, a durable transaction record, and an
atomic active-version selection. A normal root-manager-authorized supervisor
independent of the tunnel being replaced would stop only the expected old
process, preserve whether it was paused, activate a fully validated runtime,
verify the actual new process/version and relay health, and restore the exact
prior payload and configuration on failure without erasing manual edits.
Boot-only changes and unsupported managers would refuse hot activation.
This is not presently implemented; ordinary manager installation remains the
supported module upgrade path. KernelSU soft restart restarts all Android
userspace, which is disruptive to other active apps even without a kernel reboot.
