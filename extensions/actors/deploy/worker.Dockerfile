# Use a separate build context containing only reviewed runtime files.
ARG PI_RUNTIME=scratch
FROM scratch AS inventory
COPY --chmod=0555 litek8s-actors /litek8s-actors
COPY --chmod=0444 worker.json gateway-ca.pem /etc/actors/
USER 65532:65532
ENTRYPOINT ["/litek8s-actors"]

FROM inventory AS rig
COPY --chmod=0555 actors-rig-worker /opt/actors/actors-rig-worker

FROM inventory AS goose-managed
COPY --chmod=0555 actors-goose-worker /opt/actors/actors-goose-worker

# Pin a minimal runtime with the shared libraries required by Node.
FROM ${PI_RUNTIME} AS pi
COPY --from=inventory /litek8s-actors /litek8s-actors
COPY --from=inventory /etc/actors/ /etc/actors/
COPY --chmod=0555 node /opt/actors/node
COPY sdk/ /opt/actors/sdk/
USER 65532:65532
ENTRYPOINT ["/litek8s-actors"]
