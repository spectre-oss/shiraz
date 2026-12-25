// SPDX-License-Identifier: GPL-3.0-only
//! Integration tests for `shiraz-sandbox-exec`.

#![forbid(unsafe_code)]

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::Command;

use shiraz_sandbox::linux_landlock::landlock_abi_version;
use shiraz_sandbox::linux_namespaces::probe_user_namespaces;

// Tests that temporarily clear CLOEXEC must not race other private launches.
static INHERITANCE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_shiraz-sandbox-exec")
}

#[cfg(target_os = "linux")]
fn add_nix_test_libraries(plan: &mut serde_json::Value) {
    // Both the test executable and bash use a store-resident ELF loader
    // on NixOS. Mirror the read-only library grant in the other fixtures.
    if std::path::Path::new("/nix/store").is_dir() {
        plan["read_only_paths"]
            .as_array_mut()
            .unwrap()
            .push("/nix/store".into());
    }
}

#[test]
fn exit_codes_2_126_127() {
    let usage = Command::new(bin_path()).arg("only_one").output().unwrap();
    assert_eq!(usage.status.code(), Some(2));

    let missing_sep = Command::new(bin_path())
        .args(["plan.json", "/bin/true"])
        .output()
        .unwrap();
    assert_eq!(missing_sep.status.code(), Some(2));

    let tmp = tempfile::tempdir().unwrap();
    let missing_plan = Command::new(bin_path())
        .args([
            tmp.path().join("nope.json").to_str().unwrap(),
            "--",
            "/bin/true",
        ])
        .output()
        .unwrap();
    assert_eq!(missing_plan.status.code(), Some(126));

    let bad_plan = tmp.path().join("bad.json");
    fs::write(&bad_plan, r#"{"rlimit_as_bytes":0}"#).unwrap();
    let bad_rlimit = Command::new(bin_path())
        .args([bad_plan.to_str().unwrap(), "--", "/bin/true"])
        .output()
        .unwrap();
    assert_eq!(bad_rlimit.status.code(), Some(126));

    let ok_plan = tmp.path().join("ok.json");
    fs::write(
        &ok_plan,
        r#"{"read_only_paths":["/usr","/lib","/lib64","/bin","/etc"],"read_write_paths":[]}"#,
    )
    .unwrap();
    let missing_cmd = Command::new(bin_path())
        .env_remove("SHIRAZ_SANDBOX_ALLOW_FALLBACK")
        .env_remove("SHIRAZ_SANDBOX_NAMESPACES")
        .args([
            ok_plan.to_str().unwrap(),
            "--",
            "/nonexistent/shiraz_cmd_404",
        ])
        .output()
        .unwrap();
    if cfg!(target_os = "linux") && landlock_abi_version() <= 0 {
        // Sandbox setup must fail before exec on kernels without Landlock.
        assert_eq!(missing_cmd.status.code(), Some(126));
        assert!(String::from_utf8_lossy(&missing_cmd.stderr).contains("Landlock failed"));
    } else {
        assert_eq!(missing_cmd.status.code(), Some(127));
    }
}

#[test]
fn live_landlock_seccomp_and_inherited_fd_preservation() {
    let _guard = INHERITANCE.lock().unwrap();
    if !cfg!(target_os = "linux") || landlock_abi_version() <= 0 {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let rw_dir = root.join("rw");
    let ro_dir = root.join("ro");
    let blocked_dir = root.join("blocked");
    fs::create_dir_all(&rw_dir).unwrap();
    fs::create_dir_all(&ro_dir).unwrap();
    fs::create_dir_all(&blocked_dir).unwrap();
    fs::write(ro_dir.join("hello.txt"), "ro-ok").unwrap();
    fs::write(blocked_dir.join("secret.txt"), "nope").unwrap();

    let mut ro_paths = vec![
        "/usr".to_owned(),
        "/lib".to_owned(),
        "/lib64".to_owned(),
        "/bin".to_owned(),
        "/etc".to_owned(),
        "/proc".to_owned(),
        "/dev".to_owned(),
        ro_dir.to_string_lossy().into_owned(),
    ];
    if std::path::Path::new("/nix/store").is_dir() {
        ro_paths.push("/nix/store".to_owned());
    }

    let plan_path = root.join("plan.json");
    let plan_json = serde_json::json!({
        "backend": "landlock-seccomp",
        "no_new_privs": true,
        "read_only_paths": ro_paths,
        "read_write_paths": [rw_dir.to_string_lossy()],
        "seccomp_deny_network": true,
        "rlimit_as_bytes": 512 * 1024 * 1024u64,
    });
    fs::write(&plan_path, plan_json.to_string()).unwrap();

    let (mut parent_sock, child_sock) = UnixStream::pair().unwrap();
    rustix::io::fcntl_setfd(&child_sock, rustix::io::FdFlags::empty()).unwrap();
    let child_fd = child_sock.as_raw_fd();

    let script = format!(
        "val=$(cat '{}/hello.txt') && test \"$val\" = ro-ok && \
         echo written > '{}/out.txt' && \
         if echo fail > '{}/ro_fail.txt'; then exit 10; fi && \
         if cat '{}/secret.txt'; then exit 11; fi && \
         printf 'ping' >&{child_fd}",
        ro_dir.display(),
        rw_dir.display(),
        ro_dir.display(),
        blocked_dir.display(),
    );
    let out = Command::new(bin_path())
        .args([plan_path.to_str().unwrap(), "--", "/bin/sh", "-c", &script])
        .output()
        .unwrap();
    drop(child_sock);
    assert!(
        out.status.success(),
        "sandboxed shell failed ({:?}): {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(rw_dir.join("out.txt")).unwrap().trim(),
        "written"
    );
    assert!(!ro_dir.join("ro_fail.txt").exists());

    let mut buf = [0u8; 16];
    let n = parent_sock.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"ping");
    let _ = parent_sock.write_all(b"pong");
}

#[test]
fn linux_namespaces_env_isolation_and_net_isolation() {
    if !cfg!(target_os = "linux") || !probe_user_namespaces() {
        eprintln!(
            "skipping linux_namespaces_env_isolation_and_net_isolation: unprivileged userns unavailable"
        );
        return;
    }

    let parent_user = fs::read_link("/proc/self/ns/user").unwrap();
    let parent_uts = fs::read_link("/proc/self/ns/uts").unwrap();
    let parent_ipc = fs::read_link("/proc/self/ns/ipc").unwrap();
    let parent_net = fs::read_link("/proc/self/ns/net").unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mut ro_paths = vec![
        "/usr".to_owned(),
        "/lib".to_owned(),
        "/lib64".to_owned(),
        "/bin".to_owned(),
        "/etc".to_owned(),
        "/proc".to_owned(),
        "/sys".to_owned(),
        "/dev".to_owned(),
    ];
    if std::path::Path::new("/nix/store").is_dir() {
        ro_paths.push("/nix/store".to_owned());
    }

    // 1. allow_network = false (seccomp_deny_network = true) via SHIRAZ_SANDBOX_NAMESPACES=1
    let offline_plan = root.join("offline_plan.json");
    let offline_json = serde_json::json!({
        "backend": "landlock-seccomp",
        "no_new_privs": true,
        "read_only_paths": ro_paths,
        "read_write_paths": [],
        "seccomp_deny_network": true,
    });
    fs::write(&offline_plan, offline_json.to_string()).unwrap();

    let probe = "\
        printf 'user=%s\\n' \"$(readlink /proc/self/ns/user)\"; \
        printf 'uts=%s\\n' \"$(readlink /proc/self/ns/uts)\"; \
        printf 'ipc=%s\\n' \"$(readlink /proc/self/ns/ipc)\"; \
        printf 'net=%s\\n' \"$(readlink /proc/self/ns/net)\"; \
        printf 'host=%s\\n' \"$(cat /proc/sys/kernel/hostname)\"; \
        printf 'ifaces=%s\\n' \"$(awk -F: 'NR>2 {gsub(/ /,\"\",$1); printf \"%s,\",$1}' /proc/net/dev)\"; \
        printf 'sit_bytes=%s\\n' \"$(awk '$1 ~ /^sit0:$/ {print $2+$10}' /proc/net/dev)\"; \
        printf 'if6=%s\\n' \"$(wc -l < /proc/net/if_inet6)\"; \
        printf 'routes=%s\\n' \"$(wc -l < /proc/net/route)\"";

    let mut cmd = Command::new(bin_path());
    cmd.env("SHIRAZ_SANDBOX_NAMESPACES", "1");
    if landlock_abi_version() <= 0 {
        cmd.env("SHIRAZ_SANDBOX_ALLOW_FALLBACK", "1");
    }
    let out = cmd
        .args([offline_plan.to_str().unwrap(), "--", "/bin/sh", "-c", probe])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "offline namespaced exec failed ({:?}): {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let get = |key: &str| -> String {
        stdout
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    assert_ne!(get("user"), parent_user.to_string_lossy());
    assert_ne!(get("uts"), parent_uts.to_string_lossy());
    assert_ne!(get("ipc"), parent_ipc.to_string_lossy());
    assert_ne!(get("net"), parent_net.to_string_lossy());
    assert_eq!(get("host"), "shiraz-app");
    let assert_isolated = |field: &dyn Fn(&str) -> String| {
        // Kernels with built-in IPv6-in-IPv4 tunnelling also create a
        // dormant sit0 in every new network namespace.
        match field("ifaces").as_str() {
            "lo," => (),
            "lo,sit0," => assert_eq!(field("sit_bytes"), "0"),
            other => panic!("unexpected interfaces in private network: {other}"),
        }
        assert_eq!(field("if6"), "0", "unexpected private IPv6 address");
        let route_lines: usize = field("routes").parse().unwrap();
        assert!(
            route_lines <= 1,
            "expected no routes in /proc/net/route (got {route_lines} lines)"
        );
    };
    assert_isolated(&get);

    // 2. allow_network = true (seccomp_deny_network = false) via SHIRAZ_SANDBOX_NAMESPACES=1
    let online_plan = root.join("online_plan.json");
    let online_json = serde_json::json!({
        "backend": "landlock-seccomp",
        "no_new_privs": true,
        "read_only_paths": ro_paths,
        "read_write_paths": [],
        "seccomp_deny_network": false,
    });
    fs::write(&online_plan, online_json.to_string()).unwrap();

    let mut online_cmd = Command::new(bin_path());
    online_cmd.env("SHIRAZ_SANDBOX_NAMESPACES", "1");
    if landlock_abi_version() <= 0 {
        online_cmd.env("SHIRAZ_SANDBOX_ALLOW_FALLBACK", "1");
    }
    let online_out = online_cmd
        .args([online_plan.to_str().unwrap(), "--", "/bin/sh", "-c", probe])
        .output()
        .unwrap();
    assert!(
        online_out.status.success(),
        "online namespaced exec failed ({:?}): {}",
        online_out.status.code(),
        String::from_utf8_lossy(&online_out.stderr)
    );
    let online_stdout = String::from_utf8(online_out.stdout).unwrap();
    let get_online = |key: &str| -> String {
        online_stdout
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    assert_ne!(get_online("user"), parent_user.to_string_lossy());
    assert_ne!(get_online("uts"), parent_uts.to_string_lossy());
    assert_ne!(get_online("ipc"), parent_ipc.to_string_lossy());
    assert_eq!(get_online("net"), parent_net.to_string_lossy());
    assert_eq!(get_online("host"), "shiraz-app");

    // 3. Explicit plan.namespaces without env var
    let explicit_plan = root.join("explicit_ns_plan.json");
    let explicit_json = serde_json::json!({
        "backend": "landlock-seccomp",
        "namespaces": { "user": true, "uts": true, "ipc": true, "net": true },
        "no_new_privs": true,
        "read_only_paths": ro_paths,
        "read_write_paths": [],
        "seccomp_deny_network": false,
    });
    fs::write(&explicit_plan, explicit_json.to_string()).unwrap();

    let mut explicit_cmd = Command::new(bin_path());
    explicit_cmd.env_remove("SHIRAZ_SANDBOX_NAMESPACES");
    if landlock_abi_version() <= 0 {
        explicit_cmd.env("SHIRAZ_SANDBOX_ALLOW_FALLBACK", "1");
    }
    let explicit_out = explicit_cmd
        .args([
            explicit_plan.to_str().unwrap(),
            "--",
            "/bin/sh",
            "-c",
            probe,
        ])
        .output()
        .unwrap();
    assert!(
        explicit_out.status.success(),
        "explicit namespaces exec failed ({:?}): {}",
        explicit_out.status.code(),
        String::from_utf8_lossy(&explicit_out.stderr)
    );
    let explicit_stdout = String::from_utf8(explicit_out.stdout).unwrap();
    let get_explicit = |key: &str| -> String {
        explicit_stdout
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    assert_ne!(get_explicit("user"), parent_user.to_string_lossy());
    assert_ne!(get_explicit("net"), parent_net.to_string_lossy());
    assert_isolated(&get_explicit);
}

#[test]
#[cfg(target_os = "linux")]
fn private_root_hides_siblings_guards_fds_and_rejects_broad_grants() {
    use std::os::unix::fs::symlink;
    let _guard = INHERITANCE.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("root");
    let own = base.join("app");
    let neighbor = base.join("other");
    let apk = neighbor.join("chosen.apk");
    let secret = neighbor.join("unselected");
    let policy = base.join("plan.json");
    for dir in [&root, &own, &neighbor] {
        fs::create_dir(dir).unwrap();
    }
    fs::write(&apk, "readonly\n").unwrap();
    fs::write(&secret, "private").unwrap();
    symlink(&secret, own.join("link")).unwrap();
    symlink(&neighbor, base.join("alias")).unwrap();
    let mut plan = serde_json::json!({
        "read_only_paths": ["/usr/bin/bash", "/usr/lib", "/usr/lib64", "/lib", "/lib64",
            "/etc/ld.so.cache", "/proc/self", "/dev/null", apk],
        "read_write_paths": [own],
        "no_new_privs": true,
        "seccomp_deny_network": true,
    });
    add_nix_test_libraries(&mut plan);
    let shell = r#"
        set -eu
        test ! -e "$1" && test ! -e "$2" && test ! -e link || exit 23
        test ! -e /proc/1/maps && test ! -e /proc/sys/kernel/hostname || exit 24
        read -r entry < /etc/passwd
        [[ "$entry" == android:* ]]
        read -r entry < "$3"
        test "$entry" = readonly
        if echo wrong > "$3"; then exit 25; fi
        if echo wrong > link; then exit 26; fi
        echo created > written
        echo temporary > /dev/shm/shiraz-private
        while read -r key value; do
            case "$key" in
                CapEff:) test "$value" = 0000000000000000 ;;
                NoNewPrivs:) test "$value" = 1 ;;
            esac
        done < /proc/self/status
    "#;
    let launch = |policy_json: &serde_json::Value, fds: &[String]| {
        fs::write(&policy, policy_json.to_string()).unwrap();
        Command::new(bin_path())
            .current_dir(&own)
            .env_clear()
            .env("SHIRAZ_SANDBOX_ALLOW_FALLBACK", "1")
            .arg(&policy)
            .arg("--private-root")
            .arg(&root)
            .args(fds)
            .args([
                "--",
                "/usr/bin/bash",
                "--noprofile",
                "--norc",
                "-c",
                shell,
                "test",
            ])
            .args([&secret, &policy, &apk])
            .output()
            .unwrap()
    };
    for bad in [
        base.join("alias"),
        std::path::PathBuf::from("/tmp"),
        neighbor.clone(),
    ] {
        let mut invalid = plan.clone();
        invalid["read_write_paths"] = serde_json::json!([bad]);
        let out = launch(&invalid, &[]);
        assert_eq!(out.status.code(), Some(126));
    }
    let (_, fd) = UnixStream::pair().unwrap();
    rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).unwrap();
    let reject = launch(&plan, &[]);
    assert_eq!(reject.status.code(), Some(126));
    assert!(String::from_utf8_lossy(&reject.stderr).contains("inherited descriptor"));
    let pass = [format!("--pass-fd={}", fd.as_raw_fd())];
    if !probe_user_namespaces() || landlock_abi_version() == 0 {
        assert_eq!(launch(&plan, &pass).status.code(), Some(126));
        return;
    }
    for offline in [true, false] {
        plan["seccomp_deny_network"] = serde_json::Value::Bool(offline);
        let out = launch(&plan, &pass);
        assert!(
            out.status.success(),
            "private exec failed {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            fs::read_to_string(own.join("written")).unwrap(),
            "created\n"
        );
        assert_eq!(fs::read_to_string(&apk).unwrap(), "readonly\n");
        assert_eq!(fs::read_to_string(&secret).unwrap(), "private");
        assert!(root.read_dir().unwrap().next().is_none());
    }
}

// The child uses the same binary as its parent, with a different environment
// so it can test the actual helper after exec without relying on a host shell.
#[test]
#[cfg(target_os = "linux")]
fn isolated_guest_denies_new_sockets_and_keeps_internal_pairs() {
    use rustix::net::{AddressFamily, SocketType, socket};
    use std::os::unix::net::UnixListener;

    if std::env::var_os("SHIRAZ_TEST_INSIDE_ISOLATION").is_some() {
        for (domain, kind) in [
            (AddressFamily::INET, SocketType::STREAM),
            (AddressFamily::INET6, SocketType::STREAM),
            (AddressFamily::INET, SocketType::DGRAM),
            (AddressFamily::INET6, SocketType::DGRAM),
            (AddressFamily::UNIX, SocketType::STREAM),
            (AddressFamily::NETLINK, SocketType::DGRAM),
        ] {
            assert_eq!(
                socket(domain, kind, None).unwrap_err(),
                rustix::io::Errno::NETUNREACH
            );
        }
        // Even a visible socket in the app directory must be unusable.
        assert_eq!(
            UnixStream::connect("listener").unwrap_err().kind(),
            std::io::ErrorKind::NetworkUnreachable
        );
        let (mut a, mut b) = UnixStream::pair().unwrap();
        a.write_all(b"ok").unwrap();
        let mut reply = [0; 2];
        b.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"ok");
        std::thread::spawn(|| {
            assert!(std::net::UdpSocket::bind("127.0.0.1:0").is_err());
            fs::write("result", "isolated").unwrap();
        })
        .join()
        .unwrap();
        return;
    }

    let _guard = INHERITANCE.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("root");
    let own = base.join("app");
    let policy = base.join("plan.json");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&own).unwrap();
    let _listener = UnixListener::bind(own.join("listener")).unwrap();
    let exe = std::env::current_exe().unwrap();
    let launch = |offline| {
        let mut plan = serde_json::json!({
            "read_only_paths": ["/usr/lib", "/usr/lib64", "/lib", "/lib64", "/etc/ld.so.cache",
                "/proc/self", "/dev/null", "/dev/urandom", exe],
            "read_write_paths": [own],
            "no_new_privs": true,
            "seccomp_deny_network": offline,
        });
        add_nix_test_libraries(&mut plan);
        fs::write(&policy, plan.to_string()).unwrap();
        Command::new(bin_path())
            .current_dir(&own)
            .env_clear()
            .env("SHIRAZ_TEST_INSIDE_ISOLATION", "1")
            .arg(&policy)
            .arg("--private-root")
            .arg(&root)
            .args(["--socket-pairs-only", "--"])
            .arg(&exe)
            .args([
                "--exact",
                "isolated_guest_denies_new_sockets_and_keeps_internal_pairs",
                "--nocapture",
            ])
            .output()
            .unwrap()
    };
    assert_eq!(launch(false).status.code(), Some(126));
    if !probe_user_namespaces() || landlock_abi_version() == 0 {
        assert_eq!(launch(true).status.code(), Some(126));
        return;
    }
    let out = launch(true);
    assert!(
        out.status.success(),
        "guest failed {:?}: {} {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(own.join("result")).unwrap(), "isolated");
}
