// SPDX-License-Identifier: GPL-3.0-only
//! Native C-ABI/JNI Rust implementation of `libshiraz-warm-pool.so`.
//!
//! Mirrors `native/warm_pool.cpp` and reuses `shiraz_wire::warm_pool` payload decoding.

pub mod jni_abi;

use std::ffi::{CString, c_char};
use std::mem::size_of;
use std::os::fd::RawFd;
use std::ptr;

use jni_abi::{
    JBoolean, JClass, JInt, JNI_FALSE, JNI_TRUE, JObjectArray, JSize, JniEnv, JniEnvRaw,
};
use shiraz_wire::warm_pool::{
    EXPECTED_FDS, MAX_PAYLOAD_BYTES, READY_BANNER, WarmPoolHandoff, decode_handoff_payload,
};

const MAX_RECV_FDS: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub struct HandoffMessage {
    pub fds: [RawFd; EXPECTED_FDS],
    pub payload: WarmPoolHandoff,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandoffError {
    /// Peer closed the socket cleanly (`recvmsg` returned 0).
    Closed,
    /// `recvmsg` failed with the captured `errno`.
    RecvFailed(i32),
    /// Payload or ancillary control data was truncated, or descriptor count != 3.
    TruncatedOrWrongFds,
    /// Wire payload failed validation or contained an interior NUL byte.
    MalformedPayload(String),
}

fn close_fds(fds: &[RawFd]) {
    for &fd in fds {
        if fd >= 0 {
            unsafe {
                libc::close(fd);
            }
        }
    }
}

fn last_errno() -> i32 {
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location()
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    unsafe {
        *libc::__error()
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    )))]
    {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }
}

fn has_no_interior_nul(handoff: &WarmPoolHandoff) -> bool {
    let valid = |s: &str| !s.as_bytes().contains(&0);
    valid(&handoff.data_dir)
        && valid(&handoff.app_lib_dir)
        && valid(&handoff.cp_apk)
        && handoff.env_pairs.iter().all(|(k, v)| valid(k) && valid(v))
        && handoff.prop_pairs.iter().all(|(k, v)| valid(k) && valid(v))
        && handoff.activity_args.iter().all(|a| valid(a))
}

/// Sends the `"READY\n"` banner on `sock_fd` without raising `SIGPIPE`.
pub fn signal_ready(sock_fd: RawFd) -> bool {
    if sock_fd < 0 {
        return false;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let flags = {
        let no_sigpipe: libc::c_int = 1;
        unsafe {
            libc::setsockopt(
                sock_fd,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&raw const no_sigpipe).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        0
    };
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let flags = libc::MSG_NOSIGNAL;

    let mut sent: isize;
    loop {
        sent = unsafe {
            libc::send(
                sock_fd,
                READY_BANNER.as_ptr().cast(),
                READY_BANNER.len(),
                flags,
            )
        };
        if sent < 0 && last_errno() == libc::EINTR {
            continue;
        }
        break;
    }
    sent == READY_BANNER.len() as isize
}

/// Receives a single launch handoff message and its 3 `SCM_RIGHTS` descriptors.
///
/// On error, any received `SCM_RIGHTS` descriptors are closed before returning.
/// The caller retains ownership of `sock_fd` in all cases.
pub fn recv_handoff(sock_fd: RawFd) -> Result<HandoffMessage, HandoffError> {
    if sock_fd < 0 {
        return Err(HandoffError::RecvFailed(libc::EBADF));
    }

    let mut buf = vec![0u8; MAX_PAYLOAD_BYTES];
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };

    let cmsg_space =
        unsafe { libc::CMSG_SPACE((size_of::<RawFd>() * MAX_RECV_FDS) as u32) } as usize;
    let cmsg_elems = cmsg_space.div_ceil(size_of::<libc::cmsghdr>());
    let mut cmsg_buf: Vec<libc::cmsghdr> = vec![unsafe { std::mem::zeroed() }; cmsg_elems];

    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = cmsg_space as _;

    let mut received: isize;
    loop {
        received = unsafe { libc::recvmsg(sock_fd, &raw mut msg, 0) };
        if received < 0 && last_errno() == libc::EINTR {
            continue;
        }
        break;
    }

    if received == 0 {
        return Err(HandoffError::Closed);
    }
    if received < 0 {
        return Err(HandoffError::RecvFailed(last_errno()));
    }

    let mut fds = [-1 as RawFd; MAX_RECV_FDS];
    let mut fd_count = 0usize;
    let mut extra_fds = false;
    let cmsg_hdr_len = unsafe { libc::CMSG_LEN(0) } as usize;

    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
        while !cmsg.is_null() {
            let hdr = &*cmsg;
            if hdr.cmsg_level == libc::SOL_SOCKET && hdr.cmsg_type == libc::SCM_RIGHTS {
                let cmsg_len = hdr.cmsg_len as usize;
                if cmsg_len >= cmsg_hdr_len {
                    let n = (cmsg_len - cmsg_hdr_len) / size_of::<RawFd>();
                    let raw = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                    for i in 0..n {
                        let fd = ptr::read_unaligned(raw.add(i));
                        if fd_count < MAX_RECV_FDS {
                            fds[fd_count] = fd;
                            fd_count += 1;
                        } else {
                            extra_fds = true;
                            if fd >= 0 {
                                libc::close(fd);
                            }
                        }
                    }
                }
            }
            cmsg = libc::CMSG_NXTHDR(&raw const msg, cmsg);
        }
    }

    let truncated = (msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC)) != 0;
    if truncated || extra_fds || fd_count != EXPECTED_FDS {
        close_fds(&fds[..fd_count]);
        return Err(HandoffError::TruncatedOrWrongFds);
    }

    buf.truncate(received as usize);

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    while buf.len() < MAX_PAYLOAD_BYTES {
        let mut extra = [0u8; 4096];
        let remaining = MAX_PAYLOAD_BYTES - buf.len();
        let space = extra.len().min(remaining);
        let mut more: isize;
        loop {
            more = unsafe { libc::recv(sock_fd, extra.as_mut_ptr().cast(), space, 0) };
            if more < 0 && last_errno() == libc::EINTR {
                continue;
            }
            break;
        }
        if more <= 0 {
            break;
        }
        buf.extend_from_slice(&extra[..more as usize]);
    }

    let payload = match decode_handoff_payload(&buf) {
        Ok(p) => p,
        Err(err) => {
            close_fds(&fds[..fd_count]);
            return Err(HandoffError::MalformedPayload(err.to_string()));
        }
    };

    if !has_no_interior_nul(&payload) {
        close_fds(&fds[..fd_count]);
        return Err(HandoffError::MalformedPayload(
            "Interior NUL byte in warm pool payload".to_owned(),
        ));
    }

    Ok(HandoffMessage {
        fds: [fds[0], fds[1], fds[2]],
        payload,
    })
}

fn update_java_stdio_fds(jni: JniEnv, broker_fd: RawFd) {
    let fd_cls = jni.find_class(c"java/io/FileDescriptor");
    if !fd_cls.is_null() {
        let fd_field = jni.get_field_id(fd_cls, c"descriptor", c"I");
        let out_field = jni.get_static_field_id(fd_cls, c"out", c"Ljava/io/FileDescriptor;");
        let err_field = jni.get_static_field_id(fd_cls, c"err", c"Ljava/io/FileDescriptor;");
        if !fd_field.is_null() && !out_field.is_null() && !err_field.is_null() {
            let out_obj = jni.get_static_object_field(fd_cls, out_field);
            if !out_obj.is_null() {
                let j_out_fd = jni.get_int_field(out_obj, fd_field);
                if j_out_fd > 2 && j_out_fd != broker_fd {
                    unsafe { libc::dup2(libc::STDOUT_FILENO, j_out_fd) };
                }
                jni.delete_local_ref(out_obj);
            }
            let err_obj = jni.get_static_object_field(fd_cls, err_field);
            if !err_obj.is_null() {
                let j_err_fd = jni.get_int_field(err_obj, fd_field);
                if j_err_fd > 2 && j_err_fd != broker_fd {
                    unsafe { libc::dup2(libc::STDERR_FILENO, j_err_fd) };
                }
                jni.delete_local_ref(err_obj);
            }
        }
        jni.delete_local_ref(fd_cls);
    }
    if jni.exception_check() {
        jni.exception_clear();
    }
}

fn apply_bionic_library_path(app_lib_dir: &CString) {
    unsafe {
        libc::setenv(c"BIONIC_LD_LIBRARY_PATH".as_ptr(), app_lib_dir.as_ptr(), 1);
    }

    type ParsePathFn = unsafe extern "C" fn(*const c_char, *const c_char);

    let mut sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"dl_parse_library_path".as_ptr()) };
    if sym.is_null() {
        for lib_name in [c"libdl_bio.so.0", c"libdl_bio.so"] {
            let handle =
                unsafe { libc::dlopen(lib_name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD) };
            if !handle.is_null() {
                sym = unsafe { libc::dlsym(handle, c"dl_parse_library_path".as_ptr()) };
                unsafe { libc::dlclose(handle) };
                if !sym.is_null() {
                    break;
                }
            }
        }
    }
    if !sym.is_null() {
        let parse_path: ParsePathFn = unsafe { std::mem::transmute(sym) };
        unsafe { parse_path(app_lib_dir.as_ptr(), c":".as_ptr()) };
    }
}

/// Pre-dlopens Wayland, EGL, Mesa, and SDL2 shared libraries in standby.
///
/// # Safety
/// Called via JNI following the `WarmPoolRunner.prewarmGraphicsNative` signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_WarmPoolRunner_prewarmGraphicsNative(
    _env: *mut JniEnvRaw,
    _cls: JClass,
) {
    #[cfg(not(target_os = "macos"))]
    {
        let video_driver = std::env::var_os("SHIRAZ_HOST_SDL_VIDEODRIVER")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("SDL_VIDEODRIVER"));
        if video_driver.as_deref() == Some(std::ffi::OsStr::new("dummy")) {
            return;
        }
        let software_gl =
            std::env::var_os("LIBGL_ALWAYS_SOFTWARE").as_deref() == Some(std::ffi::OsStr::new("1"));

        const PREWARM_LIBS: &[&std::ffi::CStr] = &[
            c"libwayland-client.so.0",
            c"libwayland-egl.so.1",
            c"libxkbcommon.so.0",
            c"libdrm.so.2",
            c"libgbm.so.1",
            c"libEGL.so.1",
            c"libGLESv2.so.2",
            c"libSDL2-2.0.so.0",
        ];
        for lib in PREWARM_LIBS {
            unsafe {
                let _ = libc::dlopen(lib.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            }
        }
        if !software_gl {
            for lib in [
                c"libEGL_mesa.so.0",
                c"/run/opengl-driver/lib/dri/libdril_dri.so",
            ] {
                unsafe {
                    let _ = libc::dlopen(lib.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                }
            }
        }
    }
}

/// Signals readiness (`"READY\n"`) to the daemon over `sock_fd`.
///
/// # Safety
/// Called via JNI following the `WarmPoolRunner.signalReadyNative` signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_WarmPoolRunner_signalReadyNative(
    _env: *mut JniEnvRaw,
    _cls: JClass,
    sock_fd: JInt,
) -> JBoolean {
    if signal_ready(sock_fd) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

/// Receives the handoff payload and descriptors, rebinds stdio/cwd/env, and returns launch args.
///
/// # Safety
/// Called via JNI with a valid `JNIEnv*` pointer following
/// `WarmPoolRunner.receiveAndPrepareNative`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_WarmPoolRunner_receiveAndPrepareNative(
    env: *mut JniEnvRaw,
    _cls: JClass,
    sock_fd: JInt,
) -> JObjectArray {
    let Some(jni) = (unsafe { JniEnv::from_raw(env) }) else {
        if sock_fd >= 0 {
            unsafe { libc::close(sock_fd) };
        }
        return ptr::null_mut();
    };

    let handoff = match recv_handoff(sock_fd) {
        Ok(msg) => msg,
        Err(HandoffError::Closed) => {
            if sock_fd >= 0 {
                unsafe { libc::close(sock_fd) };
            }
            return ptr::null_mut();
        }
        Err(HandoffError::RecvFailed(_)) => {
            if sock_fd >= 0 {
                unsafe { libc::close(sock_fd) };
            }
            jni.throw_io("WarmPool recvmsg failed");
            return ptr::null_mut();
        }
        Err(HandoffError::TruncatedOrWrongFds) => {
            if sock_fd >= 0 {
                unsafe { libc::close(sock_fd) };
            }
            jni.throw_io("WarmPool launch handoff truncated or missing descriptors");
            return ptr::null_mut();
        }
        Err(HandoffError::MalformedPayload(_)) => {
            if sock_fd >= 0 {
                unsafe { libc::close(sock_fd) };
            }
            jni.throw_io("WarmPool malformed launch payload");
            return ptr::null_mut();
        }
    };

    let [broker_fd, stdout_fd, stderr_fd] = handoff.fds;
    let payload = handoff.payload;

    if unsafe { libc::dup2(stdout_fd, libc::STDOUT_FILENO) } < 0
        || unsafe { libc::dup2(stderr_fd, libc::STDERR_FILENO) } < 0
    {
        close_fds(&handoff.fds);
        if sock_fd >= 0 {
            unsafe { libc::close(sock_fd) };
        }
        jni.throw_io("WarmPool dup2 stdio failed");
        return ptr::null_mut();
    }
    if stdout_fd > 2 && stdout_fd != broker_fd {
        unsafe { libc::close(stdout_fd) };
    }
    if stderr_fd > 2 && stderr_fd != broker_fd && stderr_fd != stdout_fd {
        unsafe { libc::close(stderr_fd) };
    }
    if sock_fd >= 0 && sock_fd != broker_fd && sock_fd > 2 {
        unsafe { libc::close(sock_fd) };
    }

    update_java_stdio_fds(jni, broker_fd);

    let flags = unsafe { libc::fcntl(broker_fd, libc::F_GETFD) };
    if flags >= 0 {
        unsafe { libc::fcntl(broker_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
    }

    if !payload.data_dir.is_empty() {
        let Ok(data_dir_c) = CString::new(payload.data_dir.as_str()) else {
            close_fds(&[broker_fd]);
            jni.throw_io("WarmPool malformed launch payload");
            return ptr::null_mut();
        };
        if unsafe { libc::chdir(data_dir_c.as_ptr()) } != 0 {
            close_fds(&[broker_fd]);
            jni.throw_io("WarmPool chdir dataDir failed");
            return ptr::null_mut();
        }
    }

    for (k, v) in &payload.env_pairs {
        if !k.is_empty()
            && let (Ok(kc), Ok(vc)) = (CString::new(k.as_str()), CString::new(v.as_str()))
        {
            unsafe { libc::setenv(kc.as_ptr(), vc.as_ptr(), 1) };
        }
    }
    if let Ok(broker_fd_c) = CString::new(broker_fd.to_string()) {
        unsafe { libc::setenv(c"SHIRAZ_BROKER_FD".as_ptr(), broker_fd_c.as_ptr(), 1) };
    }

    if !payload.app_lib_dir.is_empty()
        && let Ok(app_lib_dir_c) = CString::new(payload.app_lib_dir.as_str())
    {
        apply_bionic_library_path(&app_lib_dir_c);
    }

    let total_len = 3 + payload.prop_pairs.len() * 2 + payload.activity_args.len();
    let Ok(total_strings) = JSize::try_from(total_len) else {
        jni.throw_io("WarmPool launch argument array too large");
        return ptr::null_mut();
    };

    let string_class = jni.find_class(c"java/lang/String");
    if string_class.is_null() {
        return ptr::null_mut();
    }
    let result = jni.new_object_array(total_strings, string_class, ptr::null_mut());
    jni.delete_local_ref(string_class);
    if result.is_null() {
        return ptr::null_mut();
    }

    let mut idx: JSize = 0;
    let mut put_str = |s: &str| {
        if let Ok(cs) = CString::new(s) {
            let js = jni.new_string_utf(&cs);
            if !js.is_null() {
                jni.set_object_array_element(result, idx, js);
                idx += 1;
                jni.delete_local_ref(js);
            }
        }
    };

    put_str(&payload.cp_apk);
    put_str(&payload.app_lib_dir);
    put_str(&payload.prop_pairs.len().to_string());
    for (k, v) in &payload.prop_pairs {
        put_str(k);
        put_str(v);
    }
    for arg in &payload.activity_args {
        put_str(arg);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::process::Command;

    use jni_abi::JniNativeInterface;
    use shiraz_wire::warm_pool::encode_handoff_payload;

    fn seqpacket_pair() -> (RawFd, RawFd) {
        let mut fds = [-1 as RawFd; 2];
        let rc = unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                0,
                fds.as_mut_ptr(),
            )
        };
        assert_eq!(rc, 0, "socketpair failed: {}", last_errno());
        (fds[0], fds[1])
    }

    fn send_with_fds(sock: RawFd, payload: &[u8], fds: &[RawFd]) {
        let mut iov = libc::iovec {
            iov_base: payload.as_ptr().cast_mut().cast(),
            iov_len: payload.len(),
        };
        let cmsg_space = unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) } as usize;
        let cmsg_elems = cmsg_space.div_ceil(size_of::<libc::cmsghdr>());
        let mut cmsg_buf: Vec<libc::cmsghdr> = vec![unsafe { std::mem::zeroed() }; cmsg_elems];

        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        if !fds.is_empty() {
            msg.msg_control = cmsg_buf.as_mut_ptr().cast();
            msg.msg_controllen = cmsg_space as _;
            unsafe {
                let cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
                assert!(!cmsg.is_null());
                (*cmsg).cmsg_level = libc::SOL_SOCKET;
                (*cmsg).cmsg_type = libc::SCM_RIGHTS;
                (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as _;
                let data = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                for (i, &fd) in fds.iter().enumerate() {
                    ptr::write_unaligned(data.add(i), fd);
                }
            }
        }

        let sent = unsafe { libc::sendmsg(sock, &raw const msg, libc::MSG_NOSIGNAL) };
        assert_eq!(
            sent,
            payload.len() as isize,
            "sendmsg failed: {}",
            last_errno()
        );
    }

    fn sample_handoff() -> WarmPoolHandoff {
        WarmPoolHandoff {
            data_dir: "/tmp/app-data".to_owned(),
            app_lib_dir: "/tmp/app-lib".to_owned(),
            cp_apk: "/tmp/app.apk".to_owned(),
            env_pairs: vec![("FOO".to_owned(), "bar".to_owned())],
            prop_pairs: vec![("ro.test".to_owned(), "1".to_owned())],
            activity_args: vec!["--arg".to_owned(), "val".to_owned()],
        }
    }

    #[test]
    fn signal_ready_native_sends_ready_banner() {
        let (a, b) = seqpacket_pair();
        let ok = unsafe {
            Java_shiraz_runtime_WarmPoolRunner_signalReadyNative(
                ptr::null_mut(),
                ptr::null_mut(),
                a,
            )
        };
        assert_eq!(ok, JNI_TRUE);

        let mut buf = [0u8; 16];
        let n = unsafe { libc::recv(b, buf.as_mut_ptr().cast(), buf.len(), 0) };
        assert_eq!(n, READY_BANNER.len() as isize);
        assert_eq!(&buf[..n as usize], b"READY\n");

        close_fds(&[a, b]);
    }

    #[test]
    fn signal_ready_on_unix_stream_pair_and_closed_peer() {
        let (tx, rx) = UnixStream::pair().expect("unix stream pair");
        let ok = unsafe {
            Java_shiraz_runtime_WarmPoolRunner_signalReadyNative(
                ptr::null_mut(),
                ptr::null_mut(),
                tx.as_raw_fd(),
            )
        };
        assert_eq!(ok, JNI_TRUE);

        let mut buf = [0u8; 16];
        let n = unsafe { libc::recv(rx.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        assert_eq!(&buf[..n as usize], b"READY\n");

        drop(rx);
        let ok_closed = unsafe {
            Java_shiraz_runtime_WarmPoolRunner_signalReadyNative(
                ptr::null_mut(),
                ptr::null_mut(),
                tx.as_raw_fd(),
            )
        };
        assert_eq!(ok_closed, JNI_FALSE);
    }

    #[test]
    fn recv_handoff_succeeds_with_three_fds() {
        let (server, client) = seqpacket_pair();
        let (fd0, fd0_peer) = seqpacket_pair();
        let (fd1, fd1_peer) = seqpacket_pair();
        let (fd2, fd2_peer) = seqpacket_pair();

        let expected = sample_handoff();
        let bytes = encode_handoff_payload(&expected).expect("encode handoff");
        send_with_fds(server, &bytes, &[fd0, fd1, fd2]);
        close_fds(&[fd0, fd1, fd2]);

        let received = recv_handoff(client).expect("recv_handoff should succeed");
        assert_eq!(received.payload, expected);
        for fd in received.fds {
            assert!(fd >= 0);
        }

        // Verify received broker fd actually works with peer.
        assert!(signal_ready(received.fds[0]));
        let mut buf = [0u8; 16];
        let n = unsafe { libc::recv(fd0_peer, buf.as_mut_ptr().cast(), buf.len(), 0) };
        assert_eq!(&buf[..n as usize], b"READY\n");

        close_fds(&received.fds);
        close_fds(&[server, client, fd0_peer, fd1_peer, fd2_peer]);
    }

    #[test]
    fn recv_handoff_rejects_wrong_fd_count() {
        let (server, client) = seqpacket_pair();
        let (fd0, fd0_peer) = seqpacket_pair();
        let (fd1, fd1_peer) = seqpacket_pair();

        let bytes = encode_handoff_payload(&sample_handoff()).expect("encode");
        send_with_fds(server, &bytes, &[fd0, fd1]);
        close_fds(&[fd0, fd1]);

        assert_eq!(recv_handoff(client), Err(HandoffError::TruncatedOrWrongFds));
        close_fds(&[server, client, fd0_peer, fd1_peer]);
    }

    #[test]
    fn recv_handoff_rejects_malformed_and_truncated_payload() {
        let (server, client) = seqpacket_pair();
        let (fd0, fd0_peer) = seqpacket_pair();
        let (fd1, fd1_peer) = seqpacket_pair();
        let (fd2, fd2_peer) = seqpacket_pair();

        // Malformed payload (truncated length field).
        send_with_fds(server, &[0x00, 0x00, 0x01], &[fd0, fd1, fd2]);
        assert!(matches!(
            recv_handoff(client),
            Err(HandoffError::MalformedPayload(_))
        ));

        // Clean shutdown.
        close_fds(&[server]);
        assert_eq!(recv_handoff(client), Err(HandoffError::Closed));

        close_fds(&[client, fd0, fd1, fd2, fd0_peer, fd1_peer, fd2_peer]);
    }

    #[test]
    fn recv_handoff_rejects_interior_nul_payload() {
        let (server, client) = seqpacket_pair();
        let (fd0, fd0_peer) = seqpacket_pair();
        let (fd1, fd1_peer) = seqpacket_pair();
        let (fd2, fd2_peer) = seqpacket_pair();

        let mut bad = sample_handoff();
        bad.data_dir = "/tmp/bad\0dir".to_owned();
        let bytes = encode_handoff_payload(&bad).expect("encode");
        send_with_fds(server, &bytes, &[fd0, fd1, fd2]);

        assert!(matches!(
            recv_handoff(client),
            Err(HandoffError::MalformedPayload(_))
        ));

        close_fds(&[server, client, fd0, fd1, fd2, fd0_peer, fd1_peer, fd2_peer]);
    }

    #[test]
    fn jni_vtable_offsets_match_spec_and_header() {
        let ptr_sz = size_of::<*const ()>();
        let slots = [
            (
                "FindClass",
                offset_of!(JniNativeInterface, find_class) / ptr_sz,
                6usize,
            ),
            (
                "ThrowNew",
                offset_of!(JniNativeInterface, throw_new) / ptr_sz,
                14,
            ),
            (
                "ExceptionClear",
                offset_of!(JniNativeInterface, exception_clear) / ptr_sz,
                17,
            ),
            (
                "DeleteLocalRef",
                offset_of!(JniNativeInterface, delete_local_ref) / ptr_sz,
                23,
            ),
            (
                "GetFieldID",
                offset_of!(JniNativeInterface, get_field_id) / ptr_sz,
                94,
            ),
            (
                "GetIntField",
                offset_of!(JniNativeInterface, get_int_field) / ptr_sz,
                100,
            ),
            (
                "GetStaticFieldID",
                offset_of!(JniNativeInterface, get_static_field_id) / ptr_sz,
                144,
            ),
            (
                "GetStaticObjectField",
                offset_of!(JniNativeInterface, get_static_object_field) / ptr_sz,
                145,
            ),
            (
                "NewStringUTF",
                offset_of!(JniNativeInterface, new_string_utf) / ptr_sz,
                167,
            ),
            (
                "NewObjectArray",
                offset_of!(JniNativeInterface, new_object_array) / ptr_sz,
                172,
            ),
            (
                "SetObjectArrayElement",
                offset_of!(JniNativeInterface, set_object_array_element) / ptr_sz,
                174,
            ),
            (
                "ExceptionCheck",
                offset_of!(JniNativeInterface, exception_check) / ptr_sz,
                228,
            ),
        ];

        for (name, actual, expected) in slots {
            assert_eq!(actual, expected, "JNI slot mismatch for {name}");
        }

        // Cross-check against installed jni.h when cc and the OpenJDK header are present.
        let jni_include = "/usr/lib/jvm/java-21-openjdk/include";
        if std::path::Path::new(&format!("{jni_include}/jni.h")).exists() {
            let tmp = std::env::temp_dir().join(format!("shiraz_jni_check_{}", std::process::id()));
            let c_path = tmp.with_extension("c");
            let c_src = r#"
#include <stddef.h>
#include <stdio.h>
#include <jni.h>
#define P(f) printf("%s=%zu\n", #f, offsetof(struct JNINativeInterface_, f) / sizeof(void*))
int main(void) {
    P(FindClass);
    P(ThrowNew);
    P(ExceptionClear);
    P(DeleteLocalRef);
    P(GetFieldID);
    P(GetIntField);
    P(GetStaticFieldID);
    P(GetStaticObjectField);
    P(NewStringUTF);
    P(NewObjectArray);
    P(SetObjectArrayElement);
    P(ExceptionCheck);
    return 0;
}
"#;
            std::fs::write(&c_path, c_src).expect("write offset check C source");
            let compiled = Command::new("cc")
                .args(["-I", jni_include, "-I", &format!("{jni_include}/linux")])
                .arg(&c_path)
                .arg("-o")
                .arg(&tmp)
                .status();
            let _ = std::fs::remove_file(&c_path);
            if let Ok(status) = compiled
                && status.success()
            {
                let out = Command::new(&tmp)
                    .output()
                    .expect("run offset check binary");
                let _ = std::fs::remove_file(&tmp);
                assert!(out.status.success());
                let text = String::from_utf8(out.stdout).expect("utf8");
                for (name, actual, _) in slots {
                    let needle = format!("{name}={actual}");
                    assert!(
                        text.lines().any(|l| l == needle),
                        "expected `{needle}` in jni.h offsets:\n{text}"
                    );
                }
            }
        }
    }
}
