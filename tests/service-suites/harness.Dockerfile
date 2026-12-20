# Protocol's conformance harness (conformance/ocaml), built for the service
# suites' test images (Dockerfile, beside this one), each of which is its
# service's image: on the Alpine release that image carries, whose C library
# is musl. The OCaml toolchain's image is Debian's, whose binaries link glibc.
# scripts/build-service-suites-harness.sh reads the release from the image each
# service's is built FROM, builds this from the repository root once for each release, and
# exports the last stage, the harness alone, to
# .local/service-suites/harness-<release>.
#
# There is no default: without the release, the FROM names no image.
ARG ALPINE_RELEASE

# opam builds dune at the pins build-tools/ocaml/toolchain.json states, with
# the compiler it states. dune then builds the harness's locked packages, the
# compiler the lock names among them, fetching each archive as Protocol's own
# build does (its curlrc).
FROM alpine:${ALPINE_RELEASE} AS harness
RUN apk add --no-cache opam jq build-base bash git curl tar bzip2 xz unzip patch rsync perl gmp-dev pkgconf linux-headers
ENV OPAMROOT=/opt/opam OPAMROOTISOK=1 OPAMYES=1 OPAMCOLOR=never
COPY build-tools/ocaml/toolchain.json /tmp/toolchain.json
RUN opam init --bare --disable-sandboxing --no-setup default \
      "git+https://github.com/ocaml/opam-repository.git#$(jq -r .opamRepository /tmp/toolchain.json)" && \
    opam switch create harness "ocaml-base-compiler.$(jq -r .ocaml /tmp/toolchain.json)" && \
    opam install --switch harness "dune.$(jq -r .dune /tmp/toolchain.json)"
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
