# Executor scheduling and PostgreSQL pool contention (#822)

This compares direct `spawn` with a bounded executor (`spawn ... on executor`, #551) for three job kinds, and
varies executor workers and PostgreSQL pool size independently. HTTP is not involved: an open-loop submitter
inside the process offers jobs at a fixed rate and records every job. Nothing is dropped.

| Job | What it does |
|---|---|
| `cpu` | 50,000 iterations of integer arithmetic (~0.1 ms) |
| `block` | `sleep_ms(10)`, a controlled blocking case without a database |
| `db` | One `@Transactional` insert that keeps the connection for 5 ms (`sleep_ms(5)` inside the transaction), so pool size bounds throughput |

## Method

- **Offered work.** Jobs are submitted per millisecond tick at the offered rate. Delays count from the **intended**
  send instant, so a submitter that falls behind (thread creation in spawn mode) appears as delay instead of
  quietly lowering the rate.
- **Outcomes.** Each job is one of:
  - **rejected**: the executor queue (4,096) was full, or the task budget (`TINOX_MAX_TASKS`, 4,096) was exhausted
    in spawn mode;
  - **timed out**: the job started more than 250 ms after its intended time and did no work;
  - **completed**.

  Admitted means offered minus rejected. "Completed per offered s" is the number of completed jobs divided by the
  2 s offer window. It equals the throughput only when the work finishes within the window: spawn+database
  completions continue for up to 15 s afterwards, which the end-to-end column shows.
- **Delays.** Start delay is intended submit → job start (queue delay). End-to-end is intended submit → job end,
  including any wait for a pool connection. The deadline is only checked at job start, so time spent waiting on the
  pool is not bounded by it.
- **Pool counters.** `dbPoolStat` was added for this issue: acquisitions, acquisitions that waited, and total and
  longest wait in µs. See SPEC.md.
- **Checks.** Each run checks a checksum of completed work, identical for spawn and executor at equal inputs. After
  every database run, an independent `psql` query requires `count(*)` to equal the completed jobs and `sum(job)` to
  equal the sum of completed job ids. Any mismatch fails the run; none occurred.
- **Setup.**
  - The application was pinned to CPUs 2–5, and PostgreSQL 16.14 (docker) to CPUs 8–11. Both were measured on an
    AMD Ryzen 9 9950X3D running Linux 7.3.8, with tinox 2.9.11 at develop 85bdec63.
  - Every point is a fresh process, 2 s per point, repeated twice. Tables show both repetitions as a range.
  - The time resolution is 1 ms (`now()`).
  - Raw per-job outcomes are in `results/raw/*.txt.gz` and the per-point summary in `results/summary.json`.
    Regenerate the tables with `python3 report.py`.
- **Reproduce.** Run `python3 run.py --out <fresh dir>`, which needs docker and about 7 minutes. `--quick` runs one
  rate per series.

## Results

### cpu

| Config | Pool | Offered/s | Completed per offered s | Rejected | Timed out | Start delay p99 ms | End-to-end p99 ms | Longest pool wait ms |
|---|---|---|---|---|---|---|---|---|
| spawn | – | 5,000 | 5,000 | 0 | 0 | 2 | 2 | – |
| spawn | – | 15,000 | 14,287–15,000 | 0 | 0–1,426 | 171–250 | 171–250 | – |
| spawn | – | 25,000 | 14,238–15,158 | 0 | 19,684–21,523 | 250 | 251 | – |
| spawn | – | 35,000 | 14,435–14,511 | 0 | 40,978–41,130 | 250 | 251 | – |
| spawn | – | 50,000 | 13,654–13,884 | 0 | 72,231–72,693 | 250 | 251 | – |
| executor 2 | – | 5,000 | 5,000 | 0 | 0 | 2 | 2 | – |
| executor 2 | – | 15,000 | 15,000 | 0 | 0 | 3–14 | 3–14 | – |
| executor 2 | – | 25,000 | 17,494–17,526 | 13,456–13,471 | 1,493–1,541 | 250 | 251 | – |
| executor 2 | – | 35,000 | 17,499–17,507 | 33,251–33,254 | 1,735–1,748 | 250 | 251 | – |
| executor 2 | – | 50,000 | 17,484–17,506 | 63,220–63,222 | 1,766–1,813 | 250 | 251 | – |
| executor 4 | – | 5,000 | 5,000 | 0 | 0 | 2 | 2 | – |
| executor 4 | – | 15,000 | 15,000 | 0 | 0 | 2 | 2 | – |
| executor 4 | – | 25,000 | 25,000 | 0 | 0 | 7–8 | 7–8 | – |
| executor 4 | – | 35,000 | 32,794–32,840 | 4,321–4,411 | 0 | 147 | 147 | – |
| executor 4 | – | 50,000 | 32,779–32,879 | 34,242–34,442 | 0 | 148–149 | 148–149 | – |
| executor 8 | – | 5,000 | 5,000 | 0 | 0 | 2 | 2 | – |
| executor 8 | – | 15,000 | 15,000 | 0 | 0 | 2 | 2 | – |
| executor 8 | – | 25,000 | 25,000 | 0 | 0 | 4–5 | 5–6 | – |
| executor 8 | – | 35,000 | 32,930–32,938 | 4,124–4,140 | 0 | 143 | 143 | – |
| executor 8 | – | 50,000 | 32,722–32,876 | 34,249–34,556 | 0 | 143 | 143 | – |
| executor 32 | – | 5,000 | 5,000 | 0 | 0 | 2 | 2 | – |
| executor 32 | – | 15,000 | 15,000 | 0 | 0 | 2 | 3 | – |
| executor 32 | – | 25,000 | 25,000 | 0 | 0 | 3–5 | 4–6 | – |
| executor 32 | – | 35,000 | 32,796–32,802 | 4,396–4,407 | 0 | 150 | 155 | – |
| executor 32 | – | 50,000 | 33,462–33,508 | 32,984–33,077 | 0 | 189–230 | 191–232 | – |

### block

| Config | Pool | Offered/s | Completed per offered s | Rejected | Timed out | Start delay p99 ms | End-to-end p99 ms | Longest pool wait ms |
|---|---|---|---|---|---|---|---|---|
| spawn | – | 200 | 200 | 0 | 0 | 1 | 11 | – |
| spawn | – | 800 | 800 | 0 | 0 | 2 | 12 | – |
| spawn | – | 3,200 | 3,200 | 0 | 0 | 2 | 12 | – |
| spawn | – | 12,800 | 12,800 | 0 | 0 | 2 | 12–13 | – |
| executor 8 | – | 200 | 200 | 0 | 0 | 1 | 11 | – |
| executor 8 | – | 800 | 800 | 0 | 0 | 13–14 | 23–24 | – |
| executor 8 | – | 3,200 | 896 | 0 | 4,608 | 250 | 261 | – |
| executor 8 | – | 12,800 | 892–896 | 0 | 23,808–23,816 | 250 | 261 | – |
| executor 32 | – | 200 | 200 | 0 | 0 | 1 | 11 | – |
| executor 32 | – | 800 | 800 | 0 | 0 | 2 | 12 | – |
| executor 32 | – | 3,200 | 3,200 | 0 | 0 | 12 | 22 | – |
| executor 32 | – | 12,800 | 3,568–3,574 | 0 | 18,452–18,464 | 250 | 261 | – |
| executor 128 | – | 200 | 200 | 0 | 0 | 1 | 11 | – |
| executor 128 | – | 800 | 800 | 0 | 0 | 2 | 12 | – |
| executor 128 | – | 3,200 | 3,200 | 0 | 0 | 2 | 12 | – |
| executor 128 | – | 12,800 | 12,800 | 0 | 0 | 15 | 25 | – |

### db

| Config | Pool | Offered/s | Completed per offered s | Rejected | Timed out | Start delay p99 ms | End-to-end p99 ms | Longest pool wait ms |
|---|---|---|---|---|---|---|---|---|
| spawn | 2 | 200 | 200 | 0 | 0 | 1 | 8–14 | 0–5 |
| spawn | 2 | 800 | 800 | 0 | 0 | 2 | 4,069–4,092 | 4,133–4,153 |
| spawn | 2 | 2,400 | 2,324–2,326 | 148–151 | 0 | 15–16 | 14,829–15,686 | 15,000–15,854 |
| spawn | 2 | 6,000 | 2,312–2,313 | 7,374–7,375 | 0 | 16–17 | 15,677–15,774 | 15,835–15,947 |
| executor 8 | 2 | 200 | 200 | 0 | 0 | 1 | 8–11 | 0–1 |
| executor 8 | 2 | 800 | 327–329 | 0 | 942–946 | 250 | 259–1,198 | 2,254–2,261 |
| executor 8 | 2 | 2,400 | 326–328 | 0 | 4,145–4,149 | 250 | 747–949 | 1,540–1,649 |
| executor 8 | 2 | 6,000 | 326–329 | 0 | 11,342–11,348 | 250 | 791–795 | 678–1,333 |
| executor 32 | 2 | 200 | 200 | 0 | 0 | 1 | 8–12 | 0–4 |
| executor 32 | 2 | 800 | 336–338 | 0 | 924–927 | 250 | 2,289–2,295 | 2,294–2,300 |
| executor 32 | 2 | 2,400 | 334–338 | 0 | 4,125–4,132 | 250 | 2,282–2,321 | 2,349–2,351 |
| executor 32 | 2 | 6,000 | 296–340 | 0 | 11,320–11,407 | 250 | 1,777–2,000 | 2,263–2,346 |
| spawn | 8 | 200 | 200 | 0 | 0 | 1 | 8–18 | 0 |
| spawn | 8 | 800 | 800 | 0 | 0 | 2 | 11–41 | 5–34 |
| spawn | 8 | 2,400 | 2,400 | 0 | 0 | 9 | 3,237–4,444 | 3,609–4,514 |
| spawn | 8 | 6,000 | 2,944–3,027 | 5,946–6,112 | 0 | 20–21 | 4,764–5,653 | 4,923–5,759 |
| executor 8 | 8 | 200 | 200 | 0 | 0 | 1 | 8 | 0 |
| executor 8 | 8 | 800 | 800 | 0 | 0 | 2–4 | 11–14 | 0 |
| executor 8 | 8 | 2,400 | 1,132–1,204 | 0 | 2,393–2,535 | 250 | 259 | 0 |
| executor 8 | 8 | 6,000 | 1,138–1,258 | 0 | 9,485–9,724 | 250 | 259 | 0 |
| executor 32 | 8 | 200 | 200 | 0 | 0 | 1 | 8–11 | 0 |
| executor 32 | 8 | 800 | 800 | 0 | 0 | 2 | 10–19 | 3–13 |
| executor 32 | 8 | 2,400 | 1,144–1,270 | 0 | 2,261–2,511 | 250 | 818–876 | 1,763–1,911 |
| executor 32 | 8 | 6,000 | 1,103–1,244 | 0 | 9,511–9,794 | 250 | 708–750 | 1,330–1,622 |
| spawn | 32 | 200 | 200 | 0 | 0 | 1 | 8–11 | 0 |
| spawn | 32 | 800 | 800 | 0 | 0 | 2 | 10–14 | 0 |
| spawn | 32 | 2,400 | 2,400 | 0 | 0 | 2 | 11–15 | 2–5 |
| spawn | 32 | 6,000 | 5,646–6,000 | 0–709 | 0 | 12–18 | 1,335–1,664 | 1,546–2,039 |
| executor 8 | 32 | 200 | 200 | 0 | 0 | 1 | 7–8 | 0 |
| executor 8 | 32 | 800 | 800 | 0 | 0 | 2 | 10–11 | 0 |
| executor 8 | 32 | 2,400 | 1,202–1,220 | 0 | 2,359–2,397 | 250 | 259–260 | 0 |
| executor 8 | 32 | 6,000 | 1,168–1,242 | 0 | 9,516–9,663 | 250 | 259–260 | 0 |
| executor 32 | 32 | 200 | 200 | 0 | 0 | 1 | 8–10 | 0 |
| executor 32 | 32 | 800 | 800 | 0 | 0 | 2 | 10–11 | 0 |
| executor 32 | 32 | 2,400 | 2,400 | 0 | 0 | 2 | 14 | 0 |
| executor 32 | 32 | 6,000 | 3,814–4,959 | 0 | 2,082–4,373 | 250 | 259–264 | 0 |

### Overload and recovery

| Series | Config | Overload: completed / rejected / timed out | Recovery phase end-to-end p99 ms | Recovery-phase p99 by 250 ms bucket (first / last) | Time until bucket p99 < 50 ms |
|---|---|---|---|---|---|
| cpu-recovery r1 | spawn | 27,639 / 0 / 72,361 | 2 | 251 / 1 | 250 ms |
| cpu-recovery r1 | executor 4 | 64,718 / 35,282 / 0 | 98 | 132 / 1 | 250 ms |
| db-recovery r1 | spawn | 5,830 / 6,170 / 0 | 4810 | 4831 / 2188 | not within the phase |
| db-recovery r1 | executor 32 | 2,358 / 0 / 9,642 | 244 | 400 / 9 | 500 ms |
| cpu-recovery r2 | spawn | 27,445 / 0 / 72,555 | 2 | 251 / 1 | 250 ms |
| cpu-recovery r2 | executor 4 | 65,757 / 34,243 / 0 | 98 | 132 / 1 | 250 ms |
| db-recovery r2 | spawn | 5,895 / 6,105 / 0 | 4905 | 4955 / 1416 | not within the phase |
| db-recovery r2 | executor 32 | 2,257 / 0 / 9,743 | 247 | 453 / 8 | 500 ms |

## What the measurements show

1. **Short CPU jobs.** On 4 CPUs, thread-per-job `spawn` saturates at about 14,000 jobs/s: creating and joining a
   thread per job dominates, and from 25,000/s on most jobs miss the deadline.
   - An executor with 4–32 workers completes about 33,000/s, rejects the excess immediately (queue full), and keeps
     the start-delay p99 near 145 ms. That is the time to drain a full 4,096-slot queue.
   - With 2 workers it caps at about 17,500/s, because only half the CPUs are used.
   - More workers than CPUs (32) gave the same throughput as 4 or 8, with a slightly worse tail at 50,000/s
     (p99 189–230 vs 143 ms).
2. **Blocking jobs.** Here an executor's throughput is bounded by `workers / block time` (8 → ~890/s,
   32 → ~3,570/s), and everything above that times out. `spawn` has no such bound and ran 12,800/s at a 12 ms p99,
   at the cost of one thread per in-flight job. **Blocking work needs a pool sized for its concurrency, not for the
   CPU count.** This is the trade-off #552's per-route policies exist for.
3. **Database jobs.** The pool size bounds throughput: pool 2 gives about 330/s, and pool 8 about 1,100–1,270/s
   (8 connections / ~6.5 ms per transaction). Every admitted job runs to completion, and the database state always
   matched.
   - **spawn admits everything.** Excess work then queues on the pool's condition variable with no time limit, and
     end-to-end p99 grows to 1.3–16 s (worse with smaller pools) while the start delay still looks fine (≤ 21 ms). Above 4,096 in flight, spawn
     rejects through the task budget.
   - **An executor whose workers ≤ pool size** never waits for a connection (longest pool wait 0–2 ms). Excess work
     times out in the executor queue, and end-to-end p99 stays at 259 ms, the deadline plus one transaction.
   - **Workers > pool size** (32 workers on 8 or 2 connections) moves the queue into the pool. Jobs pass the start
     deadline and then wait up to 2.3 s for a connection. Throughput is not higher.
4. **Recovery after overload.**
   - CPU: both modes are back to millisecond delays within 250 ms of the load dropping.
   - Database: the executor recovers within 500 ms. Spawn does not recover within the 4 s recovery phase:
     end-to-end p99 is still 1.4–2.2 s at its end, because thousands of admitted transactions are still draining
     through 8 connections.

## Proposals (not applied)

No default was changed in this issue. Two changes are supported by the data:

- **Bounded pool acquisition.** A connection request waits forever today, which is what turns overload into
  multi-second tails for spawn-based and oversized executors (points 3 and 4).
  - A configurable acquisition timeout (for example `[database] acquire_timeout_ms`) that fails the statement
    visibly would cap these tails at the timeout.
  - The trade-off is that requests are rejected under load instead of completing late. Picking a default value needs
    its own measurement, because the right value depends on the service's latency budget.
- **Guidance: size DB executors at most to the pool.** For database work, executor workers ≤ `[database] pool` gave
  the same throughput as larger executors, with no pool waits and a bounded tail. This is documentation, not a
  default change, because executors are created explicitly.

## Limitations

- These are 2-second points with two repetitions on one machine. Ranges show repeat spread, not confidence
  intervals.
- The 1 ms clock limits small delays to 1–2 ms.
- One job shape per kind. No HTTP, so it shows scheduling and pool effects only, not transport.
- PostgreSQL is local (docker loopback): network latency to a remote database would lengthen every hold.
