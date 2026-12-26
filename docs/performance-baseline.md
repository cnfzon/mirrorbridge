# Performance baseline

CPU time of the orchestrator core, measured on 2026-12-26 on the branch of P1B-2. It is a reference to notice regressions. **It is not the latency of a tap or of the picture**, which needs a phone, a network and the adapters of later phases, and it is no result of the Windows target PC.

| | |
|---|---|
| Command | `cargo bench -p mirrorbridge-orchestrator --bench reducer` |
| Machine | Shared cloud VM, 4 cores, Intel Xeon at 2.30 GHz, Linux |
| Compiler and profile | rustc 1.100.1, `bench` profile (optimized) |
| Method | Two clock readings around one call. The clock itself costs about 22 ns, which is not subtracted. |
| Not measured | Windows, other CPUs, an executor, any I/O |

| Operation | Median ns | P95 ns | P99 ns | Max ns | Samples |
|---|---|---|---|---|---|
| Reading the clock | 22 | 28 | 30 | 39806 | 200000 |
| Session derivation (groups of 100) | 2 | 3 | 3 | 355 | 20000 |
| Gate evaluation (groups of 100) | 2 | 2 | 3 | 210 | 20000 |
| Admission of a command | 40 | 41 | 58 | 30752 | 200000 |
| Transition: time only | 222 | 345 | 479 | 50224 | 200000 |
| Transition: a new frame | 218 | 362 | 600 | 61090 | 200000 |
| Transition: a command is dispatched | 227 | 269 | 350 | 58462 | 200000 |
| Transition: a stale event | 88 | 94 | 111 | 38571 | 200000 |
| Geometry: a change closes input | 205 | 238 | 302 | 34807 | 200000 |
| Cleanup: a release returned | 199 | 236 | 296 | 47070 | 200000 |
| Geometry: the acknowledgement asks for the second reading | 207 | 281 | 342 | 967588 | 200000 |
| Geometry: the second reading commits | 224 | 252 | 356 | 181766 | 200000 |
| Event snapshot without news | 215 | 289 | 351 | 164234 | 200000 |
| Event snapshot with three events | 239 | 295 | 387 | 103951 | 200000 |
| Replay of 12711 events, for each event | 229 | 349 | 374 | 448 | 500 |

The first three rows are the time of one operation. Derivation and gate are too fast for one measurement, so a sample is the mean of 100 calls. A replay sample is the mean of all events of the trace. The maxima include interruptions by the operating system and by other machines on the same host. They say nothing about the reducer.

## Memory

| Item | Value |
|---|---|
| `State`, `Event`, `Effect` | 1,536, 112 and 112 bytes |
| Effects of one transition | At most 16 by contract. The most in the property tests was 4. |
| Heap allocations of a transition | None without effects, one with effects, one more while a button or finger is pressed |
| Heap allocations of `admit()` | None |

The allocations were counted once with a throwaway allocator outside the repository. No test checks them. The limits of effects and state are checked by the property tests.
