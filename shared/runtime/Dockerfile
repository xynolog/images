# What the gateway's, the dispatcher's, the Weaver's, the Librarian's and the
# Worker's images are built FROM: Alpine, with its fixes, and tini.
#
# ci-images.json builds it once for each change of what it is made from, the
# base's digest and alpine-packages.date among them, and CI's suites and the
# releases both start from the one image. So no other build asks Alpine's
# mirror, and what ships is what the suites ran. To take a fix Alpine has made
# since, write today's date in alpine-packages.date: every runtime image is
# then built again.
#
# The Archivist's and the Smelter's images have runtime images of their own
# (archivist/runtime.Dockerfile, smelter/runtime.Dockerfile).
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk upgrade --no-cache && apk add --no-cache tini
