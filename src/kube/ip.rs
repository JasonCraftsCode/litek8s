//! Address families shared by allocation, endpoint reconciliation and DNS.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    str::FromStr,
};

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    V4,
    V6,
}

impl Family {
    pub(crate) const BOTH: [Self; 2] = [Self::V4, Self::V6];

    pub(crate) fn of(ip: IpAddr) -> Self {
        if ip.is_ipv4() { Self::V4 } else { Self::V6 }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::V4 => "IPv4",
            Self::V6 => "IPv6",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cidr {
    pub family: Family,
    pub prefix: u8,
    base: u128,
}

impl Cidr {
    fn host_bits(self) -> u8 {
        (match self.family {
            Family::V4 => 32,
            Family::V6 => 128,
        }) - self.prefix
    }

    pub(crate) fn contains(self, ip: IpAddr) -> bool {
        self.family == Family::of(ip)
            && (number(ip) ^ self.base)
                .checked_shr(self.host_bits().into())
                .unwrap_or(0)
                == 0
    }

    pub(crate) fn at(self, offset: u128) -> Option<IpAddr> {
        if offset.checked_shr(self.host_bits().into()).unwrap_or(0) != 0 {
            return None;
        }
        Some(match self.family {
            Family::V4 => Ipv4Addr::from((self.base | offset) as u32).into(),
            Family::V6 => Ipv6Addr::from(self.base | offset).into(),
        })
    }

    pub(crate) fn block(self, prefix: u8, index: u128) -> Option<Self> {
        let bits = self
            .host_bits()
            .checked_sub(prefix.checked_sub(self.prefix)?)?;
        let offset = index.checked_shl(bits.into()).unwrap_or(0);
        if offset.checked_shr(bits.into()).unwrap_or(0) != index {
            return None;
        }
        Some(Self {
            family: self.family,
            prefix,
            base: number(self.at(offset)?),
        })
    }
}

fn number(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(v4) => u32::from(v4).into(),
        IpAddr::V6(v6) => v6.into(),
    }
}

impl FromStr for Cidr {
    type Err = anyhow::Error;

    fn from_str(raw: &str) -> anyhow::Result<Self> {
        let (ip, prefix) = raw
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("invalid CIDR {raw}"))?;
        let ip: IpAddr = ip.parse()?;
        let prefix = prefix.parse()?;
        let family = Family::of(ip);
        let width = if ip.is_ipv4() { 32u8 } else { 128u8 };
        let bits = width
            .checked_sub(prefix)
            .ok_or_else(|| anyhow::anyhow!("invalid CIDR {raw}"))?;
        let base = number(ip)
            .checked_shr(bits.into())
            .and_then(|n| n.checked_shl(bits.into()))
            .unwrap_or(0);
        Ok(Self {
            family,
            prefix,
            base,
        })
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.at(0).unwrap(), self.prefix)
    }
}

/// Read current API fields, falling back to the original scalar fields in
/// objects written by older agents or servers.
pub(crate) fn addresses<'a>(
    obj: &'a Value,
    list: &str,
    primary: &'a str,
    entries: bool,
) -> impl Iterator<Item = IpAddr> + 'a {
    let values = obj
        .pointer(list)
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty());
    values
        .into_iter()
        .flatten()
        .filter_map(move |v| {
            if entries {
                v.get("ip")?.as_str()
            } else {
                v.as_str()
            }
        })
        .chain(
            obj.pointer(primary)
                .and_then(Value::as_str)
                .filter(|_| values.is_none()),
        )
        .filter_map(|ip| ip.parse().ok())
}

pub(crate) fn pod_ips(pod: &Value) -> impl Iterator<Item = IpAddr> + '_ {
    addresses(pod, "/status/podIPs", "/status/podIP", true)
}

pub(crate) fn service_ips(svc: &Value) -> impl Iterator<Item = IpAddr> + '_ {
    addresses(svc, "/spec/clusterIPs", "/spec/clusterIP", false)
}
