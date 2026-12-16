# HTTP and PostgreSQL measurements on Linux x86-64

Tinox and Go both met the budget at 3,000 mixed requests/s. At 12,000 both exceeded the p99 limit, and Tinox also missed responses in its second run. JSON validation and CRUD reached different passing points on this grid. **Two short repetitions cannot establish a capacity ratio.** At the same offered rate of 64,000 JSON requests/s the worse p99 was 4.373 ms for Tinox and 1.044 ms for Go. Both had zero errors there.

## Sweep

The complete December 16, 2026 run contains 3,975,600 scheduled requests across 72 phases. For each row, rates and p99 refer to the highest level that passed the 20 ms p99 and 0.1% error limits twice. The last column shows the next tested level. Rates are requests per second.

| Workload | Stack | Passing offered rate | Mean achieved rate | Worse p99 (ms) | Next level that missed the budget |
| --- | --- | ---: | ---: | ---: | ---: |
| JSON | Tinox | 200,000 | 199,653 | 18.363 | 400,000 in the supplemental test |
| JSON | Go | 64,000 | 63,999 | 1.041 | 200,000 |
| CRUD | Tinox | 2,400 | 2,399 | 8.546 | 8,000 |
| CRUD | Go | 1,200 | 1,199 | 7.045 | 2,400 |
| Mixed | Tinox | 3,000 | 3,000 | 5.144 | 12,000 |
| Mixed | Go | 3,000 | 2,999 | 8.854 | 12,000 |

All listed passing points had zero unsuccessful slots. The highest scheduled CRUD and mixed points were 8,000 and 12,000 respectively. At 2,400 CRUD requests/s Go passed once at 7.599 ms p99, then missed 13.49% of slots in the second run. Tinox passed twice. At 8,000 roughly 69–71% of CRUD slots failed across the two stacks. At 12,000 mixed requests/s Go returned all requested values correctly with p99 between 46.697 and 100.935 ms. Tinox's p99 ranged from 163.997 to 252.637 ms, with 5.53% unsuccessful slots in the second repetition. These tails are materially worse than the lower-rate observations.

At 200,000 JSON requests/s Tinox's p99 varied from 9.154 to 18.363 ms. Go's p99 was about 250 ms and approximately 19.6% of slots expired before dispatch. The [supplemental experiment](peak/metrics.csv) offered 400,000 requests/s for two seconds to each stack twice, after one second at 2,000. Tinox delivered 207,238–212,773 successful requests/s and Go delivered 145,936–148,487. More than 40% of scheduled slots expired in every run. Neither met the budget. This is a separate overload probe with different warm-up and duration.

## Sustained phase and resource costs

All twelve 20-second phases returned the correct values without errors. CPU seconds are the mean for one phase. The p99 and memory columns use the higher observation from the two repetitions.

| Workload | Stack | Offered/s | p99 (ms) | App CPU seconds | App RSS (MiB) | App cgroup (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| JSON | Tinox | 2,000 | 1.106 | 0.237 | 27.6 | 20.6 |
| JSON | Go | 2,000 | 1.112 | 0.477 | 17.3 | 13.1 |
| CRUD | Tinox | 400 | 9.347 | 0.168 | 23.6 | 18.4 |
| CRUD | Go | 400 | 5.411 | 0.337 | 18.7 | 13.4 |
| Mixed | Tinox | 500 | 3.608 | 0.215 | 21.4 | 14.4 |
| Mixed | Go | 500 | 3.528 | 0.419 | 18.7 | 14.0 |

On these three inputs the Tinox process consumed less CPU time and had higher observed RSS. The two memory counters account for shared pages differently. The median time to HTTP readiness across six process starts was 188.0 ms for Tinox and 170.7 ms for Go. Tinox's executable occupied 537,712 bytes and its scratch image 15,867,404 bytes including libraries. Go's executable occupied 10,920,096 bytes and its image 10,920,157 bytes.

The [primary](results/environment.json) and [supplemental](peak/environment.json) builds used identical service sources, library files, load client and toolchains. The launcher gained the optional peak schedule between runs. The Tinox executable hashes differ despite equal sizes. The cause was not isolated. Treat the commands as a reproducible procedure without a byte-for-byte build guarantee.

## How to read the measurements

The sweep numbers come from the [complete series](results/metrics.csv). Each point has two three-second repetitions. The threshold is p99 ≤ 20 ms on correct responses and errors ≤ 0.1% of all offered requests, in both repetitions. The successful rate includes the time to drain outstanding work. The observed ceiling depends on the discrete rates chosen. All raw samples, including failures, are in the matching directory. See the [method and commands](README.md).

In particular, an expired write can cause later reads to see an unexpected value. The controller and driver see the same errors a client sees. Counts of incorrect responses under overload are not counts of independent application defects. A queueing delay close to the 250 ms expiry can also leave a high fraction of excellent service times invisible in the end-to-end tail. We did not independently establish generator headroom. Attribute saturation to this complete setup.

## Earlier attempts

- The [pilot](pilot/metrics.csv) contains all 60 measured phases and 1,206,000 scheduled requests. It used two-second sweep points up to 64,000, 12,000 and 20,000 requests/s respectively, and ran the sustained phase after overload. It used a single 250 ms deadline from intended send to response completion. Overdue operations cancelled connections and contaminated following phases. The host was also running an unrelated compiler measurement during part of the pilot. Exclude these samples from the comparison.
- A [second series](interrupted/metrics.csv) retained the single deadline and changed the order and rate grid. At 200,000 JSON requests/s the Go run incurred 105,624 network timeouts. The host showed approximately 28,000 sockets in TIME_WAIT for the same Docker bridge destination. All 400 slots of the next cold phase encountered transport errors. The next Go service readiness probe ultimately failed with a connection reset. All 18 completed phases and 1,820,400 scheduled slots are retained. The report rejects this partial matrix. The observations support a connection churn explanation, but do not prove a specific kernel or runtime defect.
- The complete series uses the separate queue and network deadlines described in the README. Both checks use the same response contract. The earlier attempts also omitted the Go build flag `-buildvcs=false`. The current `--pilot` flag reproduces the earlier schedule with the corrected client. The old transport behavior is excluded from the default runner to avoid inducing connection churn on another host.
- During harness development the first version check did not recognize the local Go build suffix. The initial packaging step also attempted to hash a Tinox build directory. These were setup failures before any requests were timed. The runner now checks the version prefix and moves only the application binary into its image directory.

## Limits

These are single-host observations on a shared Linux machine. The services had fixed CPU sets, but other host tasks were free to use those cores. The small number of repetitions cannot establish a typical tail across machines. The 20-second phases exercise short sustained traffic, not long-term memory stability. Readiness includes Docker startup and a validation request. The database and host page cache are reused. The contract covers typed values and single-statement transactions only. Do not extrapolate these figures to general language speed, production capacity, or other database and HTTP stacks.
