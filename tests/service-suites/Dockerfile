# The image one of Protocol's service conformance suites runs in: the image
# of the service the suite holds, so the service runs in exactly what ships,
# with the suite's harness, the Rust services the suites start beside it and
# the broker's nats-server. scripts/run-service-suites.sh builds one for each
# suite it runs, from the repository root, once the images are built, and
# once the harness for the service image's Alpine release (harness.Dockerfile,
# beside this one) is exported to .local/service-suites/harness-<release>.
# Nothing publishes it.
#
# Each service's image is the tag build-session.sh gives it
# (scripts/local-image.sh), the broker's is the image the launcher runs
# (cli's nats-image.sh), and the packages' is built once (packages.Dockerfile,
# beside this one). There is no default: without one a FROM names no image.
#
# A suite's image is the stage `suite`, or, where the suite starts the services
# that write the stores its service reads, `with-writers`, which adds them.
ARG SERVICE_IMAGE
ARG GATEWAY_IMAGE
ARG ARCHIVIST_IMAGE
ARG DISPATCHER_IMAGE
ARG WEAVER_IMAGE
ARG SMELTER_IMAGE
ARG NATS_IMAGE
ARG PACKAGES_IMAGE
FROM ${GATEWAY_IMAGE} AS gateway
FROM ${ARCHIVIST_IMAGE} AS archivist
FROM ${DISPATCHER_IMAGE} AS dispatcher
FROM ${WEAVER_IMAGE} AS weaver
FROM ${SMELTER_IMAGE} AS smelter
FROM ${NATS_IMAGE} AS nats
FROM ${PACKAGES_IMAGE} AS packages

FROM ${SERVICE_IMAGE} AS suite
USER root
# git, which the Archivist's staging driver runs and the suites' knowledge
# bases are checkouts of; GMP, which the harness links. They come from the
# package files packages.Dockerfile, beside this one, holds, with no network,
# and what the service's image has already stays as it is. The files' index is
# our own, so no key of Alpine's signs it.
RUN --network=none --mount=type=bind,from=packages,source=/packages,target=/packages \
    apk add --no-cache --no-network --allow-untrusted --repositories-file /dev/null --repository /packages git gmp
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

# The Weaver and the Smelter, which write the graph and the index a Librarian
# reads. The Weaver's binary is static, as the others are.
FROM suite AS with-writers
USER root
ARG WEAVER_PROGRAM
COPY --from=weaver ${WEAVER_PROGRAM} ${WEAVER_PROGRAM}
# The Smelter's is not: it runs with the packages its image installs, which
# are the ones that image's apk names as asked for, and with PDFium. Its C
# library and those packages are its Alpine release's, so it runs on an image
# of that release alone.
COPY --from=smelter /etc/alpine-release /etc/apk/world /tmp/smelter/
RUN --network=none --mount=type=bind,from=packages,source=/packages,target=/packages \
    smelter="$(cut -d. -f1,2 /tmp/smelter/alpine-release)"; here="$(cut -d. -f1,2 /etc/alpine-release)"; \
    [ "$smelter" = "$here" ] || { echo "The Smelter's image is on Alpine $smelter and this one on $here" >&2; exit 1; }; \
    xargs apk add --no-cache --no-network --allow-untrusted --repositories-file /dev/null --repository /packages < /tmp/smelter/world && rm -r /tmp/smelter
COPY --from=smelter /opt/pdfium /opt/pdfium
# A link, as in the Smelter's image: the Smelter reads PDFium's VERSION beside
# the library the link leads to, and COPY would copy that library in its place.
RUN ln -s /opt/pdfium/lib/libpdfium.so /usr/lib/libpdfium.so
ARG SMELTER_PROGRAM
COPY --from=smelter ${SMELTER_PROGRAM} ${SMELTER_PROGRAM}
RUN out="$(ldd ${SMELTER_PROGRAM} 2>&1)"; echo "$out"; ! echo "$out" | grep -q Error
USER xynolog
