use hyper::Method;

use super::*;
use crate::kube::server::{Req, route};

const MAP: &str = "/apis/admissionregistration.k8s.io/v1/mutatingadmissionpolicies";
const BINDING: &str = "/apis/admissionregistration.k8s.io/v1/mutatingadmissionpolicybindings";
const DEPLOYMENTS: &str = "/apis/apps/v1/namespaces/default/deployments";
const PODS: &str = "/api/v1/namespaces/default/pods";

fn rules(group: &str, resource: &str) -> Value {
    json!({"resourceRules": [{
        "operations": ["CREATE", "UPDATE"], "apiGroups": [group],
        "apiVersions": ["v1"], "resources": [resource],
    }]})
}

fn policy(name: &str, constraints: Value, mutations: Vec<Value>) -> Value {
    json!({
        "apiVersion": "admissionregistration.k8s.io/v1", "kind": "MutatingAdmissionPolicy",
        "metadata": {"name": name},
        "spec": {"reinvocationPolicy": "Never", "matchConstraints": constraints, "mutations": mutations},
    })
}

fn binding(name: &str, policy: &str) -> Value {
    json!({
        "apiVersion": "admissionregistration.k8s.io/v1", "kind": "MutatingAdmissionPolicyBinding",
        "metadata": {"name": name},
        "spec": {"policyName": policy},
    })
}

fn apply(expression: &str) -> Value {
    json!({"patchType": "ApplyConfiguration", "applyConfiguration": {"expression": expression}})
}

fn json_patch(expression: &str) -> Value {
    json!({"patchType": "JSONPatch", "jsonPatch": {"expression": expression}})
}

fn deployment(name: &str) -> Value {
    json!({
        "apiVersion": "apps/v1", "kind": "Deployment",
        "metadata": {"name": name, "annotations": {"submitted": "yes"}},
        "spec": {
            "replicas": 1,
            "selector": {"matchLabels": {"app": "web"}},
            "template": {
                "metadata": {"labels": {"app": "web"}},
                "spec": {"containers": [{"name": "web", "image": "nginx", "env": [{"name": "KEEP", "value": "yes"}]}]},
            },
        }
    })
}

async fn request(
    api: &Arc<ApiState>,
    method: Method,
    path: &str,
    query: &str,
    content_type: &str,
    object: Value,
) -> Result<Value, ApiError> {
    let data = serde_json::to_vec(&object).unwrap();
    let request = Req::for_test(method, query, content_type, &data);
    let response = route(api, path, &request, None).await?;
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Ok(serde_json::from_slice(&bytes).unwrap())
}

async fn create(api: &Arc<ApiState>, path: &str, object: Value) -> Result<Value, ApiError> {
    request(api, Method::POST, path, "fieldManager=author", "application/json", object).await
}

async fn install(api: &Arc<ApiState>, policy: Value, binding: Value) {
    create(api, MAP, policy).await.unwrap();
    create(api, BINDING, binding).await.unwrap();
}

#[tokio::test]
async fn stable_discovery_defaults_and_lifecycle() {
    let api = api();
    let discovery = request(&api, Method::GET, "/apis/admissionregistration.k8s.io/v1", "", "", Value::Null)
        .await
        .unwrap();
    for path in [MAP, BINDING] {
        let plural = path.rsplit('/').next().unwrap();
        let resource = discovery["resources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == plural)
            .unwrap();
        assert_eq!(resource["namespaced"], false);
        for verb in ["create", "get", "list", "watch", "update", "patch", "delete", "deletecollection"] {
            assert!(resource["verbs"].as_array().unwrap().contains(&json!(verb)));
        }
        assert!(
            discovery["resources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["name"] != format!("{plural}/status"))
        );
    }

    let mut config = policy("example", rules("apps", "deployments"), vec![apply("Object{}")]);
    config["metadata"]["labels"] = json!({"sample": "true"});
    let created = create(&api, MAP, config).await.unwrap();
    assert_eq!(created["spec"]["failurePolicy"], "Fail");
    assert_eq!(created["spec"]["matchConstraints"]["matchPolicy"], "Equivalent");
    assert_eq!(created["spec"]["matchConstraints"]["namespaceSelector"], json!({}));
    assert_eq!(created["spec"]["matchConstraints"]["objectSelector"], json!({}));
    assert_eq!(created["metadata"]["generation"], 1);

    let path = format!("{MAP}/example");
    let patched = request(
        &api,
        Method::PATCH,
        &path,
        "",
        "application/merge-patch+json",
        json!({"spec": {"reinvocationPolicy": "IfNeeded"}}),
    )
    .await
    .unwrap();
    assert_eq!(patched["metadata"]["generation"], 2);
    assert_eq!(patched["spec"]["reinvocationPolicy"], "IfNeeded");
    let mut put = patched.clone();
    put["metadata"]["annotations"] = json!({"updated": "true"});
    let updated = request(&api, Method::PUT, &path, "", "application/json", put).await.unwrap();
    assert_eq!(updated["metadata"]["generation"], 2);
    assert_eq!(updated["metadata"]["annotations"]["updated"], "true");

    let mut reference = binding("example", "example");
    reference["spec"]["matchResources"] = json!({});
    let bound = create(&api, BINDING, reference).await.unwrap();
    assert_eq!(bound["metadata"]["generation"], 1);
    assert_eq!(
        bound["spec"]["matchResources"],
        json!({"matchPolicy": "Equivalent", "namespaceSelector": {}, "objectSelector": {}})
    );
    let bindings = request(&api, Method::GET, BINDING, "", "", Value::Null).await.unwrap();
    assert_eq!(bindings["kind"], "MutatingAdmissionPolicyBindingList");
    assert_eq!(bindings["items"].as_array().unwrap().len(), 1);
    request(&api, Method::DELETE, &format!("{BINDING}/example"), "", "", json!({}))
        .await
        .unwrap();
    request(&api, Method::DELETE, MAP, "labelSelector=sample%3Dtrue", "", json!({}))
        .await
        .unwrap();
    let error = request(&api, Method::GET, &path, "", "", Value::Null).await.unwrap_err();
    assert_eq!(error.code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn structured_merge_updates_deployments_and_leaves_policy_fields_unowned() {
    let api = api();
    let mut constraints = rules("apps", "deployments");
    constraints["resourceRules"][0]["resourceNames"] = json!(["web", "applied"]);
    constraints["namespaceSelector"] = json!({"matchLabels": {"kubernetes.io/metadata.name": "default"}});
    let config = policy(
        "deployment-defaults",
        constraints,
        vec![
            apply("Object{metadata: Object.metadata{annotations: {'mutated-by': 'admission-policy'}}}"),
            apply(
                r#"Object{spec: Object.spec{replicas: 1337, template: Object.spec.template{
            spec: Object.spec.template.spec{containers: [
                Object.spec.template.spec.containers{name: 'web', env: [
                    Object.spec.template.spec.containers.env{name: 'ADDED', value: object.metadata.annotations['mutated-by']}
                ]}
            ]}
        }}}"#,
            ),
        ],
    );
    install(&api, config, binding("deployment-defaults", "deployment-defaults")).await;
    let mut input = deployment("web");
    input["spec"].as_object_mut().unwrap().remove("replicas");
    let created = create(&api, DEPLOYMENTS, input).await.unwrap();
    assert_eq!(
        created["metadata"]["annotations"],
        json!({"submitted": "yes", "mutated-by": "admission-policy"})
    );
    assert_eq!(created["spec"]["replicas"], 1337);
    assert_eq!(created.pointer("/spec/template/spec/containers/0/image"), Some(&json!("nginx")));
    assert_eq!(
        created.pointer("/spec/template/spec/containers/0/env"),
        Some(&json!([
            {"name": "KEEP", "value": "yes"}, {"name": "ADDED", "value": "admission-policy"},
        ]))
    );
    let fields = created["metadata"]["managedFields"].to_string();
    assert!(fields.contains("f:submitted"));
    assert!(!fields.contains("f:mutated-by") && !fields.contains("ADDED"), "{fields}");
    let other = create(&api, DEPLOYMENTS, deployment("other")).await.unwrap();
    assert_eq!(other["spec"]["replicas"], 1);
    assert!(other.pointer("/metadata/annotations/mutated-by").is_none());

    let applied = request(
        &api,
        Method::PATCH,
        &format!("{DEPLOYMENTS}/applied"),
        "fieldManager=apply-author",
        "application/apply-patch+yaml",
        deployment("applied"),
    )
    .await
    .unwrap();
    assert_eq!(applied["spec"]["replicas"], 1337);
    let fields = &applied["metadata"]["managedFields"][0]["fieldsV1"];
    assert!(fields.pointer("/f:spec/f:replicas").is_some());
    assert!(fields.pointer("/f:metadata/f:annotations/f:mutated-by").is_none());
}

#[tokio::test]
async fn json_patch_variables_params_and_failed_test_are_applied_in_order() {
    let api = api();
    for (name, key) in [("a", "example.com/one"), ("b", "example.com/two")] {
        put(
            &api,
            "",
            "configmaps",
            "default",
            json!({
                "apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": name, "namespace": "default", "labels": {"param": "test"}},
                "data": {"key": key},
            }),
        );
    }
    let mut config = policy(
        "json",
        rules("", "pods"),
        vec![
            json_patch(
                r#"[
            JSONPatch{op: 'add', path: '/metadata/labels/rollback', value: 'yes'},
            JSONPatch{op: 'test', path: '/metadata/name', value: 'different'}
        ]"#,
            ),
            json_patch(
                r#"[
            JSONPatch{op: 'add', path: '/metadata/labels/' + jsonpatch.escapeKey(variables.key), value: variables.count},
            JSONPatch{op: 'add', path: '/metadata/labels/step', value: 'ready'}
        ]"#,
            ),
            json_patch(r#"[JSONPatch{op: 'add', path: '/metadata/labels/last', value: variables.count}]"#),
        ],
    );
    config["spec"]["paramKind"] = json!({"apiVersion": "v1", "kind": "ConfigMap"});
    config["spec"]["variables"] = json!([
        {"name": "key", "expression": "params.data.key"},
        {"name": "count", "expression": "has(object.metadata.labels.step) ? 'seen' : 'new'"},
    ]);
    config["spec"]["matchConditions"] =
        json!([{"name": "pod", "expression": "request.resource.resource == 'pods' && params != null"}]);
    let mut reference = binding("json", "json");
    reference["spec"]["paramRef"] = json!({"selector": {"matchLabels": {"param": "test"}}, "parameterNotFoundAction": "Deny"});
    install(&api, config, reference).await;

    let result = create(&api, PODS, pod()).await.unwrap();
    assert_eq!(
        result["metadata"]["labels"],
        json!({
            "app": "a", "example.com/one": "new", "example.com/two": "seen", "step": "ready", "last": "seen",
        })
    );
}

#[tokio::test]
async fn if_needed_policies_reinvoke_before_webhooks() {
    let api = api();
    let config = |name: &str| {
        policy(
            name,
            rules("", "pods"),
            vec![json_patch(&format!(
                r#"[
            JSONPatch{{op: 'add', path: '/metadata/labels/{name}', value: object.metadata.labels.?stage.orValue('initial')}}
        ]"#
            ))],
        )
    };
    let mut reinvoked = config("a-if-needed");
    reinvoked["spec"]["reinvocationPolicy"] = json!("IfNeeded");
    install(&api, reinvoked, binding("if-needed", "a-if-needed")).await;
    install(&api, config("b-never"), binding("never", "b-never")).await;
    let mut skipped = config("c-skipped");
    skipped["spec"]["reinvocationPolicy"] = json!("IfNeeded");
    skipped["spec"]["matchConditions"] = json!([{"name": "after-webhook", "expression": "has(object.metadata.labels.stage)"}]);
    install(&api, skipped, binding("skipped", "c-skipped")).await;

    let webhook = server(
        Duration::ZERO,
        Box::new(|path, body| {
            let labels = &body["request"]["object"]["metadata"]["labels"];
            let ops = if path.starts_with("/stage") {
                assert_eq!(labels["a-if-needed"], "initial");
                assert_eq!(labels["b-never"], "initial");
                json!([{"op": "add", "path": "/metadata/labels/stage", "value": "after"}])
            } else {
                json!([{"op": "add", "path": "/metadata/labels/observed", "value": labels["a-if-needed"]}])
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        }),
    )
    .await;
    webhook_config(
        &api,
        true,
        "mutating",
        json!([
            url_hook(
                "observe.example.com",
                &webhook,
                "/observe",
                json!({"reinvocationPolicy": "IfNeeded"})
            ),
            url_hook("stage.example.com", &webhook, "/stage", json!({})),
        ]),
    );
    let result = create(&api, PODS, pod()).await.unwrap();
    assert_eq!(
        result["metadata"]["labels"],
        json!({
            "app": "a", "a-if-needed": "after", "b-never": "initial", "stage": "after", "observed": "after",
        })
    );
    assert_eq!(webhook.seen.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn failure_policy_rejects_or_ignores_atomic_and_cel_errors() {
    for failure_policy in ["Fail", "Ignore"] {
        let api = api();
        let mut config = policy(
            "failure",
            rules("apps", "deployments"),
            vec![
                apply("Object{spec: Object.spec{selector: Object.spec.selector{matchLabels: {'overwritten': 'yes'}}}}"),
                apply("Object{spec: Object.spec{replicas: object.metadata.labels.absent}}"),
                apply("Object{metadata: Object.metadata{annotations: {'later': 'yes'}}}"),
            ],
        );
        config["spec"]["failurePolicy"] = json!(failure_policy);
        install(&api, config, binding("failure", "failure")).await;
        let result = create(&api, DEPLOYMENTS, deployment("target")).await;
        if failure_policy == "Fail" {
            let error = result.unwrap_err();
            assert_eq!(error.code, StatusCode::FORBIDDEN);
            assert_eq!(error.reason, "Invalid");
            assert!(
                error
                    .message
                    .contains("may not mutate atomic arrays, maps or structs: .spec.selector"),
                "{error}"
            );
            assert!(api.get_object("apps", "deployments", "default", "target").is_none());
        } else {
            let result = result.unwrap();
            assert_eq!(result["spec"]["selector"]["matchLabels"], json!({"app": "web"}));
            assert_eq!(result["spec"]["replicas"], 1);
            assert_eq!(result["metadata"]["annotations"]["later"], "yes");
        }
    }
}

#[tokio::test]
async fn invalid_policy_and_binding_are_rejected() {
    let api = api();
    let mut config = policy(
        "invalid",
        rules("apps", "deployments"),
        vec![
            apply("{'replicas': 4}"),
            json_patch("[JSONPatch{op: 'add', invalid: '/spec/replicas'}]"),
        ],
    );
    config["spec"]["reinvocationPolicy"] = Value::Null;
    config["spec"]["matchConstraints"]["resourceRules"][0]["operations"] = json!(["DELETE"]);
    let error = create(&api, MAP, config).await.unwrap_err();
    assert_eq!(error.code, StatusCode::UNPROCESSABLE_ENTITY);
    for field in [
        "reinvocationPolicy",
        "operations",
        "applyConfiguration.expression",
        "jsonPatch.expression",
    ] {
        assert!(error.message.contains(field), "{error}");
    }

    let mut reference = binding("invalid", "invalid");
    reference["spec"]["paramRef"] = json!({"name": "one", "selector": {}, "parameterNotFoundAction": "Other"});
    let error = create(&api, BINDING, reference).await.unwrap_err();
    assert_eq!(error.code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        error.message.contains("mutually exclusive") && error.message.contains("parameterNotFoundAction"),
        "{error}"
    );
}

#[tokio::test]
async fn missing_params_follow_binding_action_and_failure_policy() {
    for (action, failure, denied) in [("Allow", "Fail", false), ("Deny", "Ignore", false), ("Deny", "Fail", true)] {
        let api = api();
        let mut config = policy(
            "params",
            rules("apps", "deployments"),
            vec![apply("Object{spec: Object.spec{replicas: 4}}")],
        );
        config["spec"]["failurePolicy"] = json!(failure);
        config["spec"]["paramKind"] = json!({"apiVersion": "v1", "kind": "ConfigMap"});
        let mut reference = binding("params", "params");
        reference["spec"]["paramRef"] = json!({"name": "absent", "parameterNotFoundAction": action});
        install(&api, config, reference).await;
        let result = create(&api, DEPLOYMENTS, deployment("target")).await;
        if denied {
            let error = result.unwrap_err();
            assert_eq!(error.code, StatusCode::FORBIDDEN);
            assert_eq!(error.reason, "Forbidden");
            assert!(error.message.contains("no params found"));
        } else {
            assert_eq!(result.unwrap()["spec"]["replicas"], 1);
        }
    }
}

#[tokio::test]
async fn update_reads_old_object_and_merges_lists_with_default_key_values() {
    let api = api();
    let created = create(&api, DEPLOYMENTS, deployment("existing")).await.unwrap();
    let mut rule = rules("apps", "deployments");
    rule["resourceRules"][0]["operations"] = json!(["UPDATE"]);
    let config = policy(
        "update",
        rule,
        vec![apply(
            r#"
        Object{spec: Object.spec{
            replicas: oldObject.spec.replicas + 2,
            template: Object.spec.template{spec: Object.spec.template.spec{containers: [
                Object.spec.template.spec.containers{name: 'web', ports: [
                    Object.spec.template.spec.containers.ports{containerPort: 8080}
                ]}
            ]}}
        }}
    "#,
        )],
    );
    install(&api, config, binding("update", "update")).await;
    let mut submitted = created.clone();
    submitted["metadata"]["annotations"]["changed"] = json!("user");
    submitted["spec"]["template"]["spec"]["containers"][0]["ports"] =
        json!([{"containerPort": 8080, "name": "web"}, {"containerPort": 8080, "protocol": "UDP"}]);
    let path = format!("{DEPLOYMENTS}/existing");
    let updated = request(&api, Method::PUT, &path, "fieldManager=editor", "application/json", submitted)
        .await
        .unwrap();
    assert_eq!(updated["spec"]["replicas"], 3);
    assert_eq!(updated["metadata"]["generation"], 2);
    assert_eq!(
        updated.pointer("/spec/template/spec/containers/0/ports"),
        Some(&json!([
            {"containerPort": 8080, "name": "web", "protocol": "TCP"},
            {"containerPort": 8080, "protocol": "UDP"},
        ]))
    );
    let editor = updated["metadata"]["managedFields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["manager"] == "editor")
        .unwrap();
    assert!(editor.pointer("/fieldsV1/f:spec/f:replicas").is_none());
}

#[tokio::test]
async fn equivalent_rules_evaluate_the_matched_crd_version() {
    let api = api();
    let crds = "/apis/apiextensions.k8s.io/v1/customresourcedefinitions";
    let schema = json!({"openAPIV3Schema": {"type": "object", "properties": {
        "spec": {"type": "object", "properties": {"value": {"type": "string"}}}
    }}});
    create(
        &api,
        crds,
        json!({
            "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
            "metadata": {"name": "widgets.mutation.test"},
            "spec": {"group": "mutation.test", "scope": "Namespaced",
                "names": {"plural": "widgets", "singular": "widget", "kind": "Widget"},
                "versions": [
                    {"name": "v1", "storage": true, "served": true, "schema": schema},
                    {"name": "v2", "storage": false, "served": true, "schema": schema}
                ]
            }
        }),
    )
    .await
    .unwrap();
    let config = policy(
        "widget",
        rules("mutation.test", "widgets"),
        vec![apply(
            r#"
        Object{spec: Object.spec{value: request.resource.version + '/' + request.requestResource.version + '/' + object.apiVersion}}
    "#,
        )],
    );
    let path = "/apis/mutation.test/v2/namespaces/default/widgets";
    let widget = |name: &str| {
        json!({
            "apiVersion": "mutation.test/v2", "kind": "Widget", "metadata": {"name": name}, "spec": {"value": "original"}
        })
    };
    let mut exact = config.clone();
    exact["spec"]["matchConstraints"]["matchPolicy"] = json!("Exact");
    let stored = create(&api, MAP, exact).await.unwrap();
    create(&api, BINDING, binding("widget", "widget")).await.unwrap();
    let unchanged = create(&api, path, widget("exact")).await.unwrap();
    assert_eq!(unchanged["spec"]["value"], "original");
    request(&api, Method::PATCH, &format!("{MAP}/widget"), "", "application/merge-patch+json",
        json!({"metadata": {"resourceVersion": stored["metadata"]["resourceVersion"]}, "spec": {"matchConstraints": {"matchPolicy": "Equivalent"}}})).await.unwrap();
    let changed = create(&api, path, widget("equivalent")).await.unwrap();
    assert_eq!(changed["apiVersion"], "mutation.test/v2");
    assert_eq!(changed["spec"]["value"], "v1/v2/mutation.test/v1");
}

async fn assert_pod_create_denied(api: &Arc<ApiState>, message: &str) {
    let http = create(api, PODS, pod()).await;
    let apply = request(
        api, Method::PATCH, &format!("{PODS}/p"), "fieldManager=author",
        "application/apply-patch+yaml", pod(),
    ).await;
    let controller = api.create_object("", "pods", Some("default"), pod());
    for result in [http, apply, controller] {
        let error = result.unwrap_err();
        assert_eq!(error.code, StatusCode::FORBIDDEN, "{error}");
        assert!(error.message.contains(message), "{error}");
    }
    assert!(api.get_object("", "pods", "default", "p").is_none());
}

#[tokio::test]
async fn pod_create_enforces_limit_range_after_policy_injects_sidecar() {
    let api = api();
    create(&api, "/api/v1/namespaces/default/limitranges", json!({
        "metadata": {"name": "cpu"},
        "spec": {"limits": [{"type": "Container", "default": {"cpu": "200m"}, "max": {"cpu": "500m"}}]},
    })).await.unwrap();
    let config = policy(
        "inject",
        rules("", "pods"),
        vec![apply(r#"Object{spec: Object.spec{containers: [
            Object.spec.containers{name: 'sidecar', image: 'nginx',
                resources: Object.spec.containers.resources{limits: {'cpu': '1'}}}
        ]}}"#)],
    );
    install(&api, config, binding("inject", "inject")).await;

    assert_pod_create_denied(&api, "maximum cpu usage per Container is 500m, but limit is 1").await;
}

#[tokio::test]
async fn resource_claim_quota_uses_the_device_count_after_mutation() -> anyhow::Result<()> {
    use crate::kube::controllers::dra::{CLAIMS, GROUP};

    let mut state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
    state.enable_dra_for_test();
    let api = Arc::new(state);
    create(&api, "/api/v1/namespaces/default/resourcequotas", json!({
        "metadata": {"name": "devices"},
        "spec": {"hard": {"gold.deviceclass.resource.k8s.io/devices": "1"}},
    })).await?;
    let config = policy("size", rules(GROUP, CLAIMS), vec![json_patch(
        "[JSONPatch{op: 'replace', path: '/spec/devices/requests/0/exactly/count', value: object.metadata.name == 'grow' ? 2 : 1}]",
    )]);
    install(&api, config, binding("size", "size")).await;
    let claims = "/apis/resource.k8s.io/v1/namespaces/default/resourceclaims";
    let claim = |name, count| json!({
        "metadata": {"name": name},
        "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gold", "count": count}}]}},
    });
    let denied = create(&api, claims, claim("grow", 1)).await.expect_err("mutation exceeds the device quota");
    assert!(denied.is_forbidden() && denied.message.contains("gold.deviceclass.resource.k8s.io/devices=2"), "{denied}");
    assert!(api.get_object(GROUP, CLAIMS, "default", "grow").is_none());
    let accepted = create(&api, claims, claim("shrink", 2)).await?;
    assert_eq!(accepted["spec"]["devices"]["requests"][0]["exactly"]["count"], 1);
    Ok(())
}

#[tokio::test]
async fn pod_create_counts_defaulted_sidecar_resources_against_quota() {
    let api = api();
    create(&api, "/api/v1/namespaces/default/limitranges", json!({
        "metadata": {"name": "defaults"},
        "spec": {"limits": [{"type": "Container", "default": {"cpu": "100m"}}]},
    })).await.unwrap();
    let quota = "/api/v1/namespaces/default/resourcequotas";
    create(&api, quota, json!({
        "metadata": {"name": "cpu"},
        "spec": {"hard": {"requests.cpu": "150m"}},
    })).await.unwrap();
    let mut config = policy(
        "inject",
        rules("", "pods"),
        vec![apply(r#"Object{spec: Object.spec{containers: [
            Object.spec.containers{name: 'sidecar', image: 'nginx'}
        ]}}"#)],
    );
    config["spec"]["matchConditions"] = json!([{
        "name": "original-container-defaulted",
        "expression": "object.spec.containers[0].resources.limits.cpu == '100m'",
    }]);
    install(&api, config, binding("inject", "inject")).await;

    assert_pod_create_denied(&api, "exceeded quota: cpu, requested: requests.cpu=200m").await;
    request(
        &api, Method::PATCH, &format!("{quota}/cpu"), "", "application/merge-patch+json",
        json!({"spec": {"hard": {"requests.cpu": "200m"}}}),
    ).await.unwrap();
    let stored = create(&api, PODS, pod()).await.unwrap();
    let sidecar = stored["spec"]["containers"].as_array().unwrap().iter()
        .find(|container| container["name"] == "sidecar").unwrap();
    assert_eq!(sidecar["resources"], json!({"requests": {"cpu": "100m"}, "limits": {"cpu": "100m"}}));
}

#[tokio::test]
async fn pod_create_enforces_namespace_security_after_policy_injects_sidecar() {
    let api = api();
    request(
        &api, Method::PATCH, "/api/v1/namespaces/default", "", "application/merge-patch+json",
        json!({"metadata": {"labels": {"pod-security.kubernetes.io/enforce": "baseline"}}}),
    ).await.unwrap();
    let config = policy(
        "inject",
        rules("", "pods"),
        vec![apply(r#"Object{spec: Object.spec{containers: [
            Object.spec.containers{name: 'sidecar', image: 'nginx',
                securityContext: Object.spec.containers.securityContext{privileged: true}}
        ]}}"#)],
    );
    install(&api, config, binding("inject", "inject")).await;

    assert_pod_create_denied(&api, "violates PodSecurity \"baseline:latest\": privileged").await;
}

#[tokio::test]
async fn controller_writes_use_mutating_policies_without_claiming_fields() {
    let api = api();
    let config = policy(
        "controller",
        rules("", "configmaps"),
        vec![apply(
            r#"
        Object{metadata: Object.metadata{annotations: {'actor': request.userInfo.username}}}
    "#,
        )],
    );
    install(&api, config, binding("controller", "controller")).await;
    let stored = api
        .create_object(
            "",
            "configmaps",
            Some("default"),
            json!({"metadata": {"name": "controller"}, "data": {"hello": "world"}}),
        )
        .unwrap();
    assert_eq!(stored["metadata"]["annotations"]["actor"], "system:kube-controller-manager");
    assert!(!stored["metadata"]["managedFields"].to_string().contains("f:actor"));
}
