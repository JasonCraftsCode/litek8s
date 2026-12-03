//! Admission's receiver types for checks against the API server's authorizer.

use super::check::Ty;
use super::{Val, lib};
use crate::kube::{rbac, server::ApiState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Authorizer,
    PathCheck,
    GroupCheck,
    ResourceCheck,
    Decision,
}

impl Kind {
    pub fn name(self) -> String {
        format!("kubernetes.authorization.{self:?}")
    }
}

#[derive(Debug, Clone)]
pub enum Value {
    Authorizer(rbac::UserInfo),
    Path(rbac::UserInfo, String),
    Group(rbac::UserInfo, String),
    Resource(rbac::UserInfo, rbac::Attributes),
    Decision(rbac::Decision),
}

impl Value {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Authorizer(_) => Kind::Authorizer,
            Self::Path(..) => Kind::PathCheck,
            Self::Group(..) => Kind::GroupCheck,
            Self::Resource(..) => Kind::ResourceCheck,
            Self::Decision(_) => Kind::Decision,
        }
    }
}

pub fn result(receiver: Kind, method: &str, args: &[Ty]) -> Option<Ty> {
    use Kind::*;
    let string = |ty: &Ty| matches!(ty, Ty::Str | Ty::Dyn | Ty::Error);
    match (receiver, method, args) {
        (Authorizer, "path", [arg]) if string(arg) => Some(Ty::Authz(PathCheck)),
        (Authorizer, "group", [arg]) if string(arg) => Some(Ty::Authz(GroupCheck)),
        (Authorizer, "serviceAccount", [ns, name]) if string(ns) && string(name) => {
            Some(Ty::Authz(Authorizer))
        }
        (GroupCheck, "resource", [arg]) if string(arg) => Some(Ty::Authz(ResourceCheck)),
        (
            ResourceCheck,
            "subresource" | "namespace" | "name" | "fieldSelector" | "labelSelector",
            [arg],
        ) if string(arg) => Some(Ty::Authz(ResourceCheck)),
        (ResourceCheck | PathCheck, "check", [arg]) if string(arg) => Some(Ty::Authz(Decision)),
        (Decision, "allowed" | "errored", []) => Some(Ty::Bool),
        (Decision, "reason" | "error", []) => Some(Ty::Str),
        _ => None,
    }
}

pub fn call(api: &ApiState, receiver: Value, method: &str, args: &[Val]) -> Result<Val, String> {
    use Value::*;
    let decision = |user: &rbac::UserInfo, attrs: &rbac::Attributes| {
        Decision(super::super::authn::authorization_decision(
            api, user, attrs,
        ))
    };
    let value = match (receiver, method, args) {
        (Authorizer(user), "path", [Val::Str(path)]) => {
            if path.trim().is_empty() {
                return Err("path must not be empty".into());
            }
            Path(user, path.clone())
        }
        (Authorizer(user), "group", [Val::Str(group)]) => Group(user, group.clone()),
        (Authorizer(_), "serviceAccount", [Val::Str(namespace), Val::Str(name)]) => {
            if !lib::is_dns1123_subdomain(name).is_empty() {
                return Err("Invalid service account name".into());
            }
            if !lib::is_dns1123_label(namespace).is_empty() {
                return Err("Invalid service account namespace".into());
            }
            Authorizer(rbac::UserInfo {
                username: format!("system:serviceaccount:{namespace}:{name}"),
                groups: vec![
                    "system:serviceaccounts".into(),
                    format!("system:serviceaccounts:{namespace}"),
                ],
                ..Default::default()
            })
        }
        (Group(user, group), "resource", [Val::Str(resource)]) => {
            if resource.trim().is_empty() {
                return Err("resource must not be empty".into());
            }
            Resource(
                user,
                rbac::Attributes {
                    resource_request: true,
                    api_group: group,
                    api_version: "*".into(),
                    resource: resource.clone(),
                    ..Default::default()
                },
            )
        }
        (Resource(user, mut attrs), "subresource" | "namespace" | "name", [Val::Str(arg)]) => {
            match method {
                "subresource" => attrs.subresource.clone_from(arg),
                "namespace" => attrs.namespace.clone_from(arg),
                _ => attrs.name.clone_from(arg),
            }
            Resource(user, attrs)
        }
        // The server's RBAC authorizer evaluates the same attributes with
        // or without list selectors.
        (Resource(user, attrs), "fieldSelector" | "labelSelector", [Val::Str(_)]) => {
            Resource(user, attrs)
        }
        (Resource(user, mut attrs), "check", [Val::Str(verb)]) => {
            attrs.verb.clone_from(verb);
            decision(&user, &attrs)
        }
        (Path(user, path), "check", [Val::Str(verb)]) => {
            decision(&user, &rbac::Attributes::non_resource(verb, &path))
        }
        (Decision(d), "allowed", []) => return Ok(Val::Bool(d.allowed)),
        (Decision(d), "reason", []) => return Ok(Val::Str(d.reason)),
        // The in-process RBAC and AlwaysAllow authorizers return decisions synchronously.
        (Decision(_), "errored", []) => return Ok(Val::Bool(false)),
        (Decision(_), "error", []) => return Ok(Val::Str(String::new())),
        (other, _, _) => {
            return Err(format!(
                "no such overload: {}.{method}",
                other.kind().name()
            ));
        }
    };
    Ok(Val::Authz(Box::new(value)))
}
