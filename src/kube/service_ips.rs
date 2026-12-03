//! Service address defaulting and allocation for the configured families.

use std::{collections::HashSet, net::IpAddr};

use serde_json::{Value, json};

use super::ip::{Cidr, Family, service_ips};
use super::server::{ApiState, ServiceAllocation};

pub(crate) fn default(
    api: &ApiState, spec: &mut Value, old: Option<&Value>, allocation: &mut ServiceAllocation<'_>,
) -> Result<(), String> {
    let old = old
        .map(|o| &o["spec"])
        .filter(|s| s["type"] != "ExternalName");
    let old_primary = old
        .and_then(|s| s["clusterIP"].as_str())
        .unwrap_or_default();
    let mut ips = strings(spec, "clusterIPs")?;
    let primary = optional_string(spec, "clusterIP")?.unwrap_or_default();
    if !primary.is_empty() && ips.first().is_some_and(|ip| !same_ip(ip, primary)) {
        return Err("spec.clusterIPs[0] must match spec.clusterIP".into());
    }
    if ips.is_empty() && !(primary.is_empty() && old_primary.is_empty()) {
        let primary = if primary.is_empty() {
            old_primary
        } else {
            primary
        };
        ips.push(primary.to_string());
    }
    if !old_primary.is_empty() && ips.first().is_some_and(|ip| !same_ip(ip, old_primary)) {
        return Err("spec.clusterIP is immutable".into());
    }

    let headless = ips.first().is_some_and(|ip| ip == "None");
    let selectorless = headless && spec["selector"].as_object().is_none_or(|s| s.is_empty());
    let policy = optional_string(spec, "ipFamilyPolicy")?
        .or_else(|| old.and_then(|s| s["ipFamilyPolicy"].as_str()))
        .unwrap_or(if selectorless {
            "RequireDualStack"
        } else {
            "SingleStack"
        });
    let dual = api.cluster_network().service_cidr_v6.is_some();
    let count = match policy {
        "SingleStack" => 1,
        "PreferDualStack" if dual || selectorless => 2,
        "PreferDualStack" => 1,
        "RequireDualStack" if dual || selectorless => 2,
        "RequireDualStack" => {
            return Err("spec.ipFamilyPolicy requires a dual-stack Service network".into());
        }
        _ => {
            return Err(
                "spec.ipFamilyPolicy must be SingleStack, PreferDualStack or RequireDualStack"
                    .into(),
            );
        }
    };

    let old_ips = old
        .map(|s| strings(s, "clusterIPs"))
        .transpose()?
        .unwrap_or_default();
    let old_families = old
        .map(|s| strings(s, "ipFamilies"))
        .transpose()?
        .unwrap_or_default();
    let mut families = strings(spec, "ipFamilies")?;
    if headless && ips.len() != 1 {
        return Err("a headless Service has only clusterIPs: [None]".into());
    }
    if count == 1
        && old.is_some_and(|s| {
            matches!(
                s["ipFamilyPolicy"].as_str(),
                Some("PreferDualStack" | "RequireDualStack")
            )
        })
    {
        // A policy downgrade releases the existing secondary address.
        if ips == old_ips {
            ips.truncate(1);
        }
        if families == old_families {
            families.truncate(1);
        }
    }
    if ips.len() > count || families.len() > count {
        return Err("spec.clusterIPs or spec.ipFamilies exceed the number of families allowed by spec.ipFamilyPolicy".into());
    }

    let parsed: Vec<IpAddr> = if headless {
        Vec::new()
    } else {
        ips.iter()
            .map(|s| {
                s.parse()
                    .map_err(|_| format!("invalid spec.clusterIPs address {s}"))
            })
            .collect::<Result<_, _>>()?
    };
    for (index, ip) in parsed.iter().enumerate() {
        let family = Family::of(*ip).name();
        if let Some(requested) = families.get(index) {
            if requested != family {
                return Err(format!(
                    "spec.clusterIPs[{index}] does not match spec.ipFamilies[{index}]"
                ));
            }
        } else {
            families.push(family.into());
        }
    }
    if families.is_empty() {
        families.push(
            old_families
                .first()
                .cloned()
                .unwrap_or_else(|| "IPv4".into()),
        );
    }
    if families.len() < count {
        let secondary = if families[0] == "IPv4" {
            "IPv6"
        } else {
            "IPv4"
        };
        families.push(secondary.into());
    }
    if families.iter().any(|f| f != "IPv4" && f != "IPv6")
        || (families.len() == 2 && families[0] == families[1])
    {
        return Err("spec.ipFamilies must contain distinct IPv4 or IPv6 values".into());
    }
    if old_families.first().is_some_and(|f| *f != families[0]) {
        return Err("spec.ipFamilies[0] is immutable".into());
    }
    if !dual && !selectorless && families.iter().any(|f| f == "IPv6") {
        return Err("spec.ipFamilies: IPv6 is unavailable in this cluster".into());
    }
    spec["ipFamilyPolicy"] = json!(policy);
    spec["ipFamilies"] = json!(families);
    if !headless {
        ips = allocate(api, &parsed, &families, &old_ips, old_primary, allocation)?;
    }
    spec["clusterIP"] = json!(ips[0]);
    spec["clusterIPs"] = json!(ips);
    Ok(())
}

fn optional_string<'a>(spec: &'a Value, field: &str) -> Result<Option<&'a str>, String> {
    match &spec[field] {
        Value::Null => Ok(None),
        Value::String(value) => Ok(Some(value.as_str())),
        _ => Err(format!("spec.{field} must be a string")),
    }
}

fn strings(spec: &Value, field: &str) -> Result<Vec<String>, String> {
    match &spec[field] {
        Value::Null => Ok(Vec::new()),
        Value::Array(values) => values
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("spec.{field} must contain strings"))
            })
            .collect(),
        _ => Err(format!("spec.{field} must be a list")),
    }
}

fn same_ip(a: &str, b: &str) -> bool {
    a == b
        || a.parse::<IpAddr>()
            .ok()
            .is_some_and(|ip| b.parse() == Ok(ip))
}

fn allocate(
    api: &ApiState,
    requested: &[IpAddr],
    families: &[String],
    old_ips: &[String],
    old_primary: &str,
    allocation: &mut ServiceAllocation<'_>,
) -> Result<Vec<String>, String> {
    let previous: Vec<Option<IpAddr>> = (0..families.len())
        .map(|i| {
            old_ips
                .get(i)
                .map(String::as_str)
                .or_else(|| (i == 0).then_some(old_primary))
                .and_then(|s| s.parse().ok())
        })
        .collect();
    if previous
        .iter()
        .enumerate()
        .all(|(i, ip)| ip.is_some() && requested.get(i).is_none_or(|want| Some(*want) == *ip))
    {
        return Ok(previous
            .into_iter()
            .flatten()
            .map(|ip| ip.to_string())
            .collect());
    }
    let mut ips = Vec::new();
    let mut pending = allocation.pool.lock().unwrap();
    let (services, _) = api.store().list("", "services", None);
    let used: HashSet<_> = services.iter().flat_map(service_ips).collect();
    let reserved: HashSet<IpAddr> = pending
        .iter()
        .filter_map(|claim| claim.strip_prefix("ip:")?.parse().ok())
        .collect();
    let mut allocated = Vec::new();
    for (i, family) in families.iter().enumerate() {
        let cidr = if family == "IPv4" {
            super::join::SERVICE_CIDR
        } else {
            api.cluster_network().service_cidr_v6.as_deref().unwrap()
        };
        let range: Cidr = cidr.parse().expect("validated Service CIDR");
        let previous = previous[i];
        let ip = if let Some(ip) = requested.get(i).copied() {
            if Some(ip) != previous {
                if i == 1 && previous.is_some() {
                    return Err(
                        "spec.clusterIPs[1] is immutable while both families are enabled".into(),
                    );
                }
                if !usable(range, ip) || used.contains(&ip) || reserved.contains(&ip) {
                    return Err(format!(
                        "spec.clusterIPs[{i}]: {ip} is outside the available Service addresses or already allocated"
                    ));
                }
            }
            ip
        } else if let Some(ip) = previous {
            ip
        } else {
            // Preserve the existing dynamic starting offset. Try the lower
            // addresses too when the dynamic portion of a small range fills.
            let bound = (used.len() + reserved.len()) as u128 + 10;
            let ip = (10..=bound)
                .map_while(|offset| range.at(offset))
                .chain((1..10).map_while(|offset| range.at(offset)))
                .find(|ip| usable(range, *ip) && !used.contains(ip) && !reserved.contains(ip))
                .ok_or_else(|| format!("no free {family} Service IPs in {range}"))?;
            ip
        };
        if Some(ip) != previous {
            allocated.push(ip);
        }
        ips.push(ip.to_string());
    }
    if !allocation.dry_run {
        for ip in allocated {
            let claim = format!("ip:{ip}");
            if pending.insert(claim.clone()) {
                allocation.reserved.push(claim);
            }
        }
    }
    Ok(ips)
}

fn usable(range: Cidr, ip: IpAddr) -> bool {
    range.contains(ip)
        && Some(ip) != range.at(0)
        && (range.family != Family::V4 || Some(ip) != range.at((1u128 << (32 - range.prefix)) - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(
        api: &ApiState,
        name: &str,
        spec: Value,
    ) -> Result<Value, super::super::server::ApiError> {
        let mut spec = spec;
        spec["ports"] = json!([{"port": 80}]);
        api.create_object(
            "",
            "services",
            Some("default"),
            json!({"metadata": {"name": name}, "spec": spec}),
        )
    }

    #[test]
    fn dual_stack_service_policy_controls_order_and_secondary_lifecycle() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let preferred = create(
            &api,
            "preferred",
            json!({"ipFamilyPolicy": "PreferDualStack"}),
        )
        .unwrap();
        assert_eq!(preferred["spec"]["ipFamilies"], json!(["IPv4"]));
        assert!(
            create(
                &api,
                "required",
                json!({"ipFamilyPolicy": "RequireDualStack"})
            )
            .is_err()
        );
        api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        let default = create(&api, "default-v4", json!({})).unwrap();
        assert_eq!(default["spec"]["ipFamilies"], json!(["IPv4"]));
        let mut service = create(
            &api,
            "required",
            json!({
                "ipFamilyPolicy": "RequireDualStack",
                "ipFamilies": ["IPv6", "IPv4"],
                "clusterIP": "fd43:43:43::12",
            }),
        )
        .unwrap();
        let secondary = service["spec"]["clusterIPs"][1].clone();
        assert_eq!(service["spec"]["clusterIPs"][0], "fd43:43:43::12");
        assert!(create(&api, "duplicate", json!({"clusterIP": "fd43:43:43:0::12"})).is_err());

        service["spec"]["ipFamilyPolicy"] = json!("SingleStack");
        let mut service = api.update_object("", "services", service).unwrap();
        assert_eq!(service["spec"]["clusterIPs"], json!(["fd43:43:43::12"]));
        create(&api, "released", json!({"clusterIP": secondary})).unwrap();

        service["spec"]["ipFamilyPolicy"] = json!("RequireDualStack");
        let service = api.update_object("", "services", service).unwrap();
        assert_eq!(service["spec"]["ipFamilies"], json!(["IPv6", "IPv4"]));
        assert_eq!(service["spec"]["clusterIP"], "fd43:43:43::12");
        assert_ne!(service["spec"]["clusterIPs"][1], secondary);
    }
}
