#!/usr/bin/env bash
# Sourced by the runtime and Kubernetes reference fixtures after defining kn.
runtime_peer_start() {
  local node=$1 image=$2
  kn wait --for=create serviceaccount/default --timeout=30s
  kn apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: peer}
spec:
  nodeName: $node
  terminationGracePeriodSeconds: 2
  containers:
    - name: peer
      image: $image
      imagePullPolicy: Always
      command:
        - sh
        - -ec
        - |
          echo runtime-peer-started
          touch /tmp/started /tmp/ready
          while sleep 1; do echo runtime-peer-follow; done
      lifecycle:
        postStart:
          exec: {command: [touch, /tmp/hook-started]}
      startupProbe:
        exec: {command: [test, -f, /tmp/hook-started]}
        periodSeconds: 2
        timeoutSeconds: 3
        failureThreshold: 15
      livenessProbe:
        exec: {command: [test, -f, /tmp/started]}
        periodSeconds: 1
        timeoutSeconds: 3
        failureThreshold: 1
      readinessProbe:
        exec:
          command: [sh, -ec, 'if test -f /tmp/probe-slow; then sleep 10; fi; test -f /tmp/ready']
        periodSeconds: 1
        timeoutSeconds: 3
        failureThreshold: 1
YAML
  kn wait --for=condition=Ready pod/peer --timeout=180s
}

runtime_peer_identity() {
  kn get pod peer -o jsonpath='{.metadata.uid}{" "}{.status.containerStatuses[0].containerID}{" "}{.status.containerStatuses[0].restartCount}'
}

runtime_peer_readiness() {
  local before after
  before=$(runtime_peer_identity)
  kn exec peer -- test -f /tmp/hook-started
  kn exec peer -- rm /tmp/ready
  kn wait --for=condition=Ready=false pod/peer --timeout=30s
  kn exec peer -- touch /tmp/ready
  kn wait --for=condition=Ready pod/peer --timeout=30s

  kn exec peer -- touch /tmp/probe-slow
  kn wait --for=condition=Ready=false pod/peer --timeout=30s
  kn exec peer -- test -f /tmp/ready
  kn exec peer -- rm /tmp/probe-slow
  kn wait --for=condition=Ready pod/peer --timeout=30s
  after=$(runtime_peer_identity)
  [[ "$after" == "$before" ]]
}
