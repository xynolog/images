# What Protocol's conformance harness is built in for the service suites
# (harness.Dockerfile, beside this one): the Alpine release the services'
# images are built on, whose C library is musl, with opam's switch in it. The
# OCaml toolchain's image is Debian's, whose binaries link glibc.
#
# opam builds dune at the pins build-tools/ocaml/toolchain.json states, with
# the compiler it states. ci-images.json builds this once for each change of
# those or of the release.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk add --no-cache opam jq build-base bash git curl tar bzip2 xz unzip patch rsync perl gmp-dev pkgconf linux-headers
ENV OPAMROOT=/opt/opam OPAMROOTISOK=1 OPAMYES=1 OPAMCOLOR=never
COPY build-tools/ocaml/toolchain.json /tmp/toolchain.json
RUN opam init --bare --disable-sandboxing --no-setup default \
      "git+https://github.com/ocaml/opam-repository.git#$(jq -r .opamRepository /tmp/toolchain.json)" && \
    opam switch create harness "ocaml-base-compiler.$(jq -r .ocaml /tmp/toolchain.json)" && \
    opam install --switch harness "dune.$(jq -r .dune /tmp/toolchain.json)"
