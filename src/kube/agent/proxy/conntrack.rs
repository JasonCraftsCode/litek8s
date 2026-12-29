//! A UDP client that keeps its source port can refresh an obsolete NAT
//! mapping indefinitely. After installing the new Service rules, retire
//! only flows to known ClusterIPs that no longer reach a serving endpoint.

use super::{BTreeMap, BTreeSet, Ipv4Addr, Services, SocketAddrV4, matching_backends, port_number, s};
use anyhow::{Context, Result, ensure};

type Targets = BTreeMap<SocketAddrV4, BTreeSet<SocketAddrV4>>;

pub(super) fn targets(services: &Services) -> Option<Targets> {
    if !services.ready() || !services.authoritative {
        return None;
    }
    let mut targets = Targets::new();
    for (svc, eps) in services.entries.values() {
        let Ok(ip) = s(svc, "/spec/clusterIP").parse::<Ipv4Addr>() else {
            continue;
        };
        for port in svc.pointer("/spec/ports").and_then(|v| v.as_array()).into_iter().flatten() {
            if s(port, "/protocol") != "UDP" {
                continue;
            }
            let Some(number) = port_number(port, "/port") else { continue };
            let serving = targets.entry(SocketAddrV4::new(ip, number)).or_default();
            let Some(eps) = eps else { continue };
            // Local policy and ready-first selection govern new flows only.
            for key in ["subsets", "servingTerminatingSubsets"] {
                for backend in matching_backends(port, &eps[key], None) {
                    if let Ok(addr) = backend.ip.parse() {
                        serving.insert(SocketAddrV4::new(addr, backend.port));
                    }
                }
            }
        }
    }
    Some(targets)
}

// Linux UAPI linux/netfilter/nfnetlink_conntrack.h. Netlink headers
// are native-endian. IP addresses and ports are in network order.
const CT_NEW: u16 = 0x100;
const CT_GET: u16 = 0x101;
const CT_DELETE: u16 = 0x102;
const CTA_TUPLE_ORIG: usize = 1;
const CTA_TUPLE_REPLY: usize = 2;
const CTA_ID: usize = 12;
const CTA_ZONE: usize = 18;

fn attrs<const N: usize>(mut data: &[u8]) -> Option<[Option<&[u8]>; N]> {
    let mut out = [None; N];
    while !data.is_empty() {
        let header = data.get(..4)?;
        let len = u16::from_ne_bytes([header[0], header[1]]) as usize;
        let kind = (u16::from_ne_bytes([header[2], header[3]]) & 0x3fff) as usize;
        let payload = data.get(4..len)?;
        if kind < N && out[kind].replace(payload).is_some() {
            return None;
        }
        data = data.get(len.next_multiple_of(4)..)?;
    }
    Some(out)
}

fn udp_tuple(data: &[u8]) -> Option<(SocketAddrV4, SocketAddrV4)> {
    let [_, ip, proto, zone] = attrs(data)?;
    let [_, src, dst] = attrs(ip?)?;
    let [_, number, sport, dport] = attrs(proto?)?;
    if zone.is_some() || number? != [17] {
        return None;
    }
    let addr = |ip: &[u8], port: &[u8]| {
        let octets: [u8; 4] = ip.try_into().ok()?;
        Some(SocketAddrV4::new(octets.into(), u16::from_be_bytes(port.try_into().ok()?)))
    };
    Some((addr(src?, sport?)?, addr(dst?, dport?)?))
}

fn request(kind: u16, flags: u16, seq: u32) -> Vec<u8> {
    let mut msg = vec![0; 20]; // nlmsghdr + nfgenmsg
    msg[..4].copy_from_slice(&20u32.to_ne_bytes());
    msg[4..6].copy_from_slice(&kind.to_ne_bytes());
    msg[6..8].copy_from_slice(&flags.to_ne_bytes());
    msg[8..12].copy_from_slice(&seq.to_ne_bytes());
    msg[16] = 2; // AF_INET
    msg
}

fn attr(msg: &mut Vec<u8>, kind: u16, payload: &[u8]) {
    msg.extend_from_slice(&((4 + payload.len()) as u16).to_ne_bytes());
    msg.extend_from_slice(&kind.to_ne_bytes());
    msg.extend_from_slice(payload);
    msg.resize(msg.len().next_multiple_of(4), 0);
}

fn stale_delete(body: &[u8], targets: &Targets, seq: u32) -> Option<Vec<u8>> {
    if body.get(..2)? != [2, 0] {
        return None;
    }
    let fields = attrs::<19>(body.get(4..)?)?;
    let orig = fields[CTA_TUPLE_ORIG]?;
    let (_, service) = udp_tuple(orig)?;
    let serving = targets.get(&service)?;
    let (backend, _) = udp_tuple(fields[CTA_TUPLE_REPLY]?)?;
    let id = fields[CTA_ID]?;
    if serving.contains(&backend) || fields[CTA_ZONE].is_some() || id.len() != 4 {
        return None;
    }
    // A tuple-less DELETE is a table flush. Always include the validated
    // original tuple and the opaque kernel ID so a replacement survives.
    let mut msg = request(CT_DELETE, 1 | 4, seq); // REQUEST | ACK
    attr(&mut msg, 0x8000 | CTA_TUPLE_ORIG as u16, orig);
    attr(&mut msg, CTA_ID as u16, id);
    let len = msg.len() as u32;
    msg[..4].copy_from_slice(&len.to_ne_bytes());
    Some(msg)
}

/// Consume one kernel datagram. A partial or interrupted dump must never
/// get as far as issuing deletes.
fn replies(mut data: &[u8], seq: u32, mut entry: impl FnMut(&[u8])) -> Result<bool> {
    let dump = seq == 1;
    while !data.is_empty() {
        ensure!(data.len() >= 16, "short netlink header");
        let len = u32::from_ne_bytes(data[..4].try_into()?) as usize;
        let kind = u16::from_ne_bytes(data[4..6].try_into()?);
        let flags = u16::from_ne_bytes(data[6..8].try_into()?);
        ensure!(
            data[8..12] == seq.to_ne_bytes() && flags & 0x10 == 0,
            "unexpected or interrupted netlink reply"
        );
        let body = data.get(16..len).context("invalid netlink message length")?;
        data = data.get(len.next_multiple_of(4)..).context("missing netlink padding")?;
        match kind {
            CT_NEW if dump => entry(body),
            2 | 3 => {
                // NLMSG_ERROR (including ACK) or NLMSG_DONE
                let code = i32::from_ne_bytes(body.get(..4).context("short netlink status")?.try_into()?);
                if code < 0 && !(kind == 2 && !dump && code == -libc::ENOENT) {
                    return Err(std::io::Error::from_raw_os_error(code.saturating_neg()).into());
                }
                ensure!(code <= 0 && (kind == 3) == dump && data.is_empty(), "unexpected netlink status");
                return Ok(true);
            }
            _ => anyhow::bail!("unexpected netlink message {kind}"),
        }
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use socket2::{Domain, Protocol, Socket, Type};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    fn receive(socket: &Socket, buf: &mut [u8]) -> Result<usize> {
        // SAFETY: recvfrom writes to the provided buffer and sockaddr_nl.
        // MSG_TRUNC reports the full size, checked before slicing the buffer.
        unsafe {
            let mut addr: libc::sockaddr_nl = std::mem::zeroed();
            let mut len = size_of_val(&addr) as libc::socklen_t;
            let n = libc::recvfrom(
                socket.as_raw_fd(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                libc::MSG_TRUNC,
                (&raw mut addr).cast(),
                &mut len,
            );
            if n < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            ensure!(
                len as usize == size_of_val(&addr) && addr.nl_family as i32 == libc::AF_NETLINK && addr.nl_pid == 0,
                "expected kernel netlink sender"
            );
            ensure!(n > 0 && n as usize <= buf.len(), "truncated netlink datagram");
            Ok(n as usize)
        }
    }

    pub(super) fn clean(proxy: &super::super::Proxy, desired: &Targets) -> Result<()> {
        let socket = Socket::new(
            Domain::from(libc::AF_NETLINK),
            Type::from(libc::SOCK_RAW),
            Some(Protocol::from(libc::NETLINK_NETFILTER)),
        )?;
        socket.set_read_timeout(Some(Duration::from_millis(250)))?;
        socket.set_write_timeout(Some(Duration::from_millis(250)))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut buf = vec![0; 65536];
        let mut deletes = Vec::new();
        // A fresh netlink socket sends to the kernel (port ID 0).
        let dump = request(CT_GET, 1 | 0x300, 1); // REQUEST | DUMP
        ensure!(socket.send(&dump)? == dump.len(), "short conntrack dump request");
        loop {
            ensure!(Instant::now() < deadline, "conntrack dump timed out");
            let len = receive(&socket, &mut buf)?;
            if replies(&buf[..len], 1, |body| {
                if deletes.len() <= 512
                    && let Some(msg) = stale_delete(body, desired, deletes.len() as u32 + 2)
                {
                    deletes.push(msg);
                }
            })? {
                break;
            }
        }
        if !deletes.is_empty() {
            ensure!(
                targets(&proxy.services.lock().unwrap()).as_ref() == Some(desired),
                "UDP services changed during conntrack dump"
            );
        }
        for (i, msg) in deletes.iter().enumerate() {
            ensure!(i < 512 && Instant::now() < deadline, "more stale UDP flows to reconcile");
            ensure!(socket.send(msg)? == msg.len(), "short conntrack delete request");
            let len = receive(&socket, &mut buf)?;
            ensure!(replies(&buf[..len], i as u32 + 2, |_| {})?, "missing conntrack ACK");
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(super) struct Cleanup {
    applied: Option<Targets>,
    retry: bool,
}

#[cfg(target_os = "linux")]
impl Cleanup {
    pub(super) async fn reconcile(&mut self, proxy: &std::sync::Arc<super::Proxy>, desired: Option<Targets>) -> bool {
        let Some(desired) = desired else {
            *self = Self::default();
            return false;
        };
        if self.applied.as_ref() == Some(&desired) {
            return false;
        }
        if !desired.is_empty() {
            let proxy = proxy.clone();
            let result = tokio::task::spawn_blocking(move || {
                linux::clean(&proxy, &desired)?;
                Ok::<_, anyhow::Error>(desired)
            })
            .await
            .context("UDP cleanup worker")
            .and_then(|r| r);
            match result {
                Ok(done) => self.applied = Some(done),
                Err(e) => {
                    if !self.retry {
                        eprintln!("node-agent: cannot reconcile UDP conntrack: {e:#}");
                    }
                    self.applied = None;
                    self.retry = true;
                    return true;
                }
            }
        } else {
            self.applied = Some(desired);
        }
        self.retry = false;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn service() -> Services {
        let mut services = Services {
            ready: true,
            authoritative: true,
            ..Services::default()
        };
        let svc = json!({"spec":{"clusterIP":"10.43.0.1","internalTrafficPolicy":"Local","ports":[
            {"port":80,"protocol":"UDP","name":"echo","nodePort":30080},
            {"port":81,"protocol":"TCP","name":"http"}
        ]}});
        let eps = json!({
            "subsets":[{"addresses":[{"ip":"10.42.0.5","nodeName":"remote"}],
                "ports":[{"name":"echo","protocol":"TCP","port":100},{"name":"echo","protocol":"UDP","port":8080}]}],
            "servingTerminatingSubsets":[{"addresses":[{"ip":"10.42.1.8"}],
                "ports":[{"name":"echo","protocol":"UDP","port":9090}]}]
        });
        services.apply(("ns".into(), "echo".into()), Some((svc, Some(eps))));
        services
    }

    fn tuple(src: &str, dst: &str, protocol: u8) -> Vec<u8> {
        let src: SocketAddrV4 = src.parse().unwrap();
        let dst: SocketAddrV4 = dst.parse().unwrap();
        let mut ip = vec![];
        attr(&mut ip, 1, &src.ip().octets());
        attr(&mut ip, 2, &dst.ip().octets());
        let mut ports = vec![];
        attr(&mut ports, 1, &[protocol]);
        attr(&mut ports, 2, &src.port().to_be_bytes());
        attr(&mut ports, 3, &dst.port().to_be_bytes());
        let mut data = vec![];
        attr(&mut data, 0x8001, &ip);
        attr(&mut data, 0x8002, &ports);
        data
    }

    const CLIENT: &str = "10.42.1.4:12345";
    const VIP: &str = "10.43.0.1:80";

    fn flow(service: &str, backend: &str, protocol: u8) -> Vec<u8> {
        let mut data = vec![2, 0, 0, 0];
        attr(&mut data, 0x8001, &tuple(CLIENT, service, protocol));
        attr(&mut data, 0x8002, &tuple(backend, CLIENT, protocol));
        attr(&mut data, 12, &[1, 2, 3, 4]);
        data
    }

    #[test]
    fn only_authoritative_udp_cluster_ips_own_flows() {
        let mut services = service();
        let expected = BTreeSet::from(["10.42.0.5:8080".parse().unwrap(), "10.42.1.8:9090".parse().unwrap()]);
        assert_eq!(targets(&services).unwrap(), BTreeMap::from([(VIP.parse().unwrap(), expected)]));
        services.entries.values_mut().next().unwrap().1 = None;
        assert!(targets(&services).unwrap()[&VIP.parse().unwrap()].is_empty());
        services.entries.values_mut().next().unwrap().0["spec"]["clusterIP"] = json!("None");
        assert!(targets(&services).unwrap().is_empty());
        services.staged = Some(Default::default());
        assert!(targets(&services).is_none());
        services.staged = None;
        services.authoritative = false;
        assert!(targets(&services).is_none());
    }

    #[test]
    fn continuous_udp_reselects_after_first_backend_or_replacement() {
        let targets = targets(&service()).unwrap();
        for stale in [VIP, "10.42.0.6:8080", "10.42.0.5:9000"] {
            let msg = stale_delete(&flow(VIP, stale, 17), &targets, 2).unwrap();
            assert_eq!(msg.len(), u32::from_ne_bytes(msg[..4].try_into().unwrap()) as usize);
            assert_eq!(&msg[4..6], &0x102u16.to_ne_bytes());
            let fields = attrs::<19>(&msg[20..]).unwrap();
            assert_eq!(fields.iter().flatten().count(), 2);
            assert_eq!(fields[1].unwrap(), tuple(CLIENT, VIP, 17));
            assert_eq!(fields[12].unwrap(), &[1, 2, 3, 4]);
        }
        for valid in ["10.42.0.5:8080", "10.42.1.8:9090"] {
            assert!(stale_delete(&flow(VIP, valid, 17), &targets, 2).is_none());
        }
        for unrelated in ["10.43.0.1:81", "10.43.0.2:80", "10.43.0.1:30080"] {
            assert!(stale_delete(&flow(unrelated, VIP, 17), &targets, 2).is_none());
        }
        assert!(stale_delete(&flow(VIP, VIP, 6), &targets, 2).is_none());
    }

    #[test]
    fn never_delete_truncated_ambiguous_or_zoned_entries() {
        let targets = targets(&service()).unwrap();
        let data = flow(VIP, VIP, 17);
        for end in 0..data.len() {
            assert!(stale_delete(&data[..end], &targets, 2).is_none());
        }
        let mut other = data.clone();
        other[0] = 10;
        assert!(stale_delete(&other, &targets, 2).is_none());
        for (tag, bytes) in [(18, vec![0, 1]), (12, vec![1, 2, 3, 4]), (1, vec![])] {
            let mut other = data.clone();
            attr(&mut other, tag, &bytes);
            assert!(stale_delete(&other, &targets, 2).is_none());
        }
    }

    #[test]
    fn require_complete_dump_and_check_delete_acks() {
        let mut dump = request(CT_GET, 0x301, 1);
        dump[4..6].copy_from_slice(&CT_NEW.to_ne_bytes());
        let mut entries = 0;
        assert!(!replies(&dump, 1, |_| entries += 1).unwrap());
        assert_eq!(entries, 1);
        let status = |kind, flags, seq, code: i32| {
            let mut msg = request(kind, flags, seq);
            msg[16..].copy_from_slice(&code.to_ne_bytes());
            msg
        };
        assert!(replies(&status(3, 0, 1, 0), 1, |_| {}).unwrap());
        assert!(replies(&status(3, 16, 1, 0), 1, |_| {}).is_err());
        assert!(replies(&status(2, 0, 2, 0), 1, |_| {}).is_err());
        assert!(replies(&status(2, 0, 2, -libc::ENOENT), 2, |_| {}).unwrap());
        assert!(replies(&status(2, 0, 2, -libc::EPERM), 2, |_| {}).is_err());
    }
}
