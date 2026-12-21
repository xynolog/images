# The Ollama scripts/test-ollama-live.sh holds the driver against: the program
# of the launcher's Ollama, which cli's ollama-image.sh names by digest, and
# what it runs a model on a CPU with. ci-images.json builds it once for each
# version the cli submodule pins.
#
# The official image carries NVIDIA's libraries, which are not ours to pass
# on, and which are nearly all of its size. So each file is copied by its
# name, and one a later version adds is not. A library the program comes to
# need stops the build, at the last step.
ARG OLLAMA_IMAGE
ARG DEBIAN_IMAGE

FROM ${OLLAMA_IMAGE} AS official
# The licences are of what is copied: Ollama and the Go modules in it
# (GO_LICENSE), and llama.cpp and what it includes.
RUN mkdir -p /kept/bin /kept/lib/ollama && \
    cp -a /usr/bin/ollama /kept/bin/ && \
    cd /usr/lib/ollama && \
    cp -a GO_LICENSE LLAMA_CPP_LICENSE LLAMA_CPP_VENDORS_LICENSE CPP_HTTPLIB_LICENSE \
      llama-server libllama-server-impl.so \
      libllama-common.so.* libllama.so.* libmtmd.so.* \
      libggml.so.* libggml-base.so.* libggml-cpu-*.so \
      /kept/lib/ollama/

FROM ${DEBIAN_IMAGE}
RUN apt-get update -qq && \
    apt-get install -y -qq --no-install-recommends ca-certificates libstdc++6 && \
    rm -rf /var/lib/apt/lists/*
COPY --from=official /kept/ /usr/
RUN needs="$(ldd /usr/bin/ollama /usr/lib/ollama/llama-server /usr/lib/ollama/*.so*)" && \
    ! echo "$needs" | grep "not found"
ENV OLLAMA_HOST=0.0.0.0:11434
EXPOSE 11434
ENTRYPOINT ["/usr/bin/ollama"]
CMD ["serve"]
