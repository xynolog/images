# The image one of Protocol's service conformance suites runs in: the image
# of the service the suite holds, so the service runs in exactly what ships,
# with the suite's harness, the Rust services the suites start beside it and
# the broker's nats-server. scripts/test-service-suites.sh builds one for each
# suite it runs, from the repository root, once the images are built, and
# once the harness for the service image's Alpine release (harness.Dockerfile,
# beside this one) is exported to .local/service-suites/harness-<release>.
# Nothing publishes it.
#
# Each service's image is the tag build-session.sh gives it
# (scripts/local-image.sh), and the broker's is the image the launcher runs
# (cli's nats-image.sh). There is no default: without one a FROM names no
# image.
ARG SERVICE_IMAGE
ARG GATEWAY_IMAGE
ARG ARCHIVIST_IMAGE
ARG DISPATCHER_IMAGE
ARG NATS_IMAGE
FROM ${GATEWAY_IMAGE} AS gateway
FROM ${ARCHIVIST_IMAGE} AS archivist
FROM ${DISPATCHER_IMAGE} AS dispatcher
FROM ${NATS_IMAGE} AS nats

FROM ${SERVICE_IMAGE}
USER root
# git, which the Archivist's staging driver runs and the suites' knowledge
# bases are checkouts of; GMP, which the harness links.
RUN apk add --no-cache git gmp
# Each Rust service's binary is static, so it runs here as in its own image,
# and is where its own image keeps it: the program its image's CMD names
# (scripts/image_command.py), from which the implementations file names it
# too. In the service's own image, its binary is copied over itself.
ARG GATEWAY_PROGRAM
ARG ARCHIVIST_PROGRAM
ARG DISPATCHER_PROGRAM
COPY --from=gateway ${GATEWAY_PROGRAM} ${GATEWAY_PROGRAM}
COPY --from=archivist ${ARCHIVIST_PROGRAM} ${ARCHIVIST_PROGRAM}
COPY --from=dispatcher ${DISPATCHER_PROGRAM} ${DISPATCHER_PROGRAM}
# The broker the gateway's, the dispatcher's and the Archivist's suites start
# from PATH. It is static too.
COPY --from=nats /usr/local/bin/nats-server /usr/local/bin/
# The harness built on this image's Alpine release.
ARG ALPINE_RELEASE
COPY .local/service-suites/harness-${ALPINE_RELEASE}/xynolog-conformance /usr/local/bin/
# A library the harness links that this image lacks fails the build here, by
# its name, and not the run.
RUN out="$(ldd /usr/local/bin/xynolog-conformance 2>&1)"; echo "$out"; ! echo "$out" | grep -q Error
# The implementations file (scripts/service-suites-implementations.py), and
# Protocol's tree at the commit the SDK bundle was built from, from whose root
# the harness runs.
COPY .local/service-suites/implementations.json /opt/xynolog/service-suites/
COPY --chown=xynolog:xynolog protocol /opt/xynolog/protocol
WORKDIR /opt/xynolog/protocol
USER xynolog
