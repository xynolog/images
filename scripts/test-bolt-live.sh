#!/usr/bin/env bash
# test-bolt-live.sh — the Bolt client held against a real Neo4j
# (`make test-bolt-live`): packages/rust/bolt's examples/bolt_live.rs, run
# against the launcher's Neo4j, over plain Bolt and over TLS.
#
# 1. The run's certificates, made in the toolchain's container
#    (rust:<channel>-bookworm) on a volume of the run's own: a certificate
#    authority, and Bolt's certificate, which it signs, for the Neo4j's
#    container name, the host the example reaches.
# 2. The Neo4j: the image cli's neo4j-image.sh prints at the commit the cli
#    submodule pins, in the memory the launcher's row for it gives it
#    (scripts/launcher-memory.sh), with a password made for the run
#    (NEO4J_AUTH) and a default database of the run's own
#    (NEO4J_initial_dbms_default__database), as the launcher runs one, on a
#    network of the run's own; and with
#    Bolt's TLS optional, so that one Neo4j answers `bolt` and `bolt+s`, its
#    policy's directory on that volume.
# 3. The example, run in the toolchain's container on that network, once the
#    Neo4j answers on its HTTP port, as the launcher waits for one: on a copy
#    of the checkout, against the SDK's crates from the SDK artifact bundle
#    and the Protocol it was built from, with cargo's registry and target
#    directory under the XDG cache's xynolog-images/rust, as
#    scripts/test-rust.sh builds the workspace. It runs twice: `untrusted`,
#    then, once the run's certificate authority is added to that container's
#    system certificates (update-ca-certificates), `trusted`.
# 4. If the run fails, the Neo4j's log is printed. Both containers, the
#    volume and the network are removed by name when the run ends, however it
#    ends.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-bolt-live.sh runs on Docker, as CI does, and reaches its Neo4j by name on a network of the run's own; the runtime here is $RT" >&2
  exit 2
}
neo4j_image_script=cli/internal/launcher/scripts/neo4j-image.sh
[[ -f "$neo4j_image_script" ]] || {
  echo "$neo4j_image_script is not checked out: git submodule update --init cli" >&2
  exit 2
}
RUST_TOOLCHAIN="$(packages/rust/scripts/rust-toolchain.sh)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

network="xynolog-bolt-live-$$"
certificates="xynolog-bolt-live-certificates-$$"
neo4j="xynolog-bolt-live-neo4j-$$"
cargo="xynolog-bolt-live-cargo-$$"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
remove() {
  local status=$?
  if [[ $status -ne 0 ]]; then
    echo "The Neo4j's log:" >&2
    docker logs --tail 200 "$neo4j" >&2 2>&1 || true
  fi
  docker rm --force "$cargo" >/dev/null 2>&1 || true
  docker rm --force "$neo4j" >/dev/null 2>&1 || true
  docker volume rm "$certificates" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf "$cargo_local"
}
trap remove EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target"

neo4j_image="$(sh "$neo4j_image_script")"
neo4j_memory="$(scripts/launcher-memory.sh graph neo4j)"
echo "Neo4j: $neo4j_image, in $neo4j_memory"
password="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
database=bolt-live
docker network create "$network" >/dev/null
docker volume create "$certificates" >/dev/null

# The certificate authority (CA:TRUE), and Bolt's certificate it signs: for
# the Neo4j's name alone, for a server's authentication, its key PKCS #8 as
# Neo4j's SSL framework reads one. Both last a day. The policy's trusted and
# revoked directories are there, as Neo4j requires, and empty: no client
# presents a certificate. Every file is readable by any user, so by the one
# the Neo4j image runs Neo4j as.
docker run --rm --volume "$certificates:/certificates" \
  "rust:$RUST_TOOLCHAIN-bookworm" \
  bash -euc '
    host="$1"
    cd /certificates
    mkdir -p authority bolt/trusted bolt/revoked
    cat >/tmp/request.cnf <<CNF
[req]
distinguished_name = name
x509_extensions = authority
[name]
[authority]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
CNF
    cat >/tmp/bolt.ext <<EXT
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:$host
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
EXT
    openssl req -x509 -new -newkey rsa:2048 -noenc -days 1 -config /tmp/request.cnf \
      -subj "/CN=xynolog-bolt-live certificate authority" \
      -keyout authority/ca.key -out authority/ca.crt
    openssl req -new -newkey rsa:2048 -noenc -config /tmp/request.cnf -subj "/CN=$host" \
      -keyout bolt/private.key -out /tmp/bolt.csr
    openssl x509 -req -in /tmp/bolt.csr -CA authority/ca.crt -CAkey authority/ca.key \
      -set_serial 2 -days 1 -extfile /tmp/bolt.ext -out bolt/public.crt
    chmod -R a+rX authority bolt' \
  bash "$neo4j"

# The launcher's memory for its Neo4j, and its environment: NEO4J_AUTH
# handed from this process's, not written on the command line. Bolt's TLS
# is optional, with the policy's key and certificate at their default names
# (private.key, public.crt), and no client certificate asked for.
NEO4J_AUTH="neo4j/$password" docker run --detach --name "$neo4j" --network "$network" --memory "$neo4j_memory" \
  --volume "$certificates:/certificates:ro" \
  --env NEO4J_ACCEPT_LICENSE_AGREEMENT=yes --env NEO4J_AUTH \
  --env NEO4J_initial_dbms_default__database="$database" \
  --env NEO4J_dbms_ssl_policy_bolt_enabled=true \
  --env NEO4J_dbms_ssl_policy_bolt_base__directory=/certificates/bolt \
  --env NEO4J_dbms_ssl_policy_bolt_client__auth=NONE \
  --env NEO4J_server_bolt_tls__level=OPTIONAL \
  "$neo4j_image" >/dev/null

# The example is told the Neo4j's name, Bolt port, user and database, and
# whether the run's certificate authority is in the container's system
# certificates yet, and is given the password on standard input, as its
# header says. It starts once that Neo4j answers on its HTTP port: within
# three minutes, or the run fails.
docker run --rm --name "$cargo" --network "$network" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$certificates:/certificates:ro" \
  --volume "$cargo_local:/sdk/cargo-local:ro" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target:/target" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "rust:$RUST_TOOLCHAIN-bookworm" \
  bash -euc '
    host="$1" password="$2" database="$3"
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    tries=0
    until curl -fs -o /dev/null "http://$host:7474/"; do
      tries=$((tries + 1))
      if [ "$tries" -ge 180 ]; then
        echo "Neo4j at $host did not answer on its HTTP port within three minutes" >&2
        exit 1
      fi
      sleep 1
    done
    cd /tmp/images/packages/rust
    printf "%s\n" "$password" \
      | cargo run -p xynolog-bolt --example bolt_live --locked -- "$host" 7687 neo4j "$database" untrusted
    cp /certificates/authority/ca.crt /usr/local/share/ca-certificates/xynolog-bolt-live.crt
    update-ca-certificates
    printf "%s\n" "$password" \
      | cargo run -p xynolog-bolt --example bolt_live --locked -- "$host" 7687 neo4j "$database" trusted' \
  bash "$neo4j" "$password" "$database"
