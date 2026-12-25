// SPDX-License-Identifier: GPL-3.0-only
//! Bionic's getnameinfo has different NI_* masks, EAI_* codes and length
//! arguments from glibc. sockaddr_in and sockaddr_in6 are Linux UAPI types.

use super::{Entry, Pointer, entry};
const BAD_FLAGS: i32 = 3;
const OVERFLOW: i32 = 14;

fn flags(bits: i32) -> Result<i32, i32> {
    if bits & !0x1f != 0 {
        return Err(BAD_FLAGS);
    }
    let mut flags = 0;
    for (guest, host) in [
        (1, libc::NI_NOFQDN),
        (2, libc::NI_NUMERICHOST),
        (4, libc::NI_NAMEREQD),
        (8, libc::NI_NUMERICSERV),
        (16, libc::NI_DGRAM),
    ] {
        if bits & guest != 0 {
            flags |= host;
        }
    }
    Ok(flags)
}

fn guest_error(status: i32) -> i32 {
    match status {
        0 => 0,
        libc::EAI_AGAIN => 2,
        libc::EAI_BADFLAGS => BAD_FLAGS,
        libc::EAI_FAMILY => 5,
        libc::EAI_MEMORY => 6,
        libc::EAI_NONAME => 8,
        libc::EAI_SERVICE => 9,
        libc::EAI_SOCKTYPE => 10,
        libc::EAI_SYSTEM => 11,
        libc::EAI_OVERFLOW => OVERFLOW,
        _ => 4, // EAI_FAIL
    }
}

unsafe fn lookup(args: [u64; 7]) -> Result<i32, i32> {
    let [addr, len, host, nhost, service, nservice, bits] = args;
    let flags = flags(bits as i32)?;
    // Android ARM64 exposes size_t here. Refuse truncation to socklen_t.
    let nhost = libc::socklen_t::try_from(nhost).map_err(|_| OVERFLOW)?;
    let nservice = libc::socklen_t::try_from(nservice).map_err(|_| OVERFLOW)?;
    if addr == 0 {
        return Ok(5);
    }
    // SAFETY: The translator passes the live, shared-address-space buffers of
    // the guest call. getnameinfo does not retain them or their lengths.
    let status = unsafe {
        libc::getnameinfo(
            addr as *const _,
            len as _,
            host as *mut _,
            nhost,
            service as *mut _,
            nservice,
            flags,
        )
    };
    Ok(guest_error(status))
}

unsafe extern "C" fn getnameinfo(_: Pointer, state: *mut u64) {
    // SAFETY: Called by Digitalis with live AArch64 argument registers.
    let status = unsafe { lookup(state.cast::<[u64; 7]>().read()) }.unwrap_or_else(|code| code);
    unsafe { state.write(status as u64) };
}
pub(super) fn register(entries: &mut Vec<Entry>) {
    entries.push(entry(c"getnameinfo", getnameinfo));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_host_and_service_use_bionic_flags() {
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as _,
            sin_port: 443u16.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_ne_bytes([192, 0, 2, 1]),
            },
            sin_zero: [0; 8],
        };
        let mut host = [0u8; 32];
        let mut service = [0u8; 16];
        let mut args = [
            std::ptr::addr_of!(addr) as u64,
            size_of_val(&addr) as u64,
            host.as_mut_ptr() as u64,
            host.len() as u64,
            service.as_mut_ptr() as u64,
            service.len() as u64,
            2 | 8,
        ];
        assert_eq!(unsafe { lookup(args) }, Ok(0));
        assert_eq!(&host[..10], b"192.0.2.1\0");
        assert_eq!(&service[..4], b"443\0");
        args[3] = 2;
        assert_eq!(unsafe { lookup(args) }, Ok(OVERFLOW));
        args[3] = 1 << 32;
        assert_eq!(unsafe { lookup(args) }, Err(OVERFLOW));
        args[6] = 0x20;
        assert_eq!(unsafe { lookup(args) }, Err(BAD_FLAGS));
    }
}
