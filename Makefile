.DEFAULT_GOAL := build

# Each image by the language of the SDK it builds against: the one place the
# groups are written (scripts/image-groups.sh reads them). The Rust images share
# the Rust workspace's toolchain and recipe; the Python images, the shared Python
# packages.
RUST_IMAGES := gateway archivist dispatcher smelter weaver
TYPESCRIPT_IMAGES := browser
PYTHON_IMAGES := librarian worker
IMAGE_NAMES := $(RUST_IMAGES) $(TYPESCRIPT_IMAGES) $(PYTHON_IMAGES)

.PHONY: help build shared clean $(IMAGE_NAMES) test-rust test-python test-browser check-e2e test-service-suites test-qdrant-live test-bolt-live test-neo4j-live test-janusgraph-live test-ollama-live stack-up e2e stack-down smoke

# `make help` prints the `##` lines below, in order (build-tools/make-help.awk).
##@ Xynolog Images: make [target] [VARIABLE=value ...]
##@ Variables
## CONTAINER_RUNTIME=name: container|docker|podman; else the first to respond
CONTAINER_RUNTIME ?=
## SDK_REPO=path: The SDK checkout that builds and resolves artifacts when SDK_ARTIFACTS is unset
SDK_REPO ?= ../sdk
## SDK_ARTIFACTS=path: Use and verify this SDK artifact bundle instead
## SMOKE_TAG=tag: The image tag stack-up and smoke run
SMOKE_TAG ?= local
## E2E_SCRIPT=name: The E2E npm script
E2E_SCRIPT ?= test:ci
## E2E_MODEL=id: The E2E KB's model; else the one init picks
E2E_MODEL ?=
## E2E_ARGS=words: Extra Playwright arguments, after --
E2E_ARGS ?=
## XYNOLOG=path: The xynolog executable; else the one on PATH
XYNOLOG ?=
export CONTAINER_RUNTIME SDK_REPO XYNOLOG

help:
	@awk -v list="$(IMAGE_NAMES)" -f build-tools/make-help.awk Makefile Makefile

##@ Build locally (images are not pushed)
## build: Every image
build: shared
	@./scripts/build-session.sh all

## shared: The shared Python distributions the Python images install, built under the XDG cache's xynolog-images/local/python/packages and staged at .local/shared-python-packages
shared:
	@./scripts/build-shared-python.sh

## <image>: One image: <list>
$(IMAGE_NAMES):
	@./scripts/build-session.sh "$@"

$(PYTHON_IMAGES): shared

##@ Test
## test-rust: The Rust workspace's format, lints, tests and dependency boundaries, in its toolchain's container
test-rust:
	@./scripts/test-rust.sh

## test-python: Each Python project's type checks, lints, format and tests, in a container of the SDK wheel's oldest Python
test-python:
	@./scripts/test-python.sh

## test-browser: The Browser's tests, the type checks of its sources and tests, and stylelint over its CSS, in its build container
test-browser:
	@./scripts/test-browser.sh

## check-e2e: E2E's specs, fixtures and scripts type-check against the SDK bundle and are in Prettier's format, in a Node container
check-e2e:
	@./scripts/check-e2e.sh

## test-service-suites: Protocol's conformance suites for the smelter, gateway, dispatcher, archivist, weaver, worker and librarian images, each in a test image built FROM its service's, beside the broker and the stores it needs (Docker)
test-service-suites:
	@./scripts/test-service-suites.sh

## test-qdrant-live: The Rust Qdrant store's and reader's live leg (vectors-drivers' examples/qdrant_live.rs), in its toolchain's container, against a Qdrant of the run's own, the image the launcher runs (Docker)
test-qdrant-live:
	@./scripts/test-qdrant-live.sh

## test-bolt-live: The Bolt client's live leg (packages/rust/bolt's examples/bolt_live.rs), in its toolchain's container, against a Neo4j of the run's own, the image the launcher runs, over plain Bolt and TLS (Docker)
test-bolt-live:
	@./scripts/test-bolt-live.sh

## test-neo4j-live: The live legs of the graph's Neo4j store and readers (graph-drivers' examples/neo4j_live.rs over Bolt and the Query API, then shared/python/graph's tests/neo4j_live.py), each against a Neo4j of its own, the image the launcher runs (Docker)
test-neo4j-live:
	@./scripts/test-neo4j-live.sh

## test-janusgraph-live: The graph's JanusGraph store's live leg (graph-drivers' examples/janusgraph_live.rs), against two JanusGraphs of its own, the image the script pins by its digest, serving Gremlin over HTTP (Docker)
test-janusgraph-live:
	@./scripts/test-janusgraph-live.sh

## test-ollama-live: The Ollama driver's live leg (inference-drivers' examples/ollama_live.rs), in its toolchain's container, against an Ollama of the run's own, the image and the model the launcher runs; it pulls about 3.5 GB (Docker)
test-ollama-live:
	@./scripts/test-ollama-live.sh

##@ Stack and E2E
## stack-up: Boot and check the SMOKE_TAG images, and leave them up
stack-up:
	@./tests/stack/smoke-stack.sh up "$(SMOKE_TAG)"

## e2e: Run E2E_SCRIPT against a fresh KB beside the stack
e2e:
	@./tests/stack/smoke-stack.sh e2e --script "$(E2E_SCRIPT)" $(if $(strip $(E2E_MODEL)),--model "$(E2E_MODEL)") $(if $(strip $(E2E_ARGS)),-- $(E2E_ARGS))

## stack-down: Stop the stack and remove failed E2E KBs
stack-down:
	@./tests/stack/smoke-stack.sh down

# A standalone `make e2e` leaves a failed KB for inspection. This combined
# target is the self-cleaning stack smoke flow and always attempts teardown.
## smoke: stack-up, e2e and stack-down, tearing down whatever e2e did
smoke:
	@status=0; down_status=0; \
	./tests/stack/smoke-stack.sh up "$(SMOKE_TAG)" || status=$$?; \
	if [ $$status -eq 0 ]; then \
	  ./tests/stack/smoke-stack.sh e2e --script "$(E2E_SCRIPT)" $(if $(strip $(E2E_MODEL)),--model "$(E2E_MODEL)") $(if $(strip $(E2E_ARGS)),-- $(E2E_ARGS)) || status=$$?; \
	fi; \
	./tests/stack/smoke-stack.sh down || down_status=$$?; \
	if [ $$status -ne 0 ]; then exit $$status; else exit $$down_status; fi

##@ Clean
## clean: Remove local image tags and shared-package distributions; keep staged SDK artifacts
clean:
	@./scripts/clean.sh
