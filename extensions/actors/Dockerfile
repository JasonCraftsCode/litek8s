# Build from extensions/actors with the matching static musl artifact.
# The CI release job records the source, architecture and artifact checksum.
FROM scratch
ARG TARGETARCH
COPY --chmod=0555 dist/litek8s-actors-linux-${TARGETARCH} /litek8s-actors
USER 65532:65532
ENTRYPOINT ["/litek8s-actors"]
