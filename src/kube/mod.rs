//! A Kubernetes-compatible API server, the first piece of making the
//! Kubernetes object model litek8s's core. It speaks the real API (discovery,
//! CRUD, patch, watch, CRDs) so kubectl and Helm work against it unchanged.
//! See compat/ for the corpus that measures how compatible it is.

mod admission;
pub mod audit;
pub mod aggregator;
pub mod agent;
pub mod authn;
pub mod cel;
pub mod certificates;
pub mod controllers;
pub(crate) mod etcd;
pub mod crd_schema;
pub(crate) mod apf;
pub mod defaults;
pub mod discovery;
pub mod dns;
mod egress;
pub(crate) mod encryption;
pub mod fields;
mod fleet;
pub(crate) mod grpc;
pub mod ha;
pub mod join;
mod ip;
mod isolation;
mod service_ips;
pub mod managed;
pub mod metrics;
mod microvm_shared;
pub mod netpol;
mod security;
mod authentication_config;
mod node_authz;
pub mod openapi;
mod openapi_pb;
pub mod patch;
pub mod podsecurity;
mod pod_streams;
pub mod protobuf;
mod proto_pointers;
mod proxy;
pub mod quota;
pub mod quantity;
mod quantity_json;
mod resize;
mod resources;
pub mod rbac;
pub(crate) mod recovery;
pub mod registry;
pub mod sa_token;
pub mod selector;
pub mod server;
pub(crate) mod service;
pub(crate) mod spdy;
mod events;
pub mod store;
pub mod table;
pub mod tls;
pub mod token_auth;
pub mod validation;
mod ws;
pub mod x509;

pub use server::{ApiServerConfig, ApiState, serve, serve_listener, write_kubeconfig};
