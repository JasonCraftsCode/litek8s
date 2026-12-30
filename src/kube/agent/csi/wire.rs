//! CSI and kubelet plugin registration messages (CSI v1.11).
use std::collections::BTreeMap;
type Strings = BTreeMap<String, String>;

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
    pub versions: Vec<String>,
}

#[derive(Clone, prost::Message)]
pub(super) struct Registration {
    #[prost(bool, tag = "1")]
    pub registered: bool,
    #[prost(string, tag = "2")]
    pub error: String,
}

#[derive(Clone, prost::Message)]
pub(super) struct DriverInfo {
    #[prost(string, tag = "1")]
    pub name: String,
}

#[derive(Clone, prost::Message)]
pub(super) struct NodeInfo {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(int64, tag = "2")]
    pub max_volumes: i64,
    #[prost(message, optional, tag = "3")]
    pub topology: Option<Topology>,
}

#[derive(Clone, prost::Message)]
pub(super) struct Topology {
    #[prost(btree_map = "string, string", tag = "1")]
    pub segments: Strings,
}

#[derive(Clone, prost::Message)]
pub(super) struct Capabilities {
    #[prost(message, repeated, tag = "1")]
    pub capabilities: Vec<ServiceCapability>,
}

#[derive(Clone, prost::Message)]
pub(super) struct ServiceCapability {
    #[prost(message, optional, tag = "1")]
    pub rpc: Option<Capability>,
}

#[derive(Clone, prost::Message)]
pub(super) struct Capability {
    #[prost(int32, tag = "1")]
    pub kind: i32,
}

#[derive(Clone, prost::Message)]
pub(super) struct VolumeCapability {
    #[prost(oneof = "AccessType", tags = "1, 2")]
    pub access_type: Option<AccessType>,
    #[prost(message, optional, tag = "3")]
    pub access: Option<Capability>,
}

#[derive(Clone, prost::Oneof)]
pub(super) enum AccessType {
    #[prost(message, tag = "1")]
    Block(Empty),
    #[prost(message, tag = "2")]
    Mount(Mount),
}

#[derive(Clone, prost::Message)]
pub(super) struct Mount {
    #[prost(string, tag = "1")]
    pub fs_type: String,
    #[prost(string, repeated, tag = "2")]
    pub flags: Vec<String>,
    #[prost(string, tag = "3")]
    pub volume_mount_group: String,
}

#[derive(Clone, prost::Message)]
pub(super) struct Stage {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(btree_map = "string, string", tag = "2")]
    pub publish_context: Strings,
    #[prost(string, tag = "3")]
    pub staging: String,
    #[prost(message, optional, tag = "4")]
    pub capability: Option<VolumeCapability>,
    #[prost(btree_map = "string, string", tag = "5")]
    pub secrets: Strings,
    #[prost(btree_map = "string, string", tag = "6")]
    pub context: Strings,
}

#[derive(Clone, prost::Message)]
pub(super) struct Publish {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(btree_map = "string, string", tag = "2")]
    pub publish_context: Strings,
    #[prost(string, tag = "3")]
    pub staging: String,
    #[prost(string, tag = "4")]
    pub target: String,
    #[prost(message, optional, tag = "5")]
    pub capability: Option<VolumeCapability>,
    #[prost(bool, tag = "6")]
    pub read_only: bool,
    #[prost(btree_map = "string, string", tag = "7")]
    pub secrets: Strings,
    #[prost(btree_map = "string, string", tag = "8")]
    pub context: Strings,
}

#[derive(Clone, prost::Message)]
pub(super) struct Expand {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, optional, tag = "3")]
    pub capacity: Option<CapacityRange>,
    #[prost(string, tag = "4")]
    pub staging: String,
    #[prost(message, optional, tag = "5")]
    pub capability: Option<VolumeCapability>,
    #[prost(btree_map = "string, string", tag = "6")]
    pub secrets: Strings,
}

#[derive(Clone, prost::Message)]
pub(super) struct CapacityRange {
    #[prost(int64, tag = "1")]
    pub required_bytes: i64,
}

#[derive(Clone, prost::Message)]
pub(super) struct Expanded {
    #[prost(int64, tag = "1")]
    pub capacity_bytes: i64,
}

// NodeUnpublishVolume and NodeUnstageVolume have the same wire fields.
#[derive(Clone, prost::Message)]
pub(super) struct Unmount {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub path: String,
}

#[derive(Clone, prost::Message)]
pub(super) struct StatsRequest {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub path: String,
}

#[derive(Clone, prost::Message)]
pub(super) struct StatsResponse {
    #[prost(message, repeated, tag = "1")]
    pub usage: Vec<VolumeUsage>,
}

#[derive(Clone, prost::Message)]
pub(super) struct VolumeUsage {
    #[prost(int64, tag = "1")]
    pub available: i64,
    #[prost(int64, tag = "2")]
    pub total: i64,
    #[prost(int64, tag = "3")]
    pub used: i64,
    #[prost(int32, tag = "4")]
    pub unit: i32,
}
