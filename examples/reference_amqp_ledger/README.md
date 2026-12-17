# Idempotent RabbitMQ + PostgreSQL reference workload (#826)

A reusable message workload for release qualification (#828/#829):

- two annotation-driven `@Amqp091Consumer`s share one queue;
- they write to PostgreSQL through a `@Transactional` service;
- the schema comes from a declarative changelog;
- the whole service runs under `@Service`'s lifecycle.

## Messages

Every message on queue `ledger.credits` carries a **message-id** and a text body:

| Body | Meaning |
|---|---|
| `<account> <n>` (n > 0) | credit `n` to `account` |
| `<account> flaky` | fails its first attempt in this process, then credits 1 |
| `<account> slow` | takes 1.5 s, then credits 1 (in-flight work for shutdown tests) |
| anything else, `n <= 0` | permanent failure |

## Policy

- **Acknowledgement:** only after the handler returned normally, i.e. after the credit committed or was found
  to be a duplicate (`docs/message-failure-policy.md`).
- **Retry:** `@MessageFailure(3, 50, "ledger.dlq")`. A failure is retried twice, with 50 ms and then 100 ms
  backoff. After the third failure the original message, with its message-id, goes to `ledger.dlq` and is
  acknowledged.
- **Duplicates:** delivery is at-least-once. `credits.message_id` is `UNIQUE`, and `CreditService.apply` checks
  it inside the transaction, so a repeated message-id is acknowledged without being applied again. This holds
  across restarts and upgrades, because the key is in the database, not in memory.
  - If both consumers race on one id, the second insert fails on the key. That attempt is retried, and the
    retry sees the committed row.
- **Parallelism bound:** each consumer has prefetch 1, so at most **2** credits are in flight. `Ledger` records
  the observed maximum and prints it at shutdown.
- **Broker restart / lost connection:** the consumers report it on stderr and reconnect with backoff (Bug 523).
  A credit that committed but whose ack was lost is redelivered and becomes a duplicate.
- **Shutdown:** SIGTERM stops consuming, lets the in-flight credits finish and acknowledges them, runs
  `@OnStop` (`stopped applied=.. duplicates=.. failures=.. inFlight=0 maxInFlight=..`) and exits 0. A handler
  that fails during shutdown is left unacknowledged, and the broker redelivers it.

## Start, observe, stop

Test-only credentials, disposable containers:

```sh
docker run -d --rm --name ledger-rabbit -p 5672:5672 -p 15672:15672 \
  -e RABBITMQ_DEFAULT_USER=tinox -e RABBITMQ_DEFAULT_PASS=tinox rabbitmq:4-management
docker run -d --rm --name ledger-pg -p 5432:5432 \
  -e POSTGRES_USER=tinox -e POSTGRES_PASSWORD=tinox -e POSTGRES_DB=ledger postgres:16-alpine
# queues (durable)
curl -u tinox:tinox -X PUT -H 'content-type: application/json' -d '{"durable":true}' \
  http://localhost:15672/api/queues/%2F/ledger.credits
curl -u tinox:tinox -X PUT -H 'content-type: application/json' -d '{"durable":true}' \
  http://localhost:15672/api/queues/%2F/ledger.dlq

cd examples/reference_amqp_ledger
tinox install
tinox run Main.tnx               # migrates the schema, then prints "ready"
# publish one credit
curl -u tinox:tinox -H 'content-type: application/json' http://localhost:15672/api/exchanges/%2F/amq.default/publish \
  -d '{"properties":{"message_id":"c1","delivery_mode":2},"routing_key":"ledger.credits","payload":"acct-1 5","payload_encoding":"string"}'
psql postgres://tinox:tinox@localhost:5432/ledger -c 'SELECT account, sum(amount) FROM credits GROUP BY account'
kill -TERM <pid>                 # graceful shutdown

docker rm -f ledger-rabbit ledger-pg   # cleanup
```

## Automated qualification

`cargo test --release -p tinox --test reference_amqp_ledger -- --nocapture` uses its own disposable RabbitMQ
and PostgreSQL. The independent publisher is the management HTTP API, which sends persistent messages with
message-ids. The independent observers are `rabbitmqctl` (queue depths) and `psql` (the ledger).

Per round, the publisher sends:

- 120 valid credits;
- 20 duplicate message-ids;
- 5 flaky and 3 poison messages;
- 1 slow credit that is in flight while the broker restarts (`rabbitmqctl stop_app`/`start_app`);
- 2 slow credits in flight at SIGTERM.

The test then reconciles:

- per-account totals and row counts in PostgreSQL, so every logical credit is applied exactly once;
- every valid credit applied once, and the duplicates acknowledged without being applied;
- flaky messages retried, and poison messages attempted exactly 3 times and found in `ledger.dlq` with their
  payload and message-id;
- the in-flight credit redelivered after the broker restart and recognised as a duplicate;
- the parallelism bound (`maxInFlight <= 2`);
- in-flight work drained and acknowledged at shutdown, with empty queues afterwards.

## Upgrade and recovery

The test runs the round twice on the **same** database:

1. with the pinned published packages (`amqp091` 1.4.12, `db` 1.2.14, compiler 2.9.11);
2. after an upgrade to the workspace sources of the next release (`[[overrides]]`).

Between the two, an id applied before the upgrade must still be a duplicate afterwards.

Migration steps for an upgrade:

1. Set the new `compiler` and package versions from `docs/supported-stack.toml`, then run `tinox install` and
   rebuild.
2. Stop the old process with SIGTERM, then start the new one.
3. `migrate_on_startup` applies new changeSets. Already applied ones are skipped through the history table,
   so this round needed none.
4. Messages published while the service is down wait in the durable queue.

Recovery after a crash is the same as a restart. Unacknowledged deliveries are redelivered, and the unique key
turns any already-committed one into a duplicate. Packages are pinned to their compiler, so the path from the
previous release's package set is exercised by the release lanes (#830) with that release's compiler.

## Observations (2026-12-17, x86-64, both rounds)

| Measurement | Value |
|---|---|
| messages per round | 151 published, peak queue depth 89 |
| outcome | 128 applied, 21 duplicates, 14 failed attempts (5 flaky + 3×3 poison), `maxInFlight=2` |
| broker restart | 1 redelivered in-flight credit, recognised as a duplicate |
| threads | 7 idle, 7 at peak and in flight |
| RSS | ~10 MB idle, ~11 MB with two credits in flight |
| shutdown | `inFlight=0`, both in-flight credits committed and acknowledged, exit 0 |
