# Performance baseline

CPU time of the orchestrator core, measured on 2026-12-27 on the branch of P1B-3, step S1. It is a reference to notice regressions. **It is not the latency of a tap or of the picture**, which needs a phone, a network and the adapters of later phases, and it is no result of the Windows target PC.

| | |
|---|---|
| Command | `cargo bench -p mirrorbridge-orchestrator --bench reducer` |
| Machine | Shared cloud VM, 4 cores, Intel Xeon at 2.30 GHz, Linux |
| Compiler and profile | rustc 1.100.1, `bench` profile (optimized) |
| Method | Two clock readings around one call. The clock itself costs about 22 ns, which is not subtracted. |
| Not measured | Windows, other CPUs, an executor, any I/O |

| Operation | P1B-2 median ns | Median ns | P95 ns | P99 ns | Max ns | Samples |
|---|---|---|---|---|---|---|
| Reading the clock | 22 | 22 | 22 | 27 | 15583 | 200000 |
| Session derivation (groups of 100) | 2 | 2 | 2 | 2 | 358 | 20000 |
| Gate evaluation (groups of 100) | 2 | 2 | 2 | 2 | 146 | 20000 |
| Admission of a command | 40 | 41 | 42 | 43 | 29055 | 200000 |
| Transition: time only | 205 | 251 | 256 | 295 | 30002 | 200000 |
| Transition: a new frame | 212 | 264 | 270 | 307 | 33800 | 200000 |
| Transition: a command is dispatched | 233 | 289 | 296 | 333 | 35034 | 200000 |
| Transition: a stale event | 92 | 107 | 110 | 136 | 37871 | 200000 |
| Geometry: a change closes input | 215 | 273 | 284 | 312 | 22993 | 200000 |
| Cleanup: a release returned | 209 | 263 | 271 | 308 | 42492 | 200000 |
| Geometry: the acknowledgement asks for the second reading | 217 | 269 | 278 | 305 | 22827 | 200000 |
| Geometry: the second reading commits | 232 | 293 | 304 | 363 | 56229 | 200000 |
| Event snapshot without news | 221 | 272 | 295 | 325 | 28760 | 200000 |
| Event snapshot with three events | 240 | 297 | 320 | 337 | 17272 | 200000 |
| Next deadline (groups of 100) | — | 47 | 48 | 54 | 1114 | 20000 |
| Liveness evaluation (groups of 100) | — | 6 | 6 | 7 | 172 | 20000 |
| Probe: the next one is requested | — | 418 | 431 | 489 | 23668 | 200000 |
| Probe: it was sent | — | 267 | 294 | 394 | 350776 | 200000 |
| Probe: it was answered | — | 263 | 270 | 312 | 28112 | 200000 |
| Probe: an answer of an old epoch | — | 108 | 171 | 198 | 46005 | 200000 |
| Probe: an answer arrives twice | — | 259 | 267 | 307 | 29294 | 200000 |
| Liveness: a slow probe closes input | — | 424 | 517 | 740 | 26694 | 200000 |
| Liveness: the second fast probe opens input | — | 273 | 495 | 660 | 227590 | 200000 |
| Pipeline: the decoder fails and input closes | — | 283 | 301 | 329 | 29218 | 200000 |
| Catch-up after a loop that stood still for 60 s | — | 781 | 804 | 1057 | 33011 | 200000 |
| Replay of 12711 events, for each event | 203 | 273 | 365 | 430 | 480 | 500 |
| One hour with probes: 28800 events, for each event | — | 311 | 385 | 479 | 501 | 200 |

The column "P1B-2" is `main` at `ecf530b`, measured directly before on the same machine. A transition is 45 to 60 ns slower than there, and the long replay 70 ns. This is the cost of this step and no difference of the machine: every transition copies a state that is 176 bytes larger, and checks more deadlines. The step changes nothing at `admit()`.

The first three rows are the time of one operation. Derivation, gate, next deadline and liveness are too fast for one measurement, so a sample is the mean of 100 calls. A replay sample is the mean of all events of the trace. The maxima include interruptions by the operating system and by other machines on the same host. They say nothing about the reducer.

## Memory

| Item | Value |
|---|---|
| `State`, `Event`, `Effect` | 1,712, 112 and 112 bytes (P1B-2: 1,536, 112 and 112) |
| Effects of one transition | At most 16 by contract. The most in the property tests of P1B-2 was 4. A transition contains at most one request for a probe. |
| Probes in the state | 1 requested, 4 unanswered, 1 answered |
| Heap allocations of a transition | None without effects, one with effects, one more while a button or finger is pressed |
| Heap allocations of `admit()` and `next_deadline()` | None |
| Heap allocations for a probe | One for its request, none for its sending and its answer |

The allocations were counted with a throwaway allocator outside the repository. No test checks them. The limits of effects and state are checked by the property tests.
