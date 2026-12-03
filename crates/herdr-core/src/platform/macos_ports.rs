//! TCP sockets a process listens on, from libproc: its descriptors, then each
//! socket's info. libc has the descriptor list but not `socket_fdinfo`, so
//! the part of it we read is laid out here, checked against the SDK's offsets.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
const SOCKINFO_TCP: i32 = 2;
const TSI_S_LISTEN: i32 = 1;
const INI_IPV6: u8 = 2;

/// `struct socket_fdinfo` (`sys/proc_info.h`, 792 bytes) up to the TCP state,
/// with what we do not read kept as padding.
#[repr(C)]
struct SocketFdInfo {
    _file_and_socket: [u8; 256],
    kind: i32,
    _rfu: u32,
    _fport: i32,
    lport: i32,
    _gencnt_flags_flow: [u8; 16],
    vflag: u8,
    _ttl_rfu: [u8; 7],
    _faddr: [u8; 16],
    laddr: [u8; 16],
    _v4_v6: [u8; 16],
    state: i32,
    _rest: [u8; 444],
}

const _: () = {
    assert!(std::mem::size_of::<SocketFdInfo>() == 792);
    assert!(std::mem::offset_of!(SocketFdInfo, kind) == 256);
    assert!(std::mem::offset_of!(SocketFdInfo, lport) == 268);
    assert!(std::mem::offset_of!(SocketFdInfo, vflag) == 288);
    assert!(std::mem::offset_of!(SocketFdInfo, laddr) == 312);
    assert!(std::mem::offset_of!(SocketFdInfo, state) == 344);
};

/// Listening TCP sockets of `pid` as (port, bound address); none when it
/// cannot be read (gone, another user's).
pub(super) fn listening(pid: i32) -> Vec<(u16, IpAddr)> {
    let fd_size = std::mem::size_of::<libc::proc_fdinfo>();
    let need = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return Vec::new();
    }
    let mut fds = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; need as usize / fd_size + 16];
    let size = (fds.len() * fd_size) as libc::c_int;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), size) };
    fds.truncate(got.max(0) as usize / fd_size);
    fds.iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
        .filter_map(|fd| {
            let mut info: SocketFdInfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<SocketFdInfo>() as libc::c_int;
            let got =
                unsafe { libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDSOCKETINFO, (&raw mut info).cast(), size) };
            (got == size && info.kind == SOCKINFO_TCP && info.state == TSI_S_LISTEN).then(|| {
                let address = if info.vflag & INI_IPV6 != 0 {
                    IpAddr::V6(Ipv6Addr::from(info.laddr))
                } else {
                    let [.., a, b, c, d] = info.laddr;
                    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
                };
                (u16::from_be(info.lport as u16), address)
            })
        })
        .collect()
}
