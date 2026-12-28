# Use a clean build context containing only the verified, static Linux release.
FROM scratch
COPY --chmod=0555 agentgateway /agentgateway
USER 65532:65532
ENTRYPOINT ["/agentgateway"]
