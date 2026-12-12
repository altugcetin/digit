//! Barracuda X (2022) battery telemetry. The two USB bridges carry the same
//! PA commands with different framing. See docs/install.md for protocol notes.
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Bridge {
    Macronix,
    YsTech,
}

type Report = [u8; 64];

fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    crc
}

impl Bridge {
    fn request(self, seq: u8, family: u8, body: &[u8]) -> Report {
        let mut packet = [0; 64];
        let offset = match self {
            Self::Macronix => 3,
            Self::YsTech => 5,
        };
        packet[0] = if self == Self::Macronix { 1 } else { 2 };
        packet[1] = 0x80;
        packet[2] = 5 + body.len() as u8;
        packet[offset..offset + 5].copy_from_slice(&[b'P', b'A', family, seq, body.len() as u8]);
        packet[offset + 5..offset + 5 + body.len()].copy_from_slice(body);
        if self == Self::YsTech {
            let crc = crc16(&packet);
            packet[3..5].copy_from_slice(&crc.to_le_bytes());
        }
        packet
    }

    fn payload(self, bytes: &[u8]) -> Option<&[u8]> {
        match (self, bytes) {
            (Self::Macronix, [1, 0x80, n, data @ ..]) | (Self::YsTech, [2, n, data @ ..]) => data.get(..usize::from(*n)),
            _ => None,
        }
    }

    fn send(self, file: &mut File, request: &Report) -> Option<()> {
        for _ in 0..3 {
            if file.write(request).ok()? != request.len() { return None }
            if self == Self::Macronix { return Some(()) }
            let mut status = [0u8; 64];
            status[0] = 2;
            // SAFETY: HIDIOCGINPUT uses the exact length of this writable array on an open fd.
            let n = unsafe { libc::ioctl(file.as_raw_fd(), libc::_IOWR::<Report>(b'H' as u32, 0x0a), status.as_mut_ptr()) };
            if n < 2 || status[0] != 2 { return None }
            match status[1] {
                b'O' => return Some(()),
                b'F' => std::thread::sleep(Duration::from_millis(50)),
                _ => return None,
            }
        }
        None
    }
}

// Replies may be split between reports or share one report with a notification.
#[derive(Default)]
struct Replies(Vec<u8>);

impl Replies {
    fn next(&mut self) -> Option<(u8, Vec<u8>)> {
        loop {
            let start = self.0.windows(2).position(|w| w == b"PI").unwrap_or(self.0.len().saturating_sub(1));
            self.0.drain(..start);
            let header = self.0.get(..10)?;
            let size = usize::from(u16::from_le_bytes([header[8], header[9]]));
            if size > 240 {
                self.0.clear();
                return None;
            }
            let family = header[2];
            let data = self.0.get(10..10 + size)?.to_vec();
            self.0.drain(..10 + size);
            if !data.is_empty() { return Some((family, data)) }
        }
    }
}

fn receive(file: &mut File, until: Instant) -> Option<Vec<u8>> {
    let mut buf = [0; 64];
    while Instant::now() < until {
        match file.read(&mut buf) {
            Ok(0) => return None,
            Ok(n) => return Some(buf[..n].to_vec()),
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    None
}

struct Link<'a> {
    file: &'a mut File,
    bridge: Bridge,
    seq: u8,
    replies: Replies,
}

impl Link<'_> {
    fn command(&mut self, family: u8, body: &[u8]) -> Option<u8> {
        self.seq += 1;
        let seq = self.seq;
        self.bridge.send(self.file, &self.bridge.request(seq, family, body))?;
        let until = Instant::now() + Duration::from_millis(800);
        let mut acknowledged = false;
        while Instant::now() < until {
            while let Some((kind, data)) = self.replies.next() {
                match (kind, data.as_slice()) {
                    (1, [0x0e, number, status, ..]) if family == 0x0e && *number == seq | 0x80 => {
                        if *status != 0 { return None }
                        if body[0] == 0xe1 { return Some(0) }
                        acknowledged = true;
                    }
                    (0x0e, [cmd, value]) if acknowledged && *cmd == body[0] => return Some(*value),
                    (8, [cmd, 1, 1, value]) if family == 8 && *cmd == body[0] => return Some(*value),
                    _ => {}
                }
            }
            let report = receive(self.file, until)?;
            if let Some(data) = self.bridge.payload(&report) {
                self.replies.0.extend_from_slice(data);
            }
        }
        None
    }
}

fn telemetry(bridge: Bridge, mut command: impl FnMut(u8, &[u8]) -> Option<u8>) -> Option<(u8, bool)> {
    let verify = bridge == Bridge::Macronix;
    if verify && (command(0x0e, &[0xe3])? != 1 || command(0x0e, &[0xe6])? & 8 == 0 || command(0x0e, &[0xe0])? != 0) {
        return None;
    }
    // Even a lost acknowledgement can mean the route changed. Keep all early
    // returns inside this transaction so cleanup also runs on failed reads.
    let result = (|| {
        command(0x0e, &[0xe1, 1])?;
        if verify && command(0x0e, &[0xe0])? != 1 { return None }
        let level = command(8, &[0x21, 0, 0]).filter(|v| *v <= 100)?;
        let cable = command(8, &[0x2a, 0, 0]).filter(|v| *v <= 1)?;
        Some((level, cable == 1))
    })();
    for _ in 0..2 {
        let restored = command(0x0e, &[0xe1, 0]).is_some();
        let local = if verify { command(0x0e, &[0xe0]) == Some(0) } else { restored };
        if local {
            return result;
        }
    }
    None
}

pub(super) fn read(file: &mut File, bridge: Bridge) -> Option<(u8, bool)> {
    if bridge == Bridge::Macronix {
        let mut hello = [0; 64];
        hello[..2].copy_from_slice(&[1, 0x40]);
        bridge.send(file, &hello)?;
        let until = Instant::now() + Duration::from_millis(500);
        // Some Linux receivers already accept E3 directly and do not echo the handshake.
        while let Some(reply) = receive(file, until) {
            if reply.starts_with(&[1, 0x40]) {
                if !reply.starts_with(&[1, 0x40, 1, 1]) { return None }
                break;
            }
        }
    }
    let mut link = Link { file, bridge, seq: 0, replies: Replies::default() };
    telemetry(bridge, |family, body| link.command(family, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridges_use_distinct_headers_and_checksum() {
        let get = [0x21, 0, 0];
        let mac = Bridge::Macronix.request(1, 8, &get);
        assert_eq!(&mac[..11], &[1, 0x80, 8, 80, 65, 8, 1, 3, 0x21, 0, 0]);
        let ys = Bridge::YsTech.request(1, 8, &get);
        assert_eq!(&ys[..13], &[2, 0x80, 8, 0xbe, 0xae, 80, 65, 8, 1, 3, 0x21, 0, 0]);
        assert_eq!(Bridge::YsTech.payload(&[2, 2, 80, 73]), Some(&[80, 73][..]));
        assert!(Bridge::Macronix.payload(&[1, 0x80, 12, 1]).is_none());
        assert!(Bridge::YsTech.payload(&[2, 64, 1]).is_none());
    }

    #[test]
    fn failed_selection_or_invalid_battery_still_restores_route() {
        for failure in [0xe1, 0x21, 0x2a] {
            let mut commands = Vec::new();
            let result = telemetry(Bridge::YsTech, |_, body| {
                commands.push(body.to_vec());
                if body == [0xe1, 0] { return Some(0) }
                match body[0] {
                    cmd if cmd == failure && cmd == 0xe1 => None,
                    cmd if cmd == failure => Some(255),
                    _ => Some(1),
                }
            });
            assert!(result.is_none());
            assert_eq!(commands.last().unwrap(), &[0xe1, 0]);
        }
    }

    #[test]
    fn busy_or_disconnected_receiver_is_left_alone() {
        for (link, transport, route) in [(0, 8, 0), (1, 0, 0), (1, 8, 1)] {
            assert_eq!(telemetry(Bridge::Macronix, |_, body| match body {
                [0xe3] => Some(link),
                [0xe6] => Some(transport),
                [0xe0] => Some(route),
                _ => panic!("unexpected command"),
            }), None);
        }
    }

    #[test]
    fn macronix_reads_fragmented_replies_and_checks_route_afterwards() {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixDatagram;
        let (host, device) = UnixDatagram::pair().unwrap();
        host.set_nonblocking(true).unwrap();
        device.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let task = std::thread::spawn(move || {
            let mut packet = [0; 64];
            let receive = |buf: &mut Report| assert_eq!(device.recv(buf).unwrap(), 64);
            let reply = |family: u8, payload: &[u8]| {
                let mut msg = vec![80, 73, family, 0xa4, 0, 0, 0, 0, payload.len() as u8, 0];
                msg.extend_from_slice(payload);
                for part in msg.chunks(7) {
                    let mut report = vec![1, 0x80, part.len() as u8];
                    report.extend_from_slice(part);
                    device.send(&report).unwrap();
                }
            };
            receive(&mut packet);
            assert_eq!(&packet[..2], &[1, 0x40]);
            device.send(&[1, 0x40, 1, 1]).unwrap();
            for (cmd, value) in [(0xe3, 1), (0xe6, 0x1b), (0xe0, 0), (0xe1, 1), (0xe0, 1),
                (0x21, 68), (0x2a, 1), (0xe1, 0), (0xe0, 0)]
            {
                receive(&mut packet);
                assert_eq!(packet[8], cmd);
                if cmd == 0xe1 { assert_eq!(packet[9], value) }
                if packet[5] == 8 {
                    reply(8, &[cmd, 2, 1, 99]);
                    reply(8, &[cmd, 1, 1, value]);
                } else {
                    reply(1, &[0x0e, packet[6] | 0x80, 0]);
                    reply(0x0e, &[cmd, value]);
                }
            }
        });
        let result = read(&mut File::from(OwnedFd::from(host)), Bridge::Macronix);
        task.join().unwrap();
        assert_eq!(result, Some((68, true)));
    }
}
