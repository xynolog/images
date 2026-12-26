# What the Smelter's image is built FROM: shared/runtime/Dockerfile's
# packages, and what the Smelter runs with, each as Alpine packages it. Built
# once, as that file says.
#
#   libgcc                  the GCC runtime (libgcc_s.so.1), which a binary
#                           linked against musl dynamically unwinds through.
#   tesseract-ocr           the `tesseract` program, which the Smelter runs
#                           once for each image of a page that has no text of
#                           its own (packages/rust/tesseract). It is found on
#                           the path.
#   tesseract-ocr-data-eng  the English data the program is run with. The
#                           program finds it where Alpine installs it, and
#                           reading a page reaches no network.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk upgrade --no-cache && apk add --no-cache tini libgcc tesseract-ocr tesseract-ocr-data-eng
