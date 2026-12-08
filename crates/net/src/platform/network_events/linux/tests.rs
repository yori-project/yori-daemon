use super::*;

#[test]
fn a_socket_in_the_groups_opens_without_privileges_its_buffer_enlarged() {
    let socket = socket().expect("no routing netlink socket");
    let mut size: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `size` is a `c_int` of `len` bytes, alive for the call.
    let got = unsafe {
        libc::getsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, (&raw mut size).cast(), &mut len)
    };
    assert_eq!(got, 0);
    // Without privileges, the system's most (`rmem_max`), doubled as it
    // counts its own bookkeeping: more than its default, which is
    // `rmem_default`, doubled.
    let default: libc::c_int =
        std::fs::read_to_string("/proc/sys/net/core/rmem_default").unwrap().trim().parse().unwrap();
    let most: libc::c_int = std::fs::read_to_string("/proc/sys/net/core/rmem_max").unwrap().trim().parse().unwrap();
    assert!(size >= 2 * default.max(most.min(BUFFER)), "{size} bytes");
}

#[test]
fn a_message_another_process_sends_is_refused_by_the_kernel_or_passed_over() {
    let hearing = socket().unwrap();
    let mut address = netlink::kernel();
    let mut size = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: `address` is a `sockaddr_nl` of `size` bytes, alive for the call.
    assert_eq!(unsafe { libc::getsockname(hearing.as_raw_fd(), (&raw mut address).cast(), &mut size) }, 0);
    // Another socket, as another process's would be, says a link is up.
    let other = netlink::bound(0, 0).unwrap();
    let bytes = netlink::message(libc::RTM_NEWLINK, &[0; 16], &[]);
    // SAFETY: `bytes` is valid for its length and `address` for `size`.
    let sent = unsafe {
        libc::sendto(other.as_raw_fd(), bytes.as_ptr().cast(), bytes.len(), 0, (&raw const address).cast(), size)
    };
    if sent < 0 {
        // Unprivileged, the kernel never lets it through: only a process
        // with the network's privileges could send it, and that is what
        // `receive` passes over.
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM));
        return;
    }
    let mut buf = vec![0u8; super::super::READ];
    let heard = loop {
        match receive(&hearing, &mut buf) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::yield_now(),
            heard => break heard.unwrap(),
        }
    };
    assert_eq!(heard, None, "taken as the kernel's");
}

#[test]
fn a_router_advertisement_s_pref64_is_taken_from_the_kernel_s_message_and_nothing_else_is() {
    let mut options = vec![38, 2];
    options.extend((225u16 << 3).to_be_bytes());
    options.extend(&"2001:db8:64::".parse::<std::net::Ipv6Addr>().unwrap().octets()[..12]);
    let message = |icmp_type: u8| {
        let mut fixed = vec![libc::AF_INET6 as u8, 0];
        fixed.extend((options.len() as u16).to_ne_bytes());
        fixed.extend(3i32.to_ne_bytes());
        fixed.extend([icmp_type, 0, 0, 0, 0, 0, 0, 0]);
        fixed.extend(&options);
        netlink::message(libc::RTM_NEWNDUSEROPT, &fixed, &[])
    };
    let heard = advertised(&message(ROUTER_ADVERTISEMENT));
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].index, 3);
    assert_eq!(heard[0].pref64.lifetime, std::time::Duration::from_secs(1800));
    assert!(advertised(&message(135)).is_empty(), "not a router advertisement");
    assert!(advertised(&netlink::message(libc::RTM_NEWLINK, &[0; 16], &[])).is_empty());
}
