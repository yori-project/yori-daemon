//! What the hearing makes of the routing socket's messages, written byte
//! for byte as macOS lays them out (`<net/route.h>`, little-endian: each
//! header's first 24 bytes as written here, the rest of the message,
//! metrics and socket addresses, zero), so it runs on every system.

use super::wakes;

/// This process, as the tests have it.
const OWN: i32 = 4242;

/// A message `len` bytes long that starts with `head`.
fn message(head: &[u8], len: usize) -> Vec<u8> {
    let mut message = head.to_vec();
    message.resize(len, 0);
    message
}

/// `route -n get 1.1.1.1`'s answer (`RTM_GET`, 108 bytes: the header and
/// one `sockaddr_in`), on en0 (index 6), up with a gateway, made for the
/// process `pid`, sequence 1.
fn lookup_answer(pid: i32) -> Vec<u8> {
    let mut head = vec![108, 0, 5, 0x04, 6, 0, 0, 0, 0x43, 0x08, 0x00, 0x00, 0x37, 0x00, 0x00, 0x00];
    head.extend(pid.to_le_bytes());
    head.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    message(&head, 108)
}

/// A default route added (`RTM_ADD`, 140 bytes) on utun4 (index 19) by
/// the process `pid`: 0 when the kernel made it.
fn route_added(pid: i32) -> Vec<u8> {
    let mut head = vec![140, 0, 5, 0x01, 19, 0, 0, 0, 0x03, 0x08, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00];
    head.extend(pid.to_le_bytes());
    head.extend([9, 0, 0, 0, 0, 0, 0, 0]);
    message(&head, 140)
}

/// An address added to en0 (`RTM_NEWADDR`, an `ifa_msghdr` of 20 bytes and
/// three socket addresses), its metric field at the place a route's
/// message has its process.
fn address_added(metric: i32) -> Vec<u8> {
    let mut head = vec![68, 0, 5, 0x0c, 0x34, 0, 0, 0, 0x01, 0x00, 0x00, 0x00, 6, 0, 0, 0];
    head.extend(metric.to_le_bytes());
    message(&head, 68)
}

/// en0's carrier changing (`RTM_IFINFO`, an `if_msghdr` of 112 bytes).
fn interface_changed() -> Vec<u8> {
    message(&[112, 0, 5, 0x0e, 0x10, 0, 0, 0, 0x63, 0x88, 0x00, 0x00, 6, 0, 0, 0], 112)
}

#[test]
fn a_lookup_s_answer_wakes_no_look_whoever_asked() {
    assert!(!wakes(&lookup_answer(OWN), OWN), "this process's own lookup, copied to its hearing");
    assert!(!wakes(&lookup_answer(812), OWN), "another process's `route get`");
    let mut get2 = lookup_answer(0);
    get2[3] = 0x14;
    assert!(!wakes(&get2, OWN), "RTM_GET2");
    let mut silent = lookup_answer(0);
    silent[3] = 0x11;
    assert!(!wakes(&silent, OWN), "RTM_GET_SILENT");
}

#[test]
fn a_route_message_this_process_caused_wakes_no_look_and_another_s_or_the_kernel_s_does() {
    assert!(!wakes(&route_added(OWN), OWN));
    assert!(wakes(&route_added(377), OWN), "a VPN client's");
    assert!(wakes(&route_added(0), OWN), "the kernel's");
}

#[test]
fn an_address_s_or_an_interface_s_message_wakes_a_look_whatever_its_bytes_where_a_route_s_pid_is() {
    assert!(wakes(&address_added(OWN), OWN));
    assert!(wakes(&interface_changed(), OWN));
}

#[test]
fn a_message_too_short_to_read_wakes_a_look() {
    assert!(wakes(&[4, 0], OWN));
    assert!(wakes(&route_added(OWN)[..12], OWN), "a route's message cut before its process");
}
