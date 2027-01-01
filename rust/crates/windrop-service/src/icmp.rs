// SPDX-License-Identifier: GPL-2.0-only
use std::net::Ipv4Addr;
#[link(name = "iphlpapi")]
extern "system" {
    fn IcmpCreateFile() -> isize;
    fn IcmpCloseHandle(h: isize) -> i32;
    fn IcmpSendEcho2Ex(
        h: isize,
        event: usize,
        apc: usize,
        ctx: usize,
        src: u32,
        dst: u32,
        data: *const u8,
        size: u16,
        opts: usize,
        reply: *mut u8,
        len: u32,
        timeout: u32,
    ) -> u32;
}
pub fn parse_icmp_reply(b: &[u8], dst: Ipv4Addr) -> bool {
    b.len() >= 8 && b[..4] == dst.octets() && b[4..8] == [0; 4]
}
pub fn ping(src: Ipv4Addr, dst: Ipv4Addr, ms: u32) -> bool {
    unsafe {
        let h = IcmpCreateFile();
        if matches!(h, 0 | -1) {
            return false;
        }
        let mut buf = [0u64; 32];
        let n = IcmpSendEcho2Ex(
            h,
            0,
            0,
            0,
            u32::from_ne_bytes(src.octets()),
            u32::from_ne_bytes(dst.octets()),
            [0u8; 32].as_ptr(),
            32,
            0,
            buf.as_mut_ptr().cast(),
            256,
            ms,
        );
        IcmpCloseHandle(h);
        n > 0 && parse_icmp_reply(&buf[0].to_ne_bytes(), dst)
    }
}
#[cfg_attr(test, test)]
pub fn selftest() {
    let a = Ipv4Addr::LOCALHOST;
    let mut b = [127, 0, 0, 1, 0, 0, 0, 0];
    assert!(parse_icmp_reply(&b, a));
    assert!(!parse_icmp_reply(&b, Ipv4Addr::UNSPECIFIED));
    b[4] = 1;
    assert!(!parse_icmp_reply(&b, a));
    assert!(!parse_icmp_reply(&[], a));
}
#[test]
fn loopback() {
    if !ping(Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST, 500) {
        eprintln!("ICMP loopback unavailable")
    }
}
