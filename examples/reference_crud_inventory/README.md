# Authenticated CRUD reference service (#825)

A reusable service for release qualification. It combines:

- an annotation-driven REST API;
- OIDC bearer-token authorization against an **independent identity provider** (Keycloak);
- PostgreSQL with a declarative schema changelog;
- transactions with rollback;
- request validation;
- graceful shutdown.

## API

Every `/api` route needs an access token with the realm role `api-user` (`@OIDCRolesAllowed`).

| Request | Result |
|---|---|
| `GET /health` | 200 `"ok"` (no auth) |
| `GET /api/items` | 200, all items |
| `GET /api/items/:id` | 200, or 404 |
| `POST /api/items` `{"sku","name","stock"}` | 201 with the item; 409 if the sku exists |
| `POST /api/items/batch` `{"items":[...]}` | 201 `{"created":n}`; 409 and **nothing** stored if any sku exists |
| `PUT /api/items/:id/stock` `{"delta":n}` | 200; 409 if stock would go negative (the write is rolled back) |
| `DELETE /api/items/:id` | 204, or 404 |

Requests are rejected before any handler runs:

- 401 without a token, or with an invalid one (bad signature, issuer, audience or expiry);
- 403 with a valid token that lacks `api-user`;
- 400 for a body that fails validation (`@Length`/`@Range`, missing fields, not JSON) or a malformed path
  parameter.

Service failures map to 404 or 409 with `{"error": "..."}`.

## Start (clean checkout, test-only credentials)

```sh
# identity provider: realm tinox-demo, client tinox-api, alice (api-user) / bob (no role)
docker run -d --rm --name inventory-kc -p 8080:8080 -e KEYCLOAK_ADMIN=admin -e KEYCLOAK_ADMIN_PASSWORD=admin \
  -v "$PWD/examples/keycloak_oidc_api/keycloak/realm-export.json:/opt/keycloak/data/import/realm-export.json:ro" \
  quay.io/keycloak/keycloak:25.0 start-dev --import-realm
docker run -d --rm --name inventory-pg -p 5432:5432 \
  -e POSTGRES_USER=tinox -e POSTGRES_PASSWORD=tinox -e POSTGRES_DB=inventory postgres:16-alpine

cd examples/reference_crud_inventory
tinox install
export OIDC_ISSUER=http://localhost:8080/realms/tinox-demo
export OIDC_JWKS_URI=$OIDC_ISSUER/protocol/openid-connect/certs
export OIDC_AUDIENCE=tinox-api
TINOX_PORT=8095 tinox run Main.tnx        # migrates the schema, prints "listening 8095"

TOKEN=$(curl -s -d grant_type=password -d client_id=tinox-api -d username=alice -d password=alice-pw \
  $OIDC_ISSUER/protocol/openid-connect/token | python3 -c 'import json,sys;print(json.load(sys.stdin)["access_token"])')
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"sku":"a-1","name":"Anvil","stock":10}' localhost:8095/api/items
psql postgres://tinox:tinox@localhost:5432/inventory -c 'SELECT * FROM items'
kill -TERM <pid>                          # graceful shutdown: drains requests, closes the pool, exit 0

docker rm -f inventory-kc inventory-pg    # cleanup
```

## Automated qualification

`cargo test --release -p tinox --test reference_crud_inventory` starts its own Keycloak and PostgreSQL.
It drives the service with `curl` as an independent client and verifies every persisted effect with `psql`,
never through the service's own answers.

1. Login: password grant at Keycloak for alice and bob.
2. Authentication and authorization denial:
   - 401 without a token, with a forged signature, or with swapped claims;
   - 403 for bob, whose denied write leaves no row.
3. Valid CRUD, checked row by row.
4. Invalid input: 400, and the row count is unchanged.
5. Rollback:
   - a duplicate sku returns 409;
   - an over-shipment is written, rejected and rolled back, and the stock is unchanged;
   - a batch containing a duplicate stores none of its items.
6. Graceful shutdown: exit 0 and no client connections left in `pg_stat_activity`.

## Upgrade and rollback

The test runs on one database through three deployments:

1. **v1**, the pinned published packages (`http_server` 1.2.15, `json` 1.1.13, `rest` 1.1.13,
   `db` 1.2.14, compiler 2.9.11).
2. **Upgrade**: workspace sources of the next release, plus a new changeSet 2 (`addColumn items.note`).
   `migrate_on_startup` applies it, and data written by v1 is still served.
3. **Rollback**: stop the service, run `tinox db rollback --count 1` (removes `note`, keeps the data), then
   redeploy the v1 build. All data from both earlier deployments is still there, and the full contract passes
   again.

Upgrade steps:

1. Set the new `compiler` and package versions from `docs/supported-stack.toml`, add the new changeSets,
   then run `tinox install` and rebuild.
2. Stop the old process with SIGTERM and start the new one; it migrates on startup.

Rollback steps:

1. Stop the new process.
2. Run `tinox db rollback --count N`, or `--tag v1` because changeSet 1 is tagged `v1`, from the new build's
   project directory, which has the newer changelog.
3. Start the previous build.

Recovery after a crash: start the service again. Committed transactions are durable, and in-flight ones were
rolled back by PostgreSQL. Packages are pinned to their compiler, so the path from the previous release's
package set is exercised by the release lanes (#830) with that release's compiler.
