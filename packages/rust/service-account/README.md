# xynolog-service-account

A service's own account at its knowledge base's issuer, read from the
environment as the launcher hands it over.

**Not published.** It is a crate of this workspace, built into each service
that proves its account with a secret: the [gateway](../../../gateway/README.md),
the [dispatcher](../../../dispatcher/README.md), the
[Archivist](../../../archivist/README.md), the
[Smelter](../../../smelter/README.md) and the
[Weaver](../../../weaver/README.md).

`service_account` answers the client id and the secret, from
`XYNOLOG_OIDC_CLIENT_ID` and `XYNOLOG_OIDC_CLIENT_SECRET`, or refuses to start
the service by the names of those that are missing.

It is apart from [`xynolog-core`](../core/README.md), which the Worker links
too. The Worker proves its accounts with a key and reads neither variable, and
[`check-service-environment.mjs`](../../../scripts/check-service-environment.mjs)
holds each service to reading exactly the variables Protocol's
[table](https://github.com/xynolog/protocol/blob/main/definitions/tables/service_environment/variables.ml)
lists for it, over the source of every crate it links.
