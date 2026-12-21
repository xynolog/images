# The Alpine packages the service suites' test images add to the services'
# images (Dockerfile, beside this one), as a repository of package files that
# apk installs from with no network: git, and GMP, which the harness links, for
# every suite, and what the Smelter runs with, for the Librarian's. One that is
# missing here fails the test image's build, by its name.
#
# ci-images.json builds it once for each change of the base's digest or of
# shared/runtime/alpine-packages.date, as it does the runtime images these are
# installed on, so both are of one day.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE} AS fetched
# apk looks for each package under the machine's architecture, so the index
# says so of those Alpine builds for every one.
RUN architecture="$(apk --print-arch)" && \
    mkdir -p "/packages/$architecture" && \
    apk fetch --no-cache --recursive --output "/packages/$architecture" \
      git gmp libgcc tesseract-ocr tesseract-ocr-data-eng && \
    apk index --rewrite-arch "$architecture" \
      --output "/packages/$architecture/APKINDEX.tar.gz" "/packages/$architecture"/*.apk

FROM scratch
COPY --from=fetched /packages /packages
