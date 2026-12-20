//! TCP sockets a process listens on: its descriptors' socket inodes, matched
//! against the LISTEN rows of `/proc/net/tcp` and `tcp6` (this core's network
//! namespace).

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Listening TCP sockets of any of `pids` as (port, bound address); none
/// for what cannot be read (gone, another user's).
pub(super) fn listening(pids: &[i32]) -> Vec<(u16, IpAddr)> {
    let inodes: HashSet<u64> = pids
        .iter()
        .flat_map(|pid| std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten())
        .filter_map(|fd| {
            let link = std::fs::read_link(fd.path()).ok()?;
            link.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
        })
        .collect();
    if inodes.is_empty() {
        return Vec::new();
    }
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|table| std::fs::read_to_string(table).ok())
        .flat_map(|text| listen_rows(&text, &inodes))
        .collect()
}

/// The LISTEN (`0A`) rows of a `/proc/net/tcp*` table whose inode is one of
/// `inodes`. Addresses are hex words in host byte order.
fn listen_rows(text: &str, inodes: &HashSet<u64>) -> Vec<(u16, IpAddr)> {
    let row = |line: &str| -> Option<(u16, IpAddr)> {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (local, state, inode) = (fields.get(1)?, fields.get(3)?, fields.get(9)?.parse::<u64>().ok()?);
        if *state != "0A" || !inodes.contains(&inode) {
            return None;
        }
        let (address, port) = local.split_once(':')?;
        let words: Vec<[u8; 4]> = (0..address.len() / 8)
            .map(|i| u32::from_str_radix(address.get(i * 8..i * 8 + 8)?, 16).ok().map(u32::to_ne_bytes))
            .collect::<Option<_>>()?;
        let address = match words.as_slice() {
            [w] => IpAddr::V4(Ipv4Addr::from(*w)),
            [a, b, c, d] => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from([*a, *b, *c, *d].concat()).ok()?)),
            _ => return None,
        };
        Some((u16::from_str_radix(port, 16).ok()?, address))
    };
    text.lines().skip(1).filter_map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_listening_rows_of_the_given_sockets() {
        let ours = HashSet::from([111, 222]);
        let v4 = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1
   1: 0100007F:0BB9 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 111 1
   2: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 999 1";
        let v6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 222 1";
        let (localhost, localhost6): (IpAddr, IpAddr) = (Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into());
        assert_eq!(listen_rows(v4, &ours), [(3000, localhost)], "listening, ours");
        assert_eq!(listen_rows(v6, &ours), [(8080, localhost6)]);
    }
}
