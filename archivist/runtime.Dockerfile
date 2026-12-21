# What the Archivist's image is built FROM: shared/runtime/Dockerfile's
# packages, and git, the Archivist's staging driver's: a knowledge base that
# syncs git has its changes staged with it, and this is the one image that
# runs it. Built once, as that file says.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk upgrade --no-cache && apk add --no-cache tini git
