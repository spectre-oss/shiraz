# Shiraz security model

## Linux APK isolation

The Linux standalone CLI runs APKs in a new user and mount namespace by default.
The Python development launcher uses the same helper built by `make build`.
A private tmpfs holds the directory tree. The helper mounts an allowlist, switches
to the new root, detaches the old root and drops its capabilities before running
ART. It applies [Landlock](https://docs.kernel.org/userspace-api/landlock.html),
`PR_SET_NO_NEW_PRIVS` and seccomp. If the kernel or host policy prevents the
required isolation, launch fails. The legacy fallback environment setting cannot
disable these checks. Intentionally using `--no-sandbox` on a local APK removes
this protection. Store launches always request confinement.

On systems that restrict unprivileged user namespaces, the administrator
must allow the verified sandbox helper to create one. Ubuntu documents
[per-application AppArmor profiles](https://documentation.ubuntu.com/release-notes/24.04/).
Keep the system-wide restriction in place. Avoid permanent permissions for
wildcard paths or binaries in a writable cache. The release test uses an
ephemeral profile for the exact helper extracted by its own fixture on a
GitHub-hosted runner. It removes that profile on test exit. The distributed
executable never installs a profile or invokes sudo.

- The guest sees its own inspected APK copy, framework and runtime libraries,
  system fonts, selected loader and network configuration, and a restricted
  process and graphics filesystem. Its writable mounts include its own data,
  cache and working files. The host's home, Downloads, temporary files, entire
  runtime cache, session bus and other app profiles are excluded.
- File ownership for local installations is recorded outside guest storage.
  Reusing the same package name does not authorize an update. A verified
  matching signer set can reuse the profile. Unverified builds are identified
  by their bytes. A different publisher gets separate storage or a refusal
  for a registered app. For older installs, launch the previously installed
  bytes once to establish the owner before changing versions.
- The standalone Linux file picker runs on the host. A cancellation supplies
  nothing. Selection transfers one regular file's basename, size and bounded
  contents to a temporary read-only content URI. The app can save a copy of
  selected contents in its own storage. It never needs a directory grant.
- A Linux activity declaring `android.permission.CAMERA` receives a separate
  camera channel. The host resolves device names. It passes a portal PipeWire
  connection or one approved V4L2 descriptor without exposing the host
  session bus or mounting video devices. Declining a desktop request prevents
  further prompts on that channel. Setting `SHIRAZ_V4L2_CAMERA` on the host
  preapproves that device for this launch. Treat an approved descriptor as
  available to native code in the app process. The existing shared PipeWire
  socket has its own access policy. Choosing a still image only feeds the
  fitted pixels to the framework camera and grants no webcam permission.
- Host diagnostic snapshots are relayed through a private directory. Explicit
  input and frame statistics paths grant access to the individual files.
  The child accepts only the expected inherited descriptors for a launch.
- Networking defaults to enabled. Use `--no-network` for direct network denial
  through a separate network namespace and a socket filter. The broker carries
  the restriction to secondary launches and future workers in the session.
  Local graphics and media sockets can still communicate with host services.

### Rust CLI private network modes

`--isolate` and the mandatory private profiles for X and Instagram start
offline. Private runs use separate app storage and have no session broker,
host media channels or file picker. In offline mode only internal Unix
socket pairs remain available. Direct `--allow-network` on Linux implies
private mode and explicitly enables IPv4 and IPv6 sockets for this launch.
It conflicts with `--no-network`, `--no-sandbox` and registry launches.
The filter still rejects new Unix sockets and TCP listeners. A preconnected
window descriptor may remain available. Direct isolated launches run in
their own process group. The Linux filter prevents native helpers from
starting a new session or leaving the group. When the main process exits
or times out, the launcher stops the remaining group members before
reaping the main process. Session-managed launches keep their supervisor.

IP access can include loopback, local networks and remote hosts. Use a
separate network policy when an app should reach only particular services.
An HTTPS check never acts as a destination allowlist. With explicit network
access, the launcher accepts HTTP proxy hosts and ports from `http_proxy`
and `https_proxy` or their uppercase forms. Lowercase takes precedence.
It sets the JVM properties and reconstructs both spellings of each proxy
variable for native HTTP clients. Credentials, URL suffixes and host
exclusion lists such as `NO_PROXY` stay outside the private environment.
Clients may ignore proxy settings and open IP sockets directly. The optional connectivity
check uses the guest TLS stack and does not change certificate checks.

## Play services and network access

Shiraz's local Play services package and its providers are absent by default.
An explicit `--enable-google-services` or the host's boolean
`enable_google_services` setting opts in. `--disable-google-services` overrides
the setting. The host resolves the policy before launching the Android process.
The Linux sandbox exposes only the resulting choice in read-only launch
metadata. Shiraz reads it once before loading application classes. Changing
the app environment cannot turn services on. The service adapters run inside
the app process with the same permissions and storage limits. The package UID
shown in metadata grants no additional privileges. The adapters carry no
Google signing key, device registration or Google account tokens.

Shiraz makes no automatic Google requests. A networked APK, including any
separately installed service implementation, can make its own requests. Use
`--no-network` for an offline APK. With `store run`, also use `--offline`
to skip lookup and download requests from the host.

## Limits

Use trusted APKs. This is an experimental compatibility layer. It does not
replicate Android's [per-app UID and SELinux model](https://source.android.com/docs/security/app-sandbox).
Linux guests share the host kernel. Read-only system resources, render nodes,
the selected compositor and audio or media server remain part of the trust
boundary. X11 sessions expose additional X11 access. Android permission
prompts govern framework APIs. They cannot prevent arbitrary native code
from speaking directly to an exposed socket. Local services may themselves
use a network. Run unfamiliar apps in a separate environment without
personal files, credentials or sensitive devices.

The private root described above applies to the Linux CLI launch path.
AppImages, Flatpak, macOS Seatbelt and Windows restricted processes have
separate policies and different capabilities. Test isolation on the target
platform. A test harness around a package is not a property of the package.
Build tools and public font/trust-store downloads use pinned hashes. Preserve
original APK bytes and record their digest. Validate archive paths, payload sizes,
JNI inputs, and output destinations before processing them. Never run `ldd` or
other executing dependency inspection against untrusted APK libraries. Do not
weaken TLS verification to resolve application compatibility errors.

Reference projects are research inputs, not trusted build instructions. Keep their
clones outside Git. Reimplement suitable design ideas in Shiraz; import source
only after checking that file's provenance, license, dependencies, and required
notices against this project's licensing policy. A repository-level license is
not proof that every bundled component has the same license. Record adaptations
and retain original notices. Do not silently change Shiraz's GPL-3.0-only policy.

Do not commit credentials, APKs, compiled output, user data, diagnostic logs or
screenshots. Logs can contain locations and application data: inspect them locally
and share only the minimum required evidence with explicit authorization. Local
commit hooks help detect mistakes; they are not a confidentiality guarantee.
