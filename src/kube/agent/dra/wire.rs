//! Kubelet plugin registration v1 and DRA v1beta1 messages from Kubernetes v1.33.13.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, prost::Message)]
pub(super) struct Empty {}

#[derive(Clone, prost::Message)]
pub(super) struct PluginInfo {
    #[prost(string, tag = "1")]
    pub kind: String,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(string, tag = "3")]
    pub endpoint: String,
    #[prost(string, repeated, tag = "4")]
    pub services: Vec<String>,
}

#[derive(Clone, prost::Message)]
pub(super) struct Registration {
    #[prost(bool, tag = "1")]
    pub registered: bool,
    #[prost(string, tag = "2")]
    pub error: String,
}

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
pub(super) struct Claim {
    #[prost(string, tag = "1")]
    pub namespace: String,
    #[prost(string, tag = "2")]
    pub uid: String,
    #[prost(string, tag = "3")]
    pub name: String,
}

// Prepare and unprepare have the same request layout.
#[derive(Clone, prost::Message)]
pub(super) struct Claims {
    #[prost(message, repeated, tag = "1")]
    pub claims: Vec<Claim>,
}

#[derive(Clone, prost::Message)]
pub(super) struct PrepareResponse {
    #[prost(btree_map = "string, message", tag = "1")]
    pub claims: BTreeMap<String, PreparedClaim>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(super) struct PreparedClaim {
    #[prost(message, repeated, tag = "1")]
    pub devices: Vec<Device>,
    #[prost(string, tag = "2")]
    pub error: String,
}

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
pub(super) struct Device {
    #[prost(string, repeated, tag = "1")]
    pub request_names: Vec<String>,
    #[prost(string, tag = "2")]
    pub pool_name: String,
    #[prost(string, tag = "3")]
    pub device_name: String,
    #[prost(string, repeated, tag = "4")]
    pub cdi_devices: Vec<String>,
}

#[derive(Clone, prost::Message)]
pub(super) struct UnprepareResponse {
    #[prost(btree_map = "string, message", tag = "1")]
    pub claims: BTreeMap<String, UnpreparedClaim>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(super) struct UnpreparedClaim {
    #[prost(string, tag = "1")]
    pub error: String,
}
