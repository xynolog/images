# Protocol's conformance harness (conformance/ocaml), built for the service
# suites' test images (Dockerfile, beside this one), each of which is its
# service's image, in the toolchain on the Alpine release those are built on
# (harness-toolchain.Dockerfile, beside this one).
# scripts/build-service-suites-harness.sh builds this from the repository root,
# and exports the last stage, the harness alone, to
# .local/service-suites/harness-<release>.
#
# There is no default: without the toolchain, the FROM names no image.
ARG HARNESS_TOOLCHAIN_IMAGE

# dune builds the harness's locked packages, the compiler the lock names among
# them, fetching each archive as Protocol's own build does (its curlrc).
FROM ${HARNESS_TOOLCHAIN_IMAGE} AS harness
COPY protocol/scripts/ocaml-toolchain.curlrc /root/.curlrc
COPY protocol /src/protocol
WORKDIR /src/protocol/conformance/ocaml
# What it links is printed for the run's record. The test image refuses a
# harness it cannot load.
RUN opam exec --switch harness -- dune build --root . ./bin/main.exe && \
    cp _build/default/bin/main.exe /xynolog-conformance && \
    ldd /xynolog-conformance

FROM scratch
COPY --from=harness /xynolog-conformance /
