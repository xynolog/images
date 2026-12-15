# The image Protocol's Smelter conformance suite (conformance/ocaml/smelter)
# runs in: the Smelter's own image, so the Smelter runs in exactly what ships,
# with the suite's harness and the three Rust services the suite starts beside
# it. scripts/test-smelter-suite.sh builds it from the repository root, once
# the four service images are built, and the harness (harness.Dockerfile) is
# exported to .local/smelter-suite/harness. Nothing publishes it.
#
# Each image is the tag build-session.sh gives it (scripts/local-image.sh).
# There is no default: without one a FROM names no image.
ARG SMELTER_IMAGE
ARG GATEWAY_IMAGE
ARG ARCHIVIST_IMAGE
ARG DISPATCHER_IMAGE
FROM ${GATEWAY_IMAGE} AS gateway
FROM ${ARCHIVIST_IMAGE} AS archivist
FROM ${DISPATCHER_IMAGE} AS dispatcher

FROM ${SMELTER_IMAGE}
USER root
# git, which the Archivist's staging driver runs and the suite's knowledge
# bases are checkouts of; GMP, which the harness links.
RUN apk add --no-cache git gmp
# Each binary is static, so it runs here as in its own image, and is where its
# own image keeps it: the program its image's CMD names
# (scripts/image_command.py), from which the implementations file names it too.
ARG GATEWAY_PROGRAM
ARG ARCHIVIST_PROGRAM
ARG DISPATCHER_PROGRAM
COPY --from=gateway ${GATEWAY_PROGRAM} ${GATEWAY_PROGRAM}
COPY --from=archivist ${ARCHIVIST_PROGRAM} ${ARCHIVIST_PROGRAM}
COPY --from=dispatcher ${DISPATCHER_PROGRAM} ${DISPATCHER_PROGRAM}
COPY .local/smelter-suite/harness/xynolog-conformance /usr/local/bin/
# A library the harness links that this image lacks fails the build here, by
# its name, and not the run.
RUN out="$(ldd /usr/local/bin/xynolog-conformance 2>&1)"; echo "$out"; ! echo "$out" | grep -q Error
# The implementations file (scripts/smelter-suite-implementations.py), and
# Protocol's tree at the commit the SDK bundle was built from, from whose root
# the harness runs.
COPY .local/smelter-suite/implementations.json /opt/xynolog/smelter-suite/
COPY --chown=xynolog:xynolog protocol /opt/xynolog/protocol
WORKDIR /opt/xynolog/protocol
USER xynolog
